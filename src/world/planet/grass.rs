//! Where grass grows, scattered into tiles for the renderer to draw (see
//! [`crate::renderer::Grass`] and the book's *Grass* chapter).
//!
//! **Rings.** Grass follows the land's level of detail: it's thickest where
//! the land's patches are finest, and thins out over the next levels, each a
//! ring around the eye ([`LodParams::rings`]), out to the last of [`RINGS`].
//! Past the first ring the share of clumps drawn falls with the square of the
//! distance, so it looks about as thick on screen however far off.
//!
//! **Tiles.** Grass is scattered over quadtree triangles: 8 m ones ([`DEPTH`])
//! in the first ring, and further out bigger ones, twice as wide each time the
//! distance doubles, scattered that much thinner. So a tile holds about as many
//! clumps wherever it is, and a few hundred tiles reach a few hundred metres.
//! When the eye comes closer, a tile gives way to its four children; the old
//! one stays until they're all there, so the ground is never bare.
//!
//! **Scatter.** A [`GrassJob`] samples the land on a small lattice over its
//! tile (on a worker, like the land's own patches), then scatters clumps of
//! grass over its triangles: as many as the biomes there grow
//! ([`Biomes::GRASS`]), thinned into patches by a noise, each with its own
//! height, the color of the ground under it and how much of the sky the land
//! around hides from it. They're stored in a random order, so the renderer
//! thins them by drawing only the first so many.

use std::collections::{HashMap, HashSet};

use nalgebra::Vector3;
use serde::{Deserialize, Serialize};

use super::{LeafWorkers, LodParams, Planet, QuadNode, SurfaceSampler};
#[cfg(doc)]
use super::Biomes;
use crate::renderer::{pack_clump, Floats, Renderer, GRASS_FLOATS, GRASS_RINGS, GRASS_TILE_CAPACITY};

/// Quadtree depth of the smallest tiles: triangles about 8.2 m on a side, 29 m².
pub(super) const DEPTH: u8 = 13;
/// Depth of the biggest tiles (about 130 m on a side).
const SHALLOWEST: u8 = 9;
/// Levels of the land's detail that grass grows in, finest first.
pub(super) const RINGS: usize = GRASS_RINGS;
/// Furthest (m) that grass grows thickest, and that any grows, however high
/// the eye: what the renderer has room for.
const MOST_DENSE: f64 = 36.;
const MOST_REACH: f64 = 400.;
/// Tiles further than the reach by this (m) are dropped, so ones at the edge
/// don't come and go as the eye moves back and forth.
const KEEP_MARGIN: f64 = 15.;
/// How far (m) the eye moves before the tiles around it are worked out again.
const RESELECT: f64 = 2.;
/// The lattice the land is sampled on in the smallest tiles: edges cut `2³`
/// times (about 1 m apart). Bigger tiles cut theirs finer, up to [`MOST_LATTICE`].
/// Grass between its points sits on flat triangles.
const LATTICE: usize = 3;
const MOST_LATTICE: usize = 5;
/// Clumps per m² where grass grows thickest.
pub(super) const DENSITY: f32 = 44.;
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
  /// Its quadtree depth: bigger tiles are scattered thinner.
  depth: u8,
}

impl GrassJob {
  /// Share of [`DENSITY`] a tile at `depth` is scattered with: a quarter for
  /// each level above [`DEPTH`], so every tile holds about as many clumps.
  pub(super) fn share(depth: u8) -> f32 {
    0.25f32.powi(DEPTH.saturating_sub(depth) as i32)
  }
}

/// A scattered tile: [`GRASS_FLOATS`] floats a clump (position from `origin`,
/// then its height, color and how open to the sky the ground is, packed).
pub(super) struct GrassTile {
  pub(super) instances: Floats,
  /// Where the positions are measured from, from the planet's centre.
  pub(super) origin: [f64; 3],
  /// The share of [`DENSITY`] it was scattered with.
  pub(super) share: f32,
}

/// Scatters `job`'s tile on `sampler`'s land.
pub(super) fn scatter<S: SurfaceSampler>(job: &GrassJob, sampler: &S) -> GrassTile {
  let corners = job.corners.map(Vector3::from);
  let axes = [Vector3::x(), Vector3::z()];
  let lattice = (LATTICE + DEPTH.saturating_sub(job.depth) as usize).min(MOST_LATTICE);
  let land = Planet::subdivide_leaf(corners, axes, 0., sampler, lattice, 0., true);
  let origin = land.origin;
  let share = GrassJob::share(job.depth);
  let mut rng = Rng::new(job.key);
  let mut out: Vec<f32> = Vec::new();
  if land.grass.iter().all(|g| *g < 0.01) {
    return GrassTile { instances: Floats::Rust(out), origin: origin.into(), share };
  }
  let at = |i: u32| Vector3::from(land.geometry.vertices[i as usize]);
  // How much of the sky the land around leaves open.
  let open = |i: u32| 1. - land.geometry.tangents[i as usize][3].clamp(0., 1.);
  for &[i0, i1, i2] in &land.collider_indices {
    let grass = [i0, i1, i2].map(|i| land.grass[i as usize]);
    let most = grass.into_iter().fold(0f32, f32::max);
    if most < 0.01 {
      continue;
    }
    let (p0, p1, p2) = (at(i0), at(i1), at(i2));
    let area = 0.5 * (p1 - p0).cross(&(p2 - p0)).norm();
    let expected = DENSITY * share * area * most;
    let count = expected as usize + usize::from(rng.next() < expected.fract());
    let opens = [i0, i1, i2].map(open);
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
      let open = opens[0] * w[0] + opens[1] * w[1] + opens[2] * w[2];
      out.extend([p.x, p.y, p.z, pack_clump(height, color, open)]);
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
  GrassTile { instances: Floats::Rust(out), origin: origin.into(), share }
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
  depth: u8,
  corners: [[f32; 3]; 3],
  /// Distance (m) from the eye along the ground to its nearest part.
  distance: f64,
}

/// Whether tiles `a` and `b` overlap: one holds the other, or they're the same.
fn overlap(a: u64, b: u64) -> bool {
  // Keys hold the root in bits 0–4, the depth from bit 5 and the path from
  // bit 9 (see `QuadNode::pack_key`).
  let parts = |k: u64| (k & 31, (k >> 5) & 15, k >> 9);
  let ((ra, da, pa), (rb, db, pb)) = (parts(a), parts(b));
  let shallow = da.min(db);
  let mask = (1u64 << (2 * shallow)) - 1;
  ra == rb && pa & mask == pb & mask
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
  /// Tiles within the last ring, nearest first.
  wanted: Vec<Wanted>,
  /// Tiles within the last ring and [`KEEP_MARGIN`].
  keep: HashSet<u64>,
  /// Sent to the workers and not yet back.
  pending: HashSet<u64>,
  /// With the renderer.
  shown: HashSet<u64>,
  /// Shown tiles no longer kept, left until the ones overlapping them are
  /// shown, so the ground is never bare.
  leaving: HashSet<u64>,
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
      leaving: HashSet::new(),
    }
  }

  /// Works the rings and tiles out again next update (the land's detail has
  /// changed).
  pub(super) fn reselect(&mut self) {
    self.around = None;
  }

  /// Brings the tiles up to date around `eye` (planet frame, from the
  /// planet's centre) on the land `sampler` with tag `tag`, in the rings of
  /// `lod`: drops those no longer wanted (once what replaces them is there),
  /// takes in scattered ones (`results`: `(tag, key, tile)` from the workers)
  /// and asks for the missing ones nearest first.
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
      let gone: Vec<u64> = self.shown.iter().filter(|key| !self.keep.contains(key)).copied().collect();
      self.leaving.extend(gone);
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
          renderer.put_grass(key, tile.origin, tile.share, &tile.instances);
          self.shown.insert(key);
        }
        Some(_) => {}
        // Dropped by a worker: ask again.
        None => self.around = None,
      }
    }
    self.let_go(renderer);
    let room = workers.map_or(INLINE_PER_FRAME, LeafWorkers::free_capacity);
    let next: Vec<(u64, f64, GrassJob)> = self
      .wanted
      .iter()
      .filter(|w| !self.shown.contains(&w.key) && !self.pending.contains(&w.key))
      .take(room)
      .map(|w| (w.key, w.distance, GrassJob { corners: w.corners, key: w.key, depth: w.depth }))
      .collect();
    for (key, distance, job) in next {
      match workers {
        Some(workers) => {
          workers.send_grass(tag, key | KEY_BIT, distance as f32, &job);
          self.pending.insert(key);
        }
        None => {
          let tile = scatter(&job, sampler);
          renderer.put_grass(key, tile.origin, tile.share, &tile.instances);
          self.shown.insert(key);
        }
      }
    }
  }

  /// Drops the tiles that are leaving, once every wanted tile overlapping
  /// each is shown (or there's none).
  fn let_go(&mut self, renderer: &Renderer) {
    if self.leaving.is_empty() {
      return;
    }
    let missing: Vec<u64> = self.wanted.iter().map(|w| w.key).filter(|k| !self.shown.contains(k)).collect();
    let done: Vec<u64> =
      self.leaving.iter().filter(|old| !missing.iter().any(|new| overlap(**old, *new))).copied().collect();
    for key in done {
      self.leaving.remove(&key);
      self.shown.remove(&key);
      renderer.drop_grass(key);
    }
  }

  /// Where each ring ends (m) for `lod`, from `height` m up: the land's,
  /// the first no further than [`MOST_DENSE`] and the last than
  /// [`MOST_REACH`], each at least a metre past the one before.
  fn rings(lod: LodParams, height: f64) -> [f32; RINGS] {
    let mut rings: [f32; RINGS] = lod.rings(height.max(0.) as f32);
    rings[0] = rings[0].min(MOST_DENSE as f32);
    for i in 1..RINGS {
      // Room for the rings after it under the cap, and past the one before.
      let most = MOST_REACH as f32 - (RINGS - 1 - i) as f32;
      rings[i] = rings[i].min(most).max(rings[i - 1] + 1.);
    }
    rings
  }

  /// Works out the rings around `eye` for `lod`, and the tiles in them: down
  /// the quadtree from `roots`, stopping at triangles small enough for their
  /// distance (as wide as [`DEPTH`]'s within the first ring, and growing with
  /// the distance past it), out to the last ring (and [`KEEP_MARGIN`]).
  fn select<S: SurfaceSampler>(&mut self, eye: Vector3<f64>, roots: &[QuadNode], sampler: &S, lod: LodParams) {
    self.wanted.clear();
    self.keep.clear();
    let up = eye.normalize();
    let ground = Planet::RADIUS as f64 + sampler.elevation_for(up.cast(), 0.).0 as f64;
    let height = eye.norm() - ground;
    self.rings = Self::rings(lod, height);
    let (dense, reach) = (self.rings[0] as f64, self.rings[RINGS - 1] as f64);
    if height > reach {
      return;
    }
    let keep = reach + KEEP_MARGIN;
    let smallest = Planet::edge_at(DEPTH) as f64;
    let mut stack: Vec<(u64, u8, [Vector3<f32>; 3])> =
      roots.iter().map(|r| (r.key, r.depth, r.corners)).collect();
    let mut found = HashMap::new();
    while let Some((key, depth, corners)) = stack.pop() {
      let [a, b, c] = corners.map(|v| v.cast::<f64>());
      let middle = (a + b + c).normalize();
      let spread = [a, b, c].iter().map(|v| v.angle(&middle)).fold(0., f64::max);
      let near = (up.angle(&middle) - spread).max(0.) * ground;
      if near > keep {
        continue;
      }
      let small = Planet::edge_at(depth) as f64 <= smallest * (near / dense).max(1.);
      if depth == DEPTH || (depth >= SHALLOWEST && small) {
        found.insert(key, (depth, corners, near));
        continue;
      }
      let (root, path) = (key & 31, key >> 9);
      for (i, child) in QuadNode::split_corners(corners).into_iter().enumerate() {
        let path = path | ((i as u64) << (2 * depth as u64));
        stack.push((QuadNode::pack_key(root as u8, depth + 1, path), depth + 1, child));
      }
    }
    for (key, (depth, corners, distance)) in found {
      self.keep.insert(key);
      if distance < reach {
        self.wanted.push(Wanted { key, depth, corners: corners.map(Into::into), distance });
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
    GrassJob { corners: corners.map(Into::into), key, depth: DEPTH }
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
      let (height, color, open) = crate::renderer::unpack_clump(clump[3]);
      assert!((0.25..1.8).contains(&height), "height {height}");
      assert!(color.iter().all(|c| (0.0..=1.0).contains(c)) && color.iter().any(|c| *c > 0.01), "color {color:?}");
      assert!((0.0..=1.0).contains(&open), "open to the sky {open}");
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
  fn tiles_cover_the_rings_once_finest_near_the_eye() {
    let (sampler, roots) = land();
    let (lush, ..) = lushest_and_barest(&sampler);
    let ground = Planet::RADIUS as f64 + sampler.elevation_for(lush, 0.).0 as f64;
    let lod = LodParams::default();
    let mut field = GrassField::new();
    for up in [1.7, 20.] {
      field.select(lush.cast::<f64>() * (ground + up), &roots, &sampler, lod);
      let rings = field.rings;
      assert!(rings.windows(2).all(|w| w[0] < w[1]), "rings {rings:?}");
      assert!(rings[0] as f64 <= MOST_DENSE && rings[RINGS - 1] as f64 <= MOST_REACH);
      let reach = rings[RINGS - 1] as f64;
      if up < 2. {
        assert!(reach > 250., "standing, grass reaches only {reach} m");
      }
      // Few enough for the renderer's pool (2048), however far they reach.
      assert!(field.keep.len() < 1900, "{} tiles from {up} m up", field.keep.len());
      // No tile twice, none over another, nearest first, and the nearest are
      // the smallest.
      let keys: Vec<u64> = field.wanted.iter().map(|w| w.key).collect();
      for (i, a) in keys.iter().enumerate() {
        assert!(keys[i + 1..].iter().all(|b| !overlap(*a, *b)), "tiles over each other");
      }
      assert!(field.wanted.windows(2).all(|w| w[0].distance <= w[1].distance), "nearest first");
      assert!(field.wanted.iter().all(|w| (SHALLOWEST..=DEPTH).contains(&w.depth) && w.key & KEY_BIT == 0));
      assert!(field.wanted.iter().filter(|w| w.distance < rings[0] as f64).all(|w| w.depth == DEPTH));
      // Together they cover the disc out to the last ring (and a little past,
      // the edge tiles reaching over it).
      let area: f64 = field.wanted.iter().map(|w| 29. * 4f64.powi((DEPTH - w.depth) as i32)).sum();
      let disc = std::f64::consts::PI * reach * reach;
      assert!(area > 0.9 * disc && area < 2.0 * disc, "{area} m² of tiles for a disc of {disc}");
    }
    // Higher up the rings grow, up to what there's room for.
    field.select(lush.cast::<f64>() * (ground + 10.), &roots, &sampler, lod);
    assert!(field.rings[0] > 30., "rings from 10 m up: {:?}", field.rings);

    field.select(lush.cast::<f64>() * (ground + MOST_REACH + 1.), &roots, &sampler, lod);
    assert!(field.wanted.is_empty(), "grass wanted from {} m up", MOST_REACH + 1.);
  }

  #[test]
  fn rings_rise_and_stay_capped_from_any_height() {
    // From the ground to orbit, where the land's levels reach far past the
    // cap (once a panic: clamping between a floor above the ceiling).
    for lod in [LodParams::default(), LodParams { falloff: 1.0, sharp_area: 3.0, ..LodParams::default() }] {
      let mut height = 0.;
      while height < 100_000. {
        let rings = GrassField::rings(lod, height);
        assert!(rings.windows(2).all(|w| w[0] < w[1]), "rings {rings:?} from {height} m up");
        assert!(rings[0] as f64 <= MOST_DENSE && rings[RINGS - 1] as f64 <= MOST_REACH, "{rings:?} from {height} m");
        height = height * 1.2 + 0.5;
      }
    }
  }

  #[test]
  fn tiles_overlap_only_their_own_ancestors_and_children() {
    let key = |root: u8, path: &[u64]| {
      let p = path.iter().enumerate().fold(0, |p, (d, i)| p | (i << (2 * d)));
      QuadNode::pack_key(root, path.len() as u8, p)
    };
    let tile = key(3, &[1, 2, 0]);
    assert!(overlap(tile, tile));
    assert!(overlap(tile, key(3, &[1])) && overlap(key(3, &[1]), tile), "parent");
    assert!(overlap(tile, key(3, &[1, 2, 0, 3])), "child");
    assert!(!overlap(tile, key(3, &[1, 2, 1])), "sibling");
    assert!(!overlap(tile, key(4, &[1, 2, 0])), "another root");
    // Every clump drawn at the same thickness, wherever the tile is.
    assert_eq!(GrassJob::share(DEPTH), 1.);
    assert_eq!(GrassJob::share(DEPTH - 2), 1. / 16.);
  }
}
