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
  /// Speed (m/s) and share of the time on the ground lately: the physics steps
  /// jump around more than legs could.
  speed: f32,
  grounded: f32,
}

impl Gait {
  const CLIPS: [&'static str; 3] = ["Idle", "Walk", "Run"];
  /// Bones that hold the foot in place between them, and so stay as recorded:
  /// smoothed one by one, their small corrections no longer add up.
  const LEGS: [&'static str; 2] = ["Thigh", "Calf"];
  /// Speed (m/s) at which the feet don't slip in the walk and run clips,
  /// measured from the planted foot in `Character.glb`.
  const CLIP_SPEEDS: [f32; 2] = [1.66, 4.31];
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
  pub fn new(mut rig: Rig, scale: f32) -> Option<Self> {
    let [idle, walk, run] = Self::CLIPS.map(|name| rig.clip(name));
    let Rig { bones, clips, .. } = &mut rig;
    for clip in [idle?, walk?, run?] {
      clips[clip].smooth(|bone| !Self::LEGS.iter().any(|leg| bones[bone].name.contains(leg)));
    }
    Some(Self {
      clips: [idle?, walk?, run?],
      rig,
      weights: [1., 0., 0.],
      idle_time: 0.,
      stride: 0.,
      scale,
      speed: 0.,
      grounded: 1.,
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
    self.speed += (speed - self.speed) * follow;
    self.grounded += (if grounded { 1. } else { 0. } - self.grounded) * follow;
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
    let rate = (self.speed / natural).min(Self::MAX_RATE) * (Self::AIR_RATE + (1. - Self::AIR_RATE) * self.grounded);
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
    let model = Model::from_gltf(&std::fs::read("gltf/Character.glb").unwrap()).unwrap();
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
  fn the_walk_is_as_fast_as_its_planted_foot() {
    // The left foot is flat from 35% to 55% of the walk.
    let rig = gait().rig;
    let (clip, foot) = (rig.clip("Walk").unwrap(), rig.bones.iter().position(|b| b.name.starts_with("CC_Base_L_Foot")).unwrap());
    let duration = rig.clips[clip].duration;
    let z = |share: f32| rig.pose(&[Layer { clip, time: share * duration, weight: 1. }])[foot].column(3).z;
    let speed = ((z(0.55) - z(0.35)) / (0.2 * duration)).abs();
    assert!((speed - Gait::CLIP_SPEEDS[0]).abs() < 0.05, "{speed}");
  }

  /// Every bone's pose at each key of `clip` (30 a second).
  fn keys(rig: &Rig, clip: &str) -> Vec<Vec<Matrix4<f32>>> {
    let clip = rig.clip(clip).unwrap();
    let count = (rig.clips[clip].duration * 30.).round() as usize;
    (0..count).map(|i| rig.pose(&[Layer { clip, time: i as f32 / 30. + 1e-4, weight: 1. }])).collect()
  }

  /// Most that `bone` changes its turning speed between keys (degrees per key).
  fn twitch(keys: &[Vec<Matrix4<f32>>], bone: usize) -> f32 {
    let n = keys.len();
    let turn = |i: usize| {
      let axis = |c: usize| keys[i % n][bone].fixed_view::<3, 1>(0, c).into_owned().normalize();
      nalgebra::Rotation3::from_matrix_unchecked(nalgebra::Matrix3::from_columns(&[axis(0), axis(1), axis(2)]))
    };
    let step = |i: usize| (turn(i + 1) * turn(i).inverse()).scaled_axis();
    (0..n).map(|i| (step(i + 1) - step(i)).norm().to_degrees()).fold(0., f32::max)
  }

  #[test]
  fn the_toes_dont_twitch_and_the_feet_stay_put() {
    let raw = Model::from_gltf(&std::fs::read("gltf/Character.glb").unwrap()).unwrap().rig;
    let gait = gait();
    let bone = |name: &str| raw.bones.iter().position(|b| b.name.starts_with(name)).unwrap();
    for clip in ["Walk", "Run"] {
      let (before, after) = (keys(&raw, clip), keys(&gait.rig, clip));
      for name in ["CC_Base_L_ToeBase_", "CC_Base_R_ToeBase_"] {
        let (before, after) = (twitch(&before, bone(name)), twitch(&after, bone(name)));
        println!("{clip} {name} {before:.0}° to {after:.0}°");
        assert!(before > 35. && after < 25., "{clip} {name}: {before} to {after}");
      }
      for name in ["CC_Base_L_Foot_", "CC_Base_R_Foot_"] {
        let place = |keys: &[Vec<Matrix4<f32>>], i: usize| keys[i][bone(name)].column(3).xyz();
        assert!((0..before.len()).all(|i| (place(&before, i) - place(&after, i)).norm() < 1e-3), "{clip} {name}");
      }
    }
  }

  #[test]
  fn a_bump_in_the_ground_barely_shows_in_the_stride() {
    let mut gait = gait();
    (0..120).for_each(|_| gait.advance(7.5, true, 1. / 60.));
    let mut step = |speed, grounded| {
      let before = gait.stride;
      gait.advance(speed, grounded, 1. / 60.);
      (gait.stride - before).rem_euclid(1.)
    };
    let steady = step(7.5, true);
    let bump = step(5., false);
    assert!(bump > 0.75 * steady && bump <= steady, "{bump} after {steady}");
  }

  #[test]
  fn changing_gait_never_jumps() {
    let mut gait = gait();
    let dt = 1. / 60.;
    let foot = gait.rig.bones.iter().position(|b| b.name.starts_with("CC_Base_L_Foot")).unwrap();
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
