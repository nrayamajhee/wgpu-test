//! Sky, sun, moon, and cloud settings shared by every world. See [`SkyParams`],
//! [`CloudParams`], and the book's *Atmosphere* and *Clouds* chapters.

use nalgebra::{Point3, Similarity3, Translation3, Unit, UnitQuaternion, Vector3};
use serde::{Deserialize, Serialize};

use super::{Moon, Planet};
use crate::renderer::{Atmosphere, CloudLayer};

/// Sun, moon, air, and cloud settings for the **Atmosphere** tab.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SkyParams {
  /// Height of the top of the air (m); range [`Self::HEIGHT`].
  pub height: f32,
  /// Amount of air overhead, relative to Earth's; range [`Self::DENSITY`].
  pub density: f32,
  /// Amount of haze, relative to a clear day on Earth; range [`Self::HAZE`].
  pub haze: f32,
  /// How red the sun sets, relative to Earth's sunsets (`0` = unboosted
  /// small-planet scattering, `1` = Earth-like); range [`Self::SUNSET`].
  pub sunset: f32,
  /// How far the sun has moved west around the planet from [`SkyParams::NOON`], in
  /// hours of a 24 hour day (`0..24`).
  pub sun_hours: f32,
  /// Whether [`Self::sun_hours`] go west: they went east in settings without this, where
  /// the sun rose in the west.
  #[serde(default)]
  pub westward: bool,
  /// Days since new moon, of [`SkyParams::MONTH`] (`0..MONTH`).
  pub moon_days: f32,
  /// How bright moonlight and starlight are, against the usual; range [`Self::NIGHT`].
  pub moonlight: f32,
  pub starlight: f32,
  /// Real minutes a whole day takes (`0` pauses the sun and moon); range
  /// [`Self::DAY_MINUTES`].
  pub day_minutes: f32,
  /// Cloud layer settings.
  pub clouds: CloudParams,
}

impl Default for SkyParams {
  fn default() -> Self {
    Self {
      height: 16_000.,
      density: 1.,
      haze: 1.5,
      sunset: 1.5,
      sun_hours: 0.,
      westward: true,
      moon_days: 12.,
      moonlight: 1.,
      starlight: 1.,
      // A game minute each real second: a day in 24 minutes.
      day_minutes: 24.,
      clouds: CloudParams::default(),
    }
  }
}

/// Where the sun and moon are: [`SkyParams::time`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SkyTime {
  /// [`SkyParams::sun_hours`].
  pub sun_hours: f32,
  /// [`SkyParams::moon_days`].
  pub moon_days: f32,
  /// [`SkyParams::westward`].
  #[serde(default)]
  pub westward: bool,
}

impl SkyTime {
  /// The same time of day at `place` (from the planet's centre), if the sun went the
  /// other way when it was stored: it's as high then, but on the other side of the sky.
  pub fn seen_from(self, place: Vector3<f32>) -> Self {
    if self.westward {
      return self;
    }
    // It was this far round to the east, from where the place is.
    let sky = SkyParams { sun_hours: self.sun_hours, ..Default::default() };
    let west = 12. + self.sun_hours - sky.local_time(Vector3::from(Planet::CENTER) + place.normalize() * Planet::RADIUS);
    Self { sun_hours: (self.sun_hours + 2. * west).rem_euclid(24.), westward: true, ..self }
  }
}

/// Cloud settings for the **Clouds** and **Cloud Look** cards on the
/// **Atmosphere** tab. Where clouds form is up to the climate; these control
/// their amount, height, shape, and wind.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CloudParams {
  /// How cloudy, relative to what the climate makes usual (`0` disables clouds);
  /// range [`Self::COVER`].
  pub cover: f32,
  /// Height of the cloud base above sea level (m); range [`Self::HEIGHT`].
  pub height: f32,
  /// Height from the cloud base to the top of the tallest towers (m); range
  /// [`Self::THICKNESS`].
  pub thickness: f32,
  /// Optical density relative to real clouds' scaled extinction; range
  /// [`Self::DENSITY`].
  pub density: f32,
  /// Speed of the strongest winds (m/s); range [`Self::WIND`].
  pub wind: f32,
  /// How much the weather curls into eddies and polar vortices (`0` follows the
  /// climate's map of usual clouds, `1` is Earth-like, `2` stormy); range
  /// [`Self::SWIRL`].
  pub swirl: f32,
  /// Size (m) of the weather's largest features, and thus the biggest clouds: a
  /// little under half of weather systems' on Earth at the planet's 1:100 scale, so
  /// it's patchy rather than covered from one horizon to the other. Larger values
  /// follow the climate's map more closely; range [`Self::SIZE`].
  pub size: f32,
}

impl Default for CloudParams {
  fn default() -> Self {
    // The base at the height of the highest peaks, so they rise into the clouds as
    // real high mountains do, and the tops at 1 km, where 61% of the sea-level air is
    // left. Above them is room to fly. True to the 1:100 planet they'd be fog
    // 10–30 m up.
    Self { cover: 1., height: 300., thickness: 700., density: 1., wind: 8., swirl: 1., size: 6_000. }
  }
}

impl CloudParams {
  /// Valid range for [`Self::cover`] (multiplier of usual cloud cover).
  pub const COVER: (f32, f32) = (0., 2.);
  /// Valid range for [`Self::height`] (m).
  pub const HEIGHT: (f32, f32) = (200., 4_000.);
  /// Valid range for [`Self::thickness`] (m).
  pub const THICKNESS: (f32, f32) = (300., 4_000.);
  /// Valid range for [`Self::density`] (multiplier of [`Self::EXTINCTION`]).
  pub const DENSITY: (f32, f32) = (0.1, 4.);
  /// Valid range for [`Self::wind`] (m/s).
  pub const WIND: (f32, f32) = (0., 40.);
  /// Valid range for [`Self::swirl`].
  pub const SWIRL: (f32, f32) = (0., 2.);
  /// Valid range for [`Self::size`] (m).
  pub const SIZE: (f32, f32) = (3_000., 60_000.);
  /// Base extinction coefficient (m⁻¹) at `density = 1` (~200 m optical depth):
  /// a tenth of real clouds', matching clouds ten times thicker than 1:100 scale.
  const EXTINCTION: f32 = 0.005;

  /// Scales spatial dimensions for a planet `grow` times as wide (wind speed
  /// and dimensionless ratios are unchanged).
  fn grown(self, grow: f32) -> Self {
    Self { height: self.height * grow, thickness: self.thickness * grow, size: self.size * grow, ..self }
  }

  /// Clamps every field to its valid range, replacing non-finite values with defaults.
  fn clamped(self) -> Self {
    let default = Self::default();
    let clamp = |v: f32, (min, max): (f32, f32), default: f32| if v.is_finite() { v.clamp(min, max) } else { default };
    Self {
      cover: clamp(self.cover, Self::COVER, default.cover),
      height: clamp(self.height, Self::HEIGHT, default.height),
      thickness: clamp(self.thickness, Self::THICKNESS, default.thickness),
      density: clamp(self.density, Self::DENSITY, default.density),
      wind: clamp(self.wind, Self::WIND, default.wind),
      swirl: clamp(self.swirl, Self::SWIRL, default.swirl),
      size: clamp(self.size, Self::SIZE, default.size),
    }
  }
}

impl SkyParams {
  /// Valid range for [`Self::height`] (m).
  pub const HEIGHT: (f32, f32) = (3_000., 30_000.);
  /// Valid range for [`Self::density`] (relative to Earth).
  pub const DENSITY: (f32, f32) = (0., 5.);
  /// Valid range for [`Self::haze`] (relative to a clear day on Earth).
  pub const HAZE: (f32, f32) = (0., 20.);
  /// Valid range for [`Self::sunset`] (relative to Earth's sunsets).
  pub const SUNSET: (f32, f32) = (0., 3.);
  /// Range for [`Self::moonlight`] and [`Self::starlight`].
  pub const NIGHT: (f32, f32) = (0., 10.);
  /// Valid range for [`Self::day_minutes`] (real minutes per day; `0` = paused).
  pub const DAY_MINUTES: (f32, f32) = (0., 60.);

  /// Synodic month: days from one new moon to the next.
  pub const MONTH: f32 = 29.53;
  /// Maximum lunar inclination above the sun's path (rad), matching Earth's 5.14°.
  const MOON_TILT: f32 = 5.14 * std::f32::consts::PI / 180.;

  /// Unnormalized direction toward the sun at [`Self::sun_hours`] `0`.
  pub const NOON: [f32; 3] = [0.4, 1., 0.6];

  /// Scales atmosphere and cloud heights/sizes for a planet `grow` times as wide.
  pub fn grown(self, grow: f32) -> Self {
    Self { height: self.height * grow, clouds: self.clouds.grown(grow), ..self }
  }

  /// The same, with the clouds' default size if it's what that was before (14 km):
  /// any change on the tab remembers all of its settings, so it's hardly ever chosen.
  pub fn with_smaller_clouds(mut self) -> Self {
    if self.clouds.size == 14_000. {
      self.clouds.size = CloudParams::default().size;
    }
    self
  }

  /// The same, with the default height of the air if it's what that was before (8 km).
  pub fn with_taller_air(mut self) -> Self {
    if self.height == 8_000. {
      self.height = Self::default().height;
    }
    self
  }

  /// Clamps every setting to its valid range (wrapping `sun_hours` to `0..24` and
  /// `moon_days` to `0..MONTH`, and replacing non-finite values with defaults).
  pub fn clamped(self) -> Self {
    let default = Self::default();
    let clamp = |v: f32, (min, max): (f32, f32), default: f32| if v.is_finite() { v.clamp(min, max) } else { default };
    Self {
      height: clamp(self.height, Self::HEIGHT, default.height),
      density: clamp(self.density, Self::DENSITY, default.density),
      haze: clamp(self.haze, Self::HAZE, default.haze),
      sunset: clamp(self.sunset, Self::SUNSET, default.sunset),
      sun_hours: if self.sun_hours.is_finite() { self.sun_hours.rem_euclid(24.) } else { 0. },
      westward: self.westward,
      moon_days: if self.moon_days.is_finite() { self.moon_days.rem_euclid(Self::MONTH) } else { default.moon_days },
      moonlight: clamp(self.moonlight, Self::NIGHT, default.moonlight),
      starlight: clamp(self.starlight, Self::NIGHT, default.starlight),
      day_minutes: clamp(self.day_minutes, Self::DAY_MINUTES, default.day_minutes),
      clouds: self.clouds.clamped(),
    }
  }

  /// Cloud layer inside the atmosphere, or `None` when `cover <= 0` or the
  /// clamped base sits at or below sea level.
  ///
  /// The top is capped at 95 % of [`Self::height`] and the base stays at least
  /// 200 m below the top.
  pub fn cloud_layer(&self) -> Option<CloudLayer> {
    let c = &self.clouds;
    let top = (c.height + c.thickness).min(self.height * 0.95);
    let bottom = c.height.min(top - 200.);
    (c.cover > 0. && bottom > 0.).then_some(CloudLayer {
      axis: Self::axis(),
      cover: c.cover,
      bottom,
      top,
      extinction: CloudParams::EXTINCTION * c.density,
      wind: c.wind,
      swirl: c.swirl,
      size: c.size,
    })
  }

  /// Atmosphere parameters in the unrotated planet frame (`turn` is identity,
  /// `clouds` is `None`; callers apply planet rotation and cloud bounds).
  pub fn atmosphere(&self) -> Atmosphere {
    Atmosphere {
      center: Point3::from(Planet::CENTER),
      radius: Planet::RADIUS,
      height: self.height,
      density: self.density,
      haze: self.haze,
      // From this planet's own pale sunsets, through Earth's at 1, and beyond.
      sunset: 1. + (Atmosphere::earthlike_sunset(Planet::RADIUS, self.height) - 1.) * self.sunset,
      moon: (self.moon_transform() * Point3::origin(), Moon::RADIUS),
      turn: UnitQuaternion::identity(),
      clouds: None,
      ..Atmosphere::default()
    }
  }

  /// The planet's axis, toward its north pole: the sun circles it at right angles,
  /// so every place it passes over has the sun overhead at noon. It's up in the
  /// World Builder, so day and night sweep across the globe sideways.
  pub fn axis() -> Unit<Vector3<f32>> {
    let noon = Vector3::from(Self::NOON).normalize();
    Unit::new_normalize(Vector3::y() - noon * noon.y)
  }

  /// These settings with the sun and moon where they were when they went the other way
  /// ([`Self::westward`]).
  pub fn westward(self) -> Self {
    if self.westward { self } else { Self { sun_hours: (24. - self.sun_hours).rem_euclid(24.), westward: true, ..self } }
  }

  /// Rotation of the sun around [`Self::axis`] for [`Self::sun_hours`]: from east to
  /// west, as north is up.
  fn turn(&self) -> UnitQuaternion<f32> {
    UnitQuaternion::from_axis_angle(&Self::axis(), -self.sun_hours * std::f32::consts::TAU / 24.)
  }

  /// Transform for the sun's scene node, whose light comes from
  /// [`Self::NOON`] unturned.
  pub fn sun_transform(&self) -> Similarity3<f32> {
    Similarity3::from_parts(Translation3::identity(), self.turn(), 1.)
  }

  /// Unit direction toward the sun.
  pub fn toward_sun(&self) -> Vector3<f32> {
    self.turn() * Vector3::from(Self::NOON).normalize()
  }

  /// How far the moon is around from the sun (radians): 0 new, π full.
  fn elongation(&self) -> f32 {
    self.moon_days * std::f32::consts::TAU / Self::MONTH
  }

  /// Share of the moon's disc that's lit, seen from the planet.
  pub fn moon_lit(&self) -> f32 {
    (1. - self.elongation().cos()) / 2.
  }

  /// Transform for the moon's scene node. It trails the sun around the planet, a
  /// little more each day, always showing the same side (−Z). A full moon rides
  /// above the sun's path, clear of the planet's shadow; a new one crosses it,
  /// and eclipses the sun.
  pub fn moon_transform(&self) -> Similarity3<f32> {
    let (axis, elongation) = (Self::axis(), self.elongation());
    let angle = elongation - self.sun_hours * std::f32::consts::TAU / 24.;
    let along = UnitQuaternion::from_axis_angle(&axis, angle) * Vector3::from(Self::NOON).normalize();
    let above = Self::MOON_TILT * self.moon_lit();
    let direction = along * above.cos() + axis.into_inner() * above.sin();
    Similarity3::from_parts(
      Translation3::from(Vector3::from(Planet::CENTER) + direction * Moon::DISTANCE),
      UnitQuaternion::face_towards(&direction, &axis),
      1.,
    )
  }

  /// Where to look at the moon from: a unit direction from its centre to between
  /// the planet's side and the sunlit one, and which way is north.
  pub fn moon_viewpoint(&self) -> (Vector3<f32>, Vector3<f32>) {
    let moon = self.moon_transform().isometry;
    let (near_side, north) = (moon * -Vector3::z(), moon * Vector3::y());
    let sun = self.turn() * Vector3::from(Self::NOON).normalize();
    // Opposite at new moon: then from the side, where half of it is lit.
    let between = (near_side + sun).try_normalize(0.2).unwrap_or_else(|| near_side.cross(&north).normalize());
    (between, north)
  }

  /// What the moon looks like, e.g. "Full".
  pub fn moon_phase(&self) -> &'static str {
    const NAMES: [&str; 8] = [
      "New", "Waxing Crescent", "First Quarter", "Waxing Gibbous", "Full", "Waning Gibbous", "Last Quarter", "Waning Crescent",
    ];
    NAMES[(self.moon_days / Self::MONTH * 8.).round() as usize % 8]
  }

  /// Where the sun and moon are.
  pub fn time(&self) -> SkyTime {
    SkyTime { sun_hours: self.sun_hours, moon_days: self.moon_days, westward: self.westward }
  }

  /// The same sky with the sun and moon where they are at `time`.
  pub fn at(self, time: SkyTime) -> Self {
    Self { sun_hours: time.sun_hours, moon_days: time.moon_days, ..self }.clamped()
  }

  /// Local solar time (hours, 12 = the sun at its highest) at `place`, a point
  /// anywhere over the planet.
  pub fn local_time(&self, place: Vector3<f32>) -> f32 {
    let axis = Self::axis().into_inner();
    let noon = Vector3::from(Self::NOON).normalize();
    let east = axis.cross(&noon);
    let place = place - Vector3::from(Planet::CENTER);
    let angle = place.dot(&east).atan2(place.dot(&noon));
    (12. + self.sun_hours + angle * 24. / std::f32::consts::TAU).rem_euclid(24.)
  }

  /// Moves the sun so that it's `time` (hours) at `place`.
  pub fn set_local_time(&mut self, place: Vector3<f32>, time: f32) {
    self.sun_hours = (self.sun_hours + time - self.local_time(place)).rem_euclid(24.);
  }

  /// Advances the sun and moon by `dt` real seconds (no-op when
  /// [`Self::day_minutes`] is `<= 0`).
  pub fn advance(&mut self, dt: f32) {
    if self.day_minutes > 0. {
      self.pass(dt * 24. / (self.day_minutes * 60.));
    }
  }

  /// Lets `hours` pass, back if negative: the sun moves, and the moon with it.
  pub fn pass(&mut self, hours: f32) {
    self.sun_hours = (self.sun_hours + hours).rem_euclid(24.);
    self.moon_days = (self.moon_days + hours / 24.).rem_euclid(Self::MONTH);
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn the_moon_is_viewed_from_where_it_is_lit() {
    for day in 0..30 {
      let sky = SkyParams { moon_days: day as f32, ..Default::default() };
      let (from, north) = sky.moon_viewpoint();
      let sun = sky.turn() * Vector3::from(SkyParams::NOON).normalize();
      let near_side = sky.moon_transform().isometry * -Vector3::z();
      assert!((from.norm() - 1.).abs() < 1e-4 && from.dot(&north).abs() < 0.9, "day {day}");
      // Half of it lit or more, with at least half of the side the planet sees.
      assert!(from.dot(&sun) > -0.2 && from.dot(&near_side) > -0.1, "day {day}: {} {}", from.dot(&sun), from.dot(&near_side));
    }
  }

  fn sun(sky: &SkyParams) -> Vector3<f32> {
    sky.sun_transform().isometry.rotation * Vector3::from(SkyParams::NOON).normalize()
  }

  #[test]
  fn the_sun_rises_in_the_east_and_older_times_stay_what_they_were() {
    let north = SkyParams::axis().into_inner();
    let up = Vector3::from([0.3, 0.2, 1.]).normalize();
    let mut sky = SkyParams::default();
    let place = Vector3::from(Planet::CENTER) + up * Planet::RADIUS;
    sky.set_local_time(place, 7.);
    assert!(sun(&sky).dot(&north.cross(&up)) > 0.);
    // When the sun went the other way, it was `12 + hours + angle` o'clock.
    let noon = Vector3::from(SkyParams::NOON).normalize();
    let angle = up.dot(&noon.cross(&north)).atan2(up.dot(&noon)) * 24. / std::f32::consts::TAU;
    let old = SkyTime { sun_hours: 3., moon_days: 5., westward: false };
    let time = sky.at(old.seen_from(up)).local_time(place);
    assert!((time - (15. + angle).rem_euclid(24.)).abs() < 1e-3, "{time}");
    // The World Builder's globe is lit as it was.
    let old: SkyParams = serde_json::from_str(r#"{"sun_hours": 3}"#).unwrap();
    let was = UnitQuaternion::from_axis_angle(&SkyParams::axis(), 3. * std::f32::consts::TAU / 24.) * noon;
    assert!((sun(&old.westward()) - was).norm() < 1e-5);
  }

  #[test]
  fn local_time_follows_the_suns_height() {
    let mut sky = SkyParams::default();
    for place in [[0.3, 0.2, 1.], [-1., 0.4, 0.1], [0.4, 1., 0.6]] {
      let up = Vector3::from(place).normalize();
      let place = Vector3::from(Planet::CENTER) + up * (Planet::RADIUS + 100.);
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

  /// Direction from the planet's centre to the moon.
  fn moon(sky: &SkyParams) -> Vector3<f32> {
    (sky.moon_transform().isometry.translation.vector - Vector3::from(Planet::CENTER)).normalize()
  }

  #[test]
  fn the_moon_looks_as_big_as_the_sun() {
    let sky = SkyParams::default();
    let center = Vector3::from(Planet::CENTER);
    let place = center + moon(&sky) * Planet::RADIUS;
    // Overhead it's nearest, at the horizon farthest.
    for from in [place, center] {
      let away = (sky.moon_transform().isometry.translation.vector - from).norm();
      let ratio = (Moon::RADIUS / away).asin() / Atmosphere::SUN_RADIUS;
      assert!((0.98..1.02).contains(&ratio), "{ratio}");
    }
    assert!((Moon::RADIUS - 17_374.).abs() < 1. && (Moon::DISTANCE - 1_769_255.).abs() < 1_000.);
  }

  #[test]
  fn phases_go_with_the_angle_to_the_sun() {
    let at = |moon_days| SkyParams { moon_days, sun_hours: 7., ..SkyParams::default() };
    for (days, phase, to_sun) in [(0., "New", 1.), (7.38, "First Quarter", 0.), (14.765, "Full", -1.), (22.15, "Last Quarter", 0.)] {
      let sky = at(days);
      assert_eq!(sky.moon_phase(), phase);
      assert!((moon(&sky).dot(&sun(&sky)) - to_sun).abs() < 0.01, "{phase}");
    }
    // A full moon stays out of the planet's shadow.
    let off = std::f32::consts::PI - moon(&at(14.765)).angle(&sun(&at(14.765)));
    assert!(off > ((Planet::RADIUS + Moon::RADIUS) / Moon::DISTANCE).asin(), "{off}");
    // It trails the sun: where it's noon now, a first quarter moon is overhead
    // when the sun sets.
    let noon = at(7.38);
    let mut sunset = noon;
    sunset.pass(6.);
    assert!(moon(&sunset).dot(&sun(&noon)) > 0.99);
  }

  #[test]
  fn the_moon_shows_its_near_side() {
    let sky = SkyParams::default();
    let t = sky.moon_transform();
    assert!((t.isometry.rotation * -Vector3::z()).dot(&moon(&sky)) < -0.9999);
  }

  #[test]
  fn a_day_takes_its_minutes() {
    let mut sky = SkyParams { day_minutes: 10., ..SkyParams::default() };
    sky.advance(300.);
    assert!((sky.sun_hours - 12.).abs() < 1e-3);
    // A day of 24 real minutes unless changed: a game minute a second.
    let mut sky = SkyParams::default();
    sky.advance(60.);
    assert!((sky.sun_hours - 1.).abs() < 1e-4, "{}", sky.sun_hours);
    let still = SkyParams { day_minutes: 0., ..SkyParams::default() };
    let mut moved = still;
    moved.advance(300.);
    assert_eq!(still, moved);
  }

  #[test]
  fn clouds_stay_inside_the_air() {
    let mut sky = SkyParams::default();
    let layer = sky.cloud_layer().unwrap();
    assert_eq!((layer.bottom, layer.top), (300., 1_000.));
    sky.height = 3_000.;
    let layer = sky.cloud_layer().unwrap();
    assert!(layer.top <= 2_850. && layer.bottom < layer.top, "{layer:?}");
    sky.clouds.cover = 0.;
    assert!(sky.cloud_layer().is_none());
    // The switch they once had is ignored: there are always clouds.
    let switched: CloudParams = serde_json::from_str(r#"{"on": false, "cover": 1.5}"#).unwrap();
    assert_eq!(switched, CloudParams { cover: 1.5, ..CloudParams::default() });
    // Settings stored before there were clouds still load, with clouds.
    let old: SkyParams = serde_json::from_str(r#"{"height": 900, "haze": 2}"#).unwrap();
    assert_eq!(old.clouds, CloudParams::default());
  }

  #[test]
  fn settings_saved_for_the_smaller_planet_grow_with_it() {
    let old = SkyParams { height: 800., clouds: CloudParams { height: 60., thickness: 120., size: 1_400., ..CloudParams::default() }, ..SkyParams::default() };
    let grown = old.grown(10.);
    assert_eq!((grown.height, grown.clouds.height, grown.clouds.thickness, grown.clouds.size), (8_000., 600., 1_200., 14_000.));
    assert_eq!((grown.clouds.wind, grown.sun_hours), (old.clouds.wind, old.sun_hours), "speeds and times stay");
    // Stored while the air was 8 km high by default.
    let taller = [8_000., 6_000.].map(|height| SkyParams { height, ..SkyParams::default() }.with_taller_air().height);
    assert_eq!(taller, [SkyParams::default().height, 6_000.]);
  }

  #[test]
  fn stored_settings_are_kept_in_range() {
    let clouds = CloudParams { cover: -1., height: 99_999., thickness: f32::INFINITY, density: 0., wind: 50., swirl: -1., size: 1. };
    let sky = SkyParams { height: 0., density: f32::NAN, haze: -3., sunset: 9., sun_hours: 25., westward: true, moon_days: 30.53, moonlight: -1., starlight: f32::NAN, day_minutes: 1e9, clouds }.clamped();
    let default = SkyParams::default();
    assert_eq!(
      sky,
      SkyParams {
        height: 3_000.,
        density: default.density,
        haze: 0.,
        sunset: 3.,
        sun_hours: 1.,
        westward: true,
        moon_days: sky.moon_days,
        moonlight: 0.,
        starlight: 1.,
        day_minutes: 60.,
        clouds: CloudParams { cover: 0., height: 4_000., thickness: default.clouds.thickness, density: 0.1, wind: 40., swirl: 0., size: 3_000. },
      }
    );
    assert!((sky.moon_days - 1.).abs() < 1e-3);
  }
}
