//! The environment: skybox, global lighting, water sphere, and gradual
//! concentric `(S = 4, D = 5..0)` sector-LOD planet terrain. See [`Planet`].

use std::collections::{HashMap, VecDeque};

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

/// One coarse sector triangle from the `S = 4` base icosphere.
struct Sector {
  /// Unique sector index (`0..5120`).
  id: usize,
  /// Three unit-sphere corner directions in CCW outward winding order.
  corners: [Vector3<f32>; 3],
  /// Approximate world-space centre used for LOD distance checks.
  center: Vector3<f32>,
}

impl Sector {
  /// Scene node id when this sector is loaded at any detail level `D >= 1`.
  fn node_name(&self) -> String {
    format!("planet_sector_{}", self.id)
  }
}

/// CPU geometry produced for one subdivided sector before GPU upload.
struct SectorData {
  /// Renderable geometry (surface triangles + downward seam skirts).
  geometry: Geometry,
  /// Per-vertex linear RGB colors matching `geometry.vertices`.
  colors: Vec<[f32; 3]>,
  /// Surface-only vertices for the Rapier `trimesh` collider.
  collider_vertices: Vec<Point3<f32>>,
  /// Surface-only triangle indices for the Rapier `trimesh` collider.
  collider_indices: Vec<[u32; 3]>,
}

/// Manages the planet's gradual concentric `(S = 4, D = 5..0)` sector LOD:
/// - **Far away (`D = 0`)**: rendered by a single coarse `S = 4` shell
///   (`5,120` triangles, no collider).
/// - **Concentric rings (`D = 5 → 4 → 3 → 2 → 1`)**: each `S = 4` sector
///   selects its subdivision depth by distance to the player, shuttle and
///   camera, halving resolution smoothly at each ring (2× steps instead of a
///   single 32× jump). Every loaded sector carries both its render [`Mesh`]
///   and coupled Rapier `trimesh` collider.
/// - **LRU cache**: replaced or unloaded `(sector_id, detail)` [`Group`]s are
///   stashed via [`Scene::take_group`] for instant re-entry.
pub struct Planet {
  /// Deterministic noise height/color evaluator.
  sampler: TerrainSampler,
  /// All `S = 4` coarse sectors (`5,120` triangles).
  sectors: Vec<Sector>,
  /// Currently active sectors in [`Scene`]: `sector_id -> detail_subdivisions`.
  loaded: HashMap<usize, usize>,
  /// LRU cache of detached sector [`Group`]s keyed by `(sector_id, detail)` (newest at back).
  cache: VecDeque<((usize, usize), Group)>,
}

impl Planet {
  /// Planet radius in world units (metres). Also caps camera zoom-out.
  pub const RADIUS: f32 = 1000.;
  /// Planet centre in world space.
  pub const CENTER: [f32; 3] = [0., -Self::RADIUS - 10., 0.];
  /// Base icosphere subdivision defining the sector grid (`20 × 4⁴ = 5,120` sectors).
  pub const SECTOR_SUBDIVISIONS: usize = 4;
  /// Highest subdivision inside an immediate-ring sector (`4⁵ = 1,024` triangles/sector).
  pub const DETAIL_SUBDIVISIONS: usize = 5;
  /// Concentric LOD rings: `(detail, load_radius, unload_radius)`, nearest to farthest.
  const LOD_RINGS: [(usize, f32, f32); 5] = [
    (5, 80., 105.),  // 1,024 tris (~2 m edge)
    (4, 150., 185.), //   256 tris (~4 m edge)
    (3, 260., 310.), //    64 tris (~8 m edge)
    (2, 450., 520.), //    16 tris (~16 m edge)
    (1, 750., 840.), //     4 tris (~33 m edge)
  ];
  /// Per-frame triangle budget for freshly built sectors (e.g. 2× `D=5`, 8× `D=4`, or 32× `D=3`).
  const MAX_TRIS_PER_FRAME: usize = 2048;
  /// Maximum unloaded sector `Group`s retained in the LRU cache.
  const CACHE_CAPACITY: usize = 128;
  /// Radial inward offset on `"lithosphere_base"` to prevent z-fighting under loaded sectors.
  const BASE_SINK: f32 = 1.5;
  /// Depth below the terrain surface required before popping a fallen body back out,
  /// avoiding false triggers from small precision or slope-contact errors.
  const UNDERGROUND_BUFFER: f32 = 4.;

  /// Builds the static environment [`Group`] (`"skybox"`, `"sun"`, `"ambient"`,
  /// `"hydrosphere"`, and the coarse `S = 4` `"lithosphere_base"` shell) and
  /// returns it alongside the [`Planet`] LOD controller.
  ///
  /// Call [`Planet::preload`] after adding the group to [`Scene`] so initial
  /// colliders exist before the first physics step.
  ///
  /// # Errors
  /// If mesh creation or a skybox image load fails.
  pub async fn new(renderer: &Renderer) -> Result<(Group, Self), JsValue> {
    let hydrosphere = {
      let geo = Geometry::from_genmesh(&IcoSphere::subdivide(5));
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
    let base_geo_unit = Geometry::from_genmesh(&IcoSphere::subdivide(Self::SECTOR_SUBDIVISIONS));
    let sectors = Self::build_sectors(&base_geo_unit, &sampler);

    // Build the coarse S = 4 base shell (visual only, sunken slightly inward).
    let lithosphere_base = {
      let mut vertices = Vec::with_capacity(base_geo_unit.vertices.len());
      let mut colors = Vec::with_capacity(base_geo_unit.vertices.len());
      for v in &base_geo_unit.vertices {
        let dir = Vector3::from(*v).normalize();
        let (r, color) = sampler.sample(dir);
        let p = dir * (r - Self::BASE_SINK);
        vertices.push([p.x, p.y, p.z]);
        colors.push(color);
      }
      let mut geo = Geometry {
        vertices,
        normals: vec![],
        tangents: vec![],
        indices: base_geo_unit.indices.clone(),
      };
      geo.compute_normals();
      let mesh = Mesh::new_solid(
        renderer,
        &geo,
        &Material::vertex_color(colors).with_roughness(0.85),
      );
      Group::new("lithosphere_base")
        .with_mesh(mesh)
        .with_transform(Similarity3::from_parts(
          Translation3::from(Self::CENTER),
          UnitQuaternion::identity(),
          1.,
        ))
    };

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
      .with_child(lithosphere_base)
      .with_child(hydrosphere);

    let planet = Self {
      sampler,
      sectors,
      loaded: HashMap::new(),
      cache: VecDeque::with_capacity(Self::CACHE_CAPACITY),
    };
    Ok((group, planet))
  }

  /// Extracts the `S = 4` sector table from `base_geo`.
  fn build_sectors(base_geo: &Geometry, sampler: &TerrainSampler) -> Vec<Sector> {
    let planet_center = Vector3::from(Self::CENTER);
    base_geo
      .indices
      .chunks_exact(3)
      .enumerate()
      .map(|(id, tri)| {
        let corners = [tri[0], tri[1], tri[2]]
          .map(|idx| Vector3::from(base_geo.vertices[idx as usize]).normalize());
        let avg_dir = (corners[0] + corners[1] + corners[2]).normalize();
        let (r, _) = sampler.sample(avg_dir);
        Sector {
          id,
          corners,
          center: planet_center + avg_dir * r,
        }
      })
      .collect()
  }

  /// Chooses a sector's target detail level `0..=5` from its distance `dist`
  /// and `current` detail level, applying per-ring hysteresis.
  fn desired_detail(dist: f32, current: usize) -> usize {
    for &(detail, load_r, unload_r) in &Self::LOD_RINGS {
      let threshold = if current >= detail { unload_r } else { load_r };
      if dist <= threshold {
        return detail;
      }
    }
    0
  }

  /// Downward radial skirt length scaled to each LOD ring's coarseness.
  fn skirt_drop(detail: usize) -> f32 {
    match detail {
      5 => 2.,
      4 => 3.,
      3 => 4.,
      2 => 6.,
      _ => 8.,
    }
  }

  /// Synchronously loads all concentric LOD rings around `focus_points` (no
  /// per-frame triangle cap), ensuring initial colliders exist before the
  /// first physics step.
  pub fn preload(&mut self, scene: &mut Scene, renderer: &Renderer, focus_points: &[Vector3<f32>]) {
    self.update_with_budget(scene, renderer, focus_points, usize::MAX);
  }

  /// Streams concentric `D = 5..1` terrain sectors (coupled mesh + Rapier
  /// `trimesh` collider) around `focus_points`, unloading distant sectors into
  /// the LRU cache. Call once per frame before [`Scene::physics`].
  pub fn update(&mut self, scene: &mut Scene, renderer: &Renderer, focus_points: &[Vector3<f32>]) {
    self.update_with_budget(scene, renderer, focus_points, Self::MAX_TRIS_PER_FRAME);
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

  /// Internal LOD update with a per-frame budget of `max_tris` freshly built
  /// triangles (cache restores and unloads are free).
  fn update_with_budget(
    &mut self,
    scene: &mut Scene,
    renderer: &Renderer,
    focus_points: &[Vector3<f32>],
    max_tris: usize,
  ) {
    if focus_points.is_empty() {
      return;
    }
    let min_dist = |center: Vector3<f32>| -> f32 {
      focus_points
        .iter()
        .map(|p| (center - p).norm_squared())
        .fold(f32::INFINITY, f32::min)
        .sqrt()
    };

    let mut transitions: Vec<(usize, usize, usize, f32)> = Vec::new();
    for s in &self.sectors {
      let current = self.loaded.get(&s.id).copied().unwrap_or(0);
      let dist = min_dist(s.center);
      let desired = Self::desired_detail(dist, current);
      if desired != current {
        transitions.push((s.id, current, desired, dist));
      }
    }

    // 1. Unload sectors dropping to D = 0 immediately into the LRU cache.
    for &(id, current, desired, _) in &transitions {
      if desired == 0 && current > 0 {
        self.loaded.remove(&id);
        if let Some(group) = scene.take_group(&self.sectors[id].node_name()) {
          self.push_cache((id, current), group);
        }
      }
    }

    // 2. Process upgrades and downgrades (D >= 1), nearest sectors first.
    let mut updates: Vec<(usize, usize, usize, f32)> = transitions
      .into_iter()
      .filter(|&(_, _, desired, _)| desired > 0)
      .collect();
    updates.sort_by(|a, b| a.3.total_cmp(&b.3));

    let mut built_tris = 0usize;
    for (id, current, desired, _) in updates {
      let new_group = if let Some(cached) = self.take_cache((id, desired)) {
        Some(cached)
      } else {
        let cost = 1usize << (2 * desired);
        if built_tris == 0 || built_tris + cost <= max_tris {
          built_tris += cost;
          Some(self.build_sector_group(&self.sectors[id], desired, renderer))
        } else {
          None
        }
      };

      if let Some(group) = new_group {
        // Atomically swap old detail out (into cache) and new detail in.
        if current > 0 {
          if let Some(old_group) = scene.take_group(&self.sectors[id].node_name()) {
            self.push_cache((id, current), old_group);
          }
        }
        if scene.add_group(group).is_ok() {
          self.loaded.insert(id, desired);
        }
      }
    }
  }

  /// Inserts a detached `(sector_id, detail)` `Group` into the LRU cache,
  /// evicting the oldest entry if full.
  fn push_cache(&mut self, key: (usize, usize), group: Group) {
    if let Some(pos) = self.cache.iter().position(|(k, _)| *k == key) {
      self.cache.remove(pos);
    }
    if self.cache.len() >= Self::CACHE_CAPACITY {
      self.cache.pop_front();
    }
    self.cache.push_back((key, group));
  }

  /// Removes and returns `(sector_id, detail)` from the LRU cache, if present.
  fn take_cache(&mut self, key: (usize, usize)) -> Option<Group> {
    let pos = self.cache.iter().position(|(k, _)| *k == key)?;
    self.cache.remove(pos).map(|(_, g)| g)
  }

  /// Builds a render + collider [`Group`] for `sector` at subdivision `detail`.
  fn build_sector_group(&self, sector: &Sector, detail: usize, renderer: &Renderer) -> Group {
    let data = Self::subdivide_sector(sector.corners, &self.sampler, detail);
    let mesh = Mesh::new_solid(
      renderer,
      &data.geometry,
      &Material::vertex_color(data.colors).with_roughness(0.85),
    );
    let collider = ColliderBuilder::trimesh(data.collider_vertices, data.collider_indices).build();
    let body = RigidBodyBuilder::fixed()
      .translation(Self::CENTER.into())
      .build();
    Group::new(sector.node_name())
      .with_mesh(mesh)
      .with_body(body)
      .with_collider(collider)
  }

  /// Subdivides one spherical triangle `corners` (`[a, b, c]` in CCW order)
  /// `subdivisions` times into `4^subdivisions` displaced surface triangles
  /// plus downward visual skirts along its 3 edges.
  fn subdivide_sector(
    [a, b, c]: [Vector3<f32>; 3],
    sampler: &TerrainSampler,
    subdivisions: usize,
  ) -> SectorData {
    let n = 1usize << subdivisions;
    let surface_verts = (n + 1) * (n + 2) / 2;
    let surface_tris = n * n;
    let skirt_drop = Self::skirt_drop(subdivisions);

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

    SectorData {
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

  #[test]
  fn base_sector_count_is_5120_and_detail_is_1024_outward_triangles() {
    let sampler = TerrainSampler::new();
    let base_geo = Geometry::from_genmesh(&IcoSphere::subdivide(Planet::SECTOR_SUBDIVISIONS));
    let sectors = Planet::build_sectors(&base_geo, &sampler);
    assert_eq!(sectors.len(), 5120);

    let data = Planet::subdivide_sector(sectors[0].corners, &sampler, Planet::DETAIL_SUBDIVISIONS);
    assert_eq!(data.collider_indices.len(), 1024);
    assert_eq!(data.collider_vertices.len(), 561);

    // Every surface triangle must wind CCW outward (positive dot with radial direction).
    for [a, b, c] in data.collider_indices {
      let [pa, pb, pc] = [a, b, c].map(|i| data.collider_vertices[i as usize].coords);
      let face = (pb - pa).cross(&(pc - pa));
      let outward = pa + pb + pc;
      assert!(face.dot(&outward) > 0., "surface triangle [{a}, {b}, {c}] wound inward");
    }
  }

  #[test]
  fn concentric_lod_steps_gradually_with_hysteresis() {
    // Approaching from D = 0 upgrades 1 -> 2 -> 3 -> 4 -> 5.
    assert_eq!(Planet::desired_detail(900., 0), 0);
    assert_eq!(Planet::desired_detail(700., 0), 1);
    assert_eq!(Planet::desired_detail(400., 0), 2);
    assert_eq!(Planet::desired_detail(200., 0), 3);
    assert_eq!(Planet::desired_detail(120., 0), 4);
    assert_eq!(Planet::desired_detail(50., 0), 5);

    // Moving away from D = 5 holds D = 5 inside its hysteresis band (80..105).
    assert_eq!(Planet::desired_detail(95., 5), 5);
    assert_eq!(Planet::desired_detail(110., 5), 4);
    assert_eq!(Planet::desired_detail(170., 4), 4);
    assert_eq!(Planet::desired_detail(200., 4), 3);
  }

  #[test]
  fn rescue_underground_ignores_small_error_and_pops_out_when_deep() {
    let planet = Planet {
      sampler: TerrainSampler::new(),
      sectors: vec![],
      loaded: HashMap::new(),
      cache: VecDeque::new(),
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
