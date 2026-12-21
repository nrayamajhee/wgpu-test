//! Where grass grows, scattered into tiles for the renderer to draw (see
//! [`crate::renderer::Grass`] and the book's *Grass* chapter).
//!
//! **Tiles.** Grass is scattered over quadtree triangles of one fixed depth
//! ([`DEPTH`], about 8 m across), whatever detail the land around them is
//! drawn with: so it never moves or pops when the land's patches split or
//! merge.
//!
//! **Rings.** Grass follows the land's level of detail: it's thickest where
//! the land's patches are finest, and thins over the next [`RINGS`]` - 1`
//! levels, each a ring around the eye ([`LodParams::rings`]), drawn more
//! simply in each. Past the last ring there's none. Only the tiles within that
//! ring (at most [`MOST_REACH`]) are kept.
//!
//! **Scatter.** A [`GrassJob`] samples the land on a small lattice over its
//! tile (on a worker, like the land's own patches), then scatters clumps of
//! grass over its triangles: as many as the biomes there grow
//! ([`Biomes::GRASS`]), thinned into patches by a noise, each with its own
//! height, turn and the color of the ground under it. They're stored in a
//! random order, so the renderer thins them with distance by drawing only the
//! first so many.

use std::collections::{HashMap, HashSet};

use nalgebra::Vector3;
use serde::{Deserialize, Serialize};

use super::{LeafWorkers, LodParams, Planet, QuadNode, SurfaceSampler};
#[cfg(doc)]
use super::Biomes;
use crate::renderer::{Floats, Renderer, GRASS_FLOATS, GRASS_TILE_CAPACITY};

/// Quadtree depth of the tiles: triangles about 8.2 m on a side, 29 m².
pub(super) const DEPTH: u8 = 13;
/// Levels of the land's detail that grass grows in, finest first.
pub(super) const RINGS: usize = 4;
/// Furthest (m, along the ground) that tiles are scattered, however high the
/// eye: as far as the renderer has room for tiles.
pub(super) const MOST_REACH: f64 = 85.;
/// Tiles further than the reach by this (m) are dropped, so ones at the edge
/// don't come and go as the eye moves back and forth.
const KEEP_MARGIN: f64 = 10.;
/// How far (m) the eye moves before the tiles around it are worked out again.
const RESELECT: f64 = 2.;
/// The lattice the land is sampled on, in each tile: edges cut `2³` times
/// (about 1 m apart). Grass between its points sits on flat triangles.
const LATTICE: usize = 3;
/// Clumps per m² where grass grows thickest.
pub(super) const DENSITY: f32 = 22.;
/// Size (m) of the patches that the grass grows thicker and thinner in, and
/// of the taller and shorter stands.
const PATCHES: f64 = 3.;
const STANDS: f64 = 9.;
/// Builds made here each frame when there are no workers.
const INLINE_PER_FRAME: usize = 2;
/// Marks a grass tile's key, so it never matches a land patch's in the workers'
/// bookkeeping. Under 2⁵³: keys travel as JS numbers.
pub(super) const KEY_BIT: u64 = 1 << 52;

/// One tile to scatter: sent to a worker.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct GrassJob {
  corners: [[f32; 3]; 3],
  /// The tile's quadtree key: seeds its randomness.
  key: u64,
}

/// A scattered tile: [`GRASS_FLOATS`] floats a clump (position from `origin`,
/// height, linear color, turn).
pub(super) struct GrassTile {
  pub(super) instances: Floats,
  /// Where the positions are measured from, from the planet's centre.
  pub(super) origin: [f64; 3],
}

/// Scatters `job`'s tile on `sampler`'s land.
pub(super) fn scatter<S: SurfaceSampler>(job: &GrassJob, sampler: &S) -> GrassTile {
  let corners = job.corners.map(Vector3::from);
  let axes = [Vector3::x(), Vector3::z()];
  let land = Planet::subdivide_leaf(corners, axes, 0., sampler, LATTICE, 0., true);
  let origin = land.origin;
  let mut rng = Rng::new(job.key);
  let mut out: Vec<f32> = Vec::new();
  if land.grass.iter().all(|g| *g < 0.01) {
    return GrassTile { instances: Floats::Rust(out), origin: origin.into() };
  }
  let at = |i: u32| Vector3::from(land.geometry.vertices[i as usize]);
  for &[i0, i1, i2] in &land.collider_indices {
    let grass = [i0, i1, i2].map(|i| land.grass[i as usize]);
    let most = grass.into_iter().fold(0f32, f32::max);
    if most < 0.01 {
      continue;
    }
    let (p0, p1, p2) = (at(i0), at(i1), at(i2));
    let area = 0.5 * (p1 - p0).cross(&(p2 - p0)).norm();
    let expected = DENSITY * area * most;
    let count = expected as usize + usize::from(rng.next() < expected.fract());
    for _ in 0..count {
      // Uniform over the triangle.
      let (r1, r2) = (rng.next().sqrt(), rng.next());
      let w = [1. - r1, r1 * (1. - r2), r1 * r2];
      let p = p0 * w[0] + p1 * w[1] + p2 * w[2];
      let thick = grass[0] * w[0] + grass[1] * w[1] + grass[2] * w[2];
      let place = origin + p.cast::<f64>();
      let patchy = value_noise(place / PATCHES, job_seed(1));
      // Thick grass has fewer bare patches than thin.
      if rng.next() * most > thick * (0.35 + 0.65 * patchy).max(thick * thick * 0.8) {
        continue;
      }
      let stand = value_noise(place / STANDS, job_seed(2));
      let height = (0.55 + 0.45 * thick) * (0.75 + 0.5 * rng.next()) * (0.75 + 0.5 * stand);
      let c = [i0, i1, i2].map(|i| land.colors[i as usize]);
      let color: [f32; 3] = std::array::from_fn(|k| c[0][k] * w[0] + c[1][k] * w[1] + c[2][k] * w[2]);
      let turn = rng.next() * std::f32::consts::TAU;
      out.extend([p.x, p.y, p.z, height, color[0], color[1], color[2], turn]);
    }
  }
  // A random order, so drawing the first so many thins them evenly.
  let clumps = out.len() / GRASS_FLOATS;
  for i in (1..clumps).rev() {
    let j = (rng.next_u32() as usize) % (i + 1);
    for k in 0..GRASS_FLOATS {
      out.swap(i * GRASS_FLOATS + k, j * GRASS_FLOATS + k);
    }
  }
  out.truncate(GRASS_TILE_CAPACITY * GRASS_FLOATS);
  GrassTile { instances: Floats::Rust(out), origin: origin.into() }
}

/// Seeds of the scatter's noises: the same for every tile, so patches carry on
/// across their edges.
fn job_seed(n: u64) -> u64 {
  0x9e37_79b9_7f4a_7c15 ^ n.wrapping_mul(0xbf58_476d_1ce4_e5b9)
}

/// Smooth noise in `0..=1` with features about 1 unit across (trilinear value
/// noise on the integer lattice).
fn value_noise(p: Vector3<f64>, seed: u64) -> f32 {
  let cell = p.map(f64::floor);
  let f = (p - cell).map(|t| t * t * (3. - 2. * t));
  let at = |dx: i64, dy: i64, dz: i64| {
    let mut h = seed;
    for c in [cell.x as i64 + dx, cell.y as i64 + dy, cell.z as i64 + dz] {
      h = mix64(h ^ c as u64);
    }
    (h >> 40) as f64 / (1u64 << 24) as f64
  };
  let lerp = |a: f64, b: f64, t: f64| a + (b - a) * t;
  let x00 = lerp(at(0, 0, 0), at(1, 0, 0), f.x);
  let x10 = lerp(at(0, 1, 0), at(1, 1, 0), f.x);
  let x01 = lerp(at(0, 0, 1), at(1, 0, 1), f.x);
  let x11 = lerp(at(0, 1, 1), at(1, 1, 1), f.x);
  lerp(lerp(x00, x10, f.y), lerp(x01, x11, f.y), f.z) as f32
}

/// SplitMix64's finalizer: a good 64-bit hash.
fn mix64(mut z: u64) -> u64 {
  z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
  z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
  z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
  z ^ (z >> 31)
}

/// A small deterministic random sequence (SplitMix64).
struct Rng(u64);

impl Rng {
  fn new(seed: u64) -> Self {
    Self(mix64(seed))
  }

  fn next_u32(&mut self) -> u32 {
    self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
    (mix64(self.0) >> 32) as u32
  }

  /// In `0..1`.
  fn next(&mut self) -> f32 {
    (self.next_u32() >> 8) as f32 / (1u32 << 24) as f32
  }
}

/// A tile wanted around the eye.
struct Wanted {
  key: u64,
  corners: [[f32; 3]; 3],
  /// Distance (m) from the eye along the ground.
  distance: f64,
}

/// The grass tiles around the eye: which are wanted, being scattered, and
/// handed to the renderer.
pub(super) struct GrassField {
  /// The land layer's tag the tiles were scattered for.
  tag: u32,
  /// Where the eye was (planet frame, from the centre) when the tiles around it
  /// were last worked out.
  around: Option<Vector3<f64>>,
  /// Where each ring ends (m), as last worked out.
  rings: [f32; RINGS],
  /// Tiles within the last ring, nearest first, not yet scattered or sent.
  wanted: Vec<Wanted>,
  /// Tiles within the last ring and [`KEEP_MARGIN`].
  keep: HashSet<u64>,
  /// Sent to the workers and not yet back.
  pending: HashSet<u64>,
  /// With the renderer.
  shown: HashSet<u64>,
}

impl GrassField {
  pub(super) fn new() -> Self {
    Self {
      tag: 0,
      around: None,
      rings: [0.; RINGS],
      wanted: Vec::new(),
      keep: HashSet::new(),
      pending: HashSet::new(),
      shown: HashSet::new(),
    }
  }

  /// Brings the tiles up to date around `eye` (planet frame, from the
  /// planet's centre) on the land `sampler` with tag `tag`, in the rings of
  /// `lod`: drops those too far, takes in scattered ones (`results`: `(tag,
  /// key, tile)` from the workers) and asks for the missing ones nearest first.
  #[allow(clippy::too_many_arguments)]
  pub(super) fn update<S: SurfaceSampler>(
    &mut self,
    eye: Vector3<f64>,
    lod: LodParams,
    roots: &[QuadNode],
    sampler: &S,
    tag: u32,
    workers: Option<&LeafWorkers>,
    results: Vec<(u32, u64, Option<GrassTile>)>,
    renderer: &Renderer,
  ) {
    if tag != self.tag {
      renderer.clear_grass();
      *self = Self { tag, ..Self::new() };
    }
    if self.around.is_none_or(|at| (at - eye).norm() > RESELECT) {
      self.around = Some(eye);
      self.select(eye, roots, sampler, lod);
      renderer.set_grass_rings(self.rings);
      for key in self.shown.iter().filter(|key| !self.keep.contains(key)) {
        renderer.drop_grass(*key);
      }
      self.shown.retain(|key| self.keep.contains(key));
      // A late tile that's no longer wanted is dropped when it arrives.
      self.pending.retain(|key| self.keep.contains(key));
    }
    for (t, key, tile) in results {
      let key = key & !KEY_BIT;
      if t != self.tag || !self.pending.remove(&key) {
        continue;
      }
      match tile {
        Some(tile) if self.keep.contains(&key) => {
          renderer.put_grass(key, tile.origin, &tile.instances);
          self.shown.insert(key);
        }
        Some(_) => {}
        // Dropped by a worker: ask again.
        None => self.around = None,
      }
    }
    let room = workers.map_or(INLINE_PER_FRAME, LeafWorkers::free_capacity);
    let next: Vec<(u64, f64, GrassJob)> = self
      .wanted
      .iter()
      .filter(|w| !self.shown.contains(&w.key) && !self.pending.contains(&w.key))
      .take(room)
      .map(|w| (w.key, w.distance, GrassJob { corners: w.corners, key: w.key }))
      .collect();
    for (key, distance, job) in next {
      match workers {
        Some(workers) => {
          workers.send_grass(tag, key | KEY_BIT, distance as f32, &job);
          self.pending.insert(key);
        }
        None => {
          let tile = scatter(&job, sampler);
          renderer.put_grass(key, tile.origin, &tile.instances);
          self.shown.insert(key);
        }
      }
    }
  }

  /// Works the rings and tiles out again next update (the land's detail has
  /// changed).
  pub(super) fn reselect(&mut self) {
    self.around = None;
  }

  /// Works out the rings around `eye` for `lod`, and the tiles in them: down
  /// the quadtree from `roots`, into the triangles that reach within the last
  /// ring (and [`KEEP_MARGIN`]) of it along the ground.
  fn select<S: SurfaceSampler>(&mut self, eye: Vector3<f64>, roots: &[QuadNode], sampler: &S, lod: LodParams) {
    self.wanted.clear();
    self.keep.clear();
    let up = eye.normalize();
    let ground = Planet::RADIUS as f64 + sampler.elevation_for(up.cast(), 0.).0 as f64;
    let height = eye.norm() - ground;
    self.rings = lod.rings(height.max(0.) as f32).map(|r| r.min(MOST_REACH as f32));
    let reach = self.rings[RINGS - 1] as f64;
    if height > reach {
      return;
    }
    let keep = reach + KEEP_MARGIN;
    let mut stack: Vec<(u64, u8, [Vector3<f32>; 3])> =
      roots.iter().map(|r| (r.key, r.depth, r.corners)).collect();
    let mut found = HashMap::new();
    while let Some((key, depth, corners)) = stack.pop() {
      let [a, b, c] = corners.map(|v| v.cast::<f64>());
      let middle = (a + b + c).normalize();
      let spread = [a, b, c].iter().map(|v| v.angle(&middle)).fold(0., f64::max);
      let distance = up.angle(&middle) * ground;
      if distance - spread * ground > keep {
        continue;
      }
      if depth == DEPTH {
        found.insert(key, (corners, distance));
        continue;
      }
      let (root, path) = (key & 31, key >> 9);
      for (i, child) in QuadNode::split_corners(corners).into_iter().enumerate() {
        let path = path | ((i as u64) << (2 * depth as u64));
        stack.push((QuadNode::pack_key(root as u8, depth + 1, path), depth + 1, child));
      }
    }
    for (key, (corners, distance)) in found {
      self.keep.insert(key);
      if distance < reach {
        self.wanted.push(Wanted { key, corners: corners.map(Into::into), distance });
      }
    }
    self.wanted.sort_by(|a, b| a.distance.total_cmp(&b.distance));
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::world::planet::{PlanetParams, TerrainSampler};
  use crate::renderer::Geometry;
  use genmesh::generators::IcoSphere;

  fn land() -> (TerrainSampler, Vec<QuadNode>) {
    let params = PlanetParams::default();
    let sampler = TerrainSampler::from_params(&params.terrain);
    let roots = super::super::QuadtreeLayer::build_roots(&Geometry::from_genmesh(&IcoSphere::new()), &sampler);
    (sampler, roots)
  }

  /// The tile of depth [`DEPTH`] holding `dir`.
  fn tile_at(roots: &[QuadNode], dir: Vector3<f32>) -> GrassJob {
    let holds = |[a, b, c]: [Vector3<f32>; 3]| {
      a.cross(&b).dot(&dir) >= 0. && b.cross(&c).dot(&dir) >= 0. && c.cross(&a).dot(&dir) >= 0.
    };
    let root = roots.iter().find(|r| holds(r.corners)).unwrap();
    let (mut corners, mut key, mut path) = (root.corners, root.key, 0u64);
    for depth in 0..DEPTH {
      let (i, child) = QuadNode::split_corners(corners).into_iter().enumerate().find(|(_, c)| holds(*c)).unwrap();
      path |= (i as u64) << (2 * depth as u64);
      key = QuadNode::pack_key(root.root_face, depth + 1, path);
      corners = child;
    }
    GrassJob { corners: corners.map(Into::into), key }
  }

  /// Where on the land the most grass and the least grows, among some places.
  fn lushest_and_barest(sampler: &TerrainSampler) -> (Vector3<f32>, f32, Vector3<f32>) {
    let mut best = (Vector3::y(), -1f32);
    let mut bare = Vector3::y();
    for i in 0..4000 {
      // A Fibonacci sphere.
      let y = 1. - 2. * (i as f32 + 0.5) / 4000.;
      let r = (1. - y * y).sqrt();
      let t = i as f32 * 2.399_963;
      let dir = Vector3::new(r * t.cos(), y, r * t.sin());
      let shape = sampler.shape_for(dir, 0.);
      let (_, _, grass) = sampler.paint_with_grass(dir, shape, 0., 1e-5);
      if grass > best.1 {
        best = (dir, grass);
      }
      if shape.0 < Planet::RADIUS {
        bare = dir;
      }
    }
    (best.0, best.1, bare)
  }

  #[test]
  fn grass_grows_thick_on_grassland_and_not_under_the_sea() {
    let (sampler, roots) = land();
    let (lush, thickness, sea) = lushest_and_barest(&sampler);
    assert!(thickness > 0.8, "the greenest place grows grass only {thickness} thick");

    let tile = scatter(&tile_at(&roots, lush), &sampler);
    let clumps = tile.instances.len() / GRASS_FLOATS;
    let area = 29.;
    let per_m2 = clumps as f32 / area;
    assert!(per_m2 > 0.5 * DENSITY && clumps <= GRASS_TILE_CAPACITY, "{per_m2} clumps a m² ({clumps})");
    assert_eq!(scatter(&tile_at(&roots, sea), &sampler).instances.len(), 0, "grass under the sea");
  }

  #[test]
  fn clumps_lie_on_their_tile_and_on_the_ground() {
    let (sampler, roots) = land();
    let (lush, ..) = lushest_and_barest(&sampler);
    let job = tile_at(&roots, lush);
    let tile = scatter(&job, &sampler);
    let Floats::Rust(v) = &tile.instances else { unreachable!() };
    let origin = Vector3::from(tile.origin);
    let [a, b, c] = job.corners.map(|c| Vector3::from(c).cast::<f64>());
    let mut worst = 0f64;
    for clump in v.chunks_exact(GRASS_FLOATS) {
      let p = origin + Vector3::new(clump[0], clump[1], clump[2]).cast::<f64>();
      let dir = p.normalize();
      let inside = a.cross(&b).dot(&dir) >= -1e-9 && b.cross(&c).dot(&dir) >= -1e-9 && c.cross(&a).dot(&dir) >= -1e-9;
      assert!(inside, "a clump off its tile");
      let ground = Planet::RADIUS as f64 + sampler.elevation_for(dir.cast(), 0.).0 as f64;
      worst = worst.max((p.norm() - ground).abs());
      assert!((0.2..2.0).contains(&clump[3]), "height {}", clump[3]);
      assert!(clump[4..7].iter().all(|c| (0.0..=1.0).contains(c)), "color {:?}", &clump[4..7]);
    }
    // The lattice is about a metre apart: between its points the ground is flat.
    assert!(worst < 0.25, "clumps {worst} m off the ground");
  }

  #[test]
  fn scatter_is_the_same_every_time_and_thins_evenly() {
    let (sampler, roots) = land();
    let (lush, ..) = lushest_and_barest(&sampler);
    let job = tile_at(&roots, lush);
    let (Floats::Rust(first), Floats::Rust(again)) = (scatter(&job, &sampler).instances, scatter(&job, &sampler).instances)
    else {
      unreachable!()
    };
    assert_eq!(first, again);
    // The first half of the clumps covers the tile as the whole does: their
    // middles are near each other.
    let middle = |clumps: &[f32]| {
      let n = clumps.len() / GRASS_FLOATS;
      clumps.chunks_exact(GRASS_FLOATS).map(|c| Vector3::new(c[0], c[1], c[2])).sum::<Vector3<f32>>() / n as f32
    };
    let half = (first.len() / GRASS_FLOATS / 2) * GRASS_FLOATS;
    let off = (middle(&first[..half]) - middle(&first)).norm();
    assert!(off < 0.6, "the first half of the clumps is {off} m off the middle");
  }

  #[test]
  fn tiles_are_chosen_around_the_eye_and_only_near_the_ground() {
    let (sampler, roots) = land();
    let (lush, ..) = lushest_and_barest(&sampler);
    let ground = Planet::RADIUS as f64 + sampler.elevation_for(lush, 0.).0 as f64;
    let lod = LodParams::default();
    let mut field = GrassField::new();
    field.select(lush.cast::<f64>() * (ground + 1.7), &roots, &sampler, lod);
    // The land's rings, finest first, ending past where it's finest.
    let reach = field.rings[RINGS - 1] as f64;
    assert!(field.rings.windows(2).all(|w| w[0] < w[1]), "rings {:?}", field.rings);
    assert!((60. ..=MOST_REACH).contains(&reach), "standing, grass reaches {reach} m");
    // A disc of the last ring, in tiles of about 29 m².
    let disc = std::f64::consts::PI * reach * reach / 29.;
    let n = field.wanted.len() as f64;
    assert!(n > 0.8 * disc && n < 1.5 * disc, "{n} tiles for a disc of {disc}");
    assert!(field.keep.len() >= field.wanted.len());
    assert!(field.wanted.windows(2).all(|w| w[0].distance <= w[1].distance), "nearest first");
    let keys: HashSet<u64> = field.wanted.iter().map(|w| w.key).collect();
    assert_eq!(keys.len(), field.wanted.len(), "a tile twice");
    assert!(keys.iter().all(|k| (k >> 5) & 15 == DEPTH as u64 && k & KEY_BIT == 0));

    // Higher up, the rings grow, as far as there's room for tiles.
    field.select(lush.cast::<f64>() * (ground + 10.), &roots, &sampler, lod);
    assert!(field.rings[0] as f64 > 1.5 * 13., "rings from 10 m up: {:?}", field.rings);
    assert!(field.rings.iter().all(|r| *r as f64 <= MOST_REACH));

    field.select(lush.cast::<f64>() * (ground + MOST_REACH + 1.), &roots, &sampler, lod);
    assert!(field.wanted.is_empty(), "grass wanted from {} m up", MOST_REACH + 1.);
  }
}
