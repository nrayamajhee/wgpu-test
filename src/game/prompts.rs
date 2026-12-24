//! The key prompts over the car and the shuttle while the player can get in, or
//! stow the car or turn it back over: see [`Prompts`].

use nalgebra::Vector3;

use crate::game::{Craft, Hold, Player, Use};
use crate::renderer::{Sign, Viewport};
use crate::scene::Scene;

/// A craft in reach of the player on foot.
#[derive(Clone, Copy, Debug)]
pub struct Offer {
  pub craft: Craft,
  /// Where its prompt goes (world, m).
  pub at: Vector3<f64>,
  /// How far (rad) that is from the middle of the view; 0 with the craft itself
  /// there.
  pub off: f64,
}

impl Offer {
  /// How far (rad) off the middle of the view it can be and still be looked at:
  /// farther off its keys do nothing, and its prompt is dim.
  pub const AIM: f64 = 0.3;
}

/// Lines of a prompt: each a key and what it does.
type Lines = &'static [(char, &'static str)];

/// Shows what can be entered, brighter the nearer it is to the middle of the
/// view, and brightest the one that `F` would enter.
#[derive(Default)]
pub struct Prompts {
  /// Each prompt: where it was last, and how opaque it's now.
  shown: Vec<(Lines, Vector3<f64>, f64)>,
}

impl Prompts {
  /// Opacity of one that isn't looked at.
  const DIM: f64 = 0.3;
  /// How far (rad) off the middle of the view one is still at its brightest, and
  /// from where it's dim.
  const LOOKED_AT: (f64, f64) = (0.2, Offer::AIM);
  /// Rate (1/s) at which they brighten and fade.
  const RATE: f64 = 10.;
  /// Font size (px) of the keys and what they do, from near or far: as the page's own text.
  const TEXT: f64 = 14.;

  /// How opaque an offer `off` the middle of the view is, `first` if it's the
  /// nearest to it.
  fn opacity(off: f64, first: bool) -> f64 {
    let (near, far) = Self::LOOKED_AT;
    let t = ((far - off) / (far - near)).clamp(0., 1.);
    let share = t * t * (3. - 2. * t) * if first { 1. } else { 0.25 };
    Self::DIM + (1. - Self::DIM) * share
  }

  /// The prompts `dt` (s) on, seen from `viewport`; with none on `offer`, the last
  /// ones fade out. `door` is where the hangar door's goes, if it can be worked, and
  /// whether it's open.
  pub fn update(&mut self, player: &Player, scene: &Scene, viewport: &Viewport, offer: bool, door: Option<(Vector3<f64>, bool)>, dt: f64) -> Vec<Sign> {
    let mut offers: Vec<(Lines, Vector3<f64>, f64)> = Vec::new();
    if offer {
      let Hold { stowed, ready } = player.hold(scene);
      let ready = ready && player.usable(scene) != Some(Use::Door);
      for (i, offer) in player.offers(scene, viewport.eye_position(), viewport.forward()).iter().enumerate() {
        let lines: Lines = match offer.craft {
          Craft::Shuttle if ready && stowed => &[('F', "Enter"), ('E', "Drop car")],
          Craft::Shuttle if ready => &[('F', "Enter"), ('E', "Stow car")],
          Craft::Shuttle => &[('F', "Enter")],
          Craft::Vehicle if player.flippable(scene) => &[('E', "Flip")],
          // Nothing to do with it till it lies still.
          Craft::Vehicle if player.overturned(scene) => continue,
          Craft::Vehicle => &[('F', "Enter"), ('G', "Customize")],
        };
        offers.push((lines, offer.at, Self::opacity(offer.off, i == 0)));
      }
      // From the seat, wherever the driver looks.
      if let Some(at) = player.stuck(scene) {
        let lines: Lines = match player.tips_back(scene) {
          Some(way) if way > 0. => &[('D', "Tip back"), ('F', "Get out to flip")],
          Some(_) => &[('A', "Tip back"), ('F', "Get out to flip")],
          None => &[('F', "Get out to flip")],
        };
        offers.push((lines, at, 1.));
      }
      match player.usable(scene) {
        Some(Use::Door) => offers.extend(door.map(|(at, open)| {
          let lines: Lines = if open { &[('E', "Close door")] } else { &[('E', "Open door")] };
          (lines, at, 1.)
        })),
        // From the seat, which is in the way of looking at it.
        Some(Use::Hold) if player.in_shuttle() => offers.extend(player.over_shuttle(scene).map(|at| {
          let lines: Lines = if player.vehicle().stowed() { &[('E', "Drop car")] } else { &[('E', "Stow car")] };
          (lines, at, 1.)
        })),
        _ => {}
      }
    }
    for &(lines, at, opacity) in &offers {
      let Some(shown) = self.shown.iter_mut().find(|shown| shown.0 == lines) else {
        self.shown.push((lines, at, 0.));
        continue;
      };
      shown.1 = at;
      shown.2 += (opacity - shown.2) * (1. - (-Self::RATE * dt).exp());
    }
    self.shown.retain_mut(|(lines, _, opacity)| {
      let offered = offers.iter().any(|offer| offer.0 == *lines);
      if !offered {
        *opacity *= (-Self::RATE * dt).exp();
      }
      offered || *opacity > 0.01
    });
    let (right, up) = (viewport.right(), viewport.right().cross(&viewport.forward()));
    let sign = |&(lines, at, opacity): &(Lines, Vector3<f64>, f64)| {
      // By depth into the view, which is what makes things look smaller.
      let depth = (at - viewport.eye_position().coords).dot(&viewport.forward()).max(0.);
      let size = Self::TEXT / Sign::TEXT * viewport.metres_per_pixel(depth);
      let lines = lines.iter().map(|&(key, does)| (Some(key), does.to_owned())).collect();
      Sign { lines, at, right, up, size, opacity }
    };
    self.shown.iter().map(sign).collect()
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn what_is_looked_at_is_brightest() {
    assert_eq!(Prompts::opacity(0., true), 1.);
    assert_eq!(Prompts::opacity(1.5, true), Prompts::DIM);
    let steps: Vec<f64> = (0..8).map(|i| Prompts::opacity(i as f64 * 0.1, true)).collect();
    assert!(steps.windows(2).all(|pair| pair[0] >= pair[1]), "{steps:?}");
    assert!(Prompts::opacity(0.1, false) < 0.5, "only one stands out");
  }
}
