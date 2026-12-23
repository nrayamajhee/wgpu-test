//! A Cessna-style heading indicator (a compass card) for the flight panel.
//! See [`heading_indicator`].

use std::cell::Cell;

use fluid_macro::html;
use web_sys::Element;

use crate::game::Craft;

/// Radius of the card's edge, where its ticks start (the dial is 100
/// across, centred on 0).
const CARD: f64 = 44.;
/// The card's face.
const FACE: &str = "#1f2937";
/// The fixed index and airplane.
const AMBER: &str = "#f5b23d";

/// A tick of the compass card.
#[derive(Debug, Clone, PartialEq)]
struct Tick {
  /// Heading it marks (degrees from north, clockwise).
  degrees: u32,
  /// How far in from the card's edge it reaches (dial units).
  length: f64,
  /// What's written under it: N, E, S and W, and the tens of degrees every
  /// 30° between (3 for 30°, 33 for 330°, as on the card).
  label: Option<String>,
}

/// The card's ticks: one every 5°, longer every 10°, labelled every 30°.
fn ticks() -> Vec<Tick> {
  (0..360)
    .step_by(5)
    .map(|degrees| Tick {
      degrees,
      length: if degrees % 10 == 0 { 6. } else { 3.5 },
      label: (degrees % 30 == 0).then(|| match degrees {
        0 => "N".to_owned(),
        90 => "E".to_owned(),
        180 => "S".to_owned(),
        270 => "W".to_owned(),
        d => (d / 10).to_string(),
      }),
    })
    .collect()
}

/// How far the card turns (degrees, SVG's sense: clockwise on screen) for
/// `heading` (degrees from north): against it, so the heading flown comes
/// round to the index at the top. Within `(-180, 180]`; `0` (north up) if
/// non-finite.
fn card_rotation(heading: f64) -> f64 {
  if !heading.is_finite() {
    return 0.;
  }
  let turn = (-heading + 180.).rem_euclid(360.) - 180.;
  if turn == -180. { 180. } else { turn }
}

/// The point `radius` out from the centre, `degrees` clockwise from the top.
fn polar(radius: f64, degrees: f64) -> (f64, f64) {
  let a = degrees.to_radians();
  (radius * a.sin(), -radius * a.cos())
}

/// A Cessna-style heading indicator, an inline SVG that fills its box
/// (`size-28` here): a compass card that turns with `heading` (degrees from
/// north, clockwise, as [`Telemetry`](crate::game::Telemetry)'s), so
/// the heading flown is under the fixed index at the top, with a tick every
/// 5°, a longer one every 10°, and N, 3, 6, E, 12 … 33 every 30°; and a fixed
/// amber airplane, or car for that `craft`, in the middle, pointing at the
/// index.
///
/// Each change sets the card's `transform`, only when it changes; nothing is
/// rebuilt.
pub fn heading_indicator(craft: Craft, heading: impl Fn() -> f64 + 'static) -> Element {
  let symbol = match craft {
    Craft::Shuttle => {
      "M0 -14 L1.6 -9 L1.6 -3 L13 3 L13 6 L1.6 3 L1.2 10 L5 13 L5 15 L0 14 L-5 15 L-5 13 L-1.2 10 L-1.6 3 L-13 6 L-13 3 L-1.6 -3 L-1.6 -9 Z"
    }
    // Its windscreen and rear window cut out.
    Craft::Vehicle => {
      "M-3.5 -13 H3.5 Q6 -13 6 -10 V11 Q6 13 4 13 H-4 Q-6 13 -6 11 V-10 Q-6 -13 -3.5 -13 Z M-4.5 -5 L-3.5 -1.5 H3.5 L4.5 -5 Q0 -6.5 -4.5 -5 Z M-3.5 6 L-4.3 8.8 H4.3 L3.5 6 Z"
    }
  };
  let marks: Vec<Element> = ticks()
    .into_iter()
    .map(|tick| {
      let degrees = f64::from(tick.degrees);
      let ((x1, y1), (x2, y2)) = (polar(CARD, degrees), polar(CARD - tick.length, degrees));
      let f = |v: f64| format!("{v:.2}");
      let width = if tick.length > 5. { "1.2" } else { "0.8" };
      let line = html! { line x1={ f(x1) } y1={ f(y1) } x2={ f(x2) } y2={ f(y2) } stroke="white" stroke-width={ width } {} };
      let Some(label) = tick.label else {
        return line;
      };
      // Upright as on the card: turned with it, reading out from the middle.
      let (x, y) = polar(CARD - 13., degrees);
      let (size, weight) = if label.len() == 1 && !label.chars().all(|c| c.is_ascii_digit()) { ("10", "700") } else { ("8", "600") };
      let at = format!("rotate({degrees} {x:.2} {y:.2})");
      html! {
        g {
          { line }
          text
            x={ f(x) }
            y={ f(y) }
            transform={ at }
            fill="white"
            font-size={ size }
            font-weight={ weight }
            text-anchor="middle"
            dominant-baseline="central"
          {
            { label }
          }
        }
      }
    })
    .collect();
  let card = html! { g { { marks } } };
  // The fixed index at the top, pointing down at the card.
  let index = format!("M0 {:.1} L-3.5 {:.1} L3.5 {:.1} Z", -CARD + 6.5, -CARD - 1., -CARD - 1.);

  let root = html! {
    svg
      class="size-28 shrink-0 self-center"
      viewBox="-50 -50 100 100"
      role="img"
      aria-label="Heading indicator"
    {
      circle r="47" fill={ FACE } {}
      { card.clone() }
      path d={ index } fill={ AMBER } {}
      // Fixed, from above, nose to the index.
      path
        d={ symbol }
        fill-rule="evenodd"
        fill={ AMBER }
      {}
      // Thin bezel.
      circle r="47" fill="none" stroke="#a1a1aa" stroke-opacity="0.55" stroke-width="1.6" {}
      circle r="49.2" fill="none" stroke="black" stroke-opacity="0.5" stroke-width="1.6" {}
    }
  };

  // Only touch the DOM when what's drawn changes.
  let last = Cell::new(String::new());
  fluid::create_effect(move || {
    let next = format!("rotate({:.2})", card_rotation(heading()));
    if next != last.take().as_str() {
      let _ = card.set_attribute("transform", &next);
    }
    last.set(next);
  });
  root
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn heading_card_turns_the_heading_to_the_top() {
    assert_eq!(card_rotation(0.), 0.);
    assert_eq!(card_rotation(90.), -90.);
    assert_eq!(card_rotation(270.), 90.);
    assert_eq!(card_rotation(180.), 180.);
    assert!((card_rotation(359.) - 1.).abs() < 1e-9);
    assert_eq!(card_rotation(f64::NAN), 0.);
    // Flying east, E (at 90° on the card) is turned to the top.
    let (x, y) = polar(CARD, 90. + card_rotation(90.));
    assert!(x.abs() < 1e-9 && y < 0., "{x}, {y}");
  }

  #[test]
  fn heading_card_ticks_and_labels() {
    let ticks = ticks();
    assert_eq!(ticks.len(), 72);
    let labels: Vec<String> = ticks.iter().filter_map(|t| t.label.clone()).collect();
    assert_eq!(labels, ["N", "3", "6", "E", "12", "15", "S", "21", "24", "W", "30", "33"]);
    let length = |d: u32| ticks.iter().find(|t| t.degrees == d).unwrap().length;
    assert!(length(10) > length(5));
    let (x, y) = polar(CARD, 90.);
    assert!((x - CARD).abs() < 1e-9 && y.abs() < 1e-9, "clockwise from the top");
  }
}
