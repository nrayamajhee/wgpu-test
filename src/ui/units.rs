//! The units readings are shown in. See [`Units`].

use std::cell::RefCell;
use std::rc::Rc;

use fluid::Signal;
use serde::{Deserialize, Serialize};

const FEET_PER_METER: f64 = 1. / 0.3048;
const METERS_PER_MILE: f64 = 1_609.344;
const POUNDS_PER_KG: f64 = 2.204_622_6;
const MM_PER_INCH: f64 = 25.4;

thread_local! {
  /// The setting, once [`Units::follow`] has it.
  static CHOSEN: RefCell<Option<Rc<Signal<Units>>>> = const { RefCell::new(None) };
}

/// What speeds, lengths, weights, temperatures and rain are shown in
/// (**Settings -> Units**). The game itself, its saves and its sliders' steps are
/// metric either way.
///
/// Imperial is as in the USA, so what's metric there too stays so: a lens's mm,
/// the motor's kW, and g.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Units {
  #[default]
  Imperial,
  Metric,
}

impl Units {
  /// Both, with their labels.
  pub const ALL: [(&'static str, Self); 2] = [("Imperial", Self::Imperial), ("Metric", Self::Metric)];

  /// Makes `setting` what [`Self::now`] reads.
  pub fn follow(setting: Rc<Signal<Self>>) {
    CHOSEN.set(Some(setting));
  }

  /// The units chosen. In an effect or markup, that follows the setting.
  pub fn now() -> Self {
    CHOSEN.with_borrow(Clone::clone).map_or_else(Self::default, |setting| setting.value())
  }

  /// A speed (m/s) in mph or km/h, and its unit.
  pub fn speed(self, speed: f64) -> (f64, &'static str) {
    match self {
      Self::Imperial => (speed * 3600. / METERS_PER_MILE, "mph"),
      Self::Metric => (speed * 3.6, "km/h"),
    }
  }

  /// A speed (m/s), such as `1,243 mph`.
  pub fn speed_text(self, speed: f64) -> String {
    let (speed, unit) = self.speed(speed);
    format!("{} {unit}", grouped(speed))
  }

  /// A slow speed (m/s) in feet or metres a second, and its unit.
  pub fn slow_speed(self, speed: f64) -> (f64, &'static str) {
    match self {
      Self::Imperial => (speed * FEET_PER_METER, "ft/s"),
      Self::Metric => (speed, "m/s"),
    }
  }

  /// A way to go (m) in miles or km, and its unit.
  pub fn road(self, length: f64) -> (f64, &'static str) {
    match self {
      Self::Imperial => (length / METERS_PER_MILE, "mi"),
      Self::Metric => (length / 1000., "km"),
    }
  }

  /// How far off something is (m): tens of feet or metres close by, then miles or
  /// km to a tenth.
  pub fn away(self, length: f64) -> String {
    let tens = |length: f64| (length / 10.).round() * 10.;
    match self {
      Self::Imperial if length * FEET_PER_METER < 995. => format!("{} ft", tens(length * FEET_PER_METER)),
      Self::Metric if length < 995. => format!("{} m", tens(length)),
      _ => {
        let (length, unit) = self.road(length);
        format!("{length:.1} {unit}")
      }
    }
  }

  /// An altitude (m) in flight: feet below 10 miles, or metres below 10 km, then
  /// miles or km.
  pub fn altitude(self, height: f64) -> String {
    match self {
      Self::Imperial if height.abs() < 10. * METERS_PER_MILE => format!("{} ft", grouped(height * FEET_PER_METER)),
      Self::Metric if height.abs() < 10_000. => format!("{height:.0} m"),
      _ => {
        let (length, unit) = self.road(height);
        format!("{length:.1} {unit}")
      }
    }
  }

  /// A height (m) to fly to or above: feet, to the next hundred so that it's never
  /// short, or km to a tenth.
  pub fn target(self, height: f64) -> String {
    match self {
      // Less a hair: a round height stays what it is.
      Self::Imperial => format!("{} ft", grouped((height * FEET_PER_METER / 100. - 1e-6).ceil() * 100.)),
      Self::Metric => format!("{} km", (height / 100.).round() / 10.),
    }
  }

  /// An orbit from `low` to `high` m up. As many decimals whatever the height, so
  /// it keeps its width as it changes.
  pub fn orbit(self, (low, high): (f64, f64)) -> String {
    let (show, unit): (fn(f64) -> String, _) = match self {
      Self::Imperial => (|m| grouped((m * FEET_PER_METER / 100.).round() * 100.), "ft"),
      Self::Metric => (|m| format!("{:.1}", m / 1000.), "km"),
    };
    let (low, high) = (show(low), show(high));
    if low == high { format!("{high} {unit}") } else { format!("{low}–{high} {unit}") }
  }

  /// A length (m) of anything from a bump to a continent: `1.8 in`, `9.8 ft`,
  /// `850 ft`, `12.3 mi`, or `4.5 cm`, `3.2 m`, `850 m`, `12.3 km`.
  pub fn length(self, m: f64) -> String {
    let (small, small_unit, scale, unit, far) = match self {
      Self::Imperial => (12. * FEET_PER_METER, "in", FEET_PER_METER, "ft", METERS_PER_MILE),
      Self::Metric => (100., "cm", 1., "m", 1000.),
    };
    let near = m * scale;
    if m >= far {
      format!("{:.1} {}", m / far, self.road(m).1)
    } else if near >= 10. {
      format!("{} {unit}", grouped(near))
    } else if near >= 1. {
      format!("{near:.1} {unit}")
    } else {
      format!("{:.1} {small_unit}", m * small)
    }
  }

  /// A weight (kg): pounds to the next hundred, or tonnes.
  pub fn weight(self, mass: f64) -> String {
    match self {
      Self::Imperial => format!("{} lb", grouped((mass * POUNDS_PER_KG / 100.).round() * 100.)),
      Self::Metric => format!("{:.0} t", mass / 1000.),
    }
  }

  /// `°F` or `°C`.
  pub fn degrees(self) -> &'static str {
    match self {
      Self::Imperial => "°F",
      Self::Metric => "°C",
    }
  }

  /// A temperature (°C) in [`Self::degrees`].
  pub fn temperature(self, celsius: f64) -> f64 {
    match self {
      Self::Imperial => self.warmer(celsius) + 32.,
      Self::Metric => celsius,
    }
  }

  /// The °C of a temperature in [`Self::degrees`].
  pub fn celsius(self, temperature: f64) -> f64 {
    match self {
      Self::Imperial => (temperature - 32.) / 1.8,
      Self::Metric => temperature,
    }
  }

  /// A difference between temperatures (°C) in [`Self::degrees`].
  pub fn warmer(self, celsius: f64) -> f64 {
    match self {
      Self::Imperial => celsius * 1.8,
      Self::Metric => celsius,
    }
  }

  /// `in` or `mm`, of rain.
  pub fn rain_unit(self) -> &'static str {
    match self {
      Self::Imperial => "in",
      Self::Metric => "mm",
    }
  }

  /// How many mm of rain one [`Self::rain_unit`] is.
  pub fn rain_mm(self) -> f64 {
    match self {
      Self::Imperial => MM_PER_INCH,
      Self::Metric => 1.,
    }
  }

  /// Rain (mm), such as `39 in`.
  pub fn rain(self, mm: f64) -> String {
    format!("{} {}", grouped(mm / self.rain_mm()), self.rain_unit())
  }
}

/// `value` rounded, with its thousands separated.
fn grouped(value: f64) -> String {
  let whole = value.round() as i64;
  let digits = whole.abs().to_string();
  let mut out = String::from(if whole < 0 { "-" } else { "" });
  for (i, c) in digits.chars().enumerate() {
    if i > 0 && (digits.len() - i).is_multiple_of(3) {
      out.push(',');
    }
    out.push(c);
  }
  out
}

#[cfg(test)]
mod tests {
  use super::Units::{self, Imperial, Metric};

  #[test]
  fn imperial_is_what_it_starts_with() {
    assert_eq!(Units::now(), Imperial);
  }

  #[test]
  fn speeds_and_altitudes_read_as_a_pilot_expects() {
    assert_eq!((Imperial.speed_text(125.), Metric.speed_text(125.)), ("280 mph".into(), "450 km/h".into()));
    assert_eq!((Imperial.speed_text(1_262.), Metric.speed_text(-1_262.)), ("2,823 mph".into(), "-4,543 km/h".into()));
    assert_eq!((Imperial.altitude(4_500.), Metric.altitude(4_500.)), ("14,764 ft".into(), "4500 m".into()));
    assert_eq!((Imperial.altitude(20_000.), Metric.altitude(20_000.)), ("12.4 mi".into(), "20.0 km".into()));
    assert_eq!((Imperial.weight(180_000.), Metric.weight(180_000.)), ("396,800 lb".into(), "180 t".into()));
  }

  #[test]
  fn an_orbit_is_one_height_when_round_and_two_when_not() {
    assert_eq!((Metric.orbit((5_000., 5_000.)), Metric.orbit((4_300., 4_600.))), ("5.0 km".into(), "4.3–4.6 km".into()));
    assert_eq!((Imperial.orbit((5_000., 5_000.)), Imperial.orbit((4_300., 4_600.))), ("16,400 ft".into(), "14,100–15,100 ft".into()));
  }

  #[test]
  fn a_height_to_fly_above_is_never_short() {
    assert_eq!((Imperial.target(4_000.), Metric.target(4_000.)), ("13,200 ft".into(), "4 km".into()));
    assert_eq!(Imperial.target(3_048.), "10,000 ft");
  }

  #[test]
  fn lengths_go_from_bumps_to_continents() {
    let both = |m| (Imperial.length(m), Metric.length(m));
    assert_eq!(both(0.045), ("1.8 in".into(), "4.5 cm".into()));
    assert_eq!(both(2.), ("6.6 ft".into(), "2.0 m".into()));
    assert_eq!(both(850.), ("2,789 ft".into(), "850 m".into()));
    assert_eq!(both(12_300.), ("7.6 mi".into(), "12.3 km".into()));
  }

  #[test]
  fn temperatures_and_rain_go_there_and_back() {
    assert_eq!((Imperial.temperature(0.), Imperial.temperature(-40.), Imperial.warmer(10.)), (32., -40., 18.));
    for units in [Imperial, Metric] {
      assert!((units.celsius(units.temperature(21.5)) - 21.5).abs() < 1e-9);
    }
    assert_eq!((Imperial.rain(1_000.), Metric.rain(1_000.)), ("39 in".into(), "1,000 mm".into()));
  }
}
