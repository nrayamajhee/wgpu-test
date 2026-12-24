//! The real Earth: its measured heights as another source of land for the planet.
//!
//! The heights (GEBCO 2025) come in six files, one for each face of a cube around the
//! globe, as square tiles in five levels of detail. This module knows the files
//! ([`FaceIndex`], [`decode`]), keeps decoded tiles ([`Tiles`]) and works out the ground
//! from them ([`Earth`]). [`super::earth_tiles`] brings tiles in, and
//! [`super::earth_waters`] knows how high the water stands. See the book's *Real Earth*
//! page.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::f32::consts::{FRAC_2_PI, FRAC_PI_2};
use std::rc::Rc;

use nalgebra::{Matrix3, Vector3};
use noise::{NoiseFn, OpenSimplex};
use serde::{Deserialize, Serialize};

use super::earth_waters::Waters;
use super::{smooth_step, Planet};
use crate::world::SkyParams;

/// Where the planet's land comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TerrainSource {
  /// Made up, from plates and noise.
  #[default]
  Procedural,
  /// Measured: see [`EarthParams`].
  RealEarth,
}

/// Settings of the real Earth's land.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EarthParams {
  /// How much taller the land is than the planet's scale of 1:100 makes it.
  pub exaggeration: f32,
  /// Height of made-up bumps finer than the data (`0..=1`, for up to
  /// [`Earth::BUMPS`]).
  pub micro_detail: f32,
}

impl Default for EarthParams {
  /// At 3.5 Everest is as tall as the highest mountains made up by default.
  fn default() -> Self {
    Self { exaggeration: 3.5, micro_detail: 0.3 }
  }
}

impl EarthParams {
  /// Mount Everest on this planet (m), not exaggerated.
  pub const EVEREST_M: f32 = 88.49;
  /// The Challenger Deep, the deepest place in the sea.
  pub const MARIANA_M: f32 = 109.84;
  /// Range of [`Self::exaggeration`].
  pub const EXAGGERATION: (f32, f32) = (1., 15.);

  /// Itself with everything in range.
  pub fn clamped(&self) -> Self {
    let or = |x: f32, default: f32| if x.is_finite() { x } else { default };
    let (least, most) = Self::EXAGGERATION;
    let usual = Self::default();
    Self {
      exaggeration: or(self.exaggeration, usual.exaggeration).clamp(least, most),
      micro_detail: or(self.micro_detail, usual.micro_detail).clamp(0., 1.),
    }
  }
}

/// One tile of one level of one face.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct TileId {
  /// +X −X +Y −Y +Z −Z.
  pub face: u8,
  /// 0 for one tile a face, each next level with twice as many across.
  pub level: u8,
  pub x: u16,
  pub y: u16,
}

impl TileId {
  /// Tiles in a file.
  pub const PER_FACE: usize = 341;

  /// Place in its file's index: all of a level, row by row, before the next.
  fn index(self) -> usize {
    ((1usize << (2 * self.level)) - 1) / 3 + ((self.y as usize) << self.level) + self.x as usize
  }

  /// A number for messages. See [`Self::from_key`].
  pub fn key(self) -> u32 {
    (self.face as usize * Self::PER_FACE + self.index()) as u32
  }

  pub fn from_key(key: u32) -> Self {
    let (face, mut index, mut level) = (key as usize / Self::PER_FACE, key as usize % Self::PER_FACE, 0);
    while index >= 1 << (2 * level) {
      index -= 1 << (2 * level);
      level += 1;
    }
    Self { face: face as u8, level: level as u8, x: (index & ((1 << level) - 1)) as u16, y: (index >> level) as u16 }
  }

  /// The tile of `level` that `on_earth` is on.
  fn at(on_earth: Vector3<f32>, level: u8) -> Self {
    let face = face_of(on_earth);
    let across = 1i32 << level;
    let [x, y] = face_uv(face, on_earth).map(|w| ((w * across as f32) as i32).clamp(0, across - 1) as u16);
    Self { face, level, x, y }
  }

  /// The six tiles of the coarsest level: the whole globe.
  pub fn coarsest() -> impl Iterator<Item = Self> {
    (0..6).map(|face| Self { face, level: 0, x: 0, y: 0 })
  }

  /// The tile of `level` that's under this one.
  fn at_level(self, level: u8) -> Self {
    let up = self.level - level;
    Self { level, x: self.x >> up, y: self.y >> up, ..self }
  }
}

/// Where the tiles of a face are in its file.
#[derive(Clone, Debug)]
pub(super) struct FaceIndex(Vec<(u64, u32)>);

impl FaceIndex {
  /// Bytes at the start of the file that it's read from.
  pub const BYTES: usize = 64 + TileId::PER_FACE * 12;
  /// File names, in the order of [`TileId::face`].
  pub const FILES: [&'static str; 6] = ["posx.jxlp", "negx.jxlp", "posy.jxlp", "negy.jxlp", "posz.jxlp", "negz.jxlp"];

  /// Reads the index in `bytes`, the first [`Self::BYTES`] of the file of `face`.
  pub fn parse(bytes: &[u8], face: u8) -> Result<Self, String> {
    if bytes.len() < Self::BYTES || &bytes[..4] != b"MKDM" {
      return Err("not a height file".into());
    }
    let u16_at = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    let u32_at = |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    // Version 1 of the format, 5 levels, tiles of 512 texels with 2 more all around, the
    // tangent projection (see `face_uv`) and JPEG XL.
    let shape = (u16_at(4), bytes[6], bytes[7], u16_at(8), u16_at(10), u16_at(12), u16_at(14));
    if shape != (1, face, 5, 512, 2, 1, 1) || u32_at(24) as usize != TileId::PER_FACE {
      return Err(format!("a height file of another kind: {shape:?}"));
    }
    let scale = [16, 20].map(|at| f32::from_bits(u32_at(at)));
    if scale != [Tiles::LOWEST, Tiles::STEP] {
      return Err(format!("heights on another scale: {scale:?}"));
    }
    let entry = |i: usize| {
      let at = 64 + i * 12;
      (u32_at(at) as u64 | (u32_at(at + 4) as u64) << 32, u32_at(at + 8))
    };
    Ok(Self((0..TileId::PER_FACE).map(entry).collect()))
  }

  /// First byte and number of bytes of `tile`.
  pub fn slice(&self, tile: TileId) -> (u64, u32) {
    self.0[tile.index()]
  }
}

/// The samples of a tile from its JPEG XL image: takes 13 to 18 ms.
pub(super) fn decode(bytes: &[u8]) -> Result<Vec<u16>, String> {
  use jxl_oxide::color::{ColourSpace, EnumColourEncoding, Primaries, RenderingIntent, TransferFunction, WhitePoint};
  let mut image = jxl_oxide::JxlImage::builder().read(std::io::Cursor::new(bytes)).map_err(|e| e.to_string())?;
  // Linear, or a curve meant for looks would bend the heights.
  image.request_color_encoding(EnumColourEncoding {
    colour_space: ColourSpace::Grey,
    white_point: WhitePoint::D65,
    primaries: Primaries::Srgb,
    tf: TransferFunction::Linear,
    rendering_intent: RenderingIntent::Relative,
  });
  let frame = image.render_frame(0).map_err(|e| e.to_string())?.image_all_channels();
  if (frame.width(), frame.height(), frame.channels()) != (Tiles::SIDE, Tiles::SIDE, 1) {
    return Err(format!("a tile of {}x{}x{}", frame.width(), frame.height(), frame.channels()));
  }
  Ok(frame.buf().iter().map(|&v| (v.clamp(0., 1.) * 65535.).round() as u16).collect())
}

/// Decoded tiles, in this thread: the coarsest level for good, and of the others those
/// used last.
pub(super) struct Tiles {
  kept: RefCell<HashMap<TileId, Kept>>,
  /// Most tiles kept above the coarsest level.
  room: usize,
  clock: Cell<u64>,
  /// Tiles that heights were asked from and weren't here, so that coarser ones stood in,
  /// and how many times that was.
  missed: RefCell<Vec<TileId>>,
  misses: Cell<usize>,
  /// Tiles that have come in.
  arrivals: Cell<usize>,
  /// Reads tiles as they're needed: only outside the browser.
  disk: Option<super::earth_tiles::Disk>,
}

struct Kept {
  samples: Rc<[u16]>,
  used: Cell<u64>,
}

thread_local! {
  static SHARED: OnceCell<Rc<Tiles>> = const { OnceCell::new() };
}

impl Tiles {
  /// Texels across a stored tile: [`Self::TILE`] and [`Self::GUTTER`] more on each side.
  pub const SIDE: usize = 516;
  const TILE: usize = 512;
  const GUTTER: usize = 2;
  /// Height (m on the real Earth) of a sample of 0, and of one more.
  const LOWEST: f32 = -12_000.;
  const STEP: f32 = 4.;
  /// The sample at sea level.
  const SEA_LEVEL: u16 = 3_000;
  /// Finest level: a texel is about 12 m wide on this planet.
  pub const FINEST: u8 = 4;
  /// Tiles kept above the coarsest level (half a megabyte each): about twice what a view
  /// from the ground takes. In a worker the main thread says what's kept.
  const ROOM: usize = 48;

  pub fn new(room: usize) -> Self {
    Self {
      kept: RefCell::default(),
      room,
      clock: Cell::new(0),
      missed: RefCell::default(),
      misses: Cell::new(0),
      arrivals: Cell::new(0),
      disk: None,
    }
  }

  /// Tiles read from the files in the repository, if they're there.
  pub fn on_disk() -> Option<Self> {
    let disk = super::earth_tiles::Disk::open()?;
    Some(Self { disk: Some(disk), ..Self::new(Self::ROOM) })
  }

  /// This thread's.
  pub fn shared() -> Rc<Self> {
    SHARED.with(|shared| shared.get_or_init(|| Rc::new(Self::on_disk().unwrap_or_else(|| Self::new(Self::ROOM)))).clone())
  }

  /// [`Self::shared`], with nothing in it and none on disk. It mustn't have been used yet.
  #[cfg(test)]
  pub fn empty_shared() -> Rc<Self> {
    assert!(SHARED.with(|shared| shared.set(Rc::new(Self::new(Self::ROOM)))).is_ok());
    Self::shared()
  }

  pub fn insert(&self, id: TileId, samples: Rc<[u16]>) {
    debug_assert_eq!(samples.len(), Self::SIDE * Self::SIDE);
    self.arrivals.set(self.arrivals.get() + 1);
    let mut kept = self.kept.borrow_mut();
    kept.insert(id, Kept { samples, used: Cell::new(self.tick()) });
    let finer = kept.keys().filter(|id| id.level > 0).count();
    if finer > self.room {
      let oldest = kept.iter().filter(|(id, _)| id.level > 0).min_by_key(|(_, tile)| tile.used.get()).map(|(id, _)| *id);
      oldest.map(|id| kept.remove(&id));
    }
  }

  pub fn remove(&self, id: TileId) {
    self.kept.borrow_mut().remove(&id);
  }

  /// The samples of `id`, now used last.
  pub fn get(&self, id: TileId) -> Option<Rc<[u16]>> {
    let now = self.tick();
    let found = self.kept.borrow().get(&id).map(|tile| {
      tile.used.set(now);
      tile.samples.clone()
    });
    if found.is_none() {
      if let Some(samples) = self.disk.as_ref().and_then(|disk| disk.read(id).ok()) {
        let samples: Rc<[u16]> = samples.into();
        self.insert(id, samples.clone());
        return Some(samples);
      }
    }
    found
  }

  pub fn has(&self, id: TileId) -> bool {
    self.disk.is_some() || self.kept.borrow().contains_key(&id)
  }

  /// Whether the coarsest level is here: nothing can be told of the land before.
  pub fn ready(&self) -> bool {
    TileId::coarsest().all(|id| self.has(id))
  }

  /// Tiles missed since the last call.
  pub fn take_missed(&self) -> Vec<TileId> {
    std::mem::take(&mut self.missed.borrow_mut())
  }

  /// How many times a tile was missed so far.
  pub fn misses(&self) -> usize {
    self.misses.get()
  }

  /// How many tiles have come in so far.
  pub fn arrivals(&self) -> usize {
    self.arrivals.get()
  }

  fn tick(&self) -> u64 {
    self.clock.set(self.clock.get() + 1);
    self.clock.get()
  }

  /// Height (m on the real Earth) at (`u`, `v`) of `face`, from its texels of `level` or
  /// the finest that's here: 0 while none is. Without `strict` that's as good, and nothing
  /// is missed.
  fn sample(&self, face: u8, level: u8, [u, v]: [f32; 2], strict: bool) -> f32 {
    /// Most missed tiles worth remembering: more than any patch takes.
    const MOST_MISSED: usize = 64;
    let across = 1u16 << level;
    let of = |w: f32| ((w * across as f32) as i32).clamp(0, across as i32 - 1) as u16;
    let wanted = TileId { face, level, x: of(u), y: of(v) };
    let found = (0..=level).rev().find_map(|level| {
      let id = wanted.at_level(level);
      if !strict && level > 0 && !self.kept.borrow().contains_key(&id) {
        return None;
      }
      Some((id, self.get(id)?))
    });
    if strict && found.as_ref().map(|(id, _)| *id) != Some(wanted) {
      self.misses.set(self.misses.get() + 1);
      let mut missed = self.missed.borrow_mut();
      if missed.len() < MOST_MISSED && !missed.contains(&wanted) {
        missed.push(wanted);
      }
    }
    found.map_or(0., |(id, samples)| Self::bicubic(&samples, id, [u, v]))
  }

  /// Catmull–Rom interpolation between the 16 samples around (`u`, `v`). A little past
  /// the tile's edges the gutter has the samples.
  fn bicubic(samples: &[u16], id: TileId, [u, v]: [f32; 2]) -> f32 {
    let width = (Self::TILE << id.level) as f32;
    let place = |w: f32, tile: u16| {
      // Texel `i` has its middle at `i + 0.5`.
      let at = (w * width - 0.5 - tile as f32 * Self::TILE as f32 + Self::GUTTER as f32).clamp(1., 513.999);
      (at as usize, at.fract())
    };
    let ((x, fx), (y, fy)) = (place(u, id.x), place(v, id.y));
    let curve = |[p0, p1, p2, p3]: [f32; 4], t: f32| {
      p1 + 0.5 * t * (p2 - p0 + t * (2. * p0 - 5. * p1 + 4. * p2 - p3 + t * (3. * (p1 - p2) + p3 - p0)))
    };
    let rows = [0, 1, 2, 3].map(|row| {
      let start = (y + row - 1) * Self::SIDE + x - 1;
      curve([0, 1, 2, 3].map(|i| Self::meters(samples[start + i])), fx)
    });
    curve(rows, fy)
  }

  /// Height (m on the real Earth) of a sample. Those at sea level go a little under it:
  /// at the very height of the water, the two would show through each other.
  fn meters(sample: u16) -> f32 {
    const UNDER: f32 = 2.;
    let height = sample as f32 * Self::STEP + Self::LOWEST;
    if sample == Self::SEA_LEVEL { height - UNDER } else { height }
  }

  /// Heights (m on the real Earth) of all texels of the coarsest level, face by face and
  /// row by row, if it's here.
  pub fn coarsest(&self) -> Option<Vec<i16>> {
    let faces: Option<Vec<_>> = TileId::coarsest().map(|id| self.get(id)).collect();
    Some(
      faces?
        .iter()
        .flat_map(|samples| {
          let rows = samples.chunks(Self::SIDE).skip(Self::GUTTER).take(Self::TILE);
          rows.flat_map(|row| row[Self::GUTTER..][..Self::TILE].iter().map(|&s| Self::meters(s) as i16))
        })
        .collect(),
    )
  }
}

/// (`u`, `v`) of `d` on the plane of `face`: within `0..=1` on the face itself, and a
/// little beyond next to it. The tangent evens out the sizes of the texels.
pub(super) fn face_uv(face: u8, d: Vector3<f32>) -> [f32; 2] {
  let (s, t) = match face {
    0 => (-d.z, -d.y),
    1 => (d.z, -d.y),
    2 => (d.x, d.z),
    3 => (d.x, -d.z),
    4 => (d.x, -d.y),
    _ => (-d.x, -d.y),
  };
  let out = d[face as usize / 2].abs();
  [s, t].map(|w| (w / out).atan() * FRAC_2_PI + 0.5)
}

/// The face that `d` is on.
pub(super) fn face_of(d: Vector3<f32>) -> u8 {
  let axis = d.iamax();
  2 * axis as u8 + u8::from(d[axis] < 0.)
}

/// Unit direction of (`u`, `v`) on `face`.
pub(super) fn face_direction(face: u8, [u, v]: [f32; 2]) -> Vector3<f32> {
  let [s, t] = [u, v].map(|w| ((w - 0.5) * FRAC_PI_2).tan());
  match face {
    0 => Vector3::new(1., -t, -s),
    1 => Vector3::new(-1., -t, s),
    2 => Vector3::new(s, 1., t),
    3 => Vector3::new(s, -1., -t),
    4 => Vector3::new(s, -t, 1.),
    _ => Vector3::new(-s, -t, -1.),
  }
  .normalize()
}

/// The level whose texels are no wider than `spacing` (radians) if there is one; the
/// finest for a `spacing` of 0.
fn level_for(spacing: f32) -> u8 {
  let across = FRAC_PI_2 / spacing.max(1e-6) / Tiles::TILE as f32;
  across.log2().ceil().clamp(0., Tiles::FINEST as f32) as u8
}

/// The land of the real Earth, from this thread's [`Tiles`].
pub(super) struct Earth {
  tiles: Rc<Tiles>,
  waters: OnceCell<Rc<Waters>>,
  /// Turns directions on the planet into the Earth's: +Y through the north pole, +Z
  /// through 0° N 0° E, +X through 90° E.
  turned: Matrix3<f32>,
  /// Metres here for a metre on the real Earth.
  pub scale: f32,
  /// Most the made-up bumps rise (m).
  bumps: f32,
  noise: OpenSimplex,
}

impl Earth {
  /// The planet's size, against the real Earth's.
  const SCALE: f32 = 0.01;
  /// Most a bump finer than the data rises (m), with all the fine detail.
  pub const BUMPS: f32 = 1.5;
  /// Sizes (m) of the bumps, each half as tall as the one before.
  const BUMP_SIZES: [f32; 3] = [24., 12., 6.];
  /// Depth (m on the real Earth) given to lakes that the data knows only the surface of.
  const LAKE_DEPTH: f32 = 60.;
  /// How high the highest lake (Titicaca) lies, as a share of Everest's height.
  pub const HIGHEST_LAKE: f32 = 0.44;

  pub fn new(p: &EarthParams) -> Self {
    Self::from_tiles(p, Tiles::shared())
  }

  pub fn from_tiles(p: &EarthParams, tiles: Rc<Tiles>) -> Self {
    let p = p.clamped();
    Self {
      tiles,
      waters: OnceCell::new(),
      turned: Self::turned(),
      scale: Self::SCALE * p.exaggeration,
      bumps: Self::BUMPS * p.micro_detail,
      noise: OpenSimplex::new(7),
    }
  }

  /// See [`Self::turned`](#structfield.turned): north is the axis the sun turns about, and
  /// Greenwich where it's noon at first.
  pub fn turned() -> Matrix3<f32> {
    let north = SkyParams::axis().into_inner();
    let greenwich = Vector3::from(SkyParams::NOON).normalize();
    let east = north.cross(&greenwich);
    Matrix3::from_rows(&[east.transpose(), north.transpose(), greenwich.transpose()])
  }

  /// Where on the planet the place at `latitude` and `longitude` (degrees) is.
  #[cfg_attr(not(test), allow(dead_code))]
  pub fn place(latitude: f32, longitude: f32) -> Vector3<f32> {
    Self::turned().transpose() * Self::toward(latitude, longitude)
  }

  /// `latitude` and `longitude` as a direction on the real Earth.
  pub fn toward(latitude: f32, longitude: f32) -> Vector3<f32> {
    let (lat, lon) = (latitude.to_radians(), longitude.to_radians());
    Vector3::new(lat.cos() * lon.sin(), lat.sin(), lat.cos() * lon.cos())
  }

  /// `dir` as a direction on the real Earth.
  pub fn on_earth(&self, dir: Vector3<f32>) -> Vector3<f32> {
    self.turned * dir
  }

  pub fn tiles(&self) -> &Tiles {
    &self.tiles
  }

  /// The waters, once the coarsest level is here to tell them from.
  fn waters(&self) -> Option<&Waters> {
    if self.waters.get().is_none() {
      let _ = self.waters.set(Waters::shared(&self.tiles)?);
    }
    self.waters.get().map(|waters| &**waters)
  }

  /// Height (m here) of the ground at `dir`, for a mesh `spacing` radians apart.
  pub fn height(&self, dir: Vector3<f32>, spacing: f32) -> f32 {
    let on_earth = self.on_earth(dir);
    self.shaped(dir, on_earth, self.measured(on_earth, level_for(spacing), true), spacing)
  }

  /// [`Self::height`] from the tiles that are here, without its bumps.
  pub fn rough_height(&self, dir: Vector3<f32>) -> f32 {
    let on_earth = self.on_earth(dir);
    self.shaped(dir, on_earth, self.measured(on_earth, Tiles::FINEST, false), f32::INFINITY)
  }

  /// Height (m here) of the ground at `dir` that was `measured` so high, with its lakes
  /// and bumps.
  fn shaped(&self, dir: Vector3<f32>, on_earth: Vector3<f32>, measured: f32, spacing: f32) -> f32 {
    let Some(waters) = self.waters() else {
      return measured * self.scale;
    };
    let water = waters.at(on_earth);
    // Where a lake's surface is all there is, dig it out.
    let sunk = water.flat * smooth_step((water.level - measured) / 2.) * Self::LAKE_DEPTH;
    let above = (measured - water.level) * self.scale;
    (measured - sunk) * self.scale + self.bump(dir, spacing) * smooth_step((above.abs() - 0.3) / 3.)
  }

  /// Made-up bumps (m here) too fine for the data, on a mesh `spacing` radians apart.
  fn bump(&self, dir: Vector3<f32>, spacing: f32) -> f32 {
    if self.bumps <= 0. {
      return 0.;
    }
    let apart = spacing * Planet::RADIUS;
    let (mut sum, mut share) = (0., 0.57);
    for size in Self::BUMP_SIZES {
      // Three points at least for each bump, or it would be noise from vertex to vertex.
      let shown = smooth_step(size / (3. * apart).max(1e-3) - 1.);
      if shown <= 0. {
        break;
      }
      let at = dir.cast::<f64>() * (Planet::RADIUS / size) as f64;
      sum += share * shown * self.noise.get([at.x, at.y, at.z]) as f32;
      share *= 0.5;
    }
    sum * self.bumps
  }

  /// Height (m on the real Earth) measured at `on_earth`, from the texels of `level`.
  ///
  /// The faces of the cube don't share texels, so their curves meet at an edge about 2 m
  /// apart. Within half a texel of it, they fade into each other.
  fn measured(&self, on_earth: Vector3<f32>, level: u8, strict: bool) -> f32 {
    let main = face_of(on_earth);
    let out = on_earth[main as usize / 2].abs();
    let width = (Tiles::TILE << level) as f32;
    let (mut sum, mut shares) = (0., 0.);
    for axis in 0..3 {
      // Farther from the edge than half the widest texel.
      if axis != main as usize / 2 && on_earth[axis].abs() < 0.99 * out {
        continue;
      }
      let face = 2 * axis as u8 + u8::from(on_earth[axis] < 0.);
      let uv = face_uv(face, on_earth);
      let inside = uv.iter().map(|w| 0.5 - (w - 0.5).abs()).fold(f32::MAX, f32::min);
      let share = (0.5 + inside * width).clamp(0., 1.);
      if share > 0. {
        sum += share * self.tiles.sample(face, level, uv, strict);
        shares += share;
      }
    }
    sum / shares.max(1e-6)
  }

  /// Whether [`Self::height`] at `dir` would be exact.
  pub fn exact(&self, dir: Vector3<f32>) -> bool {
    self.tiles.has(TileId::at(self.on_earth(dir), Tiles::FINEST))
  }

  /// Height (m here) of the water at `dir` when it's still: 0 at sea.
  pub fn water_level(&self, dir: Vector3<f32>) -> f32 {
    self.waters().map_or(0., |waters| waters.at(self.on_earth(dir)).level * self.scale)
  }

  /// How open the sea is at `dir` (`0..=1`): see [`OpenSea::at`](super::OpenSea::at).
  pub fn open_sea(&self, dir: Vector3<f32>) -> f32 {
    self.waters().map_or(1., |waters| waters.at(self.on_earth(dir)).open)
  }

  /// Height (m here) of the highest water within `reach` radians of `dir`, or more.
  pub fn highest_water(&self, dir: Vector3<f32>, reach: f32) -> f32 {
    self.waters().map_or(0., |waters| waters.highest_near(self.on_earth(dir), reach) * self.scale)
  }

  /// The tiles that the ground within the triangle `corners` takes, on a mesh with
  /// `steps` steps along each side: those of its level, and of every coarser one for the
  /// land around it (see [`Surroundings`](super::Surroundings)). The coarsest level isn't
  /// among them: it's always there.
  pub fn needs(&self, corners: [Vector3<f32>; 3], steps: usize) -> Vec<TileId> {
    /// Texels past the edges that are looked at, for slopes and for the land around.
    const BEYOND: f32 = 6.;
    /// Points checked along each edge.
    const CHECKS: i32 = 48;
    let [a, b, c] = corners.map(|corner| self.on_earth(corner));
    let edge = (b - a).norm();
    let spacing = edge / steps as f32;
    let mut needs = Vec::new();
    for level in 1..=level_for(spacing) {
      let across = 1i32 << level;
      let texel = FRAC_PI_2 / (Tiles::TILE as i32 * across) as f32;
      // How far to move the edges out, as a share of the triangle's height.
      let out = (BEYOND * texel).max(2. * spacing) / (edge * 0.8);
      // Least and most x and y touched on each face.
      let mut boxes = [[i32::MAX, i32::MIN, i32::MAX, i32::MIN]; 6];
      for i in 0..=CHECKS {
        let t = -out + (1. + 3. * out) * i as f32 / CHECKS as f32;
        let last = 1. + out - t;
        for [i, j, k] in [[-out, t, last], [t, last, -out], [last, -out, t]] {
          let dir = a * i + b * j + c * k;
          let TileId { face, x, y, .. } = TileId::at(dir, level);
          let (x, y) = (x as i32, y as i32);
          let r = &mut boxes[face as usize];
          *r = [r[0].min(x), r[1].max(x), r[2].min(y), r[3].max(y)];
        }
      }
      for (face, [x0, x1, y0, y1]) in boxes.into_iter().enumerate() {
        for y in y0..=y1 {
          needs.extend((x0..=x1).map(|x| TileId { face: face as u8, level, x: x as u16, y: y as u16 }));
        }
      }
    }
    needs
  }

  /// The tiles that the ground within `reach` metres of `dir` takes at its finest.
  pub fn needs_around(&self, dir: Vector3<f32>, reach: f32) -> Vec<TileId> {
    let (t1, t2) = super::tangent_frame(dir);
    // A triangle around the circle, twice as far out at its corners.
    let corner = |turn: f32| {
      let (sin, cos) = turn.to_radians().sin_cos();
      (dir + (t1 * cos + t2 * sin) * (2. * reach / Planet::RADIUS)).normalize()
    };
    let corners = [corner(0.), corner(120.), corner(240.)];
    let finest = FRAC_PI_2 / (Tiles::TILE << Tiles::FINEST) as f32;
    self.needs(corners, ((corners[1] - corners[0]).norm() / finest).ceil().max(1.) as usize)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  /// The real Earth without made-up bumps, or `None` (and a word) if its files, which
  /// aren't in the repository, aren't here either.
  pub(in super::super) fn earth() -> Option<Earth> {
    let tiles = Tiles::on_disk();
    if tiles.is_none() {
      println!("skipped: no height files in img/earth");
    }
    Some(Earth::from_tiles(&EarthParams { exaggeration: 1., micro_detail: 0. }, Rc::new(tiles?)))
  }

  #[test]
  fn tiles_and_their_numbers_go_both_ways() {
    for key in 0..6 * TileId::PER_FACE as u32 {
      let id = TileId::from_key(key);
      assert_eq!(id.key(), key);
      assert!(id.level <= Tiles::FINEST && id.x.max(id.y) < 1 << id.level);
    }
    for face in 0..6 {
      for uv in [[0.3, 0.9], [0.01, 0.5], [0.99, 0.02]] {
        let dir = face_direction(face, uv);
        assert_eq!(face_of(dir), face);
        let back = face_uv(face, dir);
        assert!((back[0] - uv[0]).abs() + (back[1] - uv[1]).abs() < 1e-5);
      }
    }
    // The planet's own directions are only turned, never mirrored.
    assert!((Earth::turned().determinant() - 1.).abs() < 1e-5);
    assert!(FaceIndex::parse(&[0; FaceIndex::BYTES], 0).is_err() && FaceIndex::parse(b"MKDM", 0).is_err());
  }

  #[test]
  fn places_on_earth_have_their_heights() {
    let Some(earth) = earth() else { return };
    // Each at its real place, so nothing is mirrored or turned, in metres.
    for (name, latitude, longitude, heights) in [
      ("Everest", 27.988, 86.925, 8_250. ..8_500.),
      ("the Challenger Deep", 11.35, 142.2, -11_000. ..-10_400.),
      ("the South Pole", -90., 0., 2_600. ..2_900.),
      ("the North Pole", 90., 0., -4_400. ..-3_900.),
      ("Denver", 39.74, -104.99, 1_500. ..1_750.),
      ("Lhasa", 29.65, 91.1, 3_550. ..3_800.),
      ("Paris", 48.85, 2.35, 20. ..80.),
      ("the Dead Sea's shore", 31.5, 35.4, -500. ..0.),
      ("mid-Pacific", 0., -160., -6_000. ..-3_000.),
    ] {
      let height = earth.height(Earth::place(latitude, longitude), 0.) / earth.scale;
      assert!(heights.contains(&height), "{name}: {height} m");
    }
  }

  #[test]
  fn the_land_has_no_steps_where_faces_and_tiles_meet() {
    let Some(earth) = earth() else { return };
    let mut worst = 0f32;
    for face in 0..6 {
      for i in 0..60 {
        let along = (i as f32 + 0.37) / 60.;
        // Across the edge of a face and across that of a tile within it.
        for middle in [1., 0.5, 0.25] {
          let heights: Vec<_> = (-20..=20)
            .map(|step| {
              let uv = [middle + step as f32 * 2e-6, along];
              earth.measured(face_direction(face, uv), Tiles::FINEST, true)
            })
            .collect();
          worst = heights.windows(2).map(|h| (h[1] - h[0]).abs()).fold(worst, f32::max);
        }
      }
    }
    // Each step is about a 60th of a texel, which even the steepest land hardly climbs in.
    assert!(worst < 12., "a step of {worst} m");
  }

  #[test]
  fn a_patch_misses_none_of_the_tiles_it_asked_for() {
    let Some(from_disk) = earth() else { return };
    let mut most = 0;
    // Patches of all sizes, some across the edges and corners of the cube.
    for (i, toward) in [[1., 1., 1.], [1., 1., 0.2], [0.2, -1., 1.], [-1., 0.3, 0.1], [-0.7, -0.7, 0.71]].into_iter().enumerate() {
      for level in 0..11 {
        let size = 1.1 / (1 << level) as f32;
        let middle = Vector3::from(toward).normalize();
        let (t1, t2) = super::super::tangent_frame(middle);
        let corners = [0., 2.1, 4.2].map(|turn: f32| {
          let turn = turn + i as f32;
          (middle + (t1 * turn.cos() + t2 * turn.sin()) * size * 0.577).normalize()
        });
        let corners = corners.map(|corner| from_disk.turned.transpose() * corner);
        let needs = from_disk.needs(corners, 32);
        most = most.max(needs.len());
        // A cache with these alone.
        let tiles = Tiles::new(needs.len());
        for id in needs.iter().copied().chain(TileId::coarsest()) {
          tiles.insert(id, from_disk.tiles.get(id).unwrap());
        }
        let earth = Earth::from_tiles(&EarthParams::default(), Rc::new(tiles));
        let land = super::super::TerrainSampler::from_params(&super::super::TerrainParams {
          source: TerrainSource::RealEarth,
          ..Default::default()
        });
        let land = super::super::TerrainSampler { earth: Some(earth), ..land };
        Planet::subdivide_leaf(corners, [Vector3::x(), Vector3::z()], 1., &land, 5, 10., false);
        let missed = land.earth.as_ref().unwrap().tiles.take_missed();
        assert!(missed.is_empty(), "patch {i} of {size}: {missed:?} not in {needs:?}");
      }
    }
    println!("at most {most} tiles for a patch");
  }
}
