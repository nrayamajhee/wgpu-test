//! The key prompts over the car and the shuttle while the player can get in, or
//! stow the car or turn it back over: see [`Prompts`].

use nalgebra::Vector3;

use crate::game::{Craft, Hold, Player};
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
  /// Least size (m) of a key, and its least share of its distance, to be read
  /// from afar.
  const SIZE: (f64, f64) = (0.26, 0.042);

  /// How opaque an offer `off` the middle of the view is, `first` if it's the
  /// nearest to it.
  fn opacity(off: f64, first: bool) -> f64 {
    let (near, far) = Self::LOOKED_AT;
    let t = ((far - off) / (far - near)).clamp(0., 1.);
    let share = t * t * (3. - 2. * t) * if first { 1. } else { 0.25 };
    Self::DIM + (1. - Self::DIM) * share
  }

  /// The prompts `dt` (s) on, seen from `viewport`; with none on `offer`, the last
  /// ones fade out.
  pub fn update(&mut self, player: &Player, scene: &Scene, viewport: &Viewport, offer: bool, dt: f64) -> Vec<Sign> {
    let mut offers: Vec<(Lines, Vector3<f64>, f64)> = Vec::new();
    if offer {
      let Hold { stowed, ready } = player.hold(scene);
      for (i, offer) in player.offers(scene, viewport.eye_position(), viewport.forward()).iter().enumerate() {
        let lines: Lines = match offer.craft {
          Craft::Shuttle if ready && stowed => &[('F', "Enter"), ('X', "Drop car")],
          Craft::Shuttle if ready => &[('F', "Enter"), ('X', "Stow car")],
          Craft::Shuttle => &[('F', "Enter")],
          Craft::Vehicle if player.flippable(scene) => &[('Z', "Flip")],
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
      let size = Self::SIZE.0.max(Self::SIZE.1 * (at - viewport.eye_position().coords).norm());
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
