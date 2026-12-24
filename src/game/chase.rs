//! Brings the gameplay camera back behind whoever is being played. See [`Chase`].

use std::f64::consts::PI;

use nalgebra::{Unit, UnitQuaternion, Vector3};

use crate::renderer::Viewport;

/// Auto-centring chase behaviour for the gameplay camera.
///
/// The player may orbit freely; once left alone for [`Self::DELAY`] s, the
/// camera glides smoothly behind and slightly above the active character or
/// shuttle until moved again.
#[derive(Default)]
pub struct Chase {
  /// Seconds elapsed since the camera was last moved or [`Self::restart`] was
  /// called.
  still: f64,
  /// Spring angular velocity (rad/s): `(azimuth, elevation)`.
  speed: (f64, f64),
  /// Target azimuth (rad) from the previous frame, used to track turning rate
  /// and hold heading when `ahead` is nearly vertical.
  goal: Option<f64>,
  /// Cumulative azimuth angle (rad) glided since walking direction keys last
  /// changed.
  glided: f64,
  /// Last `(right, ahead)` direction keys passed to
  /// [`Self::walking_directions`].
  keys: (f64, f64),
  /// Whether it's to look behind ([`Self::look_back`]).
  back: bool,
  /// While it looks behind and till it's back from there, the azimuth (rad)
  /// glided since it began.
  glance: Option<f64>,
  /// On its way back since [`Self::reset`], which moving the mouse doesn't stop.
  returning: bool,
  /// Whether it looks from the player's eyes ([`Self::set_inside`]).
  inside: bool,
}

impl Chase {
  /// Maximum camera pitch (rad, 85°) up or down in locked-axis gameplay mode.
  pub const LIMIT: f64 = PI * 85. / 180.;
  /// Idle time (s) before the camera starts gliding back to rest.
  const DELAY: f64 = 3.;
  /// Resting camera elevation (rad, -18°): looking slightly down from behind so
  /// the horizon stays in view.
  const ELEVATION: f64 = -PI * 18. / 180.;
  /// Critically damped spring frequency (1/s) pulling the camera to rest (~1.2 s
  /// for a half turn).
  const PULL: f64 = 4.;
  /// The same to look behind and ahead again (~0.4 s): it's a glance.
  const GLANCE_PULL: f64 = 12.;
  /// Maximum target azimuth turn rate (rad/s) fed forward into the spring.
  const MAX_TURN: f64 = 2.;
  /// Minimum horizontal component (`cos(climb)`) of `ahead` needed to update
  /// the target heading; closer to vertical holds the previous heading.
  const STEEP: f64 = 0.2;

  /// Snaps `camera` immediately to its resting position behind `ahead` at
  /// [`Self::ELEVATION`].
  pub fn rest(camera: &mut Viewport, ahead: Vector3<f64>) {
    camera.set_angles(camera.angles_of(ahead).0, Self::ELEVATION);
  }

  /// Resets the idle timer, spring velocity, and heading history while keeping
  /// walking-direction tracking intact.
  pub fn restart(&mut self) {
    let Self { glided, keys, back, glance, inside, .. } = *self;
    *self = Self { glided, keys, back, glance, inside, ..Self::default() };
  }

  /// [`Self::restart`], but gliding back at once rather than after
  /// [`Self::DELAY`].
  pub fn hurry(&mut self) {
    self.restart();
    self.still = Self::DELAY;
  }

  /// Glides back to look ahead, at once.
  pub fn reset(&mut self) {
    (self.back, self.glance) = (false, None);
    self.hurry();
    self.returning = true;
  }

  /// Glides round to look behind while `held`, and ahead again once let go.
  pub fn look_back(&mut self, held: bool) {
    if held != self.back {
      self.back = held;
      self.glance.get_or_insert(0.);
      // Changing its mind halfway, it slows down before it turns.
      let speed = self.speed;
      self.hurry();
      self.speed = speed;
    }
  }

  /// From the player's eyes there's nothing to come back behind: left alone, the
  /// view stays, a glance behind keeps its tilt, and [`Self::reset`] levels it.
  pub fn set_inside(&mut self, inside: bool) {
    if inside != self.inside {
      self.inside = inside;
      self.restart();
    }
  }

  /// Glides `camera` toward its resting angle behind `ahead` over `dt` (s).
  ///
  /// Calls [`Self::restart`] if `moved` is `true` (but not in a glance behind
  /// or after a [`Self::reset`], which a nudge of the mouse mustn't end), and does nothing until
  /// [`Self::DELAY`] s of stillness have elapsed (or when `dt <= 0`). Uses a
  /// critically damped spring with heading-rate feedforward so it follows turns
  /// smoothly without overshoot, and holds its prior heading when `ahead` is
  /// steeper than [`Self::STEEP`].
  pub fn steer(&mut self, camera: &mut Viewport, ahead: Vector3<f64>, moved: bool, dt: f64) {
    if self.inside && self.glance.is_none() && !self.returning {
      // Whichever way it looks is ahead.
      self.glided = 0.;
      return;
    }
    if moved && self.glance.is_none() && !self.returning {
      self.restart();
      return;
    }
    self.still += dt;
    if self.still < Self::DELAY || dt <= 0. {
      return;
    }
    let (around, elevation) = camera.angles();
    let (heading, climb) = camera.angles_of(if self.back { -ahead } else { ahead });
    let goal = if climb.cos() > Self::STEEP { heading } else { self.goal.unwrap_or(around) };
    let turning = self.goal.map_or(0., |last| (wrap(goal - last) / dt).clamp(-Self::MAX_TURN, Self::MAX_TURN));
    self.goal = Some(goal);
    // A spring that just doesn't overshoot: it starts and stops gently.
    let rate = if self.inside || self.glance.is_some() { Self::GLANCE_PULL } else { Self::PULL };
    let rest = match self.inside {
      false => Self::ELEVATION,
      true if self.returning => 0.,
      true => elevation,
    };
    // In steps short enough for the spring to stay calm in a slow frame.
    let steps = (rate * dt / 0.2).ceil();
    let step = dt / steps;
    let pull = |speed: &mut f64, left: f64, goal_speed: f64| {
      let mut gone = 0.;
      for _ in 0..steps as usize {
        *speed += (rate * rate * (left - gone) + 2. * rate * (goal_speed - *speed)) * step;
        gone += *speed * step;
      }
      gone
    };
    let turn = pull(&mut self.speed.0, wrap(goal - around), turning);
    let tilt = pull(&mut self.speed.1, rest - elevation, 0.);
    self.glided += turn;
    camera.set_angles(around + turn, elevation + tilt);
    // Outside it glides on once it's near enough. From the eyes it stops there.
    let (near, nearly) = if self.inside { (0.01, 0.01) } else { (0.05, 0.1) };
    self.returning &= wrap(goal - around).abs().max((rest - elevation).abs()) > near;
    self.glance = self.glance.map(|glided| glided + turn).filter(|_| self.back || wrap(goal - around).abs() > nearly);
  }

  /// Returns `(forward, right)` walking basis vectors for held direction `keys`
  /// `(right, ahead)`, frozen against camera auto-glide.
  ///
  /// Counter-rotates `camera`'s forward and right vectors about
  /// [`Viewport::up_axis`] by the angle glided since `keys` last changed, so
  /// walking sideways stays straight while the chase camera swings behind the
  /// player. Changing `keys` resets the offset and calls [`Self::restart`].
  pub fn walking_directions(&mut self, camera: &Viewport, keys: (f64, f64)) -> (Vector3<f64>, Vector3<f64>) {
    if keys != self.keys {
      self.keys = keys;
      // In a glance behind, they go by where the camera looked before it.
      self.glided = self.glance.unwrap_or(0.);
      if self.glance.is_none() {
        self.restart();
      }
    }
    let back = UnitQuaternion::from_axis_angle(&Unit::new_normalize(camera.up_axis()), -self.glided);
    (back * camera.forward(), back * camera.right())
  }
}

/// Wraps `angle` (rad) into `[-π, π)`.
fn wrap(angle: f64) -> f64 {
  (angle + PI).rem_euclid(2. * PI) - PI
}

#[cfg(test)]
mod tests {
  use super::*;

  const FRAME: f64 = 1. / 60.;

  /// Builds a locked-axis gameplay camera for tests.
  fn camera() -> Viewport {
    let mut camera = Viewport::for_tests();
    camera.lock_axis(Some(Chase::LIMIT));
    camera.follow(Vector3::new(30., 0., 0.), Vector3::x());
    camera
  }

  /// Maximum angular error (rad) of `camera` from rest behind `ahead`.
  fn off(camera: &Viewport, ahead: Vector3<f64>) -> f64 {
    let (around, elevation) = camera.angles();
    wrap(around - camera.angles_of(ahead).0).abs().max((elevation - Chase::ELEVATION).abs())
  }

  #[test]
  fn it_goes_back_after_three_seconds_and_smoothly() {
    let ahead = Vector3::new(0., 0.6, 0.8);
    for drag in [(1_500., 0.), (-700., -400.), (200., 600.), (3_000., 900.)] {
      let (mut camera, mut chase) = (camera(), Chase::default());
      Chase::rest(&mut camera, ahead);
      assert!(off(&camera, ahead) < 1e-3);
      camera.orbit_by(drag.0, drag.1);
      chase.steer(&mut camera, ahead, true, FRAME);
      let (left, mut speed) = (camera.forward(), 0.);
      for _ in 0..175 {
        chase.steer(&mut camera, ahead, false, FRAME);
      }
      assert!((camera.forward() - left).norm() < 1e-6, "free for three seconds");
      for _ in 0..240 {
        let before = camera.forward();
        chase.steer(&mut camera, ahead, false, FRAME);
        let now = before.angle(&camera.forward()) / FRAME;
        assert!((now - speed).abs() < 1., "no jolts: {speed} to {now} rad/s");
        speed = now;
        assert!(camera.right().x.abs() < 1e-3, "level");
      }
      assert!(off(&camera, ahead) < 0.02, "{}", off(&camera, ahead));
      // From a little above, behind.
      let from = (camera.eye_position().coords - Vector3::new(30., 0., 0.)).normalize();
      assert!((from.x + Chase::ELEVATION.sin()).abs() < 0.02 && from.dot(&ahead) < -0.9, "{from:?}");
    }
  }

  #[test]
  fn it_keeps_up_with_a_turning_shuttle_and_doesnt_mind_a_steep_nose() {
    let (mut camera, mut chase) = (camera(), Chase { still: 10., ..Default::default() });
    let mut ahead = Vector3::y();
    for _ in 0..300 {
      ahead = UnitQuaternion::from_axis_angle(&Vector3::x_axis(), 1.6 * FRAME) * ahead;
      chase.steer(&mut camera, ahead, false, FRAME);
    }
    assert!(off(&camera, ahead) < 0.05, "{}", off(&camera, ahead));
    for _ in 0..300 {
      chase.steer(&mut camera, ahead, false, FRAME);
    }
    let before = camera.forward();
    for i in 0..60 {
      chase.steer(&mut camera, Vector3::new(1., (i as f64).sin() * 0.1, (i as f64).cos() * 0.1), false, FRAME);
    }
    assert!(before.angle(&camera.forward()) < 0.01);
  }

  #[test]
  fn walking_goes_straight_while_the_camera_comes_round() {
    for keys in [(1., 0.), (-1., 0.), (0., -1.), (1., -1.), (0., 1.)] {
      let (mut camera, mut chase) = (camera(), Chase::default());
      let walk = |chase: &mut Chase, camera: &Viewport| {
        let (forward, right) = chase.walking_directions(camera, keys);
        // Along the ground, as the player walks.
        let forward = (forward - Vector3::x() * forward.x).normalize();
        (forward * keys.1 + right * keys.0).normalize()
      };
      let first = walk(&mut chase, &camera);
      for _ in 0..600 {
        let way = walk(&mut chase, &camera);
        assert!(way.angle(&first) < 0.01, "{keys:?}");
        chase.steer(&mut camera, way, false, FRAME);
      }
      assert!(off(&camera, first) < 0.02, "behind by now");
      // Pressed anew, the keys go by the camera again.
      chase.walking_directions(&camera, (0., 0.));
      let (_, right) = chase.walking_directions(&camera, (1., 0.));
      assert!(right.angle(&camera.right()) < 1e-3);
    }
  }

  /// How far `camera` looks along `ahead` (level): 1 along it, -1 back.
  fn along(camera: &Viewport, ahead: Vector3<f64>) -> f64 {
    let up = camera.up_axis();
    (camera.forward() - up * camera.forward().dot(&up)).normalize().dot(&ahead)
  }

  #[test]
  fn it_looks_behind_only_while_held_and_glides_both_ways() {
    let (mut camera, mut chase) = (camera(), Chase::default());
    let (ahead, turned) = (-Vector3::z(), Vector3::y());
    Chase::rest(&mut camera, ahead);
    let mut hold = |held: bool, ahead: Vector3<f64>, moved: bool| {
      for _ in 0..40 {
        let before = camera.forward();
        chase.look_back(held);
        chase.steer(&mut camera, ahead, moved, FRAME);
        assert!(before.angle(&camera.forward()) < 0.3, "it glides, if fast");
      }
      along(&camera, ahead)
    };
    assert!(hold(true, ahead, false) < -0.99);
    assert!(hold(true, turned, true) < -0.99, "as the craft turns, whatever the mouse does");
    assert!(hold(false, turned, false) > 0.99);
  }

  #[test]
  fn a_reset_finishes_whatever_the_mouse_does_and_then_lets_go() {
    let (mut camera, mut chase) = (camera(), Chase::default());
    let ahead = -Vector3::z();
    Chase::rest(&mut camera, ahead);
    camera.orbit_by(900., 0.);
    chase.reset();
    (0..150).for_each(|_| chase.steer(&mut camera, ahead, true, FRAME));
    assert!(along(&camera, ahead) > 0.99);
    camera.orbit_by(900., 0.);
    let left = camera.forward();
    (0..150).for_each(|_| chase.steer(&mut camera, ahead, true, FRAME));
    assert!(camera.forward().angle(&left) < 1e-6, "free again");
  }

  #[test]
  fn walking_goes_on_the_way_it_did_while_looking_behind() {
    let (mut camera, mut chase) = (camera(), Chase::default());
    let ahead = -Vector3::z();
    Chase::rest(&mut camera, ahead);
    chase.walking_directions(&camera, (0., 1.));
    for held in [true, false] {
      for i in 0..240 {
        chase.look_back(held);
        // Stopping and going on doesn't turn it round either.
        let (forward, _) = chase.walking_directions(&camera, if i % 100 < 50 { (0., 1.) } else { (0., 0.) });
        let up = camera.up_axis();
        assert!((forward - up * forward.dot(&up)).normalize().dot(&ahead) > 0.95, "{forward:?}");
        chase.steer(&mut camera, ahead, false, FRAME);
      }
      assert!(along(&camera, ahead) * if held { -1. } else { 1. } > 0.99);
    }
  }
}
