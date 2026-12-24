//! Land cut and filled to what's built on it. See [`Grading`].

use nalgebra::Vector3;
use serde::{Deserialize, Serialize};

use super::Planet;

/// Land made level for something long and flat to lie on, in the planet's frame:
/// flat under it and a little past its edges, then in an S back to how it was, down
/// where it was lower and up where it was higher.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Grading {
  /// Where it's measured from, from the planet's centre (m).
  pub origin: [f64; 3],
  /// The ways across it, up from it and along it: units.
  pub axes: [[f64; 3]; 3],
  /// What to level, together. Along, it's level with the origin where that's above 0,
  /// and below goes round with the planet.
  pub flat: Vec<Plot>,
}

/// A rounded rectangle to level, and how it joins those before it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plot {
  /// From and to, across, then along (m).
  pub sides: [f64; 4],
  /// Radius (m) of its corners on its first side across, and on the other.
  pub round: [f64; 2],
  /// Radius (m) of the corners between it and those before.
  pub crook: f64,
}

impl Plot {
  /// How far (m) outside it a point is, 0 inside.
  fn past(&self, x: f64, z: f64) -> f64 {
    let [x0, x1, z0, z1] = self.sides;
    let round = self.round[(2. * x > x0 + x1) as usize];
    let (dx, dz) = ((x0 - x).max(x - x1) + round, (z0 - z).max(z - z1) + round);
    (dx.max(0.).hypot(dz.max(0.)) - round).max(0.)
  }

  /// How far (m) outside two of them a point is that's `a` outside one and `b` the
  /// other. Lines as far out all along it are rounded in the corner between
  /// them, by `crook` at the edge and by as much more as they're farther out: were it
  /// the nearer of the two, slopes from both would meet in a crease.
  fn join(a: f64, b: f64, crook: f64) -> f64 {
    // `c` out, the lines `c` from both are joined by an arc of radius `crook + c`,
    // whose middle is `crook + 2c` from both.
    let near = a.min(b);
    let (u, v) = (crook - a, crook - b);
    let (half, rest) = (2. * (u + v) - crook, u * u + v * v - crook * crook);
    let inside = half * half - 7. * rest;
    if near <= 0. || inside < 0. {
      return near.max(0.);
    }
    let c = (inside.sqrt() - half) / 7.;
    if a.max(b) < crook + 2. * c { c.clamp(0., near) } else { near }
  }
}

impl Grading {
  /// Level past the edges (m), before it slopes.
  const SHOULDER: f64 = 12.;
  /// How far (m) it takes to get to its slope from there.
  const EASE: f64 = 24.;
  /// How steep the slopes are then, and how far out (m) they'd be steeper by 1: gentle
  /// enough to drive up near the edge, and never so far out that they'd cut into a
  /// mountain farther off.
  const SLOPE: f64 = 0.2;
  const STEEPENS: f64 = 150.;
  /// How near the land as it was a slope starts to ease into it: a share of how far
  /// from level it could be by then, and at most this high (m).
  const SETTLE: (f64, f64) = (0.7, 30.);
  /// Farthest (m) past the edges any slope goes.
  const REACH: f64 = 300.;

  /// The height (m) above [`Planet::RADIUS`] of land at `dir` that was `natural`, on
  /// a mesh `spacing` radians apart. A coarser mesh is level farther out, by one of its
  /// triangles, or those over the edge would come up through what's built.
  pub(super) fn apply(&self, dir: Vector3<f32>, natural: f32, spacing: f32) -> f32 {
    let (dir, origin) = (dir.cast::<f64>().normalize(), Vector3::from(self.origin));
    let coarse = spacing as f64 * Planet::RADIUS as f64;
    let mut radius = origin.norm();
    let far = self.flat.iter().flat_map(|plot| plot.sides).fold(0f64, |far, v| far.max(v.abs())) * 1.5 + Self::REACH + coarse;
    if (dir * radius - origin).norm_squared() > far * far {
      return natural;
    }
    let [across, up, along] = self.axes.map(Vector3::from);
    // Where straight up from there meets the level: it leans, so up it is sideways too.
    let mut at = (0., 0.);
    for _ in 0..3 {
      let from = dir * radius - origin;
      at = (from.dot(&across), from.dot(&along));
      let level = -at.1.min(0.).powi(2) / (2. * Planet::RADIUS as f64);
      radius += (level - from.dot(&up)) / dir.dot(&up);
    }
    let past = self.flat.iter().fold(f64::MAX, |past, plot| Plot::join(past, plot.past(at.0, at.1), plot.crook));
    let edge = past - Self::SHOULDER - coarse;
    if edge > Self::REACH {
      return natural;
    }
    let edge = edge.max(0.);
    let sloping = (edge - Self::EASE).max(0.);
    let eased = edge.min(Self::EASE);
    // Farthest from level it may be here.
    let give = Self::SLOPE * (eased * eased / (2. * Self::EASE) + sloping) + sloping * sloping / (2. * Self::STEEPENS);
    let level = radius - Planet::RADIUS as f64;
    let off = natural as f64 - level;
    // The least of the two, but round where they cross.
    let settle = (Self::SETTLE.0 * give).min(Self::SETTLE.1).max(f64::MIN_POSITIVE);
    let close = (1. - (off.abs() - give).abs() / settle).max(0.);
    (level + off.signum() * (off.abs().min(give) - close * close * settle / 4.)) as f32
  }
}
