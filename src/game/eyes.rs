//! Seeing the game through the player's own eyes on foot. See [`Eyes`].

use nalgebra::{Isometry3, Point3, Vector2, Vector3};

use crate::renderer::Viewport;
use crate::scene::Scene;

/// First person on foot: the orbit camera come all the way in, to orbit the
/// player's eyes from no distance at all.
///
/// It's kept while riding, where the camera is outside as ever, so getting out
/// goes back to it.
#[derive(Default)]
pub struct Eyes {
  on: bool,
  /// How far in the camera has come: `0.0` outside, `1.0` at the eyes.
  inside: f64,
  /// How far (m) the camera goes out again.
  out: f64,
  /// Where the animated eyes are, ahead of the middle of the body and above
  /// it (m), evened out, and how fast that changes (m/s). `None` until posed.
  at: Option<Vector2<f64>>,
  speed: Vector2<f64>,
  /// How far (m, in the world) the body is drawn from where it stands, for the
  /// eye to stay in front of it: by a wall there's no room to lean out.
  pushed: Vector3<f64>,
}

impl Eyes {
  /// Time (s) the camera takes to go in or out.
  const SECONDS: f64 = 0.35;
  /// How fast (1/s) the eye follows the animated head. A stride bobs it up and
  /// down 3 to 4 times a second (some 22 rad/s), of which this lets through
  /// about a tenth: 6 mm at a run. Crouching or landing takes it along in half
  /// a second.
  const PULL: f64 = 8.;
  /// How far (m) the eye is in front of what the head turns on, and how much
  /// farther out it sees from than the character's own: from there the collar
  /// and the neck without its head are behind the near plane.
  const AHEAD: f64 = 0.1;
  const FARTHER: f64 = 0.14;
  /// Radius (m) kept clear of walls: the near plane's corners are 0.15 off at the
  /// default lens and 0.23 at the widest. It's less than the body's own (0.32), so
  /// there's always room at its middle.
  const CLEAR: f64 = 0.25;
  /// Nearer (m) to the middle of the head than this, the camera is in it or in
  /// its hair.
  const HEAD: f64 = 0.35;

  pub fn on(&self) -> bool {
    self.on
  }

  /// Goes in, to come out again to `distance` (m).
  pub fn enter(&mut self, distance: f64) {
    (self.on, self.out) = (true, distance);
  }

  /// Comes out, and returns how far (m).
  pub fn leave(&mut self) -> f64 {
    self.on = false;
    self.out
  }

  /// Outside at once, and on its way in from there if `on`.
  pub fn start(&mut self, on: bool, distance: f64) {
    *self = Self { on, out: distance, ..Self::default() };
  }

  /// Where it's going, at once: while the camera is on something else.
  pub fn settle(&mut self) {
    (self.inside, self.at, self.pushed) = (f64::from(u8::from(self.on)), None, Vector3::zeros());
  }

  /// Follows the character's own eyes, now at `eyes` (m) from the middle of its
  /// body, for `dt` (s). Only ahead and up: the head's turning and swaying from
  /// side to side would make anyone sick.
  pub fn follow(&mut self, eyes: Vector3<f64>, dt: f64) {
    let to = Vector2::new(-eyes.z, eyes.y);
    let Some(at) = &mut self.at else {
      (self.at, self.speed) = (Some(to), Vector2::zeros());
      return;
    };
    // A critically damped spring, in steps short enough to be calm in a slow frame.
    let steps = (Self::PULL * dt / 0.2).ceil().max(1.);
    let step = dt / steps;
    for _ in 0..steps as usize {
      self.speed += ((to - *at) * Self::PULL * Self::PULL - self.speed * 2. * Self::PULL) * step;
      *at += self.speed * step;
    }
  }

  pub fn pushed(&self) -> Vector3<f64> {
    self.pushed
  }

  /// Where the eye is for a `body` standing in `scene` with `viewport` looking
  /// round, short of what's in the way (but for `ignored`), and how far that has
  /// pushed it (m).
  pub fn position(&self, scene: &Scene, viewport: &Viewport, body: &Isometry3<f64>, ignored: &[&str]) -> Option<(Point3<f64>, Vector3<f64>)> {
    let at = self.at?;
    let up = viewport.up_axis();
    let middle = Point3::from(body.translation.vector + up * at.y);
    // The head goes with the body, and the eye round in it with the view: looking
    // back, it's at the back of the head.
    let lean = body.rotation * -Vector3::z() * (at.x - Self::AHEAD);
    let forward = viewport.forward();
    let level = (forward - up * forward.dot(&up)).try_normalize(1e-6).unwrap_or_else(Vector3::zeros);
    let offset = lean + level * (Self::AHEAD + Self::FARTHER);
    let Some(way) = offset.try_normalize(1e-6) else { return Some((middle, offset)) };
    let reach = offset.norm();
    let free = scene.cast_sphere(middle, way, Self::CLEAR, reach, ignored).unwrap_or(reach).min(reach);
    Some((middle + way * free, way * (free - reach)))
  }

  /// Places `viewport`, orbiting the player, `dt` (s) on: outside, kept clear of
  /// everything but `ignored` and `low` ([`Viewport::resolve_collision`]), at the
  /// eyes, or between.
  pub fn place(&mut self, scene: &Scene, viewport: &mut Viewport, body: &Isometry3<f64>, ignored: &[&str], low: Option<&str>, dt: f64) {
    let step = dt / Self::SECONDS;
    self.inside = (self.inside + if self.on { step } else { -step }).clamp(0., 1.);
    let done = self.inside * self.inside * (3. - 2. * self.inside);
    if done < 1. {
      // Near a wall the camera outside swings up over the player. Coming out,
      // that would turn the view at once.
      let (around, elevation) = viewport.angles();
      viewport.resolve_collision(scene, ignored, low);
      let (_, swung) = viewport.angles();
      viewport.set_angles(around, elevation + (swung - elevation) * (1. - done));
    }
    self.pushed = Vector3::zeros();
    if done > 0. {
      if let Some((eye, pushed)) = self.position(scene, viewport, body, ignored) {
        viewport.come_in(eye, done);
        self.pushed = pushed * done;
      }
    }
  }

  /// Whether a camera at `eye` is in the player's head, with the middle of its
  /// `body` there: then the head isn't to be seen.
  pub fn in_head(&self, eye: Point3<f64>, body: &Isometry3<f64>) -> bool {
    self.at.is_some_and(|at| (body * Point3::new(0., at.y, Self::AHEAD - at.x) + self.pushed - eye).norm() < Self::HEAD)
  }
}
