//! A Cessna-style attitude indicator (artificial horizon) for the flight
//! panel. See [`attitude_indicator`].

use std::cell::Cell;
use std::sync::atomic::{AtomicU32, Ordering};

use fluid_macro::html;
use web_sys::Element;

/// Dial units (the dial is 100 across, centred on 0) per degree of pitch:
/// ±25° reaches the ladder's edge.
const PX_PER_DEGREE: f64 = 1.4;
/// Pitch shown at most either way (degrees): past it the ladder stops
/// moving, a sliver of sky or ground still showing at the edge.
const PITCH_LIMIT: f64 = 25.;
/// Radius of the ball, the circle everything is clipped to.
const BALL: f64 = 47.;
/// Radius the pitch ladder is clipped to, inside the bank scale.
const LADDER: f64 = 37.;
/// Radius of the bank scale's arc; its ticks go out from it.
const ARC: f64 = 40.;

/// Sky-half fill color.
const SKY: &str = "#3a6a94";
/// Ground-half fill color.
const GROUND: &str = "#71502f";
/// The miniature airplane and sky pointer.
const AMBER: &str = "#f5b23d";

/// A line of the pitch ladder.
#[derive(Debug, Clone, PartialEq)]
struct Rung {
  /// Pitch it marks (degrees, positive above the horizon).
  degrees: i32,
  /// Where it sits on the ball, level and centred (dial units, down
  /// positive, as SVG's y).
  y: f64,
  /// Half its length.
  half_width: f64,
  /// Labelled with its pitch, every 10°.
  labelled: bool,
}

/// The pitch ladder: a short line every 5° and a longer, labelled one every
/// 10°, up to [`PITCH_LIMIT`] above and below the horizon.
fn ladder() -> Vec<Rung> {
  let limit = PITCH_LIMIT as i32;
  (-limit..=limit)
    .step_by(5)
    .filter(|&d| d != 0)
    .map(|degrees| {
      let labelled = degrees % 10 == 0;
      Rung {
        degrees,
        y: -f64::from(degrees) * PX_PER_DEGREE,
        half_width: if labelled { 10. } else { 5. },
        labelled,
      }
    })
    .collect()
}

/// The pitch shown: `pitch` (degrees) held within [`PITCH_LIMIT`]; level if
/// it isn't a number.
fn shown_pitch(pitch: f64) -> f64 {
  if pitch.is_nan() {
    0.
  } else {
    pitch.clamp(-PITCH_LIMIT, PITCH_LIMIT)
  }
}

/// How far the ball moves down the dial (dial units, along the horizon's
/// up) for `pitch` (degrees): nose up moves the horizon down.
fn pitch_offset(pitch: f64) -> f64 {
  shown_pitch(pitch) * PX_PER_DEGREE
}

/// How far the ball turns (degrees, SVG's sense: clockwise on screen) for
/// `bank` (degrees, right wing down positive): against the bank, so right
/// wing down tilts the horizon's right side up. Within `(-180, 180]`; `0` if
/// non-finite.
fn horizon_rotation(bank: f64) -> f64 {
  if !bank.is_finite() {
    return 0.;
  }
  let turn = (-bank + 180.).rem_euclid(360.) - 180.;
  if turn == -180. {
    180.
  } else {
    turn
  }
}

/// The ball's (and ladder's) `transform`: moved for pitch, then turned for
/// bank about the dial's centre.
fn ball_transform(pitch: f64, bank: f64) -> String {
  format!(
    "rotate({:.2}) translate(0 {:.2})",
    horizon_rotation(bank),
    pitch_offset(pitch)
  )
}

/// The sky pointer's `transform`: turned with the ball.
fn pointer_transform(bank: f64) -> String {
  format!("rotate({:.2})", horizon_rotation(bank))
}

/// A tick of the fixed bank scale.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Tick {
  /// Bank it marks (degrees from the top, clockwise).
  degrees: f64,
  /// How far it reaches out from the arc (dial units).
  length: f64,
}

/// The bank scale's ticks, each side: short at 10° and 20°, long at 30° and
/// 60°, small at 45°. 0° is the triangle.
fn bank_ticks() -> Vec<Tick> {
  [(10., 3.5), (20., 3.5), (30., 6.5), (45., 2.5), (60., 6.5)]
    .into_iter()
    .flat_map(|(degrees, length)| {
      [
        Tick {
          degrees: -degrees,
          length,
        },
        Tick { degrees, length },
      ]
    })
    .collect()
}

/// The point `radius` out from the centre, `degrees` clockwise from the top.
fn polar(radius: f64, degrees: f64) -> (f64, f64) {
  let a = degrees.to_radians();
  (radius * a.sin(), -radius * a.cos())
}

/// Keeps ids unique when there's more than one indicator.
static NEXT_ID: AtomicU32 = AtomicU32::new(0);

/// A Cessna-style attitude indicator, an inline SVG that fills its box
/// (`size-28` here): a sky-and-ground ball with a pitch ladder (a line every
/// 5°, labelled every 10°) that moves with `pitch` and turns against `bank`
/// (both degrees; pitch nose up, bank right wing down, as
/// [`Telemetry`](crate::game::flight::Telemetry)'s), a fixed bank scale at the
/// top (10°, 20°, 30°, 45°, 60°) read by a sky pointer that turns with the
/// ball, and the fixed amber miniature airplane in the middle. Pitch shows up
/// to ±25°.
///
/// Each change sets two `transform`s (the ball and the pointer), and only
/// when they change; nothing is rebuilt.
pub fn attitude_indicator(
  pitch: impl Fn() -> f64 + 'static,
  bank: impl Fn() -> f64 + 'static,
) -> Element {
  let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
  let (ball_clip, ladder_clip) = (format!("ai-ball-{id}"), format!("ai-ladder-{id}"));
  let ball_url = format!("url(#{ball_clip})");
  let ladder_url = format!("url(#{ladder_clip})");
  let (ball_r, ladder_r) = (BALL.to_string(), LADDER.to_string());

  let rungs: Vec<Element> = ladder()
    .into_iter()
    .map(|rung| {
      let (y, x1, x2) = (format!("{:.2}", rung.y), format!("{}", -rung.half_width), format!("{}", rung.half_width));
      let line = html! { line x1={ x1 } x2={ x2 } y1={ y.clone() } y2={ y.clone() } stroke="white" stroke-opacity="0.85" stroke-width="0.9" {} };
      if !rung.labelled {
        return line;
      }
      let label = rung.degrees.abs().to_string();
      let (left, right) = (format!("{}", -rung.half_width - 5.), format!("{}", rung.half_width + 5.));
      html! {
        g {
          { line }
          text x={ left } y={ y.clone() } fill="white" fill-opacity="0.85" font-size="6" text-anchor="middle" dominant-baseline="central" { { label.clone() } }
          text x={ right } y={ y } fill="white" fill-opacity="0.85" font-size="6" text-anchor="middle" dominant-baseline="central" { { label } }
        }
      }
    })
    .collect();

  let ticks: Vec<Element> = bank_ticks()
    .into_iter()
    .map(|tick| {
      let ((x1, y1), (x2, y2)) = (polar(ARC, tick.degrees), polar(ARC + tick.length, tick.degrees));
      let f = |v: f64| format!("{v:.2}");
      let width = if tick.length > 5. { "1.4" } else { "1" };
      html! { line x1={ f(x1) } y1={ f(y1) } x2={ f(x2) } y2={ f(y2) } stroke="white" stroke-width={ width } {} }
    })
    .collect();
  let ((ax, ay), (bx, by)) = (polar(ARC, -60.), polar(ARC, 60.));
  let arc = format!("M{ax:.2} {ay:.2} A{ARC} {ARC} 0 0 1 {bx:.2} {by:.2}");
  // The fixed index at 0°, pointing down at the sky pointer.
  let index = format!(
    "M0 {:.1} L-3.5 {:.1} L3.5 {:.1} Z",
    -ARC - 0.5,
    -ARC - 6.5,
    -ARC - 6.5
  );
  // The sky pointer, pointing up at the scale.
  let pointer_path = format!(
    "M0 {:.1} L-3.5 {:.1} L3.5 {:.1} Z",
    -ARC + 0.5,
    -ARC + 6.,
    -ARC + 6.
  );

  let sky = html! { rect x="-150" y="-150" width="300" height="150" fill={ SKY } {} };
  let ground = html! { rect x="-150" y="0" width="300" height="150" fill={ GROUND } {} };
  let ball = html! {
    g {
      { sky }
      { ground }
      line x1="-150" x2="150" y1="0" y2="0" stroke="white" stroke-width="1.2" {}
    }
  };
  let rungs = html! { g { { rungs } } };
  let pointer = html! { path d={ pointer_path } fill={ AMBER } {} };

  let root = html! {
    svg
      class="size-28 shrink-0 self-center"
      viewBox="-50 -50 100 100"
      role="img"
      aria-label="Attitude indicator: pitch and bank"
    {
      defs {
        clipPath id={ ball_clip } { circle r={ ball_r.clone() } {} }
        clipPath id={ ladder_clip } { circle r={ ladder_r } {} }
      }
      g clip-path={ ball_url } {
        { ball.clone() }
        g clip-path={ ladder_url } { { rungs.clone() } }
        // Fixed bank scale.
        path d={ arc } fill="none" stroke="white" stroke-opacity="0.9" stroke-width="1" {}
        { ticks }
        path d={ index } fill="white" {}
        { pointer.clone() }
        // Fixed miniature airplane: gull wings and a centre dot.
        path
          d="M-25 0 H-10 L-5 4.5 M25 0 H10 L5 4.5"
          fill="none"
          stroke={ AMBER }
          stroke-width="2.6"
          stroke-linecap="round"
          stroke-linejoin="round"
        {}
        circle r="2.1" fill={ AMBER } {}
      }
      // Thin bezel.
      circle r={ ball_r } fill="none" stroke="#a1a1aa" stroke-opacity="0.55" stroke-width="1.6" {}
      circle r="49.2" fill="none" stroke="black" stroke-opacity="0.5" stroke-width="1.6" {}
    }
  };

  // Only touch the DOM when what's drawn changes.
  let (last_ball, last_pointer) = (Cell::new(String::new()), Cell::new(String::new()));
  fluid::create_effect(move || {
    let (p, b) = (pitch(), bank());
    let next = ball_transform(p, b);
    if next != last_ball.take().as_str() {
      let _ = ball.set_attribute("transform", &next);
      let _ = rungs.set_attribute("transform", &next);
    }
    last_ball.set(next);
    let next = pointer_transform(b);
    if next != last_pointer.take().as_str() {
      let _ = pointer.set_attribute("transform", &next);
    }
    last_pointer.set(next);
  });
  root
}

#[cfg(test)]
mod tests {
  use super::*;

  /// Where the ball's transform puts the ball point `(x, y)` on the dial:
  /// translated, then rotated (SVG's sense, y down).
  fn on_dial(pitch: f64, bank: f64, (x, y): (f64, f64)) -> (f64, f64) {
    let y = y + pitch_offset(pitch);
    let a = horizon_rotation(bank).to_radians();
    (x * a.cos() - y * a.sin(), x * a.sin() + y * a.cos())
  }

  #[test]
  fn attitude_pitch_up_moves_the_horizon_down() {
    assert_eq!(pitch_offset(0.), 0.);
    assert!(
      pitch_offset(10.) > 0.,
      "nose up: the horizon goes down the dial (y down)"
    );
    assert!(pitch_offset(-10.) < 0.);
    let (_, y) = on_dial(10., 0., (0., 0.));
    assert!((y - 10. * PX_PER_DEGREE).abs() < 1e-9);
  }

  #[test]
  fn attitude_pitch_is_clamped_for_display() {
    assert_eq!(shown_pitch(80.), PITCH_LIMIT);
    assert_eq!(shown_pitch(-90.), -PITCH_LIMIT);
    assert_eq!(shown_pitch(f64::NAN), 0.);
    assert_eq!(pitch_offset(90.), pitch_offset(PITCH_LIMIT));
    // At the limit the horizon stays on the ball.
    assert!(pitch_offset(90.) < BALL);
  }

  #[test]
  fn attitude_right_wing_down_lifts_the_horizons_right_side() {
    assert!(horizon_rotation(30.) < 0., "counter-clockwise on screen");
    let (x, y) = on_dial(0., 30., (20., 0.));
    assert!(
      x > 0. && y < 0.,
      "the horizon's right end goes up: {x}, {y}"
    );
    let (x, y) = on_dial(0., -30., (20., 0.));
    assert!(
      x > 0. && y > 0.,
      "left wing down: right end goes down: {x}, {y}"
    );
    // The sky pointer turns the same way, so it leans left of the index.
    assert_eq!(pointer_transform(30.), "rotate(-30.00)");
  }

  #[test]
  fn attitude_bank_rotation_wraps() {
    assert_eq!(horizon_rotation(0.), 0.);
    assert_eq!(horizon_rotation(180.), 180.);
    assert_eq!(horizon_rotation(-180.), 180.);
    assert!((horizon_rotation(190.) - 170.).abs() < 1e-9);
    assert_eq!(horizon_rotation(f64::NAN), 0.);
    assert_eq!(
      ball_transform(10., 30.),
      "rotate(-30.00) translate(0 14.00)"
    );
  }

  #[test]
  fn attitude_ladder_ticks() {
    let rungs = ladder();
    let degrees: Vec<i32> = rungs.iter().map(|r| r.degrees).collect();
    assert_eq!(degrees, vec![-25, -20, -15, -10, -5, 5, 10, 15, 20, 25]);
    let ten = rungs.iter().find(|r| r.degrees == 10).unwrap();
    let five = rungs.iter().find(|r| r.degrees == 5).unwrap();
    assert!(ten.labelled && !five.labelled);
    assert!(ten.half_width > five.half_width);
    assert!(ten.y < 0., "nose-up lines are above the horizon (sky)");
    assert!((ten.y + 10. * PX_PER_DEGREE).abs() < 1e-9);
    // Level, every line fits in the ladder's circle.
    assert!(rungs.iter().all(|r| r.y.hypot(r.half_width) <= LADDER));
  }

  #[test]
  fn attitude_bank_scale_ticks() {
    let ticks = bank_ticks();
    let mut at: Vec<f64> = ticks.iter().map(|t| t.degrees).collect();
    at.sort_by(f64::total_cmp);
    assert_eq!(
      at,
      vec![-60., -45., -30., -20., -10., 10., 20., 30., 45., 60.]
    );
    let length = |d: f64| ticks.iter().find(|t| t.degrees == d).unwrap().length;
    assert!(length(30.) > length(20.) && length(60.) > length(10.) && length(45.) < length(10.));
    let (x, y) = polar(ARC, 90.);
    assert!(
      (x - ARC).abs() < 1e-9 && y.abs() < 1e-9,
      "clockwise from the top"
    );
  }
}
