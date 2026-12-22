//! Camera flight between two bodies. See [`TargetFlight`].

use std::f64::consts::PI;

use nalgebra::{Point3, Unit, UnitQuaternion, Vector3};

use super::Viewport;

/// A camera flight from orbiting one body to orbiting another, both ways.
///
/// The camera first turns to the body it's going to, once, and then looks at
/// its centre all the way, tipping into the view at the end only close to it
/// (a view level behind a shuttle, say). Turning away from a view that looks
/// out over the ground, the horizon stays level. Meanwhile the eye swings
/// around the first body until it's between the two, crosses over, and swings
/// around the second, easing off to come straight in to the view. It never
/// comes closer to either than it is at that end, so it can't pass through
/// one, wherever they are. It speeds up as it gets away and slows down as it
/// gets near. All turns are quaternion rotations, eased in and out.
pub struct TargetFlight {
  /// Starting viewport.
  from: Viewport,
  /// Destination viewport.
  to: Viewport,
  /// World centres (m) of the start and destination bodies to keep clear of.
  bodies: (Point3<f64>, Point3<f64>),
  /// Durations (s): `(crossing, turn)`.
  seconds: (f64, f64),
  /// Eye position along the path: `0.0` at `from`, `1.0` at `to`.
  progress: f64,
  /// Camera aim blend: `0.0` toward the first body, `1.0` toward the second.
  facing: f64,
  /// Sign (`1.0` or `-1.0`) locking the shorter turn direction between bodies.
  way: f64,
}

impl TargetFlight {
  /// Time to cross straight from one body to the other (s), and what swinging
  /// half around one adds.
  const CROSS: (f64, f64) = (3.7, 1.8);
  /// Shortest time to turn to the other body (s), and what half a turn adds.
  const TURN: (f64, f64) = (0.9, 1.7);
  /// The part of each half's time the eye swings round its body in, from
  /// halfway: the rest it goes straight out from (in to) the view.
  const SWINGING: f64 = 0.85;
  /// How many times its distance from what it looks at the eye is from a view
  /// when it starts tipping from the body's centre into it.
  const TIP: f64 = 1000.;

  /// Flight between the bodies `from` and `to` look at, starting at `from`.
  #[cfg(test)]
  pub fn new(from: Viewport, to: Viewport) -> Self {
    let bodies = (from.target_position(), to.target_position());
    Self::between(from, bodies.0, to, bodies.1)
  }

  /// Flight from `from`, by the body at `a`, to `to`, by the body at `b`,
  /// whatever the views look at: say, from beside a shuttle on a planet,
  /// keeping clear of the planet (`a` its centre), to the moon. It starts and
  /// ends with the views as they are, and keeps its distance from the bodies.
  pub fn between(from: Viewport, a: Point3<f64>, to: Viewport, b: Point3<f64>) -> Self {
    let across = b - a;
    let swings = (from.eye_position() - a).angle(&across) + (to.eye_position() - b).angle(&-across);
    let cross = Self::CROSS.0 + Self::CROSS.1 * swings / PI;
    Self { from, to, bodies: (a, b), seconds: (cross, 0.), progress: 0., facing: 0., way: 1. }.plan_turn()
  }

  /// The same flight, but starting at `to`, for going back.
  #[cfg(test)]
  pub fn at_end(mut self) -> Self {
    (self.progress, self.facing) = (1., 1.);
    self.plan_turn()
  }

  /// Picks the shorter way round to turn from here, and the time for it.
  fn plan_turn(mut self) -> Self {
    let (_, [first, second], _) = self.views(self.progress);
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
    let (eye, [first, second], level) = self.views(self.progress);
    // Keeps turning the same way where the two views are opposite, instead of
    // jumping to the other way round when that becomes shorter.
    let turn = (first.inverse() * second).into_inner() * self.way;
    let angle = 2. * turn.imag().norm().atan2(turn.w);
    let turn = Unit::try_new(turn.imag(), 1e-9)
      .map_or(UnitQuaternion::identity(), |axis| UnitQuaternion::from_axis_angle(&axis, angle * smooth(self.facing)));
    // The ground's up where it starts, straight away from the body, if it
    // starts looking out over it (behind a shuttle, say), not down at it.
    let ground = (self.from.eye_position() - self.bodies.0).normalize();
    let over = smooth((self.from.forward().cross(&ground).norm() - 0.3) / 0.4);
    (eye, Self::level(first * turn, ground, level * over))
  }

  /// Eye at `progress`, the orientations that look at each body from there,
  /// and how level with the start's horizon the camera's kept.
  ///
  /// Away from the ends both look at the bodies' centres. A view that looks
  /// elsewhere (say, level behind a shuttle) is tipped to the body's centre as
  /// it leaves, and back as it comes in, close to it ([`Self::TIP`]). The turn
  /// to the far body keeps the horizon of where it starts level, and its
  /// up comes round to the far view's only on the way. The eye swings round
  /// each body away from it, easing off to go straight out from and in to
  /// the views.
  fn views(&self, progress: f64) -> (Point3<f64>, [UnitQuaternion<f64>; 2], f64) {
    let (a, b) = self.bodies;
    let (rel_a, rel_b) = (self.from.eye_position() - a, self.to.eye_position() - b);
    let (near_a, near_b) = (rel_a.norm(), rel_b.norm());
    let half = (b - a).norm() / 2.;
    let across = (b - a) / (2. * half);
    let swing_a = Self::swing(rel_a / near_a, across, self.from.up());
    let swing_b = Self::swing(-across, rel_b / near_b, self.to.up());
    let (from_at, from_tip) = Self::at_body(&self.from, a);
    let (to_at, to_tip) = Self::at_body(&self.to, b);
    // Looking at each body from halfway.
    let (back, ahead) = (swing_a * from_at, swing_b.inverse() * to_at);

    // Distance grows evenly on a log scale up to halfway, then shrinks.
    let (grow, shrink) = ((half / near_a).ln().max(1e-3), (half / near_b).ln().max(1e-3));
    let along = smooth(progress) * (grow + shrink);
    // Swings around a body happen away from it, spread evenly over the time
    // between leaving (arriving) and halfway, so a long one doesn't whip
    // round where the eye moves fastest.
    let halfway = unsmooth(grow / (grow + shrink));
    let swung = |x: f64| {
      let x = (x / Self::SWINGING).clamp(0., 1.);
      x * x * (3. - 2. * x)
    };
    let (eye, first, second) = if along < grow {
      let orbit = swing_a.powf(1. - swung(1. - progress / halfway));
      let eye = a + orbit * rel_a * along.exp();
      let aim = Self::swing(across, (b - eye).normalize(), self.from.up());
      (eye, orbit * swing_a.inverse() * back, aim * ahead)
    } else {
      let orbit = swing_b.powf(swung((progress - halfway) / (1. - halfway)));
      let eye = b - orbit * across * near_b * (grow + shrink - along).exp();
      let aim = Self::swing(-across, (a - eye).normalize(), self.to.up());
      (eye, aim * back, orbit * ahead)
    };
    let first = first * from_tip.powf(self.tipped(&self.from, eye));
    let second = second * to_tip.powf(self.tipped(&self.to, eye));
    // Level with the horizon where it starts, until well away.
    (eye, [first, second], smooth(1. - along / grow))
  }

  /// How far from looking at its body's centre to looking as `view` does the
  /// camera at `eye` is tipped: 1 at the view, 0 from [`Self::TIP`] times its
  /// distance from what it looks at.
  fn tipped(&self, view: &Viewport, eye: Point3<f64>) -> f64 {
    let close = (view.target_position() - view.eye_position()).norm().max(1.);
    let off = (eye - view.eye_position()).norm().max(close);
    smooth(1. - (off / close).ln() / Self::TIP.ln())
  }

  /// `view`'s orientation tipped (no roll) to look at the body at `body`,
  /// and the local turn from that back to the view's own.
  fn at_body(view: &Viewport, body: Point3<f64>) -> (UnitQuaternion<f64>, UnitQuaternion<f64>) {
    let own = Self::orientation(view);
    let tip = Self::swing(own * Vector3::z(), (body - view.eye_position()).normalize(), own * Vector3::y());
    let at = tip * own;
    (at, at.inverse() * own)
  }

  /// `q` rolled about where it looks, by `amount` of the way, to put `up` at
  /// the top of the screen. Looking nearly along `up`, there's no top to put
  /// it at, so it rolls less and less.
  fn level(q: UnitQuaternion<f64>, up: Vector3<f64>, amount: f64) -> UnitQuaternion<f64> {
    let (forward, top) = (q * Vector3::z(), q * Vector3::y());
    let want = up - forward * forward.dot(&up);
    // Less the nearer it looks along `up`, where the top swings fast.
    let amount = amount * smooth((want.norm() - 0.1) / 0.6);
    if amount <= 0. {
      return q;
    }
    let angle = top.cross(&want).dot(&forward).atan2(top.dot(&want));
    UnitQuaternion::from_axis_angle(&Unit::new_normalize(forward), angle * amount) * q
  }

  /// The turn that takes direction `from` to `to`; around `up` if they're opposite.
  fn swing(from: Vector3<f64>, to: Vector3<f64>, up: Vector3<f64>) -> UnitQuaternion<f64> {
    UnitQuaternion::rotation_between(&from, &to)
      .unwrap_or_else(|| UnitQuaternion::from_axis_angle(&Unit::new_normalize(up), PI))
  }

  /// Orientation of `view` with `+Z` looking at its target and `+Y` toward its up vector.
  fn orientation(view: &Viewport) -> UnitQuaternion<f64> {
    UnitQuaternion::face_towards(&(view.target_position() - view.eye_position()), &view.up())
  }
}

/// Quintic smoothstep (`6x⁵ − 15x⁴ + 10x³`), clamped to `0..=1`.
fn smooth(x: f64) -> f64 {
  let x = x.clamp(0., 1.);
  x * x * x * (x * (x * 6. - 15.) + 10.)
}

/// Binary-search inverse of [`smooth`] for `y` in `0..=1`.
fn unsmooth(y: f64) -> f64 {
  let (mut low, mut high) = (0., 1.);
  for _ in 0..40 {
    let mid = (low + high) / 2.;
    if smooth(mid) < y { low = mid } else { high = mid }
  }
  (low + high) / 2.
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
  fn between_bodies_it_keeps_clear_of_them_whatever_the_views_look_at() {
    // From beside a shuttle 400 m up on planet A, the moon B below its
    // horizon, and back.
    let up = Vector3::new(0.3, 1., -0.2).normalize();
    let shuttle = A + up * 6400.4;
    let side = up.cross(&Vector3::x()).normalize();
    let mut beside = Viewport::for_tests();
    beside.set_look_at(shuttle + (side * 0.97 + up * 0.26) * 35., shuttle, up);
    let moon = view(B, Vector3::new(-0.4, 0.2, 1.), 4_400.);
    for there in [true, false] {
      let (from, a, to, b) = if there { (&beside, A, &moon, B) } else { (&moon, B, &beside, A) };
      let mut flight = TargetFlight::between(from.clone(), a, to.clone(), b);
      let (near_a, near_b) = ((from.eye_position() - a).norm(), (to.eye_position() - b).norm());
      assert!((flight.pose().0 - from.eye_position()).norm() < 1e-6, "starts in place");
      let mut seconds = 0.;
      while seconds == 0. || flight.arrived().is_none() {
        flight.advance(1. / 60., true);
        seconds += 1. / 60.;
        let (eye, rotation) = flight.pose();
        assert!((eye - a).norm() > near_a - 0.01 && (eye - b).norm() > near_b - 0.01, "too close at {seconds}");
        // Once turned, it looks at where it's going, not past it, until close.
        let close = (to.target_position() - to.eye_position()).norm();
        if flight.facing >= 1. && (eye - to.eye_position()).norm() > TargetFlight::TIP * close {
          let off = (rotation * Vector3::z()).angle(&(b - eye)).to_degrees();
          assert!(off < 1., "looks {off}° off the body at {seconds}");
        }
        // Turning away from beside the shuttle, the horizon stays level.
        if there && flight.progress < 0.05 {
          let tilt = (rotation * Vector3::x()).dot(&up).asin().to_degrees().abs();
          assert!(tilt < 2., "rolls {tilt}° at {seconds}");
        }
        assert!(seconds < 15., "never lands");
      }
      assert!((flight.pose().0 - to.eye_position()).norm() < 1e-6, "ends in place");
      assert!((flight.pose().1 * Vector3::z()).angle(&to.forward()) < 1e-3, "looking as the view does");
    }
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
