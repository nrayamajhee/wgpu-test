//! Standing, walking and running animation for a character. See [`Gait`].

use nalgebra::Matrix4;

use crate::renderer::{Layer, Rig};

/// Plays a character's `Idle`, `Walk` and `Run` clips together, weighted by
/// how fast it moves, like three.js's *skinning blending* example. Walk and
/// run share one stride, so the same foot leads in both while they blend.
pub struct Gait {
  rig: Rig,
  /// Clip index of idle, walk and run.
  clips: [usize; 3],
  /// Current share of idle, walk and run; they add up to 1.
  weights: [f32; 3],
  /// Playing position (s) of the idle clip.
  idle_time: f32,
  /// How far through the stride the legs are, `0..1`.
  stride: f32,
  /// Model size relative to the one the clips were made for.
  scale: f32,
}

impl Gait {
  const CLIPS: [&'static str; 3] = ["Idle", "Walk", "Run"];
  /// Speed (m/s) at which the feet don't slip in the walk and run clips,
  /// measured from the planted foot in `Soldier.glb`.
  const CLIP_SPEEDS: [f32; 2] = [1.71, 4.44];
  /// Where in the run clip's stride the walk clip's begins (the left foot
  /// comes to the front at 0.19 of the walk and 0.29 of the run).
  const RUN_OFFSET: f32 = 0.09;
  /// Speeds (m/s) between which standing turns into walking.
  const START_WALKING: (f32, f32) = (0.2, 2.0);
  /// Speeds (m/s) between which walking turns into running: between the
  /// player's top speeds without and with Shift.
  const START_RUNNING: (f32, f32) = (8.0, 10.5);
  /// How fast (1 / s) the weights follow the speed.
  const FADE_RATE: f32 = 10.;
  /// Fastest the legs go, relative to the clips. Past this the feet slip:
  /// the player moves much faster than a person walks.
  const MAX_RATE: f32 = 1.8;
  /// Leg speed in the air, relative to the ground.
  const AIR_RATE: f32 = 0.2;

  /// Animates `rig`, drawn at `scale` times its own size. `None` if it lacks
  /// one of the clips.
  pub fn new(rig: Rig, scale: f32) -> Option<Self> {
    let [idle, walk, run] = Self::CLIPS.map(|name| rig.clip(name));
    Some(Self {
      clips: [idle?, walk?, run?],
      rig,
      weights: [1., 0., 0.],
      idle_time: 0.,
      stride: 0.,
      scale,
    })
  }

  /// Share of idle, walk and run that suits `speed` (m/s).
  fn weights_at(speed: f32) -> [f32; 3] {
    let ramp = |(from, to): (f32, f32)| ((speed - from) / (to - from)).clamp(0., 1.);
    let (moving, running) = (ramp(Self::START_WALKING), ramp(Self::START_RUNNING));
    [1. - moving, moving * (1. - running), moving * running]
  }

  /// Plays on for `dt` seconds while moving at `speed` (m/s), on the ground or
  /// in the air.
  pub fn advance(&mut self, speed: f32, grounded: bool, dt: f32) {
    let target = Self::weights_at(speed);
    let follow = 1. - (-Self::FADE_RATE * dt).exp();
    for (weight, target) in self.weights.iter_mut().zip(target) {
      *weight += (target - *weight) * follow;
    }
    let duration = |i: usize| self.rig.clips[self.clips[i]].duration;
    self.idle_time = (self.idle_time + dt) % duration(0);

    // The legs keep up with the ground, as far as they can.
    let [_, walk, run] = self.weights;
    let run = run / (walk + run).max(1e-6);
    let natural = (Self::CLIP_SPEEDS[0] * (1. - run) + Self::CLIP_SPEEDS[1] * run) * self.scale;
    let strides = (1. - run) / duration(1) + run / duration(2);
    let rate = (speed / natural).min(Self::MAX_RATE) * if grounded { 1. } else { Self::AIR_RATE };
    self.stride = (self.stride + strides * rate * dt).fract();
  }

  /// The clips playing now.
  fn layers(&self) -> [Layer; 3] {
    let at = |i: usize, offset: f32| (self.stride + offset).fract() * self.rig.clips[self.clips[i]].duration;
    let times = [self.idle_time, at(1, 0.), at(2, Self::RUN_OFFSET)];
    [0, 1, 2].map(|i| Layer { clip: self.clips[i], time: times[i], weight: self.weights[i] })
  }

  /// Every bone's transform in model space now.
  pub fn pose(&self) -> Vec<Matrix4<f32>> {
    self.rig.pose(&self.layers())
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::renderer::Model;

  fn gait() -> Gait {
    let model = Model::from_gltf(&std::fs::read("gltf/Soldier.glb").unwrap()).unwrap();
    Gait::new(model.rig, 1.).unwrap()
  }

  #[test]
  fn speed_picks_idle_walk_and_run() {
    assert_eq!(Gait::weights_at(0.), [1., 0., 0.]);
    // The player's top speeds, without and with Shift.
    assert_eq!(Gait::weights_at(7.5), [0., 1., 0.]);
    assert_eq!(Gait::weights_at(11.3), [0., 0., 1.]);
    for speed in 0..120 {
      let sum: f32 = Gait::weights_at(speed as f32 / 10.).iter().sum();
      assert!((sum - 1.).abs() < 1e-5);
    }
  }

  #[test]
  fn changing_gait_never_jumps() {
    let mut gait = gait();
    let dt = 1. / 60.;
    let foot = gait.rig.bones.iter().position(|b| b.name.ends_with("LeftFoot")).unwrap();
    let mut last = gait.pose()[foot].column(3).xyz();
    let mut farthest = 0f32;
    for step in 0..360 {
      // Stand, walk, run, then stop dead.
      let speed = [0., 7.5, 11.3, 0.][step / 90];
      gait.advance(speed, true, dt);
      let now = gait.pose()[foot].column(3).xyz();
      farthest = farthest.max((now - last).norm() / dt);
      last = now;
    }
    // A running foot swings forward at about twice the running speed.
    assert!(farthest > 2. && farthest < 25., "{farthest} m/s");
    assert!(gait.weights[0] > 0.99, "standing again: {:?}", gait.weights);
  }
}
