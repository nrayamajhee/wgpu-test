//! Where grass grows, scattered into tiles for the renderer to draw (see
//! `renderer::grass::Grass`, [`Renderer::put_grass`], and the book's *Grass*
//! chapter).
//!
//! **Layers.** Grass is drawn in four layers by straight-line distance from
//! the eye alone, not the land's level of detail nor how high the eye is, one
//! for each size of tile: 8 m tiles to [`LAYER`] (50 m), 16 m ones to 100 m,
//! 33 m ones to 200 m and 65 m ones as far as
//! grass reaches (500 m, or less at lower [`Level`](crate::renderer::Level)s). Each is scattered a
//! quarter as thick as the last, and the renderer draws each its own way.
//! Rising a little only moves the grass a little further off.
//!
//! **Tiles.** The renderer draws every clump within 12.5 m and a share
//! falling with the square of the distance past it, so where each layer
//! starts, its tiles are still at least as thick as what's drawn. A tile holds
//! about as many clumps wherever it is, and about a thousand tiles reach
//! 500 m.
//! When the eye comes closer, a tile gives way to its four children; the old
//! one stays until they're all there, so the ground is never bare.
//!
//! **Scatter.** A [`GrassJob`] samples the land on a small lattice over its
//! tile (on a worker, like the land's own patches), then scatters clumps of
//! grass over its triangles: as many as the biomes there grow
//! ([`Biomes::GRASS`]), but none in the bare patches a noise leaves, each with its own
//! height, the color of the ground under it and how much of the sky the land
//! around hides from it. They're stored in a random order, so the renderer
//! thins them by drawing only the first so many.

use std::collections::{HashMap, HashSet};

use nalgebra::{UnitQuaternion, Vector3};
use serde::{Deserialize, Serialize};

use super::{Biomes, Broker, LeafWorkers, Planet, QuadNode, SurfaceSampler, TileId};
use crate::renderer::{pack_clump, Floats, Renderer, GRASS_FLOATS, GRASS_LAYER, GRASS_TILE_CAPACITY};

/// Quadtree depth of the smallest tiles: triangles about 8.2 m on a side, 29 m².
pub(super) const DEPTH: u8 = 13;
/// Depth of the biggest tiles (about 65 m on a side).
const SHALLOWEST: u8 = 10;
/// Distance (m) from the eye reached by the first layer's 8 m tiles; each
/// subsequent layer doubles both reach and tile width.
const LAYER: f64 = GRASS_LAYER as f64;
/// Tiles further than the reach by this (m) are dropped, so ones at the edge
/// don't come and go as the eye moves back and forth.
const KEEP_MARGIN: f64 = 15.;
/// How far (m) the eye moves before the tiles around it are worked out again.
const RESELECT: f64 = 2.;
/// Lattice subdivision level for the smallest tiles: edges cut `2³` times
/// (~1 m apart). Grass between lattice vertices sits on flat triangles.
const LATTICE: usize = 3;
/// Maximum lattice subdivision level used for larger tiles (`2⁵` segments/edge).
const MOST_LATTICE: usize = 5;
/// Clumps per m² where grass grows thickest.
pub(super) const DENSITY: f32 = 44.;
/// Feature size (m) of the clump height variation noise.
const STANDS: f64 = 9.;
/// Cells of the patches' noise in a patch's width: with a quarter of the ground bare, a
/// bare patch is 1.4 cells wide, measured along lines across a wide field.
const PATCH_CELL: f64 = 0.7;
/// Builds made here each frame when there are no workers.
const INLINE_PER_FRAME: usize = 2;
/// Marks a grass tile's key, so it never matches a land patch's in the workers'
/// bookkeeping. Under 2⁵³: keys travel as JS numbers.
pub(super) const KEY_BIT: u64 = 1 << 52;

/// How grass grows on a world.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Vegetation {
  /// How thick (`0..=1`) in each biome, in the order of [`Biomes::CLIMATE_NAMES`].
  pub thickness: [f32; Biomes::CLIMATE_NAMES.len()],
  /// How tall, against the usual: about a metre where it's thick.
  pub height: f32,
  /// How far its height strays from that, clump to clump and place to place: at 1, from
  /// about half to one and a half times.
  pub uneven: f32,
  /// Share of the ground left bare, in patches, in every biome. Saved under a name of its
  /// own, as `bare` once meant less: see [`Self::migrate`].
  #[serde(rename = "bare_share")]
  pub bare: f32,
  /// How wide (m) the bare patches usually are.
  pub patch_size: f32,
}

impl Default for Vegetation {
  fn default() -> Self {
    Self { thickness: Biomes::GRASS, height: 1., uneven: 1., bare: Self::BARE, patch_size: 3. }
  }
}

impl Vegetation {
  /// Ranges: any taller and clumps would be cut short ([`pack_clump`]).
  pub const HEIGHT: (f32, f32) = (0.3, 1.5);
  pub const SHARE: (f32, f32) = (0., 1.);
  pub const PATCH: (f32, f32) = (1., 20.);
  /// Bare share by default: leaves about as much grass on grassland as the thinning it
  /// replaced ([`Self::migrate`]) did at its default.
  const BARE: f32 = 0.2;

  /// Takes `raw`'s (the land's saved JSON) old `bare`, if that's what it has. That only
  /// thinned the grass between patches, and thick grass hardly, so it becomes a share
  /// that leaves about as much: its default, 0.65, the default now.
  pub(super) fn migrate(&mut self, raw: &serde_json::Value) {
    let saved = |key: &str| raw.get("vegetation").and_then(|v| v.get(key)).and_then(serde_json::Value::as_f64);
    if let (Some(thinned), None) = (saved("bare"), saved("bare_share")) {
      self.bare = Self::BARE * thinned as f32 / 0.65;
    }
  }

  /// How tall (m) a clump is where grass is `thick`, by the chances (`0..=1`) of its own
  /// and of the stand it's in.
  fn tall(&self, thick: f32, own: f32, stand: f32) -> f32 {
    let stray = |chance: f32| 1. + self.uneven * (chance - 0.5) * 0.5;
    self.height * (0.55 + 0.45 * thick) * stray(own) * stray(stand)
  }

  /// Where `place` (m) is in the patches' noise.
  fn patch_at(&self, place: Vector3<f64>) -> Vector3<f64> {
    place / (PATCH_CELL * self.patch_size.max(0.1) as f64)
  }

  /// Share (`0..=1`) of the grass that grows `at` a place in the patches' noise: none in a
  /// bare patch, all of it outside, and some at its rim. Over the land it's `1 - bare` on
  /// average, and under a half on `bare` of it.
  fn cover(&self, at: Vector3<f64>) -> f32 {
    let bare = self.bare.clamp(0., 1.);
    // Half the rim, as a share of the ground: about half a metre from side to side, or a
    // sixth of a small patch. Even about `bare`, so as much is lost outside as is won inside.
    let rim = (0.29 / self.patch_size).min(0.095).min(bare).min(1. - bare);
    if rim <= 0. {
      return 1. - bare;
    }
    ((even(value_noise(at, job_seed(1))) - bare) / (2. * rim) + 0.5).clamp(0., 1.)
  }

  /// How tall (m) the clump at `place` (from the planet's centre), `patch_at` in the
  /// patches' noise, is where grass is `thick`, if it's kept, of ones scattered as thick
  /// as `most`. Takes as many of `rng` either way, so the rest stay put as patches grow.
  fn grow(&self, place: Vector3<f64>, patch_at: Vector3<f64>, thick: f32, most: f32, rng: &mut Rng) -> Option<f32> {
    let (chance, own) = (rng.next(), rng.next());
    let cover = self.cover(patch_at);
    if chance * most >= thick * cover {
      return None;
    }
    let stand = value_noise(place / STANDS, job_seed(2));
    // Shorter at a patch's rim.
    Some(self.tall(thick, own, stand) * (0.6 + 0.4 * cover))
  }

  /// The clumps of a flat square `side` (m) wide in biome `i`, on ground of `color`: where
  /// each is from its middle, and its look ([`pack_clump`]), in a random order. It's
  /// `tile` squares along X and Z from the middle one of a bigger plot, whose patches
  /// carry on from one to the next.
  pub fn plot(&self, i: usize, tile: [i32; 2], side: f64, color: [f32; 3]) -> Vec<(Vector3<f64>, f32)> {
    /// Where the plot's middle is in the patches' noise, for every size of them, so they
    /// grow and shrink about it. Picked so that 25 m about it has its share of bare
    /// ground, within a few hundredths, even of the widest patches.
    const MIDDLE: Vector3<f64> = Vector3::new(1027., 0., 0.);
    /// The plot's X and Z in the noise: askew, as the land is, as a level cut through its
    /// cells has more bare ground at one height and less at another.
    const ASKEW: [Vector3<f64>; 2] = [Vector3::new(2. / 3., 2. / 3., -1. / 3.), Vector3::new(2. / 3., -1. / 3., 2. / 3.)];
    let thick = self.thickness[i];
    let [x, z] = tile;
    let mut rng = Rng::new(i as u64 | (x as u8 as u64) << 8 | (z as u8 as u64) << 16);
    let middle = Vector3::new(x as f64, 0., z as f64) * side;
    let count = (DENSITY as f64 * side * side * thick as f64) as usize;
    let mut clumps = Vec::new();
    for _ in 0..count.min(GRASS_TILE_CAPACITY) {
      let at = Vector3::new(rng.next() as f64 - 0.5, 0., rng.next() as f64 - 0.5) * side;
      let place = middle + at;
      let patch_at = MIDDLE + self.patch_at(ASKEW[0] * place.x + ASKEW[1] * place.z);
      if let Some(height) = self.grow(place, patch_at, thick, thick, &mut rng) {
        clumps.push((at, pack_clump(height, color, 1.)));
      }
    }
    clumps
  }
}

/// A rectangle of land grass keeps off, in the planet's frame.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Clearing {
  /// Its middle, from the planet's centre (m).
  pub middle: [f64; 3],
  /// Its axes, over half its size along them.
  pub across: [f64; 3],
  pub along: [f64; 3],
}

impl Clearing {
  /// Whether `place` (from the planet's centre) is in it, at any height on this side
  /// of the planet.
  fn holds(&self, place: Vector3<f64>) -> bool {
    let [middle, across, along] = [self.middle, self.across, self.along].map(Vector3::from);
    let from = place - middle;
    from.dot(&across).abs() < 1. && from.dot(&along).abs() < 1. && place.dot(&middle) > 0.
  }

  /// As it is with the planet turned by `turn`.
  pub(super) fn turned(self, turn: UnitQuaternion<f64>) -> Self {
    let [middle, across, along] = [self.middle, self.across, self.along].map(|v| (turn * Vector3::from(v)).into());
    Self { middle, across, along }
  }
}

/// One tile to scatter: sent to a worker.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct GrassJob {
  /// Three unit-sphere corner directions of the tile's quadtree triangle (CCW outward).
  corners: [[f32; 3]; 3],
  /// The tile's quadtree key: seeds its randomness.
  key: u64,
  /// Its quadtree depth: bigger tiles are scattered thinner.
  depth: u8,
  /// Where nothing grows.
  cleared: Vec<Clearing>,
}

impl GrassJob {
  /// Share of [`DENSITY`] a tile at `depth` is scattered with: a quarter for
  /// each level above [`DEPTH`], so every tile holds about as many clumps.
  pub(super) fn share(depth: u8) -> f32 {
    0.25f32.powi(DEPTH.saturating_sub(depth) as i32)
  }
}

/// A scattered tile: [`GRASS_FLOATS`] floats per clump (local XYZ offset from
/// [`Self::origin`], plus height, linear color, and sky openness packed via
/// [`pack_clump`]).
pub(super) struct GrassTile {
  /// Packed clump instance floats in shuffled order (at most
  /// `GRASS_TILE_CAPACITY * GRASS_FLOATS` elements).
  pub(super) instances: Floats,
  /// Where the positions are measured from, from the planet's centre.
  pub(super) origin: [f64; 3],
  /// The share of [`DENSITY`] it was scattered with.
  pub(super) share: f32,
}

/// Deterministically scatters `job`'s tile on `sampler`'s land, shuffled for
/// uniform distance thinning and truncated to [`GRASS_TILE_CAPACITY`] clumps.
pub(super) fn scatter<S: SurfaceSampler>(job: &GrassJob, sampler: &S) -> GrassTile {
  let corners = job.corners.map(Vector3::from);
  let axes = [Vector3::x(), Vector3::z()];
  let lattice = (LATTICE + DEPTH.saturating_sub(job.depth) as usize).min(MOST_LATTICE);
  let land = Planet::subdivide_leaf(corners, axes, 0., sampler, lattice, 0., true);
  let origin = land.origin;
  let share = GrassJob::share(job.depth);
  let vegetation = sampler.vegetation();
  let mut rng = Rng::new(job.key);
  let mut out: Vec<f32> = Vec::new();
  if land.grass.iter().all(|g| *g < 0.01) {
    return GrassTile { instances: Floats::Rust(out), origin: origin.into(), share };
  }
  let at = |i: u32| Vector3::from(land.geometry.vertices[i as usize]);
  // A triangle's area (m²), and how thick grass is where it's thickest on it.
  let grown = |[i0, i1, i2]: [u32; 3]| {
    let most = [i0, i1, i2].map(|i| land.grass[i as usize]).into_iter().fold(0f32, f32::max);
    (0.5 * (at(i1) - at(i0)).cross(&(at(i2) - at(i0))).norm(), most)
  };
  // No thicker than the tile holds with no patches in it: cut short after, a tile full of
  // grass would be thinner than the one beside it with a patch.
  let full: f32 = land.collider_indices.iter().map(|&t| grown(t)).map(|(area, most)| area * most).sum();
  let density = (DENSITY * share).min(GRASS_TILE_CAPACITY as f32 / full);
  // How much of the sky the land around leaves open.
  let open = |i: u32| 1. - land.geometry.tangents[i as usize][3].clamp(0., 1.);
  for &[i0, i1, i2] in &land.collider_indices {
    let grass = [i0, i1, i2].map(|i| land.grass[i as usize]);
    let (area, most) = grown([i0, i1, i2]);
    if most < 0.01 {
      continue;
    }
    let (p0, p1, p2) = (at(i0), at(i1), at(i2));
    let expected = density * area * most;
    let count = expected as usize + usize::from(rng.next() < expected.fract());
    let opens = [i0, i1, i2].map(open);
    for _ in 0..count {
      // Uniform over the triangle.
      let (r1, r2) = (rng.next().sqrt(), rng.next());
      let w = [1. - r1, r1 * (1. - r2), r1 * r2];
      let p = p0 * w[0] + p1 * w[1] + p2 * w[2];
      let thick = grass[0] * w[0] + grass[1] * w[1] + grass[2] * w[2];
      let place = origin + p.cast::<f64>();
      if job.cleared.iter().any(|c| c.holds(place)) {
        continue;
      }
      let Some(height) = vegetation.grow(place, vegetation.patch_at(place), thick, most, &mut rng) else { continue };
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
  // Each corner's hash of its place, the parts of it corners share worked out once.
  let next = |h: u64, c: f64| [mix64(h ^ c as i64 as u64), mix64(h ^ (c as i64 + 1) as u64)];
  let hashes = next(seed, cell.x).map(|h| next(h, cell.y).map(|h| next(h, cell.z)));
  let at = |dx: usize, dy: usize, dz: usize| (hashes[dx][dy][dz] >> 40) as f64 / (1u64 << 24) as f64;
  let lerp = |a: f64, b: f64, t: f64| a + (b - a) * t;
  let x00 = lerp(at(0, 0, 0), at(1, 0, 0), f.x);
  let x10 = lerp(at(0, 1, 0), at(1, 1, 0), f.x);
  let x01 = lerp(at(0, 0, 1), at(1, 0, 1), f.x);
  let x11 = lerp(at(0, 1, 1), at(1, 1, 1), f.x);
  lerp(lerp(x00, x10, f.y), lerp(x01, x11, f.y), f.z) as f32
}

/// [`value_noise`]'s `noise` spread evenly over `0..=1`, so that a share `s` of the land is
/// under `s`: a curve through its distribution, measured, within 0.01 of it.
fn even(noise: f32) -> f32 {
  let t = ((noise - 0.025) / 0.95).clamp(0., 1.);
  t * t * t * (t * (6. * t - 15.) + 10.)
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
  /// Quadtree key without [`KEY_BIT`].
  key: u64,
  /// Quadtree depth (`SHALLOWEST..=DEPTH`).
  depth: u8,
  /// Unit-sphere corner directions of the tile triangle.
  corners: [[f32; 3]; 3],
  /// Approximate straight-line distance (m) from the eye to the tile's nearest point.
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
  /// How far (m) from the eye tiles are wanted.
  reach: f64,
  /// Tiles within [`Self::reach`], nearest first.
  wanted: Vec<Wanted>,
  /// Tiles within [`Self::reach`] and [`KEEP_MARGIN`].
  keep: HashSet<u64>,
  /// Sent to the workers and not yet back.
  pending: HashSet<u64>,
  /// With the renderer.
  shown: HashSet<u64>,
  /// Shown tiles no longer kept, left until the ones overlapping them are
  /// shown, so the ground is never bare.
  leaving: HashSet<u64>,
  /// Where nothing grows.
  cleared: Vec<Clearing>,
  /// Whether the tiles are from before [`Self::cleared`] changed.
  stale: bool,
  /// Tiles of the real Earth that the land in reach takes.
  needs: Vec<TileId>,
  /// Those of them that grass was scattered without, as they couldn't be had.
  short_of: Vec<TileId>,
}

impl GrassField {
  pub(super) fn new() -> Self {
    Self {
      tag: 0,
      around: None,
      reach: 0.,
      wanted: Vec::new(),
      keep: HashSet::new(),
      pending: HashSet::new(),
      shown: HashSet::new(),
      leaving: HashSet::new(),
      cleared: Vec::new(),
      stale: false,
      needs: Vec::new(),
      short_of: Vec::new(),
    }
  }

  /// Keeps grass off `cleared`: every tile is scattered again if that's new.
  pub(super) fn clear_land(&mut self, cleared: Vec<Clearing>) {
    if self.cleared != cleared {
      (self.cleared, self.stale) = (cleared, true);
    }
  }

  /// Drops every tile, as while the land is hidden. Tiles the workers are
  /// still scattering are ignored when they arrive.
  pub(super) fn clear(&mut self, renderer: &Renderer) {
    if self.shown.is_empty() && self.pending.is_empty() && self.around.is_none() {
      return;
    }
    renderer.clear_grass();
    *self = Self { tag: self.tag, cleared: std::mem::take(&mut self.cleared), ..Self::new() };
  }

  /// Brings the tiles up to date around `eye` (planet frame, from the
  /// planet's centre) on the land `sampler` with tag `tag`: drops those no
  /// longer wanted (once what replaces them is there),
  /// takes in scattered ones (`results`: `(tag, key, tile)` from the workers)
  /// and asks for the missing ones nearest first, out to `reach` (m).
  #[allow(clippy::too_many_arguments)]
  pub(super) fn update<S: SurfaceSampler>(
    &mut self,
    eye: Vector3<f64>,
    reach: f64,
    roots: &[QuadNode],
    sampler: &S,
    tag: u32,
    workers: Option<&LeafWorkers>,
    results: Vec<(u32, u64, Option<GrassTile>)>,
    renderer: &Renderer,
  ) {
    // Tiles that couldn't be had have come after all.
    self.stale |= !self.short_of.is_empty() && Broker::shared().better(&self.short_of);
    if tag != self.tag || self.stale {
      renderer.clear_grass();
      *self = Self { tag, cleared: std::mem::take(&mut self.cleared), ..Self::new() };
    }
    if self.reach != reach || self.around.is_none_or(|at| (at - eye).norm() > RESELECT) {
      self.around = Some(eye);
      self.reach = reach;
      self.select(eye, roots, sampler);
      self.needs = sampler.earth().map_or_else(Vec::new, |earth| earth.needs_around(eye.normalize().cast(), reach as f32));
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
    if !self.wanted.is_empty() && sampler.earth().is_some() {
      let broker = Broker::shared();
      if !broker.ready(&self.needs, 0.) {
        return;
      }
      self.short_of = broker.lacking(&self.needs);
    }
    let room = workers.map_or(INLINE_PER_FRAME, LeafWorkers::free_capacity);
    let next: Vec<(u64, f64, GrassJob)> = self
      .wanted
      .iter()
      .filter(|w| !self.shown.contains(&w.key) && !self.pending.contains(&w.key))
      .take(room)
      .map(|w| (w.key, w.distance, GrassJob { corners: w.corners, key: w.key, depth: w.depth, cleared: self.cleared.clone() }))
      .collect();
    for (key, distance, job) in next {
      match workers {
        Some(workers) => {
          workers.send_grass(tag, key | KEY_BIT, distance as f32, &job, &self.needs);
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

  /// Works out the tiles around `eye`: down the quadtree from `roots`,
  /// stopping at triangles small enough for their straight-line distance from
  /// the eye (as wide as [`DEPTH`]'s within [`LAYER`], and twice as wide each
  /// time the distance doubles past it), out to [`Self::reach`]
  /// (and [`KEEP_MARGIN`]).
  fn select<S: SurfaceSampler>(&mut self, eye: Vector3<f64>, roots: &[QuadNode], sampler: &S) {
    self.wanted.clear();
    self.keep.clear();
    let up = eye.normalize();
    let ground = Planet::RADIUS as f64 + sampler.elevation_for(up.cast(), 0.).0 as f64;
    let height = (eye.norm() - ground).max(0.);
    if height > self.reach {
      return;
    }
    let keep = self.reach + KEEP_MARGIN;
    let smallest = Planet::edge_at(DEPTH) as f64;
    let mut stack: Vec<(u64, u8, [Vector3<f32>; 3])> =
      roots.iter().map(|r| (r.key, r.depth, r.corners)).collect();
    let mut found = HashMap::new();
    while let Some((key, depth, corners)) = stack.pop() {
      let [a, b, c] = corners.map(|v| v.cast::<f64>());
      let middle = (a + b + c).normalize();
      let spread = [a, b, c].iter().map(|v| v.angle(&middle)).fold(0., f64::max);
      // Nearest along the ground, then up to the eye.
      let along = (up.angle(&middle) - spread).max(0.) * ground;
      let near = along.hypot(height);
      if near > keep {
        continue;
      }
      let small = Planet::edge_at(depth) as f64 <= smallest * (2. * near / LAYER).max(1.);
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
      if distance < self.reach {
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
    GrassJob { corners: corners.map(Into::into), key, depth: DEPTH, cleared: Vec::new() }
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
  fn clumps_lie_on_their_tile_and_on_the_ground_off_cleared_land() {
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
      assert!((0.2..1.8).contains(&height), "height {height}");
      assert!(color.iter().all(|c| (0.0..=1.0).contains(c)) && color.iter().any(|c| *c > 0.01), "color {color:?}");
      assert!((0.0..=1.0).contains(&open), "open to the sky {open}");
    }
    // The lattice is about a metre apart: between its points the ground is flat.
    assert!(worst < 0.25, "clumps {worst} m off the ground");

    // Half the tile cleared: all that's left is what grew on the other half.
    let across = origin.cross(&Vector3::x()).normalize();
    let cleared = Clearing { middle: (origin + across * 50.).into(), across: (across / 50.).into(), along: (origin.cross(&across).normalize() / 50.).into() };
    let Floats::Rust(left) = scatter(&GrassJob { cleared: vec![cleared], ..job }, &sampler).instances else { unreachable!() };
    let side = |clump: &&[f32]| Vector3::new(clump[0], clump[1], clump[2]).cast::<f64>().dot(&across) <= 0.;
    let (kept, before) = (left.len() / GRASS_FLOATS, v.chunks_exact(GRASS_FLOATS).filter(side).count());
    assert!(left.chunks_exact(GRASS_FLOATS).all(|c| side(&c)));
    assert!(kept > 0 && kept.abs_diff(before) * 5 < before, "{kept} clumps left of {before}");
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
  fn tiles_cover_the_reach_once_finest_near_the_eye() {
    let (sampler, roots) = land();
    let (lush, ..) = lushest_and_barest(&sampler);
    let ground = Planet::RADIUS as f64 + sampler.elevation_for(lush, 0.).0 as f64;
    for (up, reach) in [(1.7, 500.), (20., 500.), (120., 500.), (1.7, 150.)] {
      let mut field = GrassField { reach, ..GrassField::new() };
      field.select(lush.cast::<f64>() * (ground + up), &roots, &sampler);
      // Few enough for the renderer's pool (2048).
      assert!(field.keep.len() < 1200, "{} tiles from {up} m up", field.keep.len());
      // No tile twice, none over another, nearest first, and the nearest are
      // the smallest.
      let keys: Vec<u64> = field.wanted.iter().map(|w| w.key).collect();
      for (i, a) in keys.iter().enumerate() {
        assert!(keys[i + 1..].iter().all(|b| !overlap(*a, *b)), "tiles over each other");
      }
      assert!(field.wanted.windows(2).all(|w| w[0].distance <= w[1].distance), "nearest first");
      assert!(field.wanted.iter().all(|w| (SHALLOWEST..=DEPTH).contains(&w.depth) && w.key & KEY_BIT == 0));
      // Each layer's tiles from where it starts: 50, 100 and 200 m.
      for w in &field.wanted {
        let layer = (DEPTH - w.depth) as i32;
        let starts = if layer == 0 { 0. } else { LAYER * 2f64.powi(layer - 1) };
        assert!(w.distance >= starts - 1e-6, "a layer {layer} tile {} m off", w.distance);
        // Finer than needed only just past where the next starts: the parent
        // reached in before it.
        if w.depth > SHALLOWEST {
          let parent = 2. * Planet::edge_at(w.depth) as f64;
          assert!(w.distance < 2. * starts.max(LAYER / 2.) + parent, "a layer {layer} tile {} m off", w.distance);
        }
      }
      // Together they cover the ground within reach of the eye (and a little
      // past, the edge tiles reaching over it).
      let area: f64 = field.wanted.iter().map(|w| 29. * 4f64.powi((DEPTH - w.depth) as i32)).sum();
      let disc = std::f64::consts::PI * (reach * reach - up * up);
      // The edge tiles reach over a nearer edge by more of it.
      assert!(area > 0.9 * disc && area < if reach < 500. { 4. } else { 2. } * disc, "{area} m² of tiles for a disc of {disc} from {up} m up");
      field.select(lush.cast::<f64>() * (ground + reach + 1.), &roots, &sampler);
      assert!(field.wanted.is_empty(), "grass wanted from {} m up", reach + 1.);
    }
  }

  #[test]
  fn rising_a_little_keeps_most_tiles() {
    // Orbiting the shuttle moves the eye up and down by a few metres: the
    // tiles mustn't all change (once they followed the land's rings, which
    // jump with height).
    let (sampler, roots) = land();
    let (lush, ..) = lushest_and_barest(&sampler);
    let ground = Planet::RADIUS as f64 + sampler.elevation_for(lush, 0.).0 as f64;
    let mut field = GrassField { reach: 500., ..GrassField::new() };
    for (low, high) in [(1.7, 6.), (20., 30.), (60., 80.)] {
      field.select(lush.cast::<f64>() * (ground + low), &roots, &sampler);
      let before = field.keep.clone();
      field.select(lush.cast::<f64>() * (ground + high), &roots, &sampler);
      let same = field.keep.iter().filter(|k| before.contains(k)).count() as f64;
      let share = same / before.len().max(field.keep.len()) as f64;
      assert!(share > 0.6, "only {:.0} % of the tiles stay from {low} m to {high} m up", share * 100.);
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

  #[test]
  fn grass_grows_as_its_settings_say() {
    let usual = Vegetation::default();
    let grown = |v: &Vegetation| {
      let clumps = v.plot(3, [0, 0], 5., [0.1; 3]);
      let tall = clumps.iter().map(|(_, look)| crate::renderer::unpack_clump(*look).0).sum::<f32>() / clumps.len().max(1) as f32;
      (clumps.len(), tall)
    };
    let (count, tall) = grown(&usual);
    assert!(count > 100 && (0.5..1.5).contains(&tall), "{count} clumps {tall} m tall");
    let short = grown(&Vegetation { height: 0.5, ..usual.clone() });
    assert!(short.0 == count && (short.1 / tall - 0.5).abs() < 0.05, "{short:?}");
    assert_eq!(grown(&Vegetation { thickness: [0.; 8], ..usual }).0, 0);
  }

  #[test]
  fn bare_patches_have_their_share_of_the_ground_and_stay_put() {
    let v = |bare: f32, patch_size: f32| Vegetation { bare, patch_size, ..Default::default() };
    // Over a wide field on the planet, on ground at an angle to the noise's cells.
    let (up, across) = (Vector3::new(0.5, 0.7, 0.51).normalize(), Vector3::new(1., 0., 0.));
    let along = up.cross(&across).normalize();
    let across = along.cross(&up);
    const N: usize = 400;
    for (bare, size) in [(0., 3.), (0.1, 3.), (0.25, 1.), (0.25, 3.), (0.25, 20.), (0.6, 3.), (0.9, 8.), (1., 3.)] {
      let v = v(bare, size);
      // About 170 patches across.
      let step = 170. * size as f64 / N as f64;
      let covers: Vec<f32> = (0..N * N)
        .map(|i| v.cover(v.patch_at(up * Planet::RADIUS as f64 + (across * (i % N) as f64 + along * (i / N) as f64) * step)))
        .collect();
      let share = covers.iter().filter(|c| **c < 0.5).count() as f32 / covers.len() as f32;
      let mean = covers.iter().sum::<f32>() / covers.len() as f32;
      assert!((share - bare).abs() < 0.02 && (1. - mean - bare).abs() < 0.02, "{share} bare and {mean} covered at {bare}, {size} m");
      assert!((bare != 0. && bare != 1.) || share == bare, "{share} bare at {bare}");
    }

    // The World Builder's square, and in each biome as many clumps fewer.
    let square = |v: &Vegetation, i: usize| {
      let tiles = (-2..=2).flat_map(|z| (-2..=2).map(move |x| [x, z]));
      tiles.flat_map(|[x, z]| v.plot(i, [x, z], 5., [0.1; 3]).into_iter().map(move |(at, _)| (at + Vector3::new(x as f64, 0., z as f64) * 5.).map(f64::to_bits)))
        .collect::<HashSet<_>>()
    };
    for i in [0, 1, 3, 5] {
      for size in [1., 5., 20.] {
        let full = square(&v(0., size), i);
        let mut last = full.clone();
        for bare in [0.25, 0.6, 1.] {
          let now = square(&v(bare, size), i);
          assert!(now.is_subset(&last), "a clump moved as patches grew to {bare}");
          let share = 1. - now.len() as f32 / full.len() as f32;
          assert!((share - bare).abs() < 0.09, "{share} fewer clumps in biome {i} at {bare}, {size} m");
          last = now;
        }
      }
    }
  }

  #[test]
  fn grass_saved_as_thinned_keeps_about_as_much() {
    let land = |vegetation: &str| serde_json::from_str::<super::super::TerrainParams>(&format!("{{\"vegetation\":{vegetation}}}")).unwrap();
    let usual = Vegetation::default();
    assert_eq!(land(r#"{"bare":0.65,"patch_size":3.0}"#).vegetation, usual);
    assert_eq!(land(r#"{"bare":0.0}"#).vegetation.bare, 0.);
    assert_eq!(land("{}").vegetation, usual);
    // Only once: saved now, it's kept, whatever it is, and beside an old one it wins.
    let kept = super::super::TerrainParams { vegetation: Vegetation { bare: 0.65, ..usual }, ..Default::default() };
    for kept in [kept, land(r#"{"bare":1.0}"#), land(r#"{"bare":1.0,"bare_share":0.65}"#)] {
      let again: super::super::TerrainParams = serde_json::from_str(&serde_json::to_string(&kept).unwrap()).unwrap();
      assert_eq!(again.vegetation, kept.vegetation);
    }
  }
}
