//! The environment: skybox, global lighting, and two **Icosphere Triangle
//! Quadtree (Geodesic Quadtree)** planetary layers — solid terrain and
//! translucent PBR water. See [`Planet`].
//!
//! Both layers start from the 20 faces of an icosahedron (`depth = 0`) and
//! recursively split each triangle into 4 child triangles (`1 → 4 → 16 → …`,
//! up to `MAX_DEPTH = 5`) based on distance to the player, shuttle and camera.
//! Every leaf renders a fixed `D = 3` (`64`-triangle) patch with atomic
//! parent↔children swaps backed by an LRU cache keyed by bit-packed `u64` node
//! IDs. Terrain leaves carry coupled Rapier `trimesh` colliders; water leaves
//! are render-only, double-sided, and alpha-blended with high-frequency,
//! low-depth wave displacement.

use std::collections::VecDeque;
use std::rc::Rc;

use genmesh::generators::IcoSphere;
use nalgebra::{vector, Point3, Similarity3, Translation3, UnitQuaternion, Vector3};
use noise::{Fbm, NoiseFn, Perlin};
use rapier3d::{dynamics::RigidBodyBuilder, geometry::ColliderBuilder};
use wasm_bindgen::JsValue;

use super::Backdrop;
use crate::lights::{Ambient, Sun};
use crate::renderer::{Color, Geometry, Material, Mesh, Renderer, TextureSource};
use crate::scene::{Group, Scene};

/// Deterministic elevation and linear-RGB vertex-color evaluator on the unit sphere.
trait SurfaceSampler {
  /// Returns `(world_radius, linear_rgb)` for unit direction `dir`.
  fn sample(&self, dir: Vector3<f32>) -> (f32, [f32; 3]);

  /// Evaluates the continuous smooth outward surface normal at unit direction
  /// `dir` via central finite differences on the tangent plane. Because this
  /// depends only on `dir` (not on a leaf's local triangles or skirts),
  /// adjacent quadtree leaves share bit-for-bit identical normals along seams.
  fn normal(&self, dir: Vector3<f32>, radius: f32) -> [f32; 3] {
    const EPS: f32 = 1e-3;
    let ref_axis = if dir.y.abs() < 0.9 {
      Vector3::y()
    } else {
      Vector3::x()
    };
    let t1 = ref_axis.cross(&dir).normalize();
    let t2 = dir.cross(&t1);

    let r1p = self.sample((dir + t1 * EPS).normalize()).0;
    let r1m = self.sample((dir - t1 * EPS).normalize()).0;
    let r2p = self.sample((dir + t2 * EPS).normalize()).0;
    let r2m = self.sample((dir - t2 * EPS).normalize()).0;

    let inv_2eps_r = 1. / (2. * EPS * radius);
    let slope1 = (r1p - r1m) * inv_2eps_r;
    let slope2 = (r2p - r2m) * inv_2eps_r;
    let n = (dir - t1 * slope1 - t2 * slope2).normalize();
    [n.x, n.y, n.z]
  }
}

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

  /// Elevation-band linear RGB stops `(altitude_m, [r, g, b])`:
  /// seabed → warm beach sand → lush meadow → deep forest → rocky highland → alpine peaks.
  const BIOME_STOPS: [(f32, [f32; 3]); 6] = [
    (-4.0, [0.09, 0.15, 0.12]),
    (0.4, [0.36, 0.30, 0.17]),
    (2.5, [0.07, 0.25, 0.06]),
    (6.0, [0.04, 0.15, 0.05]),
    (10.0, [0.22, 0.18, 0.15]),
    (14.0, [0.58, 0.59, 0.62]),
  ];

  fn new() -> Self {
    Self {
      macro_noise: Fbm::<Perlin>::new(0),
      detail_noise: Fbm::<Perlin>::new(1),
    }
  }

  /// Linearly interpolates the biome elevation ramp at `altitude` (metres above sea level).
  fn biome_color(altitude: f32) -> [f32; 3] {
    let stops = &Self::BIOME_STOPS;
    if altitude <= stops[0].0 {
      return stops[0].1;
    }
    for window in stops.windows(2) {
      let (h0, c0) = window[0];
      let (h1, c1) = window[1];
      if altitude <= h1 {
        let t = ((altitude - h0) / (h1 - h0)).clamp(0., 1.);
        return [
          c0[0] + (c1[0] - c0[0]) * t,
          c0[1] + (c1[1] - c0[1]) * t,
          c0[2] + (c1[2] - c0[2]) * t,
        ];
      }
    }
    stops[stops.len() - 1].1
  }
}

impl SurfaceSampler for TerrainSampler {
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
    let altitude = radius - Planet::RADIUS;
    // Slight biome shift from detail noise breaks up flat contour bands.
    let color = Self::biome_color(altitude + n_detail as f32 * 0.9);
    (radius, color)
  }
}

/// High-frequency, low-depth ocean wave sampler on the unit sphere with a
/// uniform solid blue albedo (no per-vertex color noise).
struct WaterSampler {
  /// Medium-scale ocean swell.
  swell_noise: Fbm<Perlin>,
  /// Fine surface chop/ripples matching the finest quadtree leaf spacing.
  ripple_noise: Perlin,
}

impl WaterSampler {
  /// Swell frequency & low-depth amplitude (~24 m waves, ±1.4 m on a 1000 m planet).
  const SWELL_FREQUENCY: f64 = 42.;
  const SWELL_AMPLITUDE: f64 = 0.0014;
  /// Secondary wave frequency & amplitude (~15 m waves, ±0.5 m on a 1000 m planet).
  const RIPPLE_FREQUENCY: f64 = 68.;
  const RIPPLE_AMPLITUDE: f64 = 0.0005;
  /// Solid ocean blue albedo (linear RGB), tuned so subtle alpha blending over
  /// the green-brown lowland seabed yields an aqua-blue tint near coastlines
  /// and rich deep blue over deeper/shadowed seabed.
  const COLOR: [f32; 3] = [0.015, 0.16, 0.48];

  fn new() -> Self {
    Self {
      swell_noise: Fbm::<Perlin>::new(10),
      ripple_noise: Perlin::new(11),
    }
  }
}

impl SurfaceSampler for WaterSampler {
  fn sample(&self, dir: Vector3<f32>) -> (f32, [f32; 3]) {
    let n_swell = self.swell_noise.get([
      dir.x as f64 * Self::SWELL_FREQUENCY,
      dir.y as f64 * Self::SWELL_FREQUENCY,
      dir.z as f64 * Self::SWELL_FREQUENCY,
    ]);
    let n_ripple = self.ripple_noise.get([
      dir.x as f64 * Self::RIPPLE_FREQUENCY,
      dir.y as f64 * Self::RIPPLE_FREQUENCY,
      dir.z as f64 * Self::RIPPLE_FREQUENCY,
    ]);
    let disp = (Self::SWELL_AMPLITUDE * n_swell + Self::RIPPLE_AMPLITUDE * n_ripple) as f32;
    let radius = Planet::RADIUS * (1. + disp);
    (radius, Self::COLOR)
  }
}

/// Generates a seamlessly tileable `size × size` tangent-space RGBA8 normal map
/// from a multi-octave 4D-torus Perlin height displacement field converted via
/// wrap-around central finite differences `(dh/du, dh/dv)`.
fn generate_normal_map(
  size: u32,
  seed: u32,
  octaves: &[(f64, f64)],
  strength: f32,
) -> TextureSource {
  use std::f64::consts::TAU;
  let n = size as usize;
  let noise = Perlin::new(seed);
  let mut heights = vec![0f32; n * n];
  let inv = 1. / size as f64;

  for y in 0..n {
    let av = TAU * (y as f64 * inv);
    let (sv, cv) = av.sin_cos();
    for x in 0..n {
      let au = TAU * (x as f64 * inv);
      let (su, cu) = au.sin_cos();
      let mut h = 0.0;
      for &(freq, weight) in octaves {
        let r = freq / TAU;
        h += weight * noise.get([r * cu, r * su, r * cv, r * sv]);
      }
      heights[y * n + x] = h as f32;
    }
  }

  let mut pixels = vec![0u8; n * n * 4];
  for y in 0..n {
    let ym = (y + n - 1) % n;
    let yp = (y + 1) % n;
    for x in 0..n {
      let xm = (x + n - 1) % n;
      let xp = (x + 1) % n;
      let dh_du = (heights[y * n + xp] - heights[y * n + xm]) * strength;
      let dh_dv = (heights[yp * n + x] - heights[ym * n + x]) * strength;
      let normal = Vector3::new(-dh_du, -dh_dv, 1.0).normalize();
      let idx = (y * n + x) * 4;
      pixels[idx] = ((normal.x * 0.5 + 0.5).clamp(0., 1.) * 255.).round() as u8;
      pixels[idx + 1] = ((normal.y * 0.5 + 0.5).clamp(0., 1.) * 255.).round() as u8;
      pixels[idx + 2] = ((normal.z * 0.5 + 0.5).clamp(0., 1.) * 255.).round() as u8;
      pixels[idx + 3] = 255;
    }
  }

  TextureSource::Rgba {
    width: size,
    height: size,
    pixels: Rc::from(pixels),
  }
}

/// Generates a seamlessly tileable `size × size` sRGB RGBA8 noisy albedo map
/// using 4D-torus multi-octave Perlin noise to add organic ground mottling,
/// soil/grass patch shifts, and fine mineral speckle when multiplied with
/// elevation vertex colors.
fn generate_albedo_map(size: u32, seed: u32) -> TextureSource {
  use std::f64::consts::TAU;
  let n = size as usize;
  let mottle = Perlin::new(seed);
  let grain = Perlin::new(seed.wrapping_add(1));
  let mut pixels = vec![0u8; n * n * 4];
  let inv = 1. / size as f64;

  for y in 0..n {
    let av = TAU * (y as f64 * inv);
    let (sv, cv) = av.sin_cos();
    for x in 0..n {
      let au = TAU * (x as f64 * inv);
      let (su, cu) = au.sin_cos();

      let sample = |noise: &Perlin, freq: f64| -> f32 {
        let r = freq / TAU;
        noise.get([r * cu, r * su, r * cv, r * sv]) as f32
      };

      // Broad organic ground patches (25–100 m on a 100 m tile) — larger than
      // both land normal relief and water wave displacement.
      let broad = 0.65 * sample(&mottle, 1.0) + 0.35 * sample(&mottle, 2.0);
      let medium = 0.65 * sample(&grain, 2.0) + 0.35 * sample(&grain, 4.0);
      let lum = (0.82 + 0.18 * broad + 0.12 * medium).clamp(0.55, 1.0);
      let warm = (0.5 + 0.5 * sample(&grain, 1.5)).clamp(0., 1.);

      // Subtle earthy-warm vs cool-moss hue shift modulated over luminance.
      let r = (lum * (0.90 + 0.16 * warm)).clamp(0., 1.);
      let g = (lum * (0.96 + 0.08 * (1. - warm))).clamp(0., 1.);
      let b = (lum * (0.82 + 0.14 * (1. - warm))).clamp(0., 1.);

      let idx = (y * n + x) * 4;
      pixels[idx] = (r * 255.).round() as u8;
      pixels[idx + 1] = (g * 255.).round() as u8;
      pixels[idx + 2] = (b * 255.).round() as u8;
      pixels[idx + 3] = 255;
    }
  }

  TextureSource::Rgba {
    width: size,
    height: size,
    pixels: Rc::from(pixels),
  }
}

/// Rendering, LOD, and physics parameters for one quadtree surface layer.
struct LayerConfig {
  /// Prefix for scene node IDs (`"{prefix}_{key:x}"`).
  prefix: &'static str,
  /// Maximum quadtree split depth for this layer.
  max_depth: u8,
  /// Fixed subdivision inside each leaf (`4^leaf_subdivisions` triangles).
  leaf_subdivisions: usize,
  /// Split a leaf when `distance < edge_length * split_factor`.
  split_factor: f32,
  /// Merge 4 sibling leaves when all are beyond `parent_edge * merge_factor`.
  merge_factor: f32,
  /// Maximum new splits built per frame for this layer.
  max_splits_per_frame: usize,
  /// PBR metallic factor (`0` dielectric, `1` metal).
  metallic: f32,
  /// PBR roughness factor (`0.04` glossy .. `1.0` diffuse).
  roughness: f32,
  /// Base alpha (`< 1.0` enables alpha-blended transparent rendering).
  alpha: f32,
  /// Disables back-face culling when `true`.
  double_sided: bool,
  /// Optional shared tileable sRGB albedo texture multiplied into vertex colors.
  albedo_map: Option<TextureSource>,
  /// Shared tileable tangent-space normal map derived from micro-displacement noise.
  normal_map: TextureSource,
  /// Tangent-space normal map XY perturbation strength.
  normal_scale: f32,
  /// UV tiling density per unit sphere radian (`Planet::RADIUS / tile_size_m`).
  uv_tile_scale: f32,
  /// Attaches a fixed Rapier `trimesh` collider to each leaf when `true`.
  with_collider: bool,
  /// Adds downward visual seam skirts along leaf edges when `true`.
  with_skirts: bool,
}

impl LayerConfig {
  /// Whether a leaf at `depth` and distance `dist` should split into 4 children.
  fn should_split(&self, depth: u8, dist: f32) -> bool {
    if depth >= self.max_depth {
      return false;
    }
    let edge = Planet::ROOT_EDGE / (1u32 << depth) as f32;
    dist < edge * self.split_factor
  }

  /// Whether a parent at `parent_depth` should merge its 4 leaf children back.
  fn should_merge(&self, parent_depth: u8, parent_dist: f32) -> bool {
    let edge = Planet::ROOT_EDGE / (1u32 << parent_depth) as f32;
    parent_dist > edge * self.merge_factor
  }
}

/// One node in a geodesic triangle quadtree.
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
  /// Orthonormal `(u_axis, v_axis)` tangent frame inherited from the root
  /// icosahedron face so UVs and tangents are continuous across all LOD splits.
  uv_axes: [Vector3<f32>; 2],
  /// Approximate world-space centre used for LOD distance checks.
  center: Vector3<f32>,
  /// Four child triangles when split, `None` when this node is a leaf.
  children: Option<Box<[QuadNode; 4]>>,
  /// Whether this node's `Group` is currently inserted in `Scene`.
  in_scene: bool,
}

impl QuadNode {
  /// Packs `(root_face, depth, path)` into a unique `u64` key.
  fn pack_key(root_face: u8, depth: u8, path: u64) -> u64 {
    (root_face as u64) | ((depth as u64) << 5) | (path << 9)
  }

  /// Computes a right-handed orthonormal `(u_axis, v_axis)` tangent frame for
  /// a root icosahedron triangle `[a, b, c]` in CCW outward winding order.
  fn root_uv_axes([a, b, c]: [Vector3<f32>; 3]) -> [Vector3<f32>; 2] {
    let n_face = (a + b + c).normalize();
    let u_axis = (b - a).normalize();
    let v_axis = n_face.cross(&u_axis).normalize();
    [u_axis, v_axis]
  }

  /// Creates a leaf node for spherical triangle `corners`.
  fn new<S: SurfaceSampler>(
    root_face: u8,
    depth: u8,
    path: u64,
    corners: [Vector3<f32>; 3],
    uv_axes: [Vector3<f32>; 2],
    sampler: &S,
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
      uv_axes,
      center: planet_center + avg_dir * r,
      children: None,
      in_scene: false,
    }
  }

  /// Scene node id for this quadtree patch.
  fn node_name(&self, prefix: &str) -> String {
    format!("{prefix}_{:x}", self.key)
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
  fn make_children<S: SurfaceSampler>(&self, sampler: &S) -> Box<[QuadNode; 4]> {
    let child_corners = Self::split_corners(self.corners);
    let next_depth = self.depth + 1;
    let shift = 2 * self.depth as u64;
    Box::new([
      Self::new(self.root_face, next_depth, self.path, child_corners[0], self.uv_axes, sampler),
      Self::new(
        self.root_face,
        next_depth,
        self.path | (1 << shift),
        child_corners[1],
        self.uv_axes,
        sampler,
      ),
      Self::new(
        self.root_face,
        next_depth,
        self.path | (2 << shift),
        child_corners[2],
        self.uv_axes,
        sampler,
      ),
      Self::new(
        self.root_face,
        next_depth,
        self.path | (3 << shift),
        child_corners[3],
        self.uv_axes,
        sampler,
      ),
    ])
  }
}

/// CPU geometry produced for one fixed-size leaf patch before GPU upload.
struct LeafData {
  /// Renderable geometry (surface triangles, plus optional downward seam skirts).
  geometry: Geometry,
  /// Per-vertex linear RGB colors matching `geometry.vertices`.
  colors: Vec<[f32; 3]>,
  /// Per-vertex UVs matching `geometry.vertices` for tileable normal mapping.
  uvs: Vec<[f32; 2]>,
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

/// One 20-root geodesic triangle quadtree layer (terrain or water).
struct QuadtreeLayer<S: SurfaceSampler> {
  sampler: S,
  config: LayerConfig,
  roots: Vec<QuadNode>,
  cache: LeafCache,
}

impl<S: SurfaceSampler> QuadtreeLayer<S> {
  fn new(ico: &Geometry, sampler: S, config: LayerConfig, cache_capacity: usize) -> Self {
    let roots = Self::build_roots(ico, &sampler);
    Self {
      sampler,
      config,
      roots,
      cache: LeafCache::new(cache_capacity),
    }
  }

  /// Creates the 20 root `QuadNode`s from an unsubdivided icosahedron.
  fn build_roots(ico: &Geometry, sampler: &S) -> Vec<QuadNode> {
    ico
      .indices
      .chunks_exact(3)
      .enumerate()
      .map(|(i, tri)| {
        let corners =
          [tri[0], tri[1], tri[2]].map(|idx| Vector3::from(ico.vertices[idx as usize]).normalize());
        let uv_axes = QuadNode::root_uv_axes(corners);
        QuadNode::new(i as u8, 0, 0, corners, uv_axes, sampler)
      })
      .collect()
  }

  /// Synchronously populates the 20 root faces and splits all quadtree nodes
  /// around `focus_points` down to their target depth.
  fn preload(&mut self, scene: &mut Scene, renderer: &Renderer, focus_points: &[Vector3<f32>]) {
    for root in &mut self.roots {
      if !root.in_scene && root.children.is_none() {
        let group = Self::build_leaf_group(root, &self.sampler, &self.config, renderer);
        if scene.add_group(group).is_ok() {
          root.in_scene = true;
        }
      }
    }
    self.update_with_budget(scene, renderer, focus_points, usize::MAX);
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
        &self.config,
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
  #[allow(clippy::too_many_arguments)]
  fn update_node(
    node: &mut QuadNode,
    sampler: &S,
    config: &LayerConfig,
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
          Self::update_node(
            child,
            sampler,
            config,
            cache,
            scene,
            renderer,
            focus_points,
            splits_left,
          );
        }
      }

      // If all 4 children are leaves and far enough away, atomically merge back to parent.
      let can_merge = node.children.as_ref().is_some_and(|children| {
        let all_leaves = children.iter().all(|c| c.children.is_none());
        if !all_leaves {
          return false;
        }
        let parent_dist = Planet::min_dist(node.center, focus_points);
        config.should_merge(node.depth, parent_dist)
          && children
            .iter()
            .all(|c| config.should_merge(node.depth, Planet::min_dist(c.center, focus_points)))
      });

      if can_merge {
        let parent_group = cache
          .take(node.key)
          .unwrap_or_else(|| Self::build_leaf_group(node, sampler, config, renderer));
        if let Some(children) = node.children.take() {
          for child in children.into_iter() {
            if child.in_scene {
              if let Some(g) = scene.take_group(&child.node_name(config.prefix)) {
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
    let dist = Planet::min_dist(node.center, focus_points);
    if config.should_split(node.depth, dist) && *splits_left > 0 {
      let mut children = node.make_children(sampler);
      let mut child_groups = Vec::with_capacity(4);
      let mut built_any = false;
      for child in children.iter() {
        if let Some(cached) = cache.take(child.key) {
          child_groups.push(cached);
        } else {
          built_any = true;
          child_groups.push(Self::build_leaf_group(child, sampler, config, renderer));
        }
      }
      if built_any {
        *splits_left = splits_left.saturating_sub(1);
      }

      // Atomically remove parent (into cache) and insert all 4 children.
      if node.in_scene {
        if let Some(parent_group) = scene.take_group(&node.node_name(config.prefix)) {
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
            Self::update_node(
              child,
              sampler,
              config,
              cache,
              scene,
              renderer,
              focus_points,
              splits_left,
            );
          }
        }
      }
    }
  }

  /// Builds a fixed-size `D = 3` (`64`-triangle) render [`Group`] for `node`,
  /// optionally with a coupled Rapier `trimesh` collider.
  fn build_leaf_group(
    node: &QuadNode,
    sampler: &S,
    config: &LayerConfig,
    renderer: &Renderer,
  ) -> Group {
    let skirt_drop = if config.with_skirts {
      (node.edge_length() * 0.04).clamp(1.0, 20.0)
    } else {
      0.
    };
    let data = Planet::subdivide_leaf(
      node.corners,
      node.uv_axes,
      config.uv_tile_scale,
      sampler,
      config.leaf_subdivisions,
      skirt_drop,
    );
    let mut material = Material::vertex_color(data.colors)
      .with_uvs(data.uvs)
      .with_normal_texture(config.normal_map.clone(), config.normal_scale)
      .with_metallic(config.metallic)
      .with_roughness(config.roughness)
      .with_alpha(config.alpha)
      .with_double_sided(config.double_sided);
    if let Some(albedo_map) = &config.albedo_map {
      material = material.with_base_color_texture(albedo_map.clone());
    }
    let mesh = Mesh::new_solid(renderer, &data.geometry, &material);
    let group = Group::new(node.node_name(config.prefix)).with_mesh(mesh);
    if config.with_collider {
      let collider = ColliderBuilder::trimesh(data.collider_vertices, data.collider_indices).build();
      let body = RigidBodyBuilder::fixed()
        .translation(Planet::CENTER.into())
        .build();
      group.with_body(body).with_collider(collider)
    } else {
      group.with_transform(Similarity3::from_parts(
        Translation3::from(Planet::CENTER),
        UnitQuaternion::identity(),
        1.,
      ))
    }
  }
}

/// Manages the planet via two 20-root **Icosphere Triangle Quadtrees**:
/// - **Terrain**: opaque, coupled with Rapier `trimesh` colliders and downward
///   seam skirts, refining down to ~4.1 m triangles near the player/shuttle.
/// - **Water**: render-only (no collision), smooth-shaded, double-sided,
///   subtly transparent PBR dielectric (`metallic = 0.0`, `roughness = 0.08`,
///   `alpha = 0.86`, solid ocean blue) with high-frequency, low-depth wave
///   displacement.
pub struct Planet {
  /// Solid displaced terrain quadtree (with Rapier colliders).
  terrain: QuadtreeLayer<TerrainSampler>,
  /// Translucent PBR ocean quadtree (render-only).
  water: QuadtreeLayer<WaterSampler>,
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
  /// Maximum quadtree splits (each builds up to 4 × 64 = 256 tris) per frame for terrain.
  const MAX_SPLITS_PER_FRAME: usize = 4;
  /// Water quadtree max depth (coarser than terrain since water is smooth-shaded & render-only).
  pub const WATER_MAX_DEPTH: u8 = 3;
  /// Water leaf subdivision (`4² = 16` triangles, 15 vertices per leaf).
  pub const WATER_LEAF_SUBDIVISIONS: usize = 2;
  /// Water split/merge hysteresis factors (tighter range than terrain).
  const WATER_SPLIT_FACTOR: f32 = 1.1;
  const WATER_MERGE_FACTOR: f32 = 1.5;
  /// Maximum water quadtree splits per frame.
  const WATER_MAX_SPLITS_PER_FRAME: usize = 2;
  /// Maximum detached leaf `Group`s retained in each layer's LRU cache.
  const CACHE_CAPACITY: usize = 256;
  /// Depth below the terrain surface required before popping a fallen body back out,
  /// avoiding false triggers from small precision or slope-contact errors.
  const UNDERGROUND_BUFFER: f32 = 4.;

  /// Resolution of the tileable procedural normal maps (pixels per side).
  const NORMAL_MAP_SIZE: u32 = 256;

  /// Builds the static environment [`Group`] (`"skybox"`, `"sun"`, `"ambient"`)
  /// and returns it alongside the dual-layer [`Planet`] quadtree controller
  /// (terrain + water), generating tileable procedural noise normal maps for
  /// both land and water.
  ///
  /// Call [`Planet::preload_terrain`] and [`Planet::preload_water`] after
  /// adding the group to [`Scene`] so the entire globe and initial high-res
  /// leaves around spawn are populated before frame 0.
  ///
  /// # Errors
  /// If a skybox image load fails.
  pub async fn new(renderer: &Renderer) -> Result<(Group, Self), JsValue> {
    let ico = Geometry::from_genmesh(&IcoSphere::new());
    // Noise feature-size hierarchy (smallest -> largest):
    // water normal (~0.5–2.4 m, subtle) -> land normal (~3.3–12.5 m)
    // -> water displacement (~15–24 m) -> land albedo (~25–100 m) -> land displacement (~31–167 m).
    let land_albedo_map = generate_albedo_map(Self::NORMAL_MAP_SIZE, 300);
    let land_normal_map = generate_normal_map(
      Self::NORMAL_MAP_SIZE,
      100,
      &[(8.0, 0.55), (16.0, 0.30), (30.0, 0.15)],
      2.8,
    );
    let water_normal_map = generate_normal_map(
      Self::NORMAL_MAP_SIZE,
      200,
      &[(5.0, 0.45), (12.0, 0.35), (24.0, 0.20)],
      1.6,
    );
    let terrain = QuadtreeLayer::new(
      &ico,
      TerrainSampler::new(),
      LayerConfig {
        prefix: "planet_q",
        max_depth: Self::MAX_DEPTH,
        leaf_subdivisions: Self::LEAF_SUBDIVISIONS,
        split_factor: Self::SPLIT_FACTOR,
        merge_factor: Self::MERGE_FACTOR,
        max_splits_per_frame: Self::MAX_SPLITS_PER_FRAME,
        metallic: 0.,
        roughness: 0.85,
        alpha: 1.,
        double_sided: false,
        albedo_map: Some(land_albedo_map),
        normal_map: land_normal_map,
        normal_scale: 0.85,
        uv_tile_scale: 10.,
        with_collider: true,
        with_skirts: true,
      },
      Self::CACHE_CAPACITY,
    );
    let water = QuadtreeLayer::new(
      &ico,
      WaterSampler::new(),
      LayerConfig {
        prefix: "water_q",
        max_depth: Self::WATER_MAX_DEPTH,
        leaf_subdivisions: Self::WATER_LEAF_SUBDIVISIONS,
        split_factor: Self::WATER_SPLIT_FACTOR,
        merge_factor: Self::WATER_MERGE_FACTOR,
        max_splits_per_frame: Self::WATER_MAX_SPLITS_PER_FRAME,
        metallic: 0.,
        roughness: 0.08,
        alpha: 0.86,
        double_sided: true,
        albedo_map: None,
        normal_map: water_normal_map,
        normal_scale: 0.25,
        uv_tile_scale: 85.,
        with_collider: false,
        with_skirts: false,
      },
      Self::CACHE_CAPACITY,
    );

    let sun = Group::new("sun").with_light(Sun::new(
      vector![-0.4, -1., -0.6],
      Color::rgb(1., 0.95, 0.85),
      3.,
    ));
    let ambient = Group::new("ambient").with_light(Ambient::new(Color::rgb(0.6, 0.7, 1.), 0.05));
    let group = Group::new("planet")
      .with_child(Backdrop::new(renderer).await?)
      .with_child(sun)
      .with_child(ambient);

    Ok((group, Self { terrain, water }))
  }

  /// Synchronously populates the 20 root terrain faces and splits nearby
  /// terrain quadtree nodes around `focus_points` before frame 0.
  pub fn preload_terrain(
    &mut self,
    scene: &mut Scene,
    renderer: &Renderer,
    focus_points: &[Vector3<f32>],
  ) {
    self.terrain.preload(scene, renderer, focus_points);
  }

  /// Synchronously populates the 20 root water faces and splits nearby water
  /// quadtree nodes around `focus_points` before frame 0.
  pub fn preload_water(
    &mut self,
    scene: &mut Scene,
    renderer: &Renderer,
    focus_points: &[Vector3<f32>],
  ) {
    self.water.preload(scene, renderer, focus_points);
  }

  /// Splits nearby quadtree leaves and merges distant sibling leaves around
  /// `focus_points` for both terrain and water layers. Call once per frame
  /// before [`Scene::physics`].
  pub fn update(&mut self, scene: &mut Scene, renderer: &Renderer, focus_points: &[Vector3<f32>]) {
    let terrain_budget = self.terrain.config.max_splits_per_frame;
    self
      .terrain
      .update_with_budget(scene, renderer, focus_points, terrain_budget);
    let water_budget = self.water.config.max_splits_per_frame;
    self
      .water
      .update_with_budget(scene, renderer, focus_points, water_budget);
  }

  /// Evaluates the exact terrain surface radius from [`Planet::CENTER`] along
  /// unit direction `dir`.
  pub fn surface_radius(&self, dir: Vector3<f32>) -> f32 {
    self.terrain.sampler.sample(dir).0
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

  /// Whether a terrain leaf at `depth` and distance `dist` should split into 4 children.
  #[cfg(test)]
  fn should_split(depth: u8, dist: f32) -> bool {
    if depth >= Self::MAX_DEPTH {
      return false;
    }
    let edge = Self::ROOT_EDGE / (1u32 << depth) as f32;
    dist < edge * Self::SPLIT_FACTOR
  }

  /// Whether a terrain parent at `parent_depth` should merge its 4 leaf children back.
  #[cfg(test)]
  fn should_merge(parent_depth: u8, parent_dist: f32) -> bool {
    let edge = Self::ROOT_EDGE / (1u32 << parent_depth) as f32;
    parent_dist > edge * Self::MERGE_FACTOR
  }

  /// Subdivides one spherical triangle `corners` (`[a, b, c]` in CCW order)
  /// `subdivisions` times into `4^subdivisions` displaced surface triangles,
  /// plus downward visual skirts along its 3 edges when `skirt_drop > 0.0`.
  fn subdivide_leaf<S: SurfaceSampler>(
    [a, b, c]: [Vector3<f32>; 3],
    [u_axis, v_axis]: [Vector3<f32>; 2],
    uv_tile_scale: f32,
    sampler: &S,
    subdivisions: usize,
    skirt_drop: f32,
  ) -> LeafData {
    let n = 1usize << subdivisions;
    let surface_verts = (n + 1) * (n + 2) / 2;
    let surface_tris = n * n;
    let extra_verts = if skirt_drop > 0. { 6 * (n + 1) } else { 0 };
    let extra_indices = if skirt_drop > 0. { 3 * n * 6 } else { 0 };

    let mut vertices = Vec::with_capacity(surface_verts + extra_verts);
    let mut normals = Vec::with_capacity(surface_verts + extra_verts);
    let mut tangents = Vec::with_capacity(surface_verts + extra_verts);
    let mut uvs = Vec::with_capacity(surface_verts + extra_verts);
    let mut dirs = Vec::with_capacity(surface_verts);
    let mut colors = Vec::with_capacity(surface_verts + extra_verts);
    let mut collider_vertices = Vec::with_capacity(surface_verts);
    let mut row_starts = Vec::with_capacity(n + 1);
    let tangent = [u_axis.x, u_axis.y, u_axis.z, 1.];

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
        normals.push(sampler.normal(dir, r));
        tangents.push(tangent);
        uvs.push([dir.dot(&u_axis) * uv_tile_scale, dir.dot(&v_axis) * uv_tile_scale]);
        dirs.push(dir);
        colors.push(color);
        collider_vertices.push(Point3::new(p.x, p.y, p.z));
      }
    }

    let mut indices = Vec::with_capacity(surface_tris * 3 + extra_indices);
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

    if skirt_drop > 0. {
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
          normals.push(normals[top_idx as usize]);
          tangents.push(tangent);
          uvs.push(uvs[top_idx as usize]);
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
    }

    let geometry = Geometry {
      vertices,
      normals,
      tangents,
      indices,
    };

    LeafData {
      geometry,
      colors,
      uvs,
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
    let roots = QuadtreeLayer::build_roots(&ico, &sampler);
    assert_eq!(roots.len(), 20);

    // Verify 4-way split preserves CCW outward winding and unique bit-packed keys.
    let children = roots[0].make_children(&sampler);
    let mut keys = HashSet::new();
    keys.insert(roots[0].key);
    for child in children.iter() {
      assert!(keys.insert(child.key), "duplicate quadtree key");
      let data = Planet::subdivide_leaf(
        child.corners,
        child.uv_axes,
        65.,
        &sampler,
        Planet::LEAF_SUBDIVISIONS,
        2.0,
      );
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
  fn water_quadtree_has_low_depth_high_frequency_waves_and_no_skirts() {
    let sampler = WaterSampler::new();
    let ico = Geometry::from_genmesh(&IcoSphere::new());
    let roots = QuadtreeLayer::build_roots(&ico, &sampler);
    assert_eq!(roots.len(), 20);

    let data = Planet::subdivide_leaf(
      roots[0].corners,
      roots[0].uv_axes,
      60.,
      &sampler,
      Planet::WATER_LEAF_SUBDIVISIONS,
      0.0,
    );
    // Without skirts, render geometry matches the exact 15-vert / 16-tri water patch.
    assert_eq!(data.geometry.vertices.len(), 15);
    assert_eq!(data.geometry.indices.len(), 16 * 3);
    assert_eq!(data.geometry.tangents.len(), 15);
    assert_eq!(data.uvs.len(), 15);

    let mut min_r = f32::INFINITY;
    let mut max_r = f32::NEG_INFINITY;
    for v in &data.geometry.vertices {
      let r = Vector3::from(*v).norm();
      min_r = min_r.min(r);
      max_r = max_r.max(r);
      assert!(
        (r - Planet::RADIUS).abs() < 4.0,
        "water displacement should stay shallow, got r={r}"
      );
    }
    assert!(max_r - min_r > 0.01, "water surface should have non-zero wave variation");
  }

  #[test]
  fn generated_normal_map_has_unit_outward_normals_and_variation() {
    let TextureSource::Rgba {
      width,
      height,
      pixels,
    } = generate_normal_map(32, 200, &[(4.0, 0.6), (10.0, 0.4)], 3.0)
    else {
      panic!("expected Rgba normal map");
    };
    assert_eq!(width, 32);
    assert_eq!(height, 32);
    assert_eq!(pixels.len(), 32 * 32 * 4);
    let mut max_xy = 0f32;
    for px in pixels.chunks_exact(4) {
      let nx = px[0] as f32 / 255. * 2. - 1.;
      let ny = px[1] as f32 / 255. * 2. - 1.;
      let nz = px[2] as f32 / 255. * 2. - 1.;
      let len = (nx * nx + ny * ny + nz * nz).sqrt();
      assert!((len - 1.0).abs() < 0.03, "normal not unit length: {len}");
      assert!(nz > 0.2, "tangent-space normal should point outward (+Z), got {nz}");
      assert_eq!(px[3], 255);
      max_xy = max_xy.max(nx.abs()).max(ny.abs());
    }
    assert!(max_xy > 0.05, "normal map should contain non-flat slope variation");
  }

  #[test]
  fn generated_albedo_map_has_opaque_noisy_variation() {
    let TextureSource::Rgba {
      width,
      height,
      pixels,
    } = generate_albedo_map(32, 300)
    else {
      panic!("expected Rgba albedo map");
    };
    assert_eq!(width, 32);
    assert_eq!(height, 32);
    assert_eq!(pixels.len(), 32 * 32 * 4);
    let (mut min_g, mut max_g) = (255u8, 0u8);
    for px in pixels.chunks_exact(4) {
      assert_eq!(px[3], 255);
      min_g = min_g.min(px[1]);
      max_g = max_g.max(px[1]);
    }
    assert!(max_g - min_g > 15, "albedo map should have visible noise variation");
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
    let ico = Geometry::from_genmesh(&IcoSphere::new());
    let dummy_normal = TextureSource::Rgba {
      width: 1,
      height: 1,
      pixels: Rc::from([128, 128, 255, 255]),
    };
    let planet = Planet {
      terrain: QuadtreeLayer::new(
        &ico,
        TerrainSampler::new(),
        LayerConfig {
          prefix: "planet_q",
          max_depth: Planet::MAX_DEPTH,
          leaf_subdivisions: Planet::LEAF_SUBDIVISIONS,
          split_factor: Planet::SPLIT_FACTOR,
          merge_factor: Planet::MERGE_FACTOR,
          max_splits_per_frame: Planet::MAX_SPLITS_PER_FRAME,
          metallic: 0.,
          roughness: 0.85,
          alpha: 1.,
          double_sided: false,
          albedo_map: None,
          normal_map: dummy_normal.clone(),
          normal_scale: 0.85,
          uv_tile_scale: 65.,
          with_collider: true,
          with_skirts: true,
        },
        16,
      ),
      water: QuadtreeLayer::new(
        &ico,
        WaterSampler::new(),
        LayerConfig {
          prefix: "water_q",
          max_depth: Planet::WATER_MAX_DEPTH,
          leaf_subdivisions: Planet::WATER_LEAF_SUBDIVISIONS,
          split_factor: Planet::WATER_SPLIT_FACTOR,
          merge_factor: Planet::WATER_MERGE_FACTOR,
          max_splits_per_frame: Planet::WATER_MAX_SPLITS_PER_FRAME,
          metallic: 0.,
          roughness: 0.08,
          alpha: 0.86,
          double_sided: true,
          albedo_map: None,
          normal_map: dummy_normal,
          normal_scale: 0.70,
          uv_tile_scale: 60.,
          with_collider: false,
          with_skirts: false,
        },
        16,
      ),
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
