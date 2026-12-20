//! The sky's settings, shared by every world: how much air there is and where
//! the sun stands. See [`SkyParams`].

use nalgebra::{Point3, Similarity3, Translation3, Unit, UnitQuaternion, Vector3};
use serde::{Deserialize, Serialize};

use super::Planet;
use crate::renderer::Atmosphere;

/// Air and sun settings for the **Atmosphere** card.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SkyParams {
  /// Height of the top of the air (m).
  pub height: f32,
  /// Amount of air overhead, relative to Earth's.
  pub density: f32,
  /// Amount of haze, relative to a clear day on Earth.
  pub haze: f32,
  /// How red the sun sets, relative to Earth's sunsets.
  pub sunset: f32,
  /// How far the sun has moved around the planet from [`SkyParams::NOON`], in
  /// hours of a 24 hour day.
  pub sun_hours: f32,
  /// Real minutes a whole day takes; 0 = the sun stands still.
  pub day_minutes: f32,
}

impl Default for SkyParams {
  fn default() -> Self {
    Self { height: 1_200., density: 1., haze: 1.5, sunset: 1.5, sun_hours: 0., day_minutes: 0. }
  }
}

impl SkyParams {
  /// Range of each setting.
  pub const HEIGHT: (f32, f32) = (300., 3_000.);
  pub const DENSITY: (f32, f32) = (0., 5.);
  pub const HAZE: (f32, f32) = (0., 20.);
  pub const SUNSET: (f32, f32) = (0., 3.);
  pub const DAY_MINUTES: (f32, f32) = (0., 60.);

  /// Where the sun stands at `sun_hours` 0.
  pub const NOON: [f32; 3] = [0.4, 1., 0.6];

  /// The settings with each one inside its range (a stored one may not be).
  pub fn clamped(self) -> Self {
    let default = Self::default();
    let clamp = |v: f32, (min, max): (f32, f32), default: f32| if v.is_finite() { v.clamp(min, max) } else { default };
    Self {
      height: clamp(self.height, Self::HEIGHT, default.height),
      density: clamp(self.density, Self::DENSITY, default.density),
      haze: clamp(self.haze, Self::HAZE, default.haze),
      sunset: clamp(self.sunset, Self::SUNSET, default.sunset),
      sun_hours: if self.sun_hours.is_finite() { self.sun_hours.rem_euclid(24.) } else { 0. },
      day_minutes: clamp(self.day_minutes, Self::DAY_MINUTES, default.day_minutes),
    }
  }

  /// The air around the planet.
  pub fn atmosphere(&self) -> Atmosphere {
    Atmosphere {
      center: Point3::from(Planet::CENTER),
      radius: Planet::RADIUS,
      height: self.height,
      density: self.density,
      haze: self.haze,
      // From this planet's own pale sunsets, through Earth's at 1, and beyond.
      sunset: 1. + (Atmosphere::earthlike_sunset(Planet::RADIUS, self.height) - 1.) * self.sunset,
    }
  }

  /// The axis the sun circles: at right angles to it, so every place it passes
  /// over has the sun overhead at noon, and close to the view's up in the World
  /// Builder, so day and night sweep across the globe sideways.
  fn axis() -> Unit<Vector3<f32>> {
    let noon = Vector3::from(Self::NOON).normalize();
    Unit::new_normalize(Vector3::y() - noon * noon.y)
  }

  fn turn(&self) -> UnitQuaternion<f32> {
    UnitQuaternion::from_axis_angle(&Self::axis(), self.sun_hours * std::f32::consts::TAU / 24.)
  }

  /// Transform for the sun's scene node, whose light comes from
  /// [`Self::NOON`] unturned.
  pub fn sun_transform(&self) -> Similarity3<f32> {
    Similarity3::from_parts(Translation3::identity(), self.turn(), 1.)
  }

  /// Local solar time (hours, 12 = the sun at its highest) at `place`, a point
  /// anywhere over the planet.
  pub fn local_time(&self, place: Vector3<f32>) -> f32 {
    let axis = Self::axis().into_inner();
    let noon = Vector3::from(Self::NOON).normalize();
    let east = noon.cross(&axis);
    let place = place - Vector3::from(Planet::CENTER);
    let angle = place.dot(&east).atan2(place.dot(&noon));
    (12. + self.sun_hours + angle * 24. / std::f32::consts::TAU).rem_euclid(24.)
  }

  /// Moves the sun so that it's `time` (hours) at `place`.
  pub fn set_local_time(&mut self, place: Vector3<f32>, time: f32) {
    self.sun_hours = (self.sun_hours + time - self.local_time(place)).rem_euclid(24.);
  }

  /// Moves the sun on by `dt` seconds of play.
  pub fn advance(&mut self, dt: f32) {
    if self.day_minutes > 0. {
      self.sun_hours = (self.sun_hours + dt * 24. / (self.day_minutes * 60.)).rem_euclid(24.);
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn sun(sky: &SkyParams) -> Vector3<f32> {
    sky.sun_transform().isometry.rotation * Vector3::from(SkyParams::NOON).normalize()
  }

  #[test]
  fn local_time_follows_the_suns_height() {
    let mut sky = SkyParams::default();
    for place in [[0.3, 0.2, 1.], [-1., 0.4, 0.1], [0.4, 1., 0.6]] {
      let up = Vector3::from(place).normalize();
      let place = Vector3::from(Planet::CENTER) + up * 10_100.;
      let mut height = |time: f32| {
        sky.set_local_time(place, time);
        let back = sky.local_time(place);
        assert!((back - time).abs() < 0.01 || (back - time).abs() > 23.99, "{time} became {back}");
        sun(&sky).dot(&up)
      };
      let (noon, evening, sunset, night) = (height(12.), height(16.), height(18.), height(0.));
      assert!(noon > evening && evening > sunset && sunset > night, "{noon} {evening} {sunset} {night}");
      assert!(sunset.abs() < 1e-3, "the sun sets at 18:00: {sunset}");
      assert!((noon + night).abs() < 1e-3);
    }
  }

  #[test]
  fn a_day_takes_its_minutes() {
    let mut sky = SkyParams { day_minutes: 10., ..SkyParams::default() };
    sky.advance(300.);
    assert!((sky.sun_hours - 12.).abs() < 1e-3);
    let still = SkyParams::default();
    let mut moved = still;
    moved.advance(300.);
    assert_eq!(still, moved);
  }

  #[test]
  fn stored_settings_are_kept_in_range() {
    let sky = SkyParams { height: 0., density: f32::NAN, haze: -3., sunset: 9., sun_hours: 25., day_minutes: 1e9 }.clamped();
    let default = SkyParams::default();
    assert_eq!(
      sky,
      SkyParams { height: 300., density: default.density, haze: 0., sunset: 3., sun_hours: 1., day_minutes: 60. }
    );
  }
}
