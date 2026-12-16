//! The environment: skybox, global lighting, water sphere, and an **Icosphere
//! Triangle Quadtree (Geodesic Quadtree)** planet terrain. See [`Planet`].
//!
//! Starts from the 20 faces of an icosahedron (`depth = 0`) and recursively
//! splits each triangle into 4 child triangles (`1 → 4 → 16 → …`, up to
//! `MAX_DEPTH = 6`) based on distance to the player, shuttle and camera.
//! Every leaf renders a fixed `D = 4` (`256`-triangle) patch with a coupled
//! Rapier `trimesh` collider and atomic parent↔children swaps backed by an
//! LRU cache keyed by bit-packed `u64` node IDs.

use std::collections::VecDeque;

use genmesh::generators::IcoSphere;
use nalgebra::{vector, Point3, Similarity3, Translation3, UnitQuaternion, Vector3};
use noise::{Fbm, NoiseFn, Perlin};
use rapier3d::{dynamics::RigidBodyBuilder, geometry::ColliderBuilder};
use wasm_bindgen::JsValue;

use super::Backdrop;
use crate::lights::{Ambient, Sun};
use crate::renderer::{Color, Geometry, Material, Mesh, Renderer};
use crate::scene::{Group, Scene};

/// Deterministic terrain elevation and vertex-color sampler on the unit sphere.
struct TerrainSampler {
  /// Broad continent-scale noise.
  macro_noise: Fbm<Perlin>,
  /// Higher-frequency local hills and ridges.
  detail_noise: Fbm<Perlin>,
}

impl TerrainSampler {
  /// Macro continent frequency & amplitude (relative to planet radius).
  const FREQUENCY: f64 = 6.;
  const AMPLITUDE: f64 = 0.022;
  /// Fine local terrain detail frequency & amplitude.
  const DETAIL_FREQUENCY: f64 = 32.;
  const DETAIL_AMPLITUDE: f64 = 0.004;
  /// Terrain albedo (linear), from lowlands to highlands.
  const LOWLAND: [f32; 3] = [0.12, 0.28, 0.09];
  const HIGHLAND: [f32; 3] = [0.45, 0.38, 0.28];

  fn new() -> Self {
    Self {
      macro_noise: Fbm::<Perlin>::new(0),
      detail_noise: Fbm::<Perlin>::new(1),
    }
  }

  /// Evaluates world-space radius and linear RGB albedo for a unit-sphere
  /// direction `dir`.
  fn sample(&self, dir: Vector3<f32>) -> (f32, [f32; 3]) {
    let n_macro = self.macro_noise.get([
      dir.x as f64 * Self::FREQUENCY,
      dir.y as f64 * Self::FREQUENCY,
      dir.z as f64 * Self::FREQUENCY,
    ]);
    let n_detail = self.detail_noise.get([
      dir.x as f64 * Self::DETAIL_FREQUENCY,
      dir.y as f64 * Self::DETAIL_FREQUENCY,
      dir.z as f64 * Self::DETAIL_FREQUENCY,
    ]);
    let disp = (Self::AMPLITUDE * n_macro + Self::DETAIL_AMPLITUDE * n_detail) as f32;
    let radius = Planet::RADIUS * (1. + disp);
    let max_amp = (Self::AMPLITUDE + Self::DETAIL_AMPLITUDE) as f32;
    let t = (0.5 + 0.5 * (disp / max_amp)).clamp(0., 1.);
    let color = [
      Self::LOWLAND[0] + (Self::HIGHLAND[0] - Self::LOWLAND[0]) * t,
      Self::LOWLAND[1] + (Self::HIGHLAND[1] - Self::LOWLAND[1]) * t,
      Self::LOWLAND[2] + (Self::HIGHLAND[2] - Self::LOWLAND[2]) * t,
    ];
    (radius, color)
  }
}

/// One node in the geodesic triangle quadtree.
struct QuadNode {
  /// Unique bit-packed key: `[root_face: 5b | depth: 4b | child_path: 2b * depth]`.
  key: u64,
  /// Root icosahedron face index (`0..20`).
  root_face: u8,
  /// Quadtree depth (`0..=Planet::MAX_DEPTH`).
  depth: u8,
  /// Bit-packed 2-bit child indices along the path from the root face.
  path: u64,
  /// Three unit-sphere corner directions in CCW outward winding order.
  corners: [Vector3<f32>; 3],
  /// Approximate world-space centre used for LOD distance checks.
  center: Vector3<f32>,
  /// Four child triangles when split, `None` when this node is a leaf.
  children: Option<Box<[QuadNode; 4]>>,
  /// Whether this node's mesh + collider `Group` is currently inserted in `Scene`.
  in_scene: bool,
}

impl QuadNode {
  /// Packs `(root_face, depth, path)` into a unique `u64` key.
  fn pack_key(root_face: u8, depth: u8, path: u64) -> u64 {
    (root_face as u64) | ((depth as u64) << 5) | (path << 9)
  }

  /// Creates a leaf node for spherical triangle `corners`.
  fn new(
    root_face: u8,
    depth: u8,
    path: u64,
    corners: [Vector3<f32>; 3],
    sampler: &TerrainSampler,
  ) -> Self {
    let planet_center = Vector3::from(Planet::CENTER);
    let avg_dir = (corners[0] + corners[1] + corners[2]).normalize();
    let (r, _) = sampler.sample(avg_dir);
    Self {
      key: Self::pack_key(root_face, depth, path),
      root_face,
      depth,
      path,
      corners,
      center: planet_center + avg_dir * r,
      children: None,
      in_scene: false,
    }
  }

  /// Scene node id for this quadtree patch.
  fn node_name(&self) -> String {
    format!("planet_q_{:x}", self.key)
  }

  /// Approximate chord edge length of this triangle in world units.
  fn edge_length(&self) -> f32 {
    Planet::ROOT_EDGE / (1u32 << self.depth) as f32
  }

  /// Splits `[a, b, c]` at edge midpoints into 4 CCW outward child triangles.
  fn split_corners([a, b, c]: [Vector3<f32>; 3]) -> [[Vector3<f32>; 3]; 4] {
    let ab = (a + b).normalize();
    let bc = (b + c).normalize();
    let ca = (c + a).normalize();
    [
      [a, ab, ca],
      [ab, b, bc],
      [ca, bc, c],
      [ab, bc, ca],
    ]
  }

  /// Constructs the 4 child `QuadNode`s of this node.
  fn make_children(&self, sampler: &TerrainSampler) -> Box<[QuadNode; 4]> {
    let child_corners = Self::split_corners(self.corners);
    let next_depth = self.depth + 1;
    let shift = 2 * self.depth as u64;
    Box::new([
      Self::new(self.root_face, next_depth, self.path, child_corners[0], sampler),
      Self::new(self.root_face, next_depth, self.path | (1 << shift), child_corners[1], sampler),
      Self::new(self.root_face, next_depth, self.path | (2 << shift), child_corners[2], sampler),
      Self::new(self.root_face, next_depth, self.path | (3 << shift), child_corners[3], sampler),
    ])
  }
}

/// CPU geometry produced for one fixed-size leaf patch before GPU upload.
struct LeafData {
  /// Renderable geometry (surface triangles + downward seam skirts).
  geometry: Geometry,
  /// Per-vertex linear RGB colors matching `geometry.vertices`.
  colors: Vec<[f32; 3]>,
  /// Surface-only vertices for the Rapier `trimesh` collider.
  collider_vertices: Vec<Point3<f32>>,
  /// Surface-only triangle indices for the Rapier `trimesh` collider.
  collider_indices: Vec<[u32; 3]>,
}

/// LRU cache of detached quadtree leaf [`Group`]s keyed by bit-packed `u64` node key.
struct LeafCache {
  entries: VecDeque<(u64, Group)>,
  capacity: usize,
}

impl LeafCache {
  fn new(capacity: usize) -> Self {
    Self {
      entries: VecDeque::with_capacity(capacity),
      capacity,
    }
  }

  fn push(&mut self, key: u64, group: Group) {
    if let Some(pos) = self.entries.iter().position(|(k, _)| *k == key) {
      self.entries.remove(pos);
    }
    if self.entries.len() >= self.capacity {
      self.entries.pop_front();
    }
    self.entries.push_back((key, group));
  }

  fn take(&mut self, key: u64) -> Option<Group> {
    let pos = self.entries.iter().position(|(k, _)| *k == key)?;
    self.entries.remove(pos).map(|(_, g)| g)
  }
}

/// Manages the planet via a 20-root **Icosphere Triangle Quadtree**:
/// - Starts from the 20 faces of an unsubdivided icosahedron (`depth = 0`).
/// - Recursively splits triangles (`1 → 4 → 16 → …` up to [`Planet::MAX_DEPTH`])
///   near the player, shuttle and camera, and merges distant siblings back into
///   their parent with hysteresis.
/// - Every active leaf renders a fixed `D = 4` (`256`-triangle) patch with a
///   coupled Rapier `trimesh` collider: ~66 m triangles on the far side of the
///   globe, smoothly refining down to **~1.0 m** triangles right under your feet.
/// - Parent↔children swaps are atomic (no holes or missing colliders) and backed
///   by an LRU cache keyed by bit-packed `u64` node keys.
pub struct Planet {
  /// Deterministic noise height/color evaluator.
  sampler: TerrainSampler,
  /// The 20 root icosahedron quadtrees (`depth = 0`).
  roots: Vec<QuadNode>,
  /// LRU cache of recently split/merged leaf [`Group`]s.
  cache: LeafCache,
}

impl Planet {
  /// Planet radius in world units (metres). Also caps camera zoom-out.
  pub const RADIUS: f32 = 1000.;
  /// Planet centre in world space.
  pub const CENTER: [f32; 3] = [0., -Self::RADIUS - 10., 0.];
  /// Chord edge length of an icosahedron face on a sphere of [`Self::RADIUS`].
  const ROOT_EDGE: f32 = 1051.4622;
  /// Maximum quadtree split depth (`depth = 5` with `LEAF_SUBDIVISIONS = 3` → ~4.1 m tris).
  pub const MAX_DEPTH: u8 = 5;
  /// Fixed subdivision inside every quadtree leaf (`4³ = 64` triangles, 45 vertices).
  pub const LEAF_SUBDIVISIONS: usize = 3;
  /// Split a leaf when `distance < edge_length * SPLIT_FACTOR`.
  const SPLIT_FACTOR: f32 = 1.4;
  /// Merge 4 leaf siblings back to parent when all are beyond `parent_edge * MERGE_FACTOR`.
  const MERGE_FACTOR: f32 = 1.8;
  /// Maximum quadtree splits (each builds up to 4 × 64 = 256 tris) per frame.
  const MAX_SPLITS_PER_FRAME: usize = 4;
  /// Maximum detached leaf `Group`s retained in the LRU cache.
  const CACHE_CAPACITY: usize = 256;
  /// Depth below the terrain surface required before popping a fallen body back out,
  /// avoiding false triggers from small precision or slope-contact errors.
  const UNDERGROUND_BUFFER: f32 = 4.;

  /// Builds the static environment [`Group`] (`"skybox"`, `"sun"`, `"ambient"`,
  /// `"hydrosphere"`) and returns it alongside the 20-root [`Planet`] quadtree
  /// controller.
  ///
  /// Call [`Planet::preload`] after adding the group to [`Scene`] so the entire
  /// globe and initial high-res leaves around spawn are populated before frame 0.
  ///
  /// # Errors
  /// If mesh creation or a skybox image load fails.
  pub async fn new(renderer: &Renderer) -> Result<(Group, Self), JsValue> {
    let hydrosphere = {
      let geo = Geometry::from_genmesh(&IcoSphere::subdivide(4));
      let mesh = Mesh::new(
        renderer,
        &geo,
        &Material::new(Color::rgb(0.01, 0.17, 0.45))
          .with_roughness(0.2)
          .with_double_sided(true),
      )
      .await?;
      Group::new("hydrosphere")
        .with_mesh(mesh)
        .with_transform(Similarity3::from_parts(
          Translation3::from(Self::CENTER),
          UnitQuaternion::identity(),
          Self::RADIUS,
        ))
    };

    let sampler = TerrainSampler::new();
    let ico = Geometry::from_genmesh(&IcoSphere::new());
    let roots = Self::build_roots(&ico, &sampler);

    let sun = Group::new("sun").with_light(Sun::new(
      vector![-0.4, -1., -0.6],
      Color::rgb(1., 0.95, 0.85),
      3.,
    ));
    let ambient = Group::new("ambient").with_light(Ambient::new(Color::rgb(0.6, 0.7, 1.), 0.05));
    let group = Group::new("planet")
      .with_child(Backdrop::new(renderer).await?)
      .with_child(sun)
      .with_child(ambient)
      .with_child(hydrosphere);

    let planet = Self {
      sampler,
      roots,
      cache: LeafCache::new(Self::CACHE_CAPACITY),
    };
    Ok((group, planet))
  }

  /// Creates the 20 root `QuadNode`s from an unsubdivided icosahedron.
  fn build_roots(ico: &Geometry, sampler: &TerrainSampler) -> Vec<QuadNode> {
    ico
      .indices
      .chunks_exact(3)
      .enumerate()
      .map(|(i, tri)| {
        let corners =
          [tri[0], tri[1], tri[2]].map(|idx| Vector3::from(ico.vertices[idx as usize]).normalize());
        QuadNode::new(i as u8, 0, 0, corners, sampler)
      })
      .collect()
  }

  /// Synchronously populates the 20 root faces and splits all quadtree nodes
  /// around `focus_points` down to their target depth before frame 0.
  pub fn preload(&mut self, scene: &mut Scene, renderer: &Renderer, focus_points: &[Vector3<f32>]) {
    // Insert any uninitialized root leaves first, then split to full depth.
    for root in &mut self.roots {
      if !root.in_scene && root.children.is_none() {
        let group = Self::build_leaf_group(root, &self.sampler, renderer);
        if scene.add_group(group).is_ok() {
          root.in_scene = true;
        }
      }
    }
    self.update_with_budget(scene, renderer, focus_points, usize::MAX);
  }

  /// Splits nearby quadtree leaves and merges distant sibling leaves around
  /// `focus_points`, keeping the planet smoothly covered with coupled render +
  /// Rapier `trimesh` colliders. Call once per frame before [`Scene::physics`].
  pub fn update(&mut self, scene: &mut Scene, renderer: &Renderer, focus_points: &[Vector3<f32>]) {
    self.update_with_budget(scene, renderer, focus_points, Self::MAX_SPLITS_PER_FRAME);
  }

  /// Evaluates the exact terrain surface radius from [`Planet::CENTER`] along
  /// unit direction `dir`.
  pub fn surface_radius(&self, dir: Vector3<f32>) -> f32 {
    self.sampler.sample(dir).0
  }

  /// If node `node`'s rigid body has fallen more than
  /// [`Self::UNDERGROUND_BUFFER`] units beneath the terrain surface, pops it
  /// back out to `surface_radius + clearance` and cancels inward radial velocity.
  pub fn rescue_underground(&self, scene: &mut Scene, node: &str, clearance: f32) {
    let Some(body) = scene.get_body_mut(node) else {
      return;
    };
    let center = Vector3::from(Self::CENTER);
    let offset = *body.translation() - center;
    let dist = offset.norm();
    let up = if dist > 1e-6 {
      offset / dist
    } else {
      Vector3::y()
    };
    let surface_r = self.surface_radius(up);
    if dist < surface_r - Self::UNDERGROUND_BUFFER {
      body.set_translation(center + up * (surface_r + clearance), true);
      let vel = *body.linvel();
      let v_up = vel.dot(&up);
      if v_up < 0. {
        body.set_linvel(vel - up * v_up, true);
      }
    }
  }

  /// Minimum Euclidean distance from `point` to any of `focus_points`.
  fn min_dist(point: Vector3<f32>, focus_points: &[Vector3<f32>]) -> f32 {
    focus_points
      .iter()
      .map(|p| (point - p).norm_squared())
      .fold(f32::INFINITY, f32::min)
      .sqrt()
  }

  /// Whether a leaf at `depth` and distance `dist` should split into 4 children.
  fn should_split(depth: u8, dist: f32) -> bool {
    if depth >= Self::MAX_DEPTH {
      return false;
    }
    let edge = Self::ROOT_EDGE / (1u32 << depth) as f32;
    dist < edge * Self::SPLIT_FACTOR
  }

  /// Whether a parent at `parent_depth` should merge its 4 leaf children back
  /// (when its own centre and all 4 children are beyond the merge threshold).
  fn should_merge(parent_depth: u8, parent_dist: f32) -> bool {
    let edge = Self::ROOT_EDGE / (1u32 << parent_depth) as f32;
    parent_dist > edge * Self::MERGE_FACTOR
  }

  /// Traverses all 20 root quadtrees, merging distant sibling groups and
  /// splitting nearby leaves up to `max_splits` per call.
  fn update_with_budget(
    &mut self,
    scene: &mut Scene,
    renderer: &Renderer,
    focus_points: &[Vector3<f32>],
    max_splits: usize,
  ) {
    if focus_points.is_empty() {
      return;
    }
    let mut splits_left = max_splits;
    for root in &mut self.roots {
      Self::update_node(
        root,
        &self.sampler,
        &mut self.cache,
        scene,
        renderer,
        focus_points,
        &mut splits_left,
      );
    }
  }

  /// Recursively updates one quadtree node: merges distant leaf siblings first,
  /// then splits nearby leaves while `splits_left > 0`.
  fn update_node(
    node: &mut QuadNode,
    sampler: &TerrainSampler,
    cache: &mut LeafCache,
    scene: &mut Scene,
    renderer: &Renderer,
    focus_points: &[Vector3<f32>],
    splits_left: &mut usize,
  ) {
    if node.children.is_some() {
      // First update children bottom-up so grand-children can merge before us.
      if let Some(children) = node.children.as_mut() {
        for child in children.iter_mut() {
          Self::update_node(child, sampler, cache, scene, renderer, focus_points, splits_left);
        }
      }

      // If all 4 children are leaves and far enough away, atomically merge back to parent.
      let can_merge = node.children.as_ref().is_some_and(|children| {
        let all_leaves = children.iter().all(|c| c.children.is_none());
        if !all_leaves {
          return false;
        }
        let parent_dist = Self::min_dist(node.center, focus_points);
        Self::should_merge(node.depth, parent_dist)
          && children
            .iter()
            .all(|c| Self::should_merge(node.depth, Self::min_dist(c.center, focus_points)))
      });

      if can_merge {
        let parent_group = cache
          .take(node.key)
          .unwrap_or_else(|| Self::build_leaf_group(node, sampler, renderer));
        if let Some(children) = node.children.take() {
          for child in children.into_iter() {
            if child.in_scene {
              if let Some(g) = scene.take_group(&child.node_name()) {
                cache.push(child.key, g);
              }
            }
          }
        }
        if scene.add_group(parent_group).is_ok() {
          node.in_scene = true;
        }
      }
      return;
    }

    // Leaf node: check if we should split into 4 children.
    let dist = Self::min_dist(node.center, focus_points);
    if Self::should_split(node.depth, dist) && *splits_left > 0 {
      let mut children = node.make_children(sampler);
      let mut child_groups = Vec::with_capacity(4);
      let mut built_any = false;
      for child in children.iter() {
        if let Some(cached) = cache.take(child.key) {
          child_groups.push(cached);
        } else {
          built_any = true;
          child_groups.push(Self::build_leaf_group(child, sampler, renderer));
        }
      }
      if built_any {
        *splits_left = splits_left.saturating_sub(1);
      }

      // Atomically remove parent (into cache) and insert all 4 children.
      if node.in_scene {
        if let Some(parent_group) = scene.take_group(&node.node_name()) {
          cache.push(node.key, parent_group);
        }
        node.in_scene = false;
      }
      for (child, group) in children.iter_mut().zip(child_groups) {
        if scene.add_group(group).is_ok() {
          child.in_scene = true;
        }
      }
      node.children = Some(children);

      // Continue recursing into the newly created children while budget allows.
      if *splits_left > 0 {
        if let Some(children) = node.children.as_mut() {
          for child in children.iter_mut() {
            Self::update_node(child, sampler, cache, scene, renderer, focus_points, splits_left);
          }
        }
      }
    }
  }

  /// Builds a fixed-size `D = 4` (`256`-triangle) render + Rapier `trimesh`
  /// collider [`Group`] for `node`.
  fn build_leaf_group(node: &QuadNode, sampler: &TerrainSampler, renderer: &Renderer) -> Group {
    let skirt_drop = (node.edge_length() * 0.04).clamp(1.0, 20.0);
    let data = Self::subdivide_leaf(node.corners, sampler, Self::LEAF_SUBDIVISIONS, skirt_drop);
    let mesh = Mesh::new_solid(
      renderer,
      &data.geometry,
      &Material::vertex_color(data.colors).with_roughness(0.85),
    );
    let collider = ColliderBuilder::trimesh(data.collider_vertices, data.collider_indices).build();
    let body = RigidBodyBuilder::fixed()
      .translation(Self::CENTER.into())
      .build();
    Group::new(node.node_name())
      .with_mesh(mesh)
      .with_body(body)
      .with_collider(collider)
  }

  /// Subdivides one spherical triangle `corners` (`[a, b, c]` in CCW order)
  /// `subdivisions` times into `4^subdivisions` displaced surface triangles
  /// plus downward visual skirts along its 3 edges.
  fn subdivide_leaf(
    [a, b, c]: [Vector3<f32>; 3],
    sampler: &TerrainSampler,
    subdivisions: usize,
    skirt_drop: f32,
  ) -> LeafData {
    let n = 1usize << subdivisions;
    let surface_verts = (n + 1) * (n + 2) / 2;
    let surface_tris = n * n;

    let mut vertices = Vec::with_capacity(surface_verts + 6 * (n + 1));
    let mut dirs = Vec::with_capacity(surface_verts);
    let mut colors = Vec::with_capacity(surface_verts + 6 * (n + 1));
    let mut collider_vertices = Vec::with_capacity(surface_verts);
    let mut row_starts = Vec::with_capacity(n + 1);

    let inv_n = 1. / n as f32;
    for i in 0..=n {
      row_starts.push(vertices.len() as u32);
      let wc = i as f32 * inv_n;
      for j in 0..=(n - i) {
        let wb = j as f32 * inv_n;
        let wa = (n - i - j) as f32 * inv_n;
        let dir = (a * wa + b * wb + c * wc).normalize();
        let (r, color) = sampler.sample(dir);
        let p = dir * r;
        vertices.push([p.x, p.y, p.z]);
        dirs.push(dir);
        colors.push(color);
        collider_vertices.push(Point3::new(p.x, p.y, p.z));
      }
    }

    let mut indices = Vec::with_capacity(surface_tris * 3 + 3 * n * 6);
    let mut collider_indices = Vec::with_capacity(surface_tris);
    for i in 0..n {
      let r0 = row_starts[i];
      let r1 = row_starts[i + 1];
      let count = n - i;
      for j in 0..count {
        let ju = j as u32;
        let v00 = r0 + ju;
        let v01 = v00 + 1;
        let v10 = r1 + ju;
        indices.extend_from_slice(&[v00, v01, v10]);
        collider_indices.push([v00, v01, v10]);
        if j + 1 < count {
          let v11 = r1 + ju + 1;
          indices.extend_from_slice(&[v01, v11, v10]);
          collider_indices.push([v01, v11, v10]);
        }
      }
    }

    // Visual-only downward skirts along the 3 CCW perimeter edges to hide LOD seams.
    let edge_ab: Vec<u32> = (0..=n).map(|j| row_starts[0] + j as u32).collect();
    let edge_bc: Vec<u32> = (0..=n).map(|i| row_starts[i] + (n - i) as u32).collect();
    let edge_ca: Vec<u32> = (0..=n).rev().map(|i| row_starts[i]).collect();

    for edge in [edge_ab, edge_bc, edge_ca] {
      let skirt_start = vertices.len() as u32;
      for &top_idx in &edge {
        let top = Vector3::from(vertices[top_idx as usize]);
        let bot = top - dirs[top_idx as usize] * skirt_drop;
        vertices.push([bot.x, bot.y, bot.z]);
        colors.push(colors[top_idx as usize]);
      }
      for s in 0..n as u32 {
        let t0 = edge[s as usize];
        let t1 = edge[s as usize + 1];
        let b0 = skirt_start + s;
        let b1 = b0 + 1;
        indices.extend_from_slice(&[t0, b0, t1, t1, b0, b1]);
      }
    }

    let mut geometry = Geometry {
      vertices,
      normals: vec![],
      tangents: vec![],
      indices,
    };
    geometry.compute_normals();

    LeafData {
      geometry,
      colors,
      collider_vertices,
      collider_indices,
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::collections::HashSet;

  #[test]
  fn quadtree_has_20_roots_unique_keys_and_outward_leaves() {
    let sampler = TerrainSampler::new();
    let ico = Geometry::from_genmesh(&IcoSphere::new());
    let roots = Planet::build_roots(&ico, &sampler);
    assert_eq!(roots.len(), 20);

    // Verify 4-way split preserves CCW outward winding and unique bit-packed keys.
    let children = roots[0].make_children(&sampler);
    let mut keys = HashSet::new();
    keys.insert(roots[0].key);
    for child in children.iter() {
      assert!(keys.insert(child.key), "duplicate quadtree key");
      let data = Planet::subdivide_leaf(child.corners, &sampler, Planet::LEAF_SUBDIVISIONS, 2.0);
      assert_eq!(data.collider_indices.len(), 64);
      assert_eq!(data.collider_vertices.len(), 45);
      for [a, b, c] in data.collider_indices {
        let [pa, pb, pc] = [a, b, c].map(|i| data.collider_vertices[i as usize].coords);
        let face = (pb - pa).cross(&(pc - pa));
        let outward = pa + pb + pc;
        assert!(face.dot(&outward) > 0., "leaf triangle [{a}, {b}, {c}] wound inward");
      }
    }
  }

  #[test]
  fn split_and_merge_thresholds_have_hysteresis() {
    for depth in 0..Planet::MAX_DEPTH {
      let edge = Planet::ROOT_EDGE / (1u32 << depth) as f32;
      assert!(Planet::should_split(depth, edge * 1.2));
      assert!(!Planet::should_split(depth, edge * 1.6));
      assert!(!Planet::should_merge(depth, edge * 1.6));
      assert!(Planet::should_merge(depth, edge * 2.0));
    }
    assert!(!Planet::should_split(Planet::MAX_DEPTH, 0.));
  }

  #[test]
  fn rescue_underground_ignores_small_error_and_pops_out_when_deep() {
    let planet = Planet {
      sampler: TerrainSampler::new(),
      roots: vec![],
      cache: LeafCache::new(16),
    };
    let center = Vector3::from(Planet::CENTER);
    let up = Vector3::y();
    let surface_r = planet.surface_radius(up);

    // 1. Slightly below surface (1.0 < UNDERGROUND_BUFFER = 4.0): should NOT pop out.
    let mut scene = Scene::new();
    let shallow_pos = center + up * (surface_r - 1.0);
    scene
      .add_group(
        Group::new("test").with_body(
          RigidBodyBuilder::dynamic()
            .translation(shallow_pos)
            .linvel(vector![0., -5., 0.])
            .build(),
        ),
      )
      .unwrap();
    planet.rescue_underground(&mut scene, "test", 1.0);
    let after_shallow = *scene.get_body("test").unwrap().translation();
    assert!((after_shallow - shallow_pos).norm() < 1e-5, "small error should not trigger pop-out");

    // 2. Significantly underground (10.0 > UNDERGROUND_BUFFER): should pop out & cancel fall velocity.
    let deep_pos = center + up * (surface_r - 10.0);
    scene.get_body_mut("test").unwrap().set_translation(deep_pos, true);
    planet.rescue_underground(&mut scene, "test", 1.0);
    let body = scene.get_body("test").unwrap();
    let dist_after = (*body.translation() - center).norm();
    assert!(
      (dist_after - (surface_r + 1.0)).abs() < 1e-3,
      "expected pop-out to surface + 1.0, got {dist_after} vs {}",
      surface_r + 1.0
    );
    assert!(body.linvel().y >= 0., "downward velocity should be cancelled");
  }
}
