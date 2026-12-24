//! The ground right under someone, whose color shines back up at them.
//!
//! From the air, the [color map](super::color_map) tells what color the ground
//! is. On foot its texels are far too large, so the land is asked directly. An
//! object's own shadow says nothing about the light on the ground around it
//! either, so whether a mountain shades the place is looked up too.

use nalgebra::{Point3, Vector3};

use super::surroundings::Land;
use super::{Planet, SurfaceSampler};
use crate::renderer::NearbyGround;

/// Follows someone around, looking again only when something changed.
#[derive(Default)]
pub struct Underfoot {
  /// Last world-space query position and unit sun direction at which
  /// [`Planet::ground_under`] ran.
  looked: Option<(Vector3<f64>, Vector3<f32>)>,
  /// Most recently sampled ground state, eased toward by [`Self::shown`].
  target: Option<NearbyGround>,
  /// Smoothed ground state returned to the renderer.
  shown: Option<NearbyGround>,
}

impl Underfoot {
  /// Distance (m) the query point must move before re-sampling the ground.
  const MOVED: f32 = 0.5;
  /// Change in the unit sun direction (approx. rad) before re-sampling.
  const TURNED: f32 = 0.005;
  /// Maximum height above the surface (m) at which nearby-ground sampling runs.
  const REACH: f32 = 60.;
  /// Exponential smoothing time constant (s) for color and sunlight transitions.
  const EASE: f32 = 0.15;

  /// Returns the smoothed ground under world-space point `at` with unit sun
  /// direction `sun` after `dt` s, or `None` when higher than [`Self::REACH`]
  /// above the surface.
  pub fn update(&mut self, planet: &Planet, at: Vector3<f64>, sun: Vector3<f32>, dt: f32) -> Option<NearbyGround> {
    let stale = self.looked.is_none_or(|(place, toward)| {
      (place - at).norm() > Self::MOVED as f64 || (toward - sun).norm() > Self::TURNED
    });
    if stale {
      self.looked = Some((at, sun));
      self.target = planet.ground_under(at, Self::REACH, sun);
    }
    let Some(target) = self.target else {
      self.shown = None;
      return None;
    };
    let mut shown = self.shown.unwrap_or(target);
    let share = 1. - (-dt / Self::EASE).exp();
    shown.sunlit += (target.sunlit - shown.sunlit) * share;
    for (c, t) in shown.color.iter_mut().zip(target.color) {
      *c += (t - *c) * share;
    }
    shown.point = target.point;
    self.shown = Some(shown);
    self.shown
  }
}

impl Planet {
  /// The ground (or water) under the world-space point `at`, if it's within
  /// `reach` metres.
  fn ground_under(&self, at: Vector3<f64>, reach: f32, sun: Vector3<f32>) -> Option<NearbyGround> {
    /// Distance (m) over which the slope is taken.
    const STEP: f32 = 2.;
    let center = Self::center();
    let up = (at - center).try_normalize(1e-6)?;
    let land = &self.terrain.sampler;
    let spacing = STEP / Self::RADIUS;
    let dir = self.unturned(up);
    let lie = land.shape_for(dir, spacing);
    let water = land.water(dir);
    let height = land.elevation_for(dir, spacing).0.max(water - Self::RADIUS) as f64;
    let radius = lie.0.max(water);
    if (at - center).norm() - (Self::RADIUS as f64 + height) > reach as f64 {
      return None;
    }
    let color = if lie.0 < water {
      self.water.sampler.water(dir, 1.).color
    } else {
      let side = dir.cross(&if dir.y.abs() < 0.9 { Vector3::y() } else { Vector3::x() }).normalize();
      let slope = |axis: Vector3<f32>| (land.radius((dir + axis * spacing).normalize()) - lie.0) / STEP;
      let steepness = slope(side).hypot(slope(dir.cross(&side))).atan().to_degrees();
      land.color(dir, lie, steepness, spacing)
    };
    let sunlit = self.sunlight_share(dir * (radius + 1.), self.unturned(sun.cast()));
    Some(NearbyGround { point: Point3::from(center + up * (Self::RADIUS as f64 + height)), color, sunlit })
  }

  /// Share of the sun (`0..=1`) that the terrain leaves unoccluded from `from`
  /// (planet frame, relative to the planet's centre) along unit direction `sun`.
  fn sunlight_share(&self, from: Vector3<f32>, sun: Vector3<f32>) -> f32 {
    /// Distance (m) of the first horizon-shadow sample along `sun`.
    const FIRST: f32 = 6.;
    /// Geometric spacing ratio between successive shadow samples (~1.7 km max).
    const GROWTH: f32 = 1.6;
    /// Number of shadow samples along `sun`.
    const STEPS: i32 = 13;
    /// Half-width of the soft shadow edge (rad).
    const SOFT: f32 = 0.02;
    let highest = Self::RADIUS + self.max_relief();
    let mut share = 1.0_f32;
    for i in 0..STEPS {
      let distance = FIRST * GROWTH.powi(i);
      let at = from + sun * distance;
      let height = at.norm();
      if height > highest {
        break;
      }
      let land = self.terrain.sampler.radius(at / height);
      share = share.min(((height - land) / distance / SOFT * 0.5 + 0.5).clamp(0., 1.));
    }
    share
  }
}

#[cfg(test)]
mod tests {
  use super::super::{generate_albedo_map, PlanetParams};
  use super::*;

  #[test]
  fn the_ground_underfoot_is_found_lit_and_shaded() {
    let params = PlanetParams::default();
    let planet = Planet::from_params_with_textures(&params, generate_albedo_map(8, &params.terrain.albedo_noise, 0.3));
    let center = Planet::center();
    let (mut shaded, mut lit) = (0, 0);
    for i in 0..300 {
      let y = 1. - (i as f32 + 0.5) / 150.;
      let ring = (1. - y * y).sqrt();
      let up = Vector3::new(ring * (i as f32 * 2.4).cos(), y, ring * (i as f32 * 2.4).sin());
      let at = center + up.cast() * (planet.surface_radius(up.cast()).max(Planet::RADIUS as f64) + 1.);
      let side = up.cross(&Vector3::x()).normalize();
      let noon = planet.ground_under(at, 60., up).unwrap();
      assert_eq!(noon.sunlit, 1., "nothing hides the sun overhead");
      assert!(noon.color.iter().all(|c| (0. ..=1.).contains(c)));
      assert!((noon.point.coords - at).norm() < 2.);
      // The sun 6° up.
      let evening = planet.ground_under(at, 60., (side + up * 0.1).normalize()).unwrap();
      if evening.sunlit < 0.1 { shaded += 1 } else if evening.sunlit > 0.9 { lit += 1 }
      assert!(planet.ground_under(at + up.cast() * 100., 60., up).is_none());
    }
    assert!(shaded > 5 && lit > 100, "{shaded} shaded, {lit} lit");
  }
}
