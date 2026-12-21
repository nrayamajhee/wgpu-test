//! Camera flight between two bodies. See [`TargetFlight`].

use std::f64::consts::PI;

use nalgebra::{Point3, Unit, UnitQuaternion, Vector3};

use super::Viewport;

/// A camera flight from orbiting one body to orbiting another, both ways.
///
/// The camera first turns to the body it's going to, once, and then looks at it
/// all the way. Meanwhile the eye swings around the first body until it's
/// between the two, crosses over, and swings around the second into place. It
/// never comes closer to either than it is at that end, so it can't pass through
/// one, wherever they are. It speeds up as it gets away and slows down as it
/// gets near. All turns are quaternion rotations, eased in and out.
pub struct TargetFlight {
  from: Viewport,
  to: Viewport,
  /// Time the eye takes to cross, and the camera to turn (s).
  seconds: (f64, f64),
  /// Where the eye is: 0 at `from`, 1 at `to`.
  progress: f64,
  /// What the camera looks at: 0 for the first body, 1 for the second.
  facing: f64,
  /// Which way round the camera turns between the bodies: 1 or −1.
  way: f64,
}

impl TargetFlight {
  /// Time to cross straight from one body to the other (s), and what swinging
  /// half around one adds.
  const CROSS: (f64, f64) = (3.7, 1.6);
  /// Shortest time to turn to the other body (s), and what half a turn adds.
  const TURN: (f64, f64) = (0.9, 1.7);

  /// Flight between the bodies `from` and `to` look at, starting at `from`.
  pub fn new(from: Viewport, to: Viewport) -> Self {
    let across = to.target_position() - from.target_position();
    let swings = (from.eye_position() - from.target_position()).angle(&across)
      + (to.eye_position() - to.target_position()).angle(&-across);
    let cross = Self::CROSS.0 + Self::CROSS.1 * swings / PI;
    Self { from, to, seconds: (cross, 0.), progress: 0., facing: 0., way: 1. }.plan_turn()
  }

  /// The same flight, but starting at `to`, for going back.
  pub fn at_end(mut self) -> Self {
    (self.progress, self.facing) = (1., 1.);
    self.plan_turn()
  }

  /// Picks the shorter way round to turn from here, and the time for it.
  fn plan_turn(mut self) -> Self {
    let (_, [first, second]) = self.views(self.progress);
    let turn = first.inverse() * second;
    self.way = if turn.w < 0. { -1. } else { 1. };
    self.seconds.1 = Self::TURN.0 + Self::TURN.1 * turn.angle() / PI;
    self
  }

  /// Moves on by `dt` seconds, toward `to` or back toward `from`. It can turn
  /// back at any time.
  pub fn advance(&mut self, dt: f64, forward: bool) {
    let turn = dt / self.seconds.1;
    self.facing = (self.facing + if forward { turn } else { -turn }).clamp(0., 1.);
    // It only moves toward what it looks at, so it slows down to turn back.
    let speed = 2. * smooth(self.facing) - 1.;
    self.progress = (self.progress + speed * dt / self.seconds.0).clamp(0., 1.);
  }

  /// The view it ends with, once it's at either end.
  pub fn arrived(&self) -> Option<&Viewport> {
    match (self.progress, self.facing) {
      (p, f) if p <= 0. && f <= 0. => Some(&self.from),
      (p, f) if p >= 1. && f >= 1. => Some(&self.to),
      _ => None,
    }
  }

  /// Moves `viewport` to where the flight is now.
  pub fn apply(&self, viewport: &mut Viewport) {
    let (eye, rotation) = self.pose();
    let (forward, up) = (rotation * Vector3::z(), rotation * Vector3::y());
    // What it looks at only sets the orbit, which isn't used in flight.
    let distance = (self.from.target_position() - self.from.eye_position()).norm();
    viewport.set_look_at(eye, eye + forward * distance, up);
  }

  /// Eye and orientation (looking along +Z, up along +Y) now.
  fn pose(&self) -> (Point3<f64>, UnitQuaternion<f64>) {
    let (eye, [first, second]) = self.views(self.progress);
    // Keeps turning the same way where the two views are opposite, instead of
    // jumping to the other way round when that becomes shorter.
    let turn = (first.inverse() * second).into_inner() * self.way;
    let angle = 2. * turn.imag().norm().atan2(turn.w);
    let turn = Unit::try_new(turn.imag(), 1e-9)
      .map_or(UnitQuaternion::identity(), |axis| UnitQuaternion::from_axis_angle(&axis, angle * smooth(self.facing)));
    (eye, first * turn)
  }

  /// Eye at `progress`, and the orientations that look at each body from there.
  fn views(&self, progress: f64) -> (Point3<f64>, [UnitQuaternion<f64>; 2]) {
    let (a, b) = (self.from.target_position(), self.to.target_position());
    let (rel_a, rel_b) = (self.from.eye_position() - a, self.to.eye_position() - b);
    let (near_a, near_b) = (rel_a.norm(), rel_b.norm());
    let half = (b - a).norm() / 2.;
    let across = (b - a) / (2. * half);
    let swing_a = Self::swing(rel_a / near_a, across, self.from.up());
    let swing_b = Self::swing(-across, rel_b / near_b, self.to.up());
    // Looking at each body from halfway.
    let (back, ahead) = (swing_a * Self::orientation(&self.from), swing_b.inverse() * Self::orientation(&self.to));

    // Distance grows evenly on a log scale up to halfway, then shrinks.
    let (grow, shrink) = ((half / near_a).ln().max(1e-3), (half / near_b).ln().max(1e-3));
    let along = smooth(progress) * (grow + shrink);
    // Swinging starts and ends gently halfway. Near the bodies, `smooth` sees to it.
    let swung = |x: f64| x * x * (2. - x);
    if along < grow {
      let orbit = swing_a.powf(1. - swung(1. - along / grow));
      let eye = a + orbit * rel_a * along.exp();
      let aim = Self::swing(across, (b - eye).normalize(), self.from.up());
      (eye, [orbit * swing_a.inverse() * back, aim * ahead])
    } else {
      let orbit = swing_b.powf(swung((along - grow) / shrink));
      let eye = b - orbit * across * near_b * (grow + shrink - along).exp();
      let aim = Self::swing(-across, (a - eye).normalize(), self.to.up());
      (eye, [aim * back, orbit * ahead])
    }
  }

  /// The turn that takes direction `from` to `to`; around `up` if they're opposite.
  fn swing(from: Vector3<f64>, to: Vector3<f64>, up: Vector3<f64>) -> UnitQuaternion<f64> {
    UnitQuaternion::rotation_between(&from, &to)
      .unwrap_or_else(|| UnitQuaternion::from_axis_angle(&Unit::new_normalize(up), PI))
  }

  fn orientation(view: &Viewport) -> UnitQuaternion<f64> {
    UnitQuaternion::face_towards(&(view.target_position() - view.eye_position()), &view.up())
  }
}

/// Eases `x` from 0 to 1 in and out.
fn smooth(x: f64) -> f64 {
  let x = x.clamp(0., 1.);
  x * x * x * (x * (x * 6. - 15.) + 10.)
}

#[cfg(test)]
mod tests {
  use super::*;

  const A: Point3<f64> = Point3::new(0., -6388., 0.);
  const B: Point3<f64> = Point3::new(90_000., 120_000., 70_000.);

  fn view(target: Point3<f64>, direction: Vector3<f64>, distance: f64) -> Viewport {
    let mut view = Viewport::for_tests();
    view.set_look_at(target + direction.normalize() * distance, target, Vector3::new(0.1, 1., 0.2));
    view
  }

  #[test]
  fn it_flies_smoothly_between_bodies_without_passing_through_them() {
    let across = (B - A).normalize();
    let side = across.cross(&Vector3::y()).normalize();
    // Starting and ending in front of, beside and right behind the bodies.
    let around = [across, -across, side, -across + side * 0.01, side - across * 0.5];
    const DT: f64 = 1. / 120.;
    for from in around {
      for to in around {
        for there in [true, false] {
          let mut flight = TargetFlight::new(view(A, from, 16_000.), view(B, to, 4_400.));
          if !there {
            flight = flight.at_end();
          }
          let goal = if there { B } else { A };
          let (mut before, mut off, mut fastest, mut seconds) = (flight.pose(), f64::MAX, 0f64, 0.);
          let in_place = |pose: (Point3<f64>, UnitQuaternion<f64>), view: &Viewport| {
            assert!((pose.0 - view.eye_position()).norm() < 1., "starts and ends in place");
            assert!((pose.1 * Vector3::z()).angle(&view.forward()) < 1e-2 && (pose.1 * Vector3::y()).angle(&view.up()) < 1e-2);
          };
          in_place(before, if there { &flight.from } else { &flight.to });
          while seconds == 0. || flight.arrived().is_none() {
            flight.advance(DT, there);
            seconds += DT;
            let now = flight.pose();
            let (to_a, to_b) = ((now.0 - A).norm(), (now.0 - B).norm());
            assert!(to_a > 15_900. && to_b > 4_350., "too close at {seconds}: {to_a} {to_b}");
            let step = (now.0 - before.0).norm() / to_a.min(to_b);
            assert!(step < 0.07, "jumps at {seconds}: {step}");
            fastest = fastest.max(now.1.angle_to(&before.1).to_degrees() / DT);
            // It turns to where it's going once, and then keeps looking at it.
            let aim = (now.1 * Vector3::z()).angle(&(goal - now.0)).to_degrees();
            assert!(aim < off + 0.5, "turns away at {seconds}: {off}° to {aim}°");
            assert!(aim < 91. || (now.0 - before.0).norm() < 1., "flies off at {seconds} before turning: {aim}°");
            assert!(aim < 0.2 || seconds < 2.7, "looks away at {seconds}: {aim}°");
            (before, off) = (now, aim);
          }
          in_place(before, if there { &flight.to } else { &flight.from });
          assert!(fastest < 200., "spins: {fastest}°/s");
          assert!((4.0..8.5).contains(&seconds), "takes {seconds} s");
        }
      }
    }
  }

  #[test]
  fn it_can_turn_back_midway() {
    let mut flight = TargetFlight::new(view(A, Vector3::z(), 16_000.), view(B, Vector3::x(), 4_400.));
    let run = |flight: &mut TargetFlight, seconds: f64, forward| {
      for _ in 0..(seconds * 100.) as usize {
        flight.advance(0.01, forward);
      }
    };
    run(&mut flight, 3., true);
    assert!(flight.arrived().is_none());
    run(&mut flight, 1., false);
    assert!(flight.arrived().is_none());
    run(&mut flight, 7., false);
    assert_eq!(flight.arrived().unwrap().target_position(), A);
    let mut back = TargetFlight::new(view(A, Vector3::z(), 16_000.), view(B, Vector3::x(), 4_400.)).at_end();
    assert_eq!(back.arrived().unwrap().target_position(), B);
    run(&mut back, 9., false);
    assert_eq!(back.arrived().unwrap().target_position(), A);
  }
}
