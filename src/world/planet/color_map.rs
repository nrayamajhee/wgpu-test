//! Small maps of the whole planet, painted by the workers whenever the land,
//! water or climate change ([`ColorMap`]):
//!
//! - **Colors**, from which the light that the ground reflects up is taken: onto
//!   the shuttle in flight, the water, and into what shiny surfaces reflect.
//!   The six faces of a cube, [`SIZE`] texels wide (about 390 m each), painted
//!   in strips once no patch waits for them.
//! - **Usual clouds**, from the [climate](crate::world::climate): how cloudy each
//!   place is as a rule, how tall its clouds grow, and their water content. The
//!   weather varies around that. [`CLOUD_SIZE`] texels a side (about 1.6 km
//!   each), painted in one go before anything else, as it's quick and the sky
//!   waits for it.

use std::collections::HashSet;
use std::rc::Rc;

use nalgebra::Vector3;

use super::surroundings::Land;
use crate::world::climate::Climate;
use super::{LeafWorkers, Planet, SurfaceSampler, WaterSampler};
use crate::renderer::{GROUND_MAP_SIZE as SIZE, USUAL_CLOUDS_SIZE as CLOUD_SIZE};

/// Rows painted per color-map strip job: a few hundredths of a second's work.
const ROWS: u32 = 16;
/// Number of strips covering all six faces of the ground color cube map.
pub(super) const STRIPS: u32 = 6 * SIZE / ROWS;
/// Strip-id sentinel for the usual-clouds cube map job (queued ahead of color strips).
pub(super) const CLOUDS: u32 = STRIPS;
/// Angular spacing (rad) between adjacent texels on a color-map face.
const SPACING: f32 = std::f32::consts::FRAC_PI_2 / SIZE as f32;

/// Direction of the point (`x`, `y`) of a face of a cube texture `SIZE` texels
/// wide. Points past the edges of the face are fine.
fn direction(face: u32, x: f32, y: f32) -> Vector3<f32> {
  direction_in(SIZE, face, x, y)
}

/// [`direction`] in a cube `size` texels wide.
fn direction_in(size: u32, face: u32, x: f32, y: f32) -> Vector3<f32> {
  let (a, b) = ((x + 0.5) / size as f32 * 2. - 1., (y + 0.5) / size as f32 * 2. - 1.);
  match face {
    0 => Vector3::new(1., -b, -a),
    1 => Vector3::new(-1., -b, a),
    2 => Vector3::new(a, 1., b),
    3 => Vector3::new(a, -1., -b),
    4 => Vector3::new(a, -b, 1.),
    _ => Vector3::new(-a, -b, -1.),
  }
  .normalize()
}

/// Linear light as an 8-bit sRGB value.
fn to_srgb(x: f32) -> u8 {
  let x = x.clamp(0., 1.);
  let encoded = if x <= 0.003_130_8 { x * 12.92 } else { 1.055 * x.powf(1. / 2.4) - 0.055 };
  (encoded * 255.).round() as u8
}

/// Paints strip `strip` of the ground color cube map (`SIZE × ROWS` RGBA sRGB
/// pixels, faces in +X −X +Y −Y +Z −Z order).
pub(super) fn paint(water: &WaterSampler, strip: u32) -> Vec<u8> {
  let (face, top) = (strip * ROWS / SIZE, strip * ROWS % SIZE);
  let land = &water.land;
  // One more texel all around, for the slopes.
  let width = SIZE as usize + 2;
  let points: Vec<_> = (0..(ROWS as usize + 2) * width)
    .map(|i| {
      let dir = direction(face, (i % width) as f32 - 1., top as f32 + (i / width) as f32 - 1.);
      (dir, land.shape_for(dir, SPACING))
    })
    .collect();
  let mut pixels = Vec::with_capacity((ROWS * SIZE * 4) as usize);
  for row in 1..=ROWS as usize {
    for column in 1..=SIZE as usize {
      let i = row * width + column;
      let (dir, lie) = points[i];
      let color = if lie.0 < Planet::RADIUS {
        water.water(dir, 1.).color
      } else {
        let at = |i: usize| points[i].0 * points[i].1 .0.max(Planet::RADIUS);
        let normal = (at(i + 1) - at(i - 1)).cross(&(at(i + width) - at(i - width))).normalize();
        land.color(dir, lie, normal.dot(&dir).abs().min(1.).acos().to_degrees(), SPACING)
      };
      pixels.extend(color.map(to_srgb));
      pixels.push(255);
    }
  }
  pixels
}

/// Paints the usual-clouds cube map (all six `CLOUD_SIZE²` faces in +X −X +Y
/// −Y +Z −Z order, linear RGBA: cover, towers, water over
/// [`Climate::MOST_WATER`], 255).
pub(super) fn paint_clouds(water: &WaterSampler) -> Vec<u8> {
  let climate = &water.land.climate;
  let byte = |x: f32| (x.clamp(0., 1.) * 255.).round() as u8;
  (0..6 * CLOUD_SIZE * CLOUD_SIZE)
    .flat_map(|i| {
      let (face, y, x) = (i / (CLOUD_SIZE * CLOUD_SIZE), i / CLOUD_SIZE % CLOUD_SIZE, i % CLOUD_SIZE);
      let usual = climate.clouds(direction_in(CLOUD_SIZE, face, x as f32, y as f32));
      [byte(usual.cover), byte(usual.towers), byte(usual.water / Climate::MOST_WATER), 255]
    })
    .collect()
}

/// A finished planet-wide cube map, RGBA as produced by [`paint`] and
/// [`paint_clouds`].
pub(super) enum Painted<'a> {
  /// All six faces of the ground color map (`6 × SIZE²` RGBA sRGB bytes).
  Colors(&'a [u8]),
  /// All six faces of the usual-clouds map (`6 × CLOUD_SIZE²` linear RGBA bytes).
  Clouds(Vec<u8>),
}

/// Coordinates painting of the planet's color and usual-clouds cube maps on workers.
#[derive(Default)]
pub(super) struct ColorMap {
  /// The water layer's tag that the maps are for (its sampler knows the land too).
  tag: u32,
  /// Assembled RGBA sRGB pixels for all six faces of the ground color map.
  pixels: Vec<u8>,
  /// Color-map strip indices still awaiting worker results for [`Self::tag`].
  missing: HashSet<u32>,
}

impl ColorMap {
  /// Asks for new maps if `tag` is new. Returns those that are in since the last
  /// call: the colors once their last strip is.
  pub(super) fn update(&mut self, workers: &Rc<LeafWorkers>, tag: u32) -> Vec<Painted<'_>> {
    if tag != self.tag {
      self.tag = tag;
      self.pixels.resize((6 * SIZE * SIZE * 4) as usize, 0);
      self.missing = (0..STRIPS).collect();
      workers.send_colors(tag, CLOUDS);
      for strip in 0..STRIPS {
        workers.send_colors(tag, strip);
      }
    }
    let mut painted = Vec::new();
    let mut colors = false;
    for (tag, strip, pixels) in workers.take_colors() {
      if tag != self.tag {
        continue;
      }
      if strip == CLOUDS {
        painted.push(Painted::Clouds(pixels));
      } else if self.missing.remove(&strip) {
        let start = strip as usize * pixels.len();
        self.pixels[start..start + pixels.len()].copy_from_slice(&pixels);
        colors = self.missing.is_empty();
      }
    }
    if colors {
      painted.push(Painted::Colors(&self.pixels));
    }
    painted
  }
}

#[cfg(test)]
mod tests {
  use super::super::PlanetParams;
  use super::*;

  #[test]
  fn faces_meet_at_their_edges() {
    let end = SIZE as f32 - 0.5;
    let start = -0.5;
    for i in [0., 100., 255.] {
      // +X's right edge is −Z's left, and +Y's bottom is +Z's top.
      assert!((direction(0, end, i) - direction(5, start, i)).norm() < 1e-5);
      assert!((direction(2, i, end) - direction(4, i, start)).norm() < 1e-5);
    }
  }

  #[test]
  fn the_map_shows_land_water_and_ice() {
    let water = Planet::water_sampler(&PlanetParams::default());
    let texel = |strip: u32, x: u32| {
      let (face, row) = (strip * ROWS / SIZE, strip * ROWS % SIZE);
      let pixels = paint(&water, strip);
      let p = &pixels[(x * 4) as usize..][..4];
      (direction(face, x as f32, row as f32), [p[0], p[1], p[2]])
    };
    let sea = water.color.map(to_srgb);
    let (mut wet, mut dry) = (0, 0);
    for strip in [3, 24, 55, 70] {
      for x in [5, 90, 130, 200] {
        let (dir, color) = texel(strip, x);
        if water.land.shape_for(dir, SPACING).0 >= Planet::RADIUS {
          dry += 1;
        } else if water.land.sea_ice(dir) == 0. {
          wet += 1;
          assert_eq!(color, sea);
        } else {
          assert!(color[0] > sea[0], "ice is bright");
        }
      }
    }
    assert!(wet > 0 && dry > 0, "{wet} wet, {dry} dry");
  }

  #[test]
  fn usual_clouds_are_painted_where_the_climate_says() {
    let water = Planet::water_sampler(&PlanetParams::default());
    let start = std::time::Instant::now();
    let pixels = paint_clouds(&water);
    println!("{:?}", start.elapsed());
    assert_eq!(pixels.len(), (6 * CLOUD_SIZE * CLOUD_SIZE * 4) as usize);
    for i in [0, 777, 5_000, 20_000] {
      let (face, y, x) = (i / (CLOUD_SIZE * CLOUD_SIZE), i / CLOUD_SIZE % CLOUD_SIZE, i % CLOUD_SIZE);
      let usual = water.land.climate.clouds(direction_in(CLOUD_SIZE, face, x as f32, y as f32));
      let p = &pixels[i as usize * 4..][..2];
      assert!((p[0] as f32 / 255. - usual.cover).abs() < 0.01 && (p[1] as f32 / 255. - usual.towers).abs() < 0.01);
    }
    let cover = pixels.chunks(4).map(|p| p[0] as f32 / 255.).sum::<f32>() / (pixels.len() / 4) as f32;
    assert!((0.3..0.7).contains(&cover), "{cover}");
  }

  /// Time to paint the map, and a picture of it at `OUT`.
  #[test]
  #[ignore]
  fn draw_color_map() {
    let water = Planet::water_sampler(&PlanetParams::default());
    let start = std::time::Instant::now();
    let pixels: Vec<u8> = (0..STRIPS).flat_map(|s| paint(&water, s)).collect();
    println!("{:?} for {STRIPS} strips", start.elapsed());
    let mean = pixels.chunks(4).map(|p| p[1] as f32).sum::<f32>() / (pixels.len() / 4) as f32;
    println!("average green: {mean}");
    if let Ok(out) = std::env::var("OUT") {
      let mut ppm = format!("P6 {SIZE} {} 255\n", 6 * SIZE).into_bytes();
      ppm.extend(pixels.chunks(4).flat_map(|p| [p[0], p[1], p[2]]));
      std::fs::write(out, ppm).unwrap();
    }
  }
}
