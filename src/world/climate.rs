//! The planet's climate: how warm it is and how much rain falls, anywhere on
//! or above the ground.
//!
//! It knows nothing of what uses it. The land colors its biomes by it and the
//! sea freezes by it (see [`super::planet`]); anything else that depends on the
//! weather can ask the same questions:
//!
//! ```ignore
//! let climate = Climate::new(&params.climate, params.terrain.highest());
//! let here = climate.at(direction, altitude); // from the planet's center, and m above the sea
//! if here.temperature > 5. && here.precipitation > 800. { /* a tree could grow */ }
//! ```
//!
//! Everything is a yearly mean, so the time of day doesn't matter. See the
//! book's *Climate* page.

use std::rc::Rc;

use nalgebra::{Matrix3, Unit, Vector3};
use serde::{Deserialize, Serialize};

use super::planet::{smooth_step, NoiseParams, SimplexFbm, SPHERE_NOISE_SPAN};
use super::rainfall::Rainfall;
use super::SkyParams;

/// Settings of a [`Climate`]. The defaults give Earth's.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClimateParams {
  // --- Temperature ---
  /// Sunlight, relative to what Earth gets.
  pub sun_strength: f32,
  /// How far the planet's axis leans over through the year (degrees, `0..=90`).
  /// It evens out the year: the more it leans, the more sun the poles get.
  pub axial_tilt: f32,
  /// How much colder the highest peak is than the sea below it (°C). See
  /// [`Climate::new`].
  pub peak_cooling: f32,
  /// How much warmer or colder than usual for its latitude a place may be (°C).
  pub temperature_variation: f32,
  /// Yearly mean of the air below which the sea stays frozen (°C). Well below
  /// the freezing point: where it's only just that cold, summer melts the ice.
  pub sea_freezes: f32,

  // --- Rain and snow (mm of water per year) ---
  /// Rain at the equator (mm/yr).
  pub equator_rain: f32,
  /// Latitude (degrees) where the desert belts are driest.
  pub desert_latitude: f32,
  /// Rain in the middle of the desert belts (mm/yr).
  pub desert_rain: f32,
  /// Degrees past [`Self::desert_latitude`] where the rain is back.
  pub recovery: f32,
  /// Rain beyond the desert belts, before the cold takes its share (mm/yr).
  pub temperate_rain: f32,
  /// How much wetter or drier than usual for its latitude a place may be (mm/yr).
  pub rain_variation: f32,

  /// Shape of the variation: how large the warm/cold and wet/dry regions are.
  pub variation: NoiseParams,
}

impl Default for ClimateParams {
  fn default() -> Self {
    Self {
      sun_strength: 1.,
      axial_tilt: 23.4,
      peak_cooling: 45.,
      temperature_variation: 5.,
      sea_freezes: -8.,

      equator_rain: 2_500.,
      desert_latitude: 25.,
      desert_rain: 80.,
      recovery: 20.,
      temperate_rain: 1_000.,
      rain_variation: 600.,

      variation: NoiseParams { seed: 500, size: 48., details: 4, persistence: 0.5, lacunarity: 2. },
    }
  }
}

/// The climate of one place: yearly means.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Conditions {
  /// Air temperature (°C).
  pub temperature: f32,
  /// Rain and snow (mm of water per year).
  pub precipitation: f32,
}

/// The clouds a place usually has: what the weather varies around.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UsualClouds {
  /// Share of the time the sky there is clouded over, `0.0..=1.0`.
  pub cover: f32,
  /// How tall they grow, `0.0..=1.0`: 0 for flat layers, 1 for towers as tall as
  /// the cloud layer.
  pub towers: f32,
  /// Water in a metre of cloud, against a cloud at [`Climate::MILD`]: from a
  /// tenth at the poles to [`Climate::MOST_WATER`] in the tropics. Cold air
  /// holds little water, so its clouds are thin and pale.
  pub water: f32,
}

/// The climate of a planet, ready to be asked about any place on it.
pub struct Climate {
  /// The line from pole to pole: the one the sun turns about.
  axis: Unit<Vector3<f32>>,
  /// Usual sea-level temperature at the equator (°C).
  equator: f32,
  /// How much colder the poles are than the equator at sea level (°C).
  pole_cooling: f32,
  /// Lapse rate: °C lost per metre of altitude.
  lapse: f32,
  /// Regional temperature variation amplitude (°C).
  temperature_variation: f32,
  /// Yearly mean air temperature below which the sea stays frozen (°C).
  sea_freezes: f32,
  /// Usual precipitation by latitude.
  belts: RainBelts,
  /// The real Earth's rain instead, and what turns directions on the planet into those it
  /// goes by.
  rainfall: Option<(Rc<Rainfall>, Matrix3<f32>)>,
  /// Regional precipitation variation amplitude (mm/yr).
  rain_variation: f32,
  /// Regional temperature noise field.
  warmth: SimplexFbm,
  /// Regional precipitation noise field (offset seed from [`Self::warmth`]).
  wetness: SimplexFbm,
}

/// Usual precipitation (mm/yr) by latitude: see [`ClimateParams`].
struct RainBelts {
  equator_rain: f32,
  /// In radians, as [`Self::recovery`].
  desert_latitude: f32,
  desert_rain: f32,
  recovery: f32,
  temperate_rain: f32,
}

impl RainBelts {
  fn new(p: &ClimateParams) -> Self {
    Self {
      equator_rain: p.equator_rain.max(0.),
      desert_latitude: p.desert_latitude.to_radians().max(1e-3),
      desert_rain: p.desert_rain.max(0.),
      recovery: p.recovery.to_radians().max(1e-3),
      temperate_rain: p.temperate_rain.max(0.),
    }
  }

  /// Usual at `latitude` (rad, `0..`), before the cold takes its share.
  fn at(&self, latitude: f32) -> f32 {
    if latitude < self.desert_latitude {
      self.equator_rain + (self.desert_rain - self.equator_rain) * smooth_step(latitude / self.desert_latitude)
    } else {
      self.desert_rain + (self.temperate_rain - self.desert_rain) * smooth_step((latitude - self.desert_latitude) / self.recovery)
    }
  }
}

impl Climate {
  /// Earth's mean sea-level temperature (°C).
  const EARTH_MEAN: f32 = 15.;
  /// Earth's equator-to-pole sea-level temperature drop (°C).
  const EARTH_POLE_COOLING: f32 = 50.;
  /// Earth's axial tilt (degrees).
  const EARTH_TILT: f32 = 23.4;
  /// 0 °C in kelvins.
  const KELVIN: f32 = 273.15;
  /// Share of its rain that the coldest place keeps: cold air carries little water.
  const COLD_RAIN: f32 = 0.2;
  /// Over which temperatures (°C) the rain gets back from that to all of it.
  const COLD: (f32, f32) = (-15., 10.);
  /// Margin (°C) around freezing within which [`Self::sea_frost`] always
  /// evaluates regional temperature noise.
  pub const NEAR_FREEZING: f32 = 7.5;
  /// Humidity (rain over rain and evaporation) at which clouds begin, and at
  /// which they're as usual as they get.
  const HUMIDITY: (f32, f32) = (0.08, 0.7);
  /// Most of the time a place is clouded over: Earth's cloudiest are near 80 %.
  const MOST_COVER: f32 = 0.8;
  /// The polar highs: from this latitude (rad, 65°) to the pole, air sinks and
  /// dries, as over the desert belts, until the clouds are this much less usual.
  /// Cold air counts as humid (it can't evaporate much), so without this the
  /// poles would be about as cloudy as anywhere.
  const POLAR_HIGH: (f32, f32) = (1.134, 0.6);
  /// Temperatures (°C) over which towers take over from flat layers.
  const TOWERS: (f32, f32) = (12., 26.);
  /// Temperature (°C) of air whose clouds hold as much water as the Density
  /// setting says.
  pub const MILD: f32 = 15.;
  /// Share more water air holds per °C warmer (Clausius–Clapeyron).
  const WATER_PER_DEGREE: f32 = 0.07;
  /// Least water in a cloud, relative to [`Self::MILD`], so cold clouds still show.
  const LEAST_WATER: f32 = 0.1;
  /// Most water in a cloud, relative to [`Self::MILD`], so tropical towers don't go black.
  pub const MOST_WATER: f32 = 1.25;
  /// The noise is about ±0.2 as a rule; this makes it about ±1.
  const NOISE_GAIN: f32 = 5.;

  /// The climate of a planet whose highest peak is `highest` metres.
  ///
  /// Real air loses 6.5 °C per km, which the hills here would barely notice at a
  /// few hundred metres tall. So the lapse rate is set by its result instead:
  /// the top of this world is [`ClimateParams::peak_cooling`] colder than the
  /// sea, however tall the peaks are. For the top of Everest that's 57 °C
  /// (8.8 km × 6.5 °C). The default is less, as more of the land here is high up.
  pub fn new(p: &ClimateParams, highest: f32) -> Self {
    // The sunlight a year brings to a latitude follows 3cos²(tilt) − 1: the poles
    // get less than the equator up to a tilt of 55°, and more beyond it.
    let unevenness = |tilt: f32| 3. * tilt.to_radians().cos().powi(2) - 1.;
    let tilt = unevenness(p.axial_tilt.clamp(0., 90.)) / unevenness(Self::EARTH_TILT);
    // A body gives off heat with the fourth power of its temperature.
    let sun = p.sun_strength.max(0.).powf(0.25);
    let mean = (Self::EARTH_MEAN + Self::KELVIN) * sun - Self::KELVIN;
    let pole_cooling = Self::EARTH_POLE_COOLING * sun * tilt;
    let wetness = NoiseParams { seed: p.variation.seed.wrapping_add(7_001), ..p.variation.clone() };
    Self {
      axis: SkyParams::axis(),
      // Tilt only moves warmth around: the mean over the globe stays. That's where
      // a quarter of the cooling has set in (the mean of the cube below).
      equator: mean + 0.25 * pole_cooling,
      pole_cooling,
      lapse: p.peak_cooling / highest.max(1.),
      temperature_variation: p.temperature_variation,
      sea_freezes: p.sea_freezes,
      belts: RainBelts::new(p),
      rainfall: None,
      rain_variation: p.rain_variation,
      warmth: SimplexFbm::from_noise(&p.variation, SPHERE_NOISE_SPAN),
      wetness: SimplexFbm::from_noise(&wetness, SPHERE_NOISE_SPAN),
    }
  }

  /// With the real Earth's rain, `turned` making directions on the planet those that
  /// [`Rainfall::at`] goes by. The settings then make it wetter or drier than it is by as
  /// much as they do the usual rain there.
  pub(super) fn on_earth(mut self, turned: Matrix3<f32>) -> Self {
    self.rainfall = Some((Rainfall::shared(), turned));
    self
  }

  /// The climate in `direction` (a unit vector from the planet's center),
  /// `altitude` metres above the sea (clamped at `0` so seabed is not warmer
  /// than sea level).
  pub fn at(&self, direction: Vector3<f32>, altitude: f32) -> Conditions {
    let sea_level = self.at_sea_level(direction);
    Conditions { temperature: sea_level.temperature - self.lapse * altitude.max(0.), ..sea_level }
  }

  /// [`Self::at`] without the altitude: what the place would be like if it lay by
  /// the sea.
  pub fn at_sea_level(&self, direction: Vector3<f32>) -> Conditions {
    let temperature = self.sea_level_temperature(direction);
    let latitude = direction.dot(&self.axis).abs().min(1.).asin();
    let usual = self.belts.at(latitude);
    if let Some((rainfall, turned)) = &self.rainfall {
      /// Share of the variation left: the map has the large regions.
      const LEFT: f32 = 0.25;
      let earths = ClimateParams::default();
      let wetter = (usual / RainBelts::new(&earths).at(latitude).max(1.)).min(20.);
      let varied = 1. + LEFT * self.rain_variation / earths.rain_variation * Self::variation(&self.wetness, direction);
      return Conditions { temperature, precipitation: rainfall.at(turned * direction) * wetter * varied.max(0.) };
    }
    let (cold, mild) = Self::COLD;
    let carried = Self::COLD_RAIN + (1. - Self::COLD_RAIN) * smooth_step((temperature - cold) / (mild - cold));
    let varied = usual + self.rain_variation * Self::variation(&self.wetness, direction);
    Conditions { temperature, precipitation: varied.max(0.) * carried }
  }

  /// How cloudy it usually is in `direction`, by the sea: cloudy where the
  /// air holds about all the water it can, clear where the sun would dry up
  /// more rain than falls. Warm, wet air rises in towers; cool air lies in
  /// flat layers.
  pub fn clouds(&self, direction: Vector3<f32>) -> UsualClouds {
    let here = self.at_sea_level(direction);
    let humidity = here.precipitation / (here.precipitation + Self::evaporation(here.temperature));
    let (dry, wet) = Self::HUMIDITY;
    let latitude = direction.dot(&self.axis).abs().min(1.).asin();
    let (from, drier) = Self::POLAR_HIGH;
    let sinking = 1. - drier * smooth_step((latitude - from) / (std::f32::consts::FRAC_PI_2 - from));
    let cover = Self::MOST_COVER * smooth_step((humidity - dry) / (wet - dry)) * sinking;
    let (cool, warm) = Self::TOWERS;
    let towers = smooth_step((here.temperature - cool) / (warm - cool)) * smooth_step((humidity - 0.3) / 0.3);
    let water = (Self::WATER_PER_DEGREE * (here.temperature - Self::MILD)).exp().clamp(Self::LEAST_WATER, Self::MOST_WATER);
    UsualClouds { cover, towers, water }
  }

  /// Water (mm a year) that open ground at `temperature` (°C) could give off:
  /// how much rain it takes to keep the air there moist. After Turc's formula
  /// for Earth, never below what cold air still takes.
  fn evaporation(temperature: f32) -> f32 {
    (300. + 25. * temperature + 0.05 * temperature.powi(3)).max(100.)
  }

  /// Temperature (°C) by the sea in `direction`. Takes half as long as
  /// [`Self::at_sea_level`].
  pub fn sea_level_temperature(&self, direction: Vector3<f32>) -> f32 {
    self.usual_temperature(direction) + self.temperature_variation * Self::variation(&self.warmth, direction)
  }

  /// How far (°C) the air by the sea in `direction` is below what keeps it frozen
  /// all year; negative where the sea is open. Within [`Self::NEAR_FREEZING`] it's
  /// exact. Further off it may leave out the variation, which saves time over most
  /// of the globe.
  pub fn sea_frost(&self, direction: Vector3<f32>) -> f32 {
    let usual = self.sea_freezes - self.usual_temperature(direction);
    let most = 0.5 * Self::NOISE_GAIN * self.temperature_variation.abs();
    if usual.abs() > most + Self::NEAR_FREEZING {
      return usual;
    }
    usual - self.temperature_variation * Self::variation(&self.warmth, direction)
  }

  /// Temperature (°C) by the sea that's usual for the latitude.
  fn usual_temperature(&self, direction: Vector3<f32>) -> f32 {
    // Flat in the tropics and steep further out, as winds even out the tropics.
    let toward_pole = direction.dot(&self.axis).abs().min(1.);
    self.equator - self.pole_cooling * toward_pole.powi(3)
  }

  /// `noise` in `direction`, about `-1.0..=1.0`.
  fn variation(noise: &SimplexFbm, direction: Vector3<f32>) -> f32 {
    (noise.sample(direction) - 0.5) * Self::NOISE_GAIN
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  /// As tall as the tallest peaks in these tests (m).
  const HIGHEST: f32 = 100.;

  /// A place at `latitude` and `longitude` (degrees).
  fn place(latitude: f32, longitude: f32) -> Vector3<f32> {
    let axis = SkyParams::axis();
    let x = axis.cross(&Vector3::x()).normalize();
    let y = axis.cross(&x);
    let (latitude, longitude) = (latitude.to_radians(), longitude.to_radians());
    axis.into_inner() * latitude.sin() + (x * longitude.cos() + y * longitude.sin()) * latitude.cos()
  }

  /// Mean climate all the way around at `latitude`, by the sea.
  fn around(p: &ClimateParams, latitude: f32) -> Conditions {
    let climate = Climate::new(p, HIGHEST);
    let all: Vec<_> = (0..180).map(|i| climate.at_sea_level(place(latitude, i as f32 * 2.))).collect();
    let mean = |of: fn(&Conditions) -> f32| all.iter().map(of).sum::<f32>() / all.len() as f32;
    Conditions { temperature: mean(|c| c.temperature), precipitation: mean(|c| c.precipitation) }
  }

  #[test]
  fn default_climate_has_earths_zones() {
    let p = ClimateParams::default();
    let zones = [0., 25., 45., 60., 90.].map(|latitude| around(&p, latitude));
    println!("{zones:?}");
    let [equator, desert, temperate, cold, pole] = zones;
    // Earth's yearly means by the sea: 27, 23, 10, -1 and about -20 °C.
    for (zone, earth) in zones.iter().zip([27., 23., 10., -1., -20.]) {
      assert!((zone.temperature - earth).abs() < 5., "{zone:?}, {earth} °C on Earth");
    }
    assert!(equator.precipitation > 2_000., "a wet equator: {equator:?}");
    assert!(desert.precipitation < 400. && desert.temperature > 20., "hot, dry belts: {desert:?}");
    assert!(temperate.precipitation > 2. * desert.precipitation, "rain recovers: {temperate:?}");
    assert!(pole.precipitation < 0.5 * temperate.precipitation, "cold air is dry: {pole:?}");
    assert!(cold.temperature > pole.temperature);
    // Both halves of the planet have them.
    assert!((around(&p, -45.).temperature - temperate.temperature).abs() < 3.);
  }

  #[test]
  fn the_poles_are_where_the_sun_never_passes_over() {
    // The sun stands above the equator all day long.
    for hours in [0., 6., 15.] {
      let sun = SkyParams { sun_hours: hours, ..Default::default() }.sun_transform() * Vector3::from(SkyParams::NOON);
      assert!(sun.dot(&SkyParams::axis()).abs() < 1e-4, "{hours} h");
    }
  }

  #[test]
  fn uphill_is_colder_by_the_share_of_the_highest_peak() {
    let p = ClimateParams::default();
    for highest in [96., 160.] {
      let climate = Climate::new(&p, highest);
      let up = |share: f32| climate.at(place(30., 10.), highest * share).temperature;
      assert!((up(0.) - up(1.) - p.peak_cooling).abs() < 1e-3);
      assert!((up(0.) - up(0.5) - 0.5 * p.peak_cooling).abs() < 1e-3);
      assert_eq!(up(0.), up(-1.), "no warmer below the sea");
    }
  }

  #[test]
  fn tilt_evens_out_the_year_and_the_sun_heats_everything() {
    let with = |axial_tilt, sun_strength| ClimateParams { axial_tilt, sun_strength, ..Default::default() };
    let spread = |tilt| around(&with(tilt, 1.), 0.).temperature - around(&with(tilt, 1.), 90.).temperature;
    println!("equator to pole: {:?}", [0., 23.4, 40., 54.7, 80.].map(spread));
    assert!(spread(0.) > spread(23.4) && spread(23.4) > spread(40.));
    assert!(spread(54.7).abs() < 3. && spread(80.) < -5., "leaning over, the poles get more sun");
    for latitude in [0., 50., 90.] {
      let [weak, earth, strong] = [0.7, 1., 1.3].map(|sun| around(&with(23.4, sun), latitude).temperature);
      assert!(weak + 10. < earth && earth + 10. < strong, "{weak} {earth} {strong} at {latitude}°");
    }
  }

  #[test]
  fn desert_belts_follow_their_settings() {
    let driest = |p: &ClimateParams| {
      (5..70_i32).map(|l| (l, around(p, l as f32).precipitation)).min_by(|a, b| a.1.total_cmp(&b.1)).unwrap().0
    };
    let p = ClimateParams { rain_variation: 0., ..Default::default() };
    assert!((driest(&p) - 25).abs() <= 2, "{}", driest(&p));
    let moved = ClimateParams { desert_latitude: 40., ..p.clone() };
    assert!((driest(&moved) - 40).abs() <= 2, "{}", driest(&moved));
    let slow = ClimateParams { recovery: 40., ..p.clone() };
    assert!(around(&slow, 40.).precipitation < 0.6 * around(&p, 40.).precipitation);
  }

  /// No seams: steps of ~5 m never change the climate noticeably.
  #[test]
  fn climate_is_continuous_and_its_bands_are_not_straight() {
    let climate = Climate::new(&ClimateParams::default(), HIGHEST);
    for longitude in [0., 77., 200.] {
      let mut last: Option<Conditions> = None;
      for i in 0..=40_000 {
        let now = climate.at_sea_level(place(-90. + 180. * i as f32 / 40_000., longitude));
        if let Some(last) = last {
          assert!((now.temperature - last.temperature).abs() < 0.1, "{last:?} to {now:?}");
          assert!((now.precipitation - last.precipitation).abs() < 12., "{last:?} to {now:?}");
        }
        last = Some(now);
      }
    }
    let along: Vec<_> = (0..360).map(|i| climate.at_sea_level(place(35., i as f32))).collect();
    let range = |of: fn(&Conditions) -> f32| {
      along.iter().map(of).fold(f32::MIN, f32::max) - along.iter().map(of).fold(f32::MAX, f32::min)
    };
    assert!(range(|c| c.temperature) > 5. && range(|c| c.precipitation) > 400.);
  }

  /// Mean usual clouds all the way around at `latitude`.
  fn clouds_around(latitude: f32) -> UsualClouds {
    let climate = Climate::new(&ClimateParams::default(), HIGHEST);
    let all: Vec<_> = (0..180).map(|i| climate.clouds(place(latitude, i as f32 * 2.))).collect();
    let n = all.len() as f32;
    let mean = |f: fn(&UsualClouds) -> f32| all.iter().map(f).sum::<f32>() / n;
    UsualClouds { cover: mean(|c| c.cover), towers: mean(|c| c.towers), water: mean(|c| c.water) }
  }

  #[test]
  fn clouds_follow_the_rain_and_the_warmth() {
    let [equator, desert, temperate, pole] = [0., 25., 50., 85.].map(clouds_around);
    println!("{equator:?} {desert:?} {temperate:?} {pole:?}");
    // On Earth: about 65 %, 30 % or less and 70 %; at the poles, under the
    // sinking air of the polar highs, from about half (the Arctic) to much
    // less (inland Antarctica).
    assert!(equator.cover > 0.5 && temperate.cover > 0.5, "cloudy where it's wet");
    assert!(pole.cover > 0.1 && pole.cover < 0.35, "the polar highs are fairly clear: {pole:?}");
    assert!(desert.cover < 0.2, "the desert belts are nearly clear: {desert:?}");
    assert!(equator.towers > 0.6, "towers over the wet tropics: {equator:?}");
    assert!(temperate.towers < 0.15 && pole.towers < 0.05, "flat layers where it's cool");
    // Thin where it's cold: cold air holds little water.
    assert!(pole.water < 0.4 && equator.water > 1.1, "{pole:?} {equator:?}");
    assert!(desert.water > temperate.water && temperate.water > pole.water);
    // Cloudier wherever the rain is heavier, at the same latitude.
    let climate = Climate::new(&ClimateParams::default(), HIGHEST);
    let mut along: Vec<_> = (0..360).map(|i| {
      let here = place(40., i as f32);
      (climate.at_sea_level(here).precipitation, climate.clouds(here).cover)
    }).collect();
    along.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (dry, wet) = along.split_at(180);
    let mean = |half: &[(f32, f32)]| half.iter().map(|x| x.1).sum::<f32>() / half.len() as f32;
    assert!(mean(wet) > mean(dry) + 0.05, "{} {}", mean(wet), mean(dry));
  }

  #[test]
  fn only_cold_seas_freeze() {
    let climate = Climate::new(&ClimateParams::default(), HIGHEST);
    let frozen = |latitude: f32| {
      (0..180).filter(|i| climate.sea_frost(place(latitude, *i as f32 * 2.)) > 0.).count()
    };
    assert_eq!((frozen(0.), frozen(40.), frozen(85.)), (0, 0, 180));
    // Close to freezing, the shortcut never shows.
    for i in 0..20_000 {
      let there = place(-90. + i as f32 * 0.009, i as f32 * 1.7);
      let (quick, exact) = (climate.sea_frost(there), climate.sea_freezes - climate.sea_level_temperature(there));
      let near = quick.abs().min(exact.abs()) < Climate::NEAR_FREEZING;
      assert!(quick.signum() == exact.signum() && (!near || (quick - exact).abs() < 1e-3), "{quick} {exact}");
    }
  }
}
