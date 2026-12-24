//! How much sky the land around a place hides, and what color that land is.
//! See [`Surroundings`].

use std::cell::RefCell;
use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, TAU};
use std::hash::{BuildHasherDefault, Hasher};

use nalgebra::Vector3;

use super::{tangent_frame, Planet};

/// The land to look around on.
pub(super) trait Land {
  /// Radius of the surface at unit direction `dir`, and the ridge map there,
  /// leaving out what's too fine for points `spacing` (radians) apart.
  fn lie(&self, dir: Vector3<f32>, spacing: f32) -> (f32, f32);
  /// Linear color of the ground of that `lie`, `steepness` degrees steep: the
  /// share of the light it gets that it sends back.
  fn color(&self, dir: Vector3<f32>, lie: (f32, f32), steepness: f32, spacing: f32) -> [f32; 3];
  /// Radius of the water at `dir` where there is any.
  fn water(&self, _dir: Vector3<f32>) -> f32 {
    Planet::RADIUS
  }
  /// How many times the land was only roughly known so far, as the data for it wasn't
  /// here yet, and how many times more of it came in.
  fn missing(&self) -> usize {
    0
  }
  fn arrivals(&self) -> usize {
    0
  }
}

/// What a place sees of the land around it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct View {
  /// Share of the sky hemisphere (`0..=1`) hidden behind surrounding land: `0`
  /// on a peak, plain, or even slope.
  pub hidden: f32,
  /// Mean linear RGB color of the surrounding land, weighted toward what stands
  /// highest.
  pub color: [f32; 3],
}

/// Looks around on the land, from points of a grid fixed to the globe.
///
/// Each point looks in [`Self::WAYS`] directions for the highest land against
/// the sky, farther and farther out. For that it needs heights all around, which
/// cost a lot. So every height is taken at the points of a grid and kept: near
/// ones on a fine grid, and farther ones on coarser and coarser grids, which
/// neighbouring places share. Being fixed to the globe, the points give patches
/// that meet, of any level, about the same view.
///
/// The grids are the surface of a cube blown up into a sphere, like
/// [`OpenSea`](super::OpenSea)'s, each with half the cells of the one before.
#[derive(Default)]
pub(super) struct Surroundings {
  /// Cached terrain lies, colors, and horizon views across grid levels.
  kept: RefCell<Kept>,
}

/// Cached terrain samples and views keyed by [`GridPoint::key`].
#[derive(Default)]
struct Kept {
  /// Cached `(radius, ridge)` pairs clamped at sea level.
  lies: Grid<(f32, f32)>,
  /// Cached linear RGB ground colors.
  colors: Grid<[f32; 3]>,
  /// Cached horizon occlusion and surrounding color views.
  views: Grid<View>,
  /// [`Land::missing`] and [`Land::arrivals`] when it was last empty.
  known: (usize, usize),
}

/// Values by [`GridPoint::key`].
type Grid<T> = HashMap<u64, T, BuildHasherDefault<KeyHasher>>;

/// The default hasher takes longer than what's looked up here is worth.
#[derive(Default)]
struct KeyHasher(u64);

impl Hasher for KeyHasher {
  fn finish(&self) -> u64 {
    self.0
  }
  fn write(&mut self, _bytes: &[u8]) {
    unreachable!("keys are u64");
  }
  fn write_u64(&mut self, key: u64) {
    let mixed = key.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    self.0 = mixed ^ (mixed >> 32);
  }
}

/// A point of the grid with `2^level` cells along each edge of the cube.
#[derive(Clone, Copy)]
struct GridPoint {
  /// Grid resolution exponent (`2^level` cells per cube face edge).
  level: u32,
  /// Cube-surface grid coordinates in `0..=2^level`.
  at: [u32; 3],
}

impl GridPoint {
  /// Packs `(level, x, y, z)` into a 64-bit lookup key (16 bits per coordinate).
  fn key(self) -> u64 {
    self.at.iter().fold(self.level as u64, |key, &i| key << 16 | i as u64)
  }

  /// The tangent evens out the sizes of the cells.
  fn direction(self) -> Vector3<f32> {
    let cells = (1u32 << self.level) as f32;
    Vector3::from(self.at.map(|i| ((2. * i as f32 / cells - 1.) * FRAC_PI_4).tan())).normalize()
  }

  /// The corners of the cell of grid `level` around `dir`, and the share of each
  /// in the mean there.
  fn around(dir: Vector3<f32>, level: u32) -> [(GridPoint, f32); 4] {
    let cells = 1u32 << level;
    let side = dir.iamax();
    let (u, v) = ((side + 1) % 3, (side + 2) % 3);
    let place = |axis: usize| {
      let on_cube = dir[axis] / dir[side].abs();
      let x = ((on_cube.atan() / FRAC_PI_4 + 1.) / 2. * cells as f32).clamp(0., cells as f32);
      let cell = (x as u32).min(cells - 1);
      (cell, x - cell as f32)
    };
    let ((cu, fu), (cv, fv)) = (place(u), place(v));
    [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(du, dv)| {
      let mut at = [0; 3];
      at[side] = if dir[side] > 0. { cells } else { 0 };
      at[u] = cu + du;
      at[v] = cv + dv;
      let share = |d: u32, f: f32| if d == 1 { f } else { 1. - f };
      (GridPoint { level, at }, share(du, fu) * share(dv, fv))
    })
  }
}

impl Surroundings {
  /// Directions each point looks in.
  const WAYS: usize = 8;
  /// Coarsest and finest grid levels: `(4, 13)` (cells about 6.3 km down to 12 m).
  const LEVELS: (u32, u32) = (4, 13);
  /// Target grid cell width as a multiple of mesh vertex spacing.
  const CELL: f32 = 3.;
  /// How far out to look on each grid level (in cells).
  const REACH: f32 = 2.;
  /// Share of the land's color that comes from all around, the rest being what
  /// hides the sky.
  const PLAIN: f32 = 0.05;
  /// Maximum cached `lies` entries before clearing the entire cache.
  const MOST: usize = 300_000;

  /// Size (rad) of the cells of grid `level`.
  fn cell(level: u32) -> f32 {
    FRAC_PI_2 / (1u32 << level) as f32
  }

  /// What `dir` sees of `land`, for a mesh with `spacing` (rad) between its
  /// vertices.
  pub fn at(&self, land: &impl Land, dir: Vector3<f32>, spacing: f32) -> View {
    self.forget_rough(land);
    let finest = (FRAC_PI_2 / (Self::CELL * spacing).max(1e-6)).log2().floor() as i64;
    let level = finest.clamp(Self::LEVELS.0 as i64 + 1, Self::LEVELS.1 as i64) as u32;
    let mut seen = View::default();
    for (point, share) in GridPoint::around(dir, level) {
      if share <= 0. {
        continue;
      }
      let view = self.view(land, point);
      seen.hidden += share * view.hidden;
      seen.color = [0, 1, 2].map(|i| seen.color[i] + share * view.color[i]);
    }
    seen
  }

  /// Forgets everything if some of it is from land only roughly known, now that more is.
  fn forget_rough(&self, land: &impl Land) {
    let now = (land.missing(), land.arrivals());
    let known = self.kept.borrow().known;
    if now.1 != known.1 {
      let mut kept = self.kept.borrow_mut();
      if now.0 != known.0 {
        *kept = Kept::default();
      }
      kept.known = now;
    }
  }

  /// Computes and caches the horizon occlusion and surrounding color at `point`
  /// by stepping outward across progressively coarser grids in [`Self::WAYS`]
  /// directions. Clears the cache once `lies` exceeds [`Self::MOST`].
  fn view(&self, land: &impl Land, point: GridPoint) -> View {
    if let Some(view) = self.kept.borrow().views.get(&point.key()) {
      return *view;
    }
    let dir = point.direction();
    let here = dir * self.lie(land, point).0;
    let normal = self.normal(land, dir, point.level);
    let (t1, t2) = tangent_frame(dir);
    let (mut hidden, mut color, mut weight) = (0., [0.; 3], 0.);
    for way in 0..Self::WAYS {
      let (sin, cos) = (way as f32 * TAU / Self::WAYS as f32).sin_cos();
      let out = t1 * cos + t2 * sin;
      // Sine of the highest land's angle over the slope here, and where it is.
      let (mut highest, mut level, mut toward) = (0f32, point.level, dir);
      for farther in (Self::LEVELS.0..=point.level).rev() {
        let there = (dir + out * (Self::REACH * Self::cell(farther))).normalize();
        let away = there * self.radius(land, there, farther) - here;
        let height = away.normalize().dot(&normal);
        if height > highest || farther == point.level {
          (highest, level, toward) = (height.max(highest), farther, there);
        }
      }
      // Light from straight up counts most and from the side least, so land up to
      // an angle hides the square of its sine.
      let hides = highest * highest;
      hidden += hides / Self::WAYS as f32;
      let seen = hides + Self::PLAIN;
      let nearest = GridPoint::around(toward, level).into_iter().max_by(|a, b| a.1.total_cmp(&b.1));
      let ground = nearest.map_or([0.; 3], |(point, _)| self.color(land, point));
      color = [0, 1, 2].map(|i| color[i] + seen * ground[i]);
      weight += seen;
    }
    let view = View { hidden, color: color.map(|c| c / weight) };
    let mut kept = self.kept.borrow_mut();
    if kept.lies.len() > Self::MOST {
      *kept = Kept { known: kept.known, ..Kept::default() };
    }
    kept.views.insert(point.key(), view);
    view
  }

  /// Radius at `dir`, between the points of grid `level`.
  fn radius(&self, land: &impl Land, dir: Vector3<f32>, level: u32) -> f32 {
    GridPoint::around(dir, level).into_iter().map(|(point, share)| share * self.lie(land, point).0).sum()
  }

  /// Which way the ground at `dir` faces, on grid `level`.
  fn normal(&self, land: &impl Land, dir: Vector3<f32>, level: u32) -> Vector3<f32> {
    let (t1, t2) = tangent_frame(dir);
    let step = Self::cell(level);
    let across = |t: Vector3<f32>| {
      let [ahead, behind] = [step, -step].map(|by| {
        let there = (dir + t * by).normalize();
        there * self.radius(land, there, level)
      });
      ahead - behind
    };
    across(t1).cross(&across(t2)).normalize()
  }

  /// Cached [`Land::lie`] at `point`, clamping radii below the water to
  /// [`Land::water`].
  fn lie(&self, land: &impl Land, point: GridPoint) -> (f32, f32) {
    let key = point.key();
    if let Some(lie) = self.kept.borrow().lies.get(&key) {
      return *lie;
    }
    let dir = point.direction();
    let (radius, ridge) = land.lie(dir, Self::cell(point.level));
    // The sea lies flat over its bed.
    let lie = (radius.max(land.water(dir)), ridge);
    self.kept.borrow_mut().lies.insert(key, lie);
    lie
  }

  /// Cached [`Land::color`] at `point`, shaded with its grid-level slope.
  fn color(&self, land: &impl Land, point: GridPoint) -> [f32; 3] {
    let key = point.key();
    if let Some(color) = self.kept.borrow().colors.get(&key) {
      return *color;
    }
    let dir = point.direction();
    let steepness = self.normal(land, dir, point.level).dot(&dir).clamp(-1., 1.).acos().to_degrees();
    let color = land.color(dir, self.lie(land, point), steepness, Self::cell(point.level));
    self.kept.borrow_mut().colors.insert(key, color);
    color
  }
}

#[cfg(test)]
mod tests {
  use super::super::{PlanetParams, TerrainSampler};
  use super::*;

  /// Land whose height (m) is a function of the place, red above 50 m and green
  /// below.
  struct Made<F>(F);

  impl<F: Fn(Vector3<f32>) -> f32> Land for Made<F> {
    fn lie(&self, dir: Vector3<f32>, _spacing: f32) -> (f32, f32) {
      (Planet::RADIUS + (self.0)(dir), 0.)
    }
    fn color(&self, _dir: Vector3<f32>, lie: (f32, f32), _steepness: f32, _spacing: f32) -> [f32; 3] {
      if lie.0 > Planet::RADIUS + 50. { [1., 0., 0.] } else { [0., 1., 0.] }
    }
  }

  /// Metres from the line that a valley or a ridge runs along.
  fn off_line(dir: Vector3<f32>) -> f32 {
    (dir.x * Planet::RADIUS).abs()
  }

  const FINE: f32 = 1e-4;

  #[test]
  fn plains_peaks_and_slopes_see_the_whole_sky_and_valleys_do_not() {
    let on_line = Vector3::new(0., 0.8, 0.6);
    let plain = Surroundings::default().at(&Made(|_| 20.), on_line, FINE);
    assert!(plain.hidden < 1e-3, "{plain:?}");
    let ridge = Surroundings::default().at(&Made(|d| (200. - 0.6 * off_line(d)).max(0.)), on_line, FINE);
    assert!(ridge.hidden < 1e-3, "{ridge:?}");
    // Halfway up a long even slope.
    let slope = Made(|d: Vector3<f32>| 3_000. + 0.5 * (d.x * Planet::RADIUS).clamp(-2_000., 2_000.));
    let slope = Surroundings::default().at(&slope, on_line, FINE);
    assert!(slope.hidden < 0.02, "{slope:?}");
    // Walls at 45° on both sides leave half of the sky straight across, and more
    // along the valley.
    let valley = Made(|d| off_line(d).min(300.));
    let deep = Surroundings::default().at(&valley, on_line, FINE);
    assert!((0.2..0.45).contains(&deep.hidden), "{deep:?}");
    let shallow = Surroundings::default().at(&Made(|d| 0.3 * off_line(d).min(300.)), on_line, FINE);
    assert!(shallow.hidden > 0.02 && shallow.hidden < 0.3 * deep.hidden, "{shallow:?}");
  }

  #[test]
  fn the_color_is_that_of_the_land_in_view() {
    // A red wall on one side of a green plain, seen from its foot and from
    // 19 km away, where it's below the horizon.
    let wall = Made(|d: Vector3<f32>| if d.x * Planet::RADIUS > 300. { 1_500. } else { 5. });
    let around = Surroundings::default();
    let foot = around.at(&wall, Vector3::new(0., 0.8, 0.6), FINE);
    assert!(foot.hidden > 0.15 && foot.color[0] > 0.6, "{foot:?}");
    let far = around.at(&wall, Vector3::new(-0.3, 0.8, 0.5).normalize(), FINE);
    assert!(far.hidden < 1e-3 && far.color[1] > 0.99, "{far:?}");
  }

  /// On the default planet: no seams between cells, across the cube's edges or
  /// between levels of detail, and something to see.
  #[test]
  fn the_default_land_is_shaded_without_seams() {
    let land = TerrainSampler::from_params(&PlanetParams::default().terrain);
    let around = Surroundings::default();
    let mut deepest = 0f32;
    for start in [Vector3::new(1., 1., 0.2), Vector3::new(0.3, 0.9, -0.4), Vector3::new(-1., 0.3, 1.)] {
      let (start, across) = (start.normalize(), Vector3::new(0.3, -0.8, 0.5));
      let mut last: Option<View> = None;
      for i in 0..20_000 {
        let dir = (start + across * (i as f32 * 4e-5)).normalize();
        let view = around.at(&land, dir, FINE);
        assert!((0. ..=1.).contains(&view.hidden) && view.color.iter().all(|c| (0. ..=1.).contains(c)), "{view:?}");
        deepest = deepest.max(view.hidden);
        if let Some(last) = last {
          assert!((view.hidden - last.hidden).abs() < 0.03, "{last:?} to {view:?}");
        }
        last = Some(view);
      }
    }
    println!("most of the sky hidden: {deepest}");
    // The default mountains, a quarter of the relief, hide a tenth of the sky.
    assert!(deepest > 0.08, "{deepest}");
    // Coarser patches see about the same.
    let mean = |spacing: f32| {
      let all = (0..4_000).map(|i| {
        let (y, turn) = (1. - 2. * (i as f32 + 0.5) / 4_000., i as f32 * 2.399_963);
        let r = (1. - y * y).sqrt();
        around.at(&land, Vector3::new(r * turn.cos(), y, r * turn.sin()), spacing).hidden
      });
      all.sum::<f32>() / 4_000.
    };
    let [fine, coarse] = [1e-3, 4e-3].map(mean);
    println!("hidden on average: {fine} near, {coarse} from afar");
    // Or both too little to see: ridges a few hundred metres apart hide a
    // fraction of a percent of the sky on average, and patches as coarse as
    // they are wide can't see them at all.
    assert!((0.4..1.3).contains(&(coarse / fine)) || (coarse - fine).abs() < 0.005, "{fine} {coarse}");
  }
}
