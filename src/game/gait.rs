//! Animation states of the player's character. See [`Motion`] and [`Gait`].

use nalgebra::{Matrix4, Point3};

use crate::renderer::{Layer, Rig};

/// Everything the character's model can do, one clip each. The World Builder's
/// Player tab shows them all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
  Idle,
  Walk,
  RunFemale,
  /// A jump or fall while running.
  RunJump,
  /// A jump or fall from standing or walking.
  JumpStart,
  /// Coming down to stay: not when it's going on somewhere, whose stride takes
  /// over straight away.
  JumpLand,
  CrouchIdle,
  CrouchWalk,
  /// In the car's seat. Its clip isn't over time but over the steering: from the
  /// wheel turned 60° to the left to 60° to the right.
  Driving,
}

impl Motion {
  /// Every motion after the name of its clip, in declaration order.
  pub const ALL: [(&'static str, Self); 9] = [
    ("Idle", Self::Idle),
    ("Walk", Self::Walk),
    ("Run Female", Self::RunFemale),
    ("Run Jump", Self::RunJump),
    ("Jump Start", Self::JumpStart),
    ("Jump Land", Self::JumpLand),
    ("Crouch Idle", Self::CrouchIdle),
    ("Crouch Walk", Self::CrouchWalk),
    ("Driving", Self::Driving),
  ];
}

/// How the player is moving, for [`Gait::advance`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Movement {
  /// Speed (m/s) along the ground, or level speed in the air.
  pub speed: f32,
  /// Speed upward (m/s), negative when falling.
  pub climb: f32,
  pub grounded: bool,
  pub crouched: bool,
  /// Whether it's being told to go somewhere, whatever its speed so far.
  pub going: bool,
  /// Whether it steps backward, facing the other way.
  pub backward: bool,
}

/// A value that follows its target, easing both out of the old one and into the
/// new one. A plain exponential follow sets off at full speed, which shows as a
/// jolt at the start of every blend; this follows one that does.
#[derive(Clone, Copy, Debug, Default)]
struct Eased {
  value: f32,
  ahead: f32,
}

impl Eased {
  /// Rate (1/s) of each of the two follows: together they lag 0.1 s.
  const RATE: f32 = 20.;

  /// Resting at `value`.
  fn at(value: f32) -> Self {
    Self { value, ahead: value }
  }

  fn follow(&mut self, target: f32, dt: f32) {
    let share = 1. - (-Self::RATE * dt).exp();
    self.ahead += (target - self.ahead) * share;
    self.value += (self.ahead - self.value) * share;
  }

  /// Follows `1.0` while `on`, else `0.0`.
  fn fade(&mut self, on: bool, dt: f32) {
    self.follow(f32::from(u8::from(on)), dt);
  }
}

/// Picks and blends the character's clips to match how the player moves:
/// standing, walking and running by speed, crouched or not, a jump in the air,
/// and a landing where it comes to a stop.
///
/// Walking, running and crouch-walking share one normalized stride phase so the
/// same foot leads across transitions without snapping.
pub struct Gait {
  /// Character skeleton and animation clips.
  rig: Rig,
  /// Clip of each [`Motion`], in its order.
  clips: [usize; Motion::ALL.len()],
  /// Current blend weights for `[Idle, Walk, Run]`, summing to `1.0`.
  weights: [Eased; 3],
  /// How far the crouch has faded in (`0.0..=1.0`).
  crouch: Eased,
  /// How far the jump has faded in over the others (`0.0..=1.0`).
  jump: Eased,
  /// Which jump it is, by what it jumped from: kept until the next, however
  /// fast it goes in the air.
  jump_motion: Motion,
  /// How far through the jump it is: `0.0` leaving the ground, `0.5` at the
  /// top, `1.0` coming down as fast as it left.
  jump_phase: f32,
  /// Time (s) off the ground so far.
  air_time: f32,
  /// Whether it's landing, `landing` (s) into the clip, which is kept while it
  /// fades out.
  touching_down: bool,
  landing: f32,
  /// How far the landing has faded in over the rest.
  landed: Eased,
  /// Playback time (s) within the standing clips.
  idle_time: f32,
  /// Normalized phase (`0.0..1.0`) shared by the clips with strides.
  stride: f32,
  /// Model scale relative to the unscaled glTF rig, used to match stride
  /// cadence to ground speed.
  scale: f32,
  /// Eased movement speed (m/s), damping per-step jitter.
  speed: Eased,
  /// Eased grounded factor (`0.0` airborne .. `1.0` grounded),
  /// damping brief terrain-contact blips.
  grounded: Eased,
  /// The model's parts that are on its head.
  head: Vec<usize>,
  /// The part that closes the neck while those aren't seen.
  stump: Option<usize>,
  /// The bones of the two eyes.
  eyes: [usize; 2],
  /// The motion shown by [`Self::show`] and its time (s), the one before, and
  /// how far the first has faded in.
  shown: Option<[(Motion, f32); 2]>,
  shown_weight: Eased,
}

impl Gait {
  /// Bone name substrings excluded from track smoothing: thigh and calf
  /// rotations coordinate to keep the planted foot still, and smoothing them
  /// independently breaks that cancellation.
  const LEGS: [&'static str; 2] = ["Thigh", "Calf"];
  /// The motions with strides.
  const STRIDES: [Motion; 3] = [Motion::Walk, Motion::RunFemale, Motion::CrouchWalk];
  /// Speed range (m/s) over which `Idle` blends linearly into `Walk`.
  const START_WALKING: (f32, f32) = (0.2, 1.5);
  /// Speed range (m/s) over which `Walk` blends linearly into the run, sitting
  /// between the player's normal (~2.5 m/s) and Shift (~11.2 m/s) top speeds.
  const START_RUNNING: (f32, f32) = (3.0, 5.5);
  /// Rate (1/s) at which `jump_phase` follows the climb, which only changes with
  /// each physics step: evens it out on faster displays.
  const JUMP_RATE: f32 = 40.;
  /// Most strides (of two steps) a second: above this the feet slip rather
  /// than cycling unrealistically fast.
  const MAX_CADENCE: f32 = 2.;
  /// Stride playback rate multiplier while airborne, relative to grounded.
  const AIR_RATE: f32 = 0.2;

  /// Time (s) off the ground before it counts as falling rather than a bump.
  const FALLING_AFTER: f32 = 0.15;
  /// Speed upward (m/s) above which it's a jump, though the ground is still
  /// close: half a jump's take-off speed.
  const TAKING_OFF: f32 = 6.;
  /// Speed upward (m/s) at which a jump leaves the ground.
  const TAKE_OFF: f32 = 12.;
  /// Time (s) into `Jump Land`, from its feet meeting the ground, at which it's
  /// upright: after it the clip only stands.
  const LAND: f32 = 0.9;

  /// Speed (m/s) at which the planted foot of `motion` does not slip, in the
  /// unscaled `gltf/Character.glb`, and the stride phase offset that makes its
  /// footfalls coincide with those of `Walk` (whose left foot is farthest
  /// forward `0.96` of the way through the clip).
  fn stride_of(motion: Motion) -> (f32, f32) {
    match motion {
      Motion::RunFemale => (2.9, 0.46),
      Motion::CrouchWalk => (0.8, 0.01),
      _ => (0.82, 0.),
    }
  }

  /// Part (s) of a jump's clip that's off the ground.
  fn flight_of(motion: Motion) -> (f32, f32) {
    match motion {
      Motion::RunJump => (0.1, 1.1),
      _ => (0.25, 1.15),
    }
  }

  /// Creates a gait controller for `rig` rendered at `scale` times its native
  /// size, smoothing non-leg tracks. Returns `None` if the clip of any
  /// [`Motion`] is missing.
  pub fn new(mut rig: Rig, scale: f32) -> Option<Self> {
    let mut clips = [0; Motion::ALL.len()];
    for (clip, (name, _)) in clips.iter_mut().zip(Motion::ALL) {
      *clip = rig.clip(name)?;
    }
    let eye = |name| rig.bones.iter().position(|bone| bone.name.contains(name));
    let eyes = [eye("L_Eye")?, eye("R_Eye")?];
    let Rig { bones, clips: all, .. } = &mut rig;
    for clip in clips {
      all[clip].smooth(|bone| !Self::LEGS.iter().any(|leg| bones[bone].name.contains(leg)));
    }
    Some(Self {
      rig,
      clips,
      weights: [1., 0., 0.].map(Eased::at),
      crouch: Eased::default(),
      jump: Eased::default(),
      jump_motion: Motion::JumpStart,
      jump_phase: 0.,
      air_time: 0.,
      touching_down: false,
      landing: 0.,
      landed: Eased::default(),
      idle_time: 0.,
      stride: 0.,
      scale,
      speed: Eased::default(),
      grounded: Eased::at(1.),
      head: Vec::new(),
      stump: None,
      eyes,
      shown: None,
      shown_weight: Eased::at(1.),
    })
  }

  /// Notes that the model's parts `head` are on its head, and that `stump` closes the
  /// neck without them.
  pub fn with_head(self, head: Vec<usize>, stump: Option<usize>) -> Self {
    Self { head, stump, ..self }
  }

  pub fn stump(&self) -> Option<usize> {
    self.stump
  }

  pub fn head(&self) -> &[usize] {
    &self.head
  }

  /// Target `[Idle, Walk, Run]` blend weights (summing to `1.0`) for `speed`
  /// (m/s).
  fn weights_at(speed: f32) -> [f32; 3] {
    let ramp = |(from, to): (f32, f32)| ((speed - from) / (to - from)).clamp(0., 1.);
    let (moving, running) = (ramp(Self::START_WALKING), ramp(Self::START_RUNNING));
    [1. - moving, moving * (1. - running), moving * running]
  }

  /// Length (s) of the clip of `motion`.
  fn duration(&self, motion: Motion) -> f32 {
    self.rig.clips[self.clips[motion as usize]].duration
  }

  /// Advances every state by `dt` (s) for a player moving as `now`.
  ///
  /// The jump follows the speed upward rather than a clock, so its landing
  /// meets the ground whatever the clip's length. In a longer fall it waits in
  /// its last pose.
  pub fn advance(&mut self, now: Movement, dt: f32) {
    let Movement { speed, climb, grounded, crouched, going, backward } = now;
    self.shown = None;
    if self.air_time == 0. {
      self.jump_motion = if self.weights[2].value > 0.5 { Motion::RunJump } else { Motion::JumpStart };
    }
    self.speed.follow(speed, dt);
    self.grounded.fade(grounded, dt);
    for (weight, target) in self.weights.iter_mut().zip(Self::weights_at(speed)) {
      weight.follow(target, dt);
    }
    self.crouch.fade(crouched, dt);

    let taking_off = climb > Self::TAKING_OFF;
    if grounded && !taking_off {
      if self.air_time > Self::FALLING_AFTER {
        self.touching_down = !going && !crouched;
        if self.touching_down {
          self.landing = 0.;
        }
      }
      self.air_time = 0.;
    } else {
      self.air_time += dt;
    }
    let jumping = self.air_time > Self::FALLING_AFTER || self.air_time > 0. && taking_off;
    if jumping {
      let phase = ((1. - climb / Self::TAKE_OFF) / 2.).clamp(0., 1.);
      if self.air_time <= dt {
        self.jump_phase = phase;
      }
      self.jump_phase += (phase - self.jump_phase) * (1. - (-Self::JUMP_RATE * dt).exp());
      self.touching_down = false;
    }
    self.jump.fade(jumping, dt);
    if self.touching_down {
      self.landing += dt;
      // Setting off or crouching cuts it short: its feet stay put.
      self.touching_down = self.landing < Self::LAND && !crouched && !going;
    }
    self.landed.fade(self.touching_down, dt);

    self.idle_time += dt;
    // The legs keep up with the ground, as far as they can.
    let [_, walk, run] = self.weights.map(|weight| weight.value);
    let run = run / (walk + run).max(1e-6);
    let crouch = self.crouch.value;
    let shares = [(1. - run) * (1. - crouch), run * (1. - crouch), crouch];
    let natural: f32 = shares.iter().zip(Self::STRIDES).map(|(share, motion)| share * Self::stride_of(motion).0 * self.scale).sum();
    let strides: f32 = shares.iter().zip(Self::STRIDES).map(|(share, motion)| share / self.duration(motion)).sum();
    let cadence = (self.speed.value / natural * strides).min(Self::MAX_CADENCE);
    let way = if backward { -1. } else { 1. };
    self.stride = (self.stride + way * cadence * (Self::AIR_RATE + (1. - Self::AIR_RATE) * self.grounded.value) * dt).rem_euclid(1.);
  }

  /// Has it standing at once, with nothing before it fading out: for when the
  /// player appears on the ground.
  pub fn stand(&mut self) {
    self.weights = [1., 0., 0.].map(Eased::at);
    self.speed = Eased::default();
    self.crouch = Eased::default();
    self.landed = Eased::default();
    self.touching_down = false;
    self.jump = Eased::default();
    self.grounded = Eased::at(1.);
    self.air_time = 0.;
  }

  /// Plays the clip of `motion` over and over, `dt` (s) further each time,
  /// fading over from the one shown before.
  pub fn show(&mut self, motion: Motion, dt: f32) {
    let [now, before] = self.shown.get_or_insert([(motion, 0.); 2]);
    if now.0 != motion {
      (*before, *now) = (*now, (motion, 0.));
      self.shown_weight = Eased::default();
    }
    now.1 += dt;
    before.1 += dt;
    self.shown_weight.fade(true, dt);
  }

  /// Has it at the wheel at once, steered from `-1.0` (left) to `1.0` (right).
  pub fn drive(&mut self, steered: f32) {
    // The angle that [`Self::layers`] takes for a time.
    self.shown = Some([(Motion::Driving, steered.clamp(-1., 1.).asin()); 2]);
    self.shown_weight = Eased::at(1.);
  }

  /// The clips playing, and how much of each: weights sum to `1.0`.
  fn layers(&self) -> Vec<Layer> {
    let layer = |motion: Motion, time: f32, weight: f32| Layer {
      clip: self.clips[motion as usize],
      time: time.min(self.duration(motion)),
      weight,
    };
    let looped = |motion: Motion, time: f32, weight: f32| match motion {
      // Shown by itself, it steers from side to side.
      Motion::Driving => layer(motion, self.duration(motion) * (1. + time.sin()) / 2., weight),
      _ => layer(motion, time % self.duration(motion), weight),
    };
    if let Some([now, before]) = self.shown {
      let weight = self.shown_weight.value;
      return vec![looped(now.0, now.1, weight), looped(before.0, before.1, 1. - weight)];
    }
    let stride = |motion: Motion, weight: f32| {
      layer(motion, (self.stride + Self::stride_of(motion).1).fract() * self.duration(motion), weight)
    };
    let (landed, jump, crouch) = (self.landed.value, self.jump.value, self.crouch.value);
    let on_foot = (1. - landed) * (1. - jump);
    let (upright, crouched) = (on_foot * (1. - crouch), on_foot * crouch);
    let [idle, walk, run] = self.weights.map(|weight| weight.value);
    let (from, to) = Self::flight_of(self.jump_motion);
    vec![
      looped(Motion::Idle, self.idle_time, upright * idle),
      stride(Motion::Walk, upright * walk),
      stride(Motion::RunFemale, upright * run),
      looped(Motion::CrouchIdle, self.idle_time, crouched * idle),
      stride(Motion::CrouchWalk, crouched * (walk + run)),
      layer(self.jump_motion, from + (to - from) * self.jump_phase, (1. - landed) * jump),
      layer(Motion::JumpLand, self.landing, landed),
    ]
  }

  /// The point between the eyes in `pose`, in model space.
  pub fn between_eyes(&self, pose: &[Matrix4<f32>]) -> Point3<f32> {
    let [left, right] = self.eyes.map(|bone| Point3::from(pose[bone].column(3).xyz()));
    nalgebra::center(&left, &right)
  }

  /// Evaluates each bone's current transform in model space.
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

  /// Moving at `speed` (m/s) on level ground.
  fn on_ground(speed: f32) -> Movement {
    Movement { speed, grounded: true, going: speed > 0., ..Default::default() }
  }

  #[test]
  fn the_hands_go_round_with_the_steering_wheel() {
    let mut gait = gait();
    let bone = |gait: &Gait, name: &str| gait.rig.bones.iter().position(|bone| bone.name.contains(name)).unwrap();
    let (left, right) = (bone(&gait, "L_Hand"), bone(&gait, "R_Hand"));
    let mut heights = |steered| {
      gait.drive(steered);
      let pose = gait.pose();
      [left, right].map(|hand| pose[hand][(1, 3)])
    };
    let [[l0, r0], [l1, r1], [l2, r2]] = [-1., 0., 1.].map(&mut heights);
    assert!(l0 < l1 - 0.1 && l1 < l2 - 0.1, "to the right the left hand goes up: {l0} {l1} {l2}");
    assert!(r0 > r1 + 0.1 && r1 > r2 + 0.1, "and the right one down: {r0} {r1} {r2}");
  }

  #[test]
  fn speed_picks_idle_walk_and_run() {
    assert_eq!(Gait::weights_at(0.), [1., 0., 0.]);
    // The player's top speeds, without and with Shift.
    assert_eq!(Gait::weights_at(2.5), [0., 1., 0.]);
    assert_eq!(Gait::weights_at(11.3), [0., 0., 1.]);
    for speed in 0..120 {
      let sum: f32 = Gait::weights_at(speed as f32 / 10.).iter().sum();
      assert!((sum - 1.).abs() < 1e-5);
    }
  }

  #[test]
  fn each_gait_is_as_fast_as_its_planted_foot() {
    let rig = gait().rig;
    let foot = rig.bones.iter().position(|b| b.name.starts_with("CC_Base_L_Foot")).unwrap();
    // While the left foot is flat, by the walk's phase.
    for (motion, (from, to)) in Gait::STRIDES.into_iter().zip([(0.02, 0.2), (0.09, 0.22), (0.19, 0.44)]) {
      let name = Motion::ALL[motion as usize].0;
      let clip = rig.clip(name).unwrap();
      let duration = rig.clips[clip].duration;
      let (expected, offset) = Gait::stride_of(motion);
      let z = |phase: f32| {
        let time = (phase + offset).fract() * duration;
        rig.pose(&[Layer { clip, time, weight: 1. }])[foot].column(3).z
      };
      let speed = (z(from) - z(to)) / ((to - from) * duration);
      assert!((speed / expected - 1.).abs() < 0.1, "{name}: {speed} m/s");
    }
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
    for clip in ["Walk", "Run Female", "Crouch Walk"] {
      let (before, after) = (keys(&raw, clip), keys(&gait.rig, clip));
      for name in ["CC_Base_L_ToeBase_", "CC_Base_R_ToeBase_"] {
        let (before, after) = (twitch(&before, bone(name)), twitch(&after, bone(name)));
        println!("{clip} {name} {before:.0}° to {after:.0}°");
        assert!(after < 36. && after < before + 1., "{clip} {name}: {before} to {after}");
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
    (0..120).for_each(|_| gait.advance(on_ground(2.5), 1. / 60.));
    let mut step = |speed, grounded| {
      let before = gait.stride;
      gait.advance(Movement { grounded, ..on_ground(speed) }, 1. / 60.);
      (gait.stride - before).rem_euclid(1.)
    };
    let steady = step(2.5, true);
    let bump = step(1.7, false);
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
      let speed = [0., 2.5, 11.3, 0.][step / 90];
      gait.advance(on_ground(speed), dt);
      let now = gait.pose()[foot].column(3).xyz();
      farthest = farthest.max((now - last).norm() / dt);
      last = now;
    }
    // A running foot swings forward at about twice the running speed.
    assert!(farthest > 2. && farthest < 25., "{farthest} m/s");
    assert!(gait.weights[0].value > 0.99, "standing again: {:?}", gait.weights);
  }

  /// Runs `gait` through a jump at `speed` (m/s) that lands falling at `fall`
  /// (m/s), under 25 m/s².
  fn jump(gait: &mut Gait, speed: f32, fall: f32) {
    let (dt, mut climb) = (1. / 60., 12.);
    while climb > -fall {
      gait.advance(Movement { speed, climb, ..Default::default() }, dt);
      let total: f32 = gait.layers().iter().map(|l| l.weight).sum();
      assert!((total - 1.).abs() < 1e-3, "{total}");
      climb -= 25. * dt;
    }
  }

  /// Weight of `motion`.
  fn weight(gait: &Gait, motion: Motion) -> f32 {
    gait.layers().iter().filter(|l| l.clip == gait.clips[motion as usize]).map(|l| l.weight).sum()
  }

  #[test]
  fn a_jump_plays_once_from_take_off_to_landing() {
    let mut gait = gait();
    (0..60).for_each(|_| gait.advance(on_ground(11.3), 1. / 60.));
    assert_eq!(weight(&gait, Motion::RunJump), 0., "not on the ground");
    jump(&mut gait, 11.3, 0.);
    assert!((gait.jump_phase - 0.5).abs() < 0.04 && weight(&gait, Motion::RunJump) > 0.95, "halfway at the top");
    let mut gait = super::tests::gait();
    jump(&mut gait, 2.5, 12.);
    assert!(gait.jump_phase > 0.97, "down by the end");
    (0..30).for_each(|_| gait.advance(on_ground(2.5), 1. / 60.));
    assert!(weight(&gait, Motion::Walk) > 0.98, "walking on");
  }

  #[test]
  fn a_moving_landing_blends_straight_into_the_stride() {
    for (speed, jumping, motion) in [(2.5, Motion::JumpStart, Motion::Walk), (11.3, Motion::RunJump, Motion::RunFemale)] {
      let mut gait = gait();
      (0..60).for_each(|_| gait.advance(on_ground(speed), 1. / 60.));
      jump(&mut gait, speed, 12.);
      for _ in 0..30 {
        gait.advance(on_ground(speed), 1. / 60.);
        let both = weight(&gait, jumping) + weight(&gait, motion);
        assert!(both > 0.99, "nothing in between: {both}");
      }
      assert!(weight(&gait, motion) > 0.98);
    }
  }

  #[test]
  fn bumps_dont_jump_but_falls_do() {
    let mut gait = gait();
    let off = |climb| Movement { speed: 11.3, climb, ..Default::default() };
    (0..6).for_each(|_| gait.advance(off(-1.), 1. / 60.));
    assert_eq!(gait.jump.value, 0., "a tenth of a second off a bump");
    gait.advance(on_ground(11.3), 1. / 60.);
    assert!(!gait.touching_down, "nor land");
    (0..60).for_each(|_| gait.advance(off(-36.), 1. / 60.));
    assert!(gait.jump.value > 0.99 && gait.jump_phase > 0.99, "off a cliff");
  }

  #[test]
  fn crouching_has_its_own_stand_and_walk() {
    let mut gait = gait();
    let crouched = |speed| Movement { crouched: true, ..on_ground(speed) };
    (0..60).for_each(|_| gait.advance(crouched(0.), 1. / 60.));
    assert!(weight(&gait, Motion::CrouchIdle) > 0.98);
    (0..60).for_each(|_| gait.advance(crouched(1.9), 1. / 60.));
    assert!(weight(&gait, Motion::CrouchWalk) > 0.98);
    (0..60).for_each(|_| gait.advance(on_ground(0.), 1. / 60.));
    assert!(weight(&gait, Motion::Idle) > 0.98, "up again");
  }

  #[test]
  fn every_motion_can_be_shown_on_its_own() {
    let mut gait = gait();
    for (i, (name, motion)) in Motion::ALL.into_iter().enumerate() {
      assert_eq!(motion as usize, i, "{name} is out of order");
      (0..60).for_each(|_| gait.show(motion, 1. / 60.));
      assert!(weight(&gait, motion) > 0.98, "{name}");
    }
    gait.advance(on_ground(0.), 1. / 60.);
    assert!(gait.shown.is_none(), "until it moves again");
  }

  #[test]
  fn it_stands_at_once_whatever_it_did_before() {
    let mut gait = gait();
    (0..60).for_each(|_| gait.advance(on_ground(11.3), 1. / 60.));
    (0..30).for_each(|_| gait.advance(Movement { climb: -10., ..Default::default() }, 1. / 60.));
    gait.stand();
    for _ in 0..30 {
      assert!(weight(&gait, Motion::Idle) > 0.99);
      gait.advance(on_ground(0.), 1. / 60.);
    }
  }

  #[test]
  fn it_lands_to_stay_but_not_to_go_on() {
    // Speed at take-off, and whether it's told to go on after landing.
    for (speed, going) in [(0., false), (0., true), (2.5, false), (11.3, false), (11.3, true)] {
      let mut gait = gait();
      (0..60).for_each(|_| gait.advance(on_ground(speed), 1. / 60.));
      jump(&mut gait, speed, 12.);
      // Slowing down without going on is still landing.
      (0..30).for_each(|i| gait.advance(Movement { going, ..on_ground(speed * 0.8f32.powi(i)) }, 1. / 60.));
      let landing = weight(&gait, Motion::JumpLand);
      assert!(if going { landing == 0. } else { landing > 0.95 }, "{speed} m/s, going on: {going}: {landing}");
      gait.advance(Movement { going: true, ..on_ground(1.) }, 1. / 60.);
      (0..40).for_each(|_| gait.advance(on_ground(2.5), 1. / 60.));
      assert!(weight(&gait, Motion::JumpLand) < 0.02, "setting off cuts it short");
    }
  }

  #[test]
  fn loops_have_no_hitch_at_their_ends() {
    let rig = gait().rig;
    let points: Vec<usize> = ["CC_Base_Hip", "CC_Base_Head", "CC_Base_L_Foot", "CC_Base_R_Foot"]
      .map(|name| rig.bones.iter().position(|b| b.name.starts_with(name)).unwrap())
      .into();
    let loops = Motion::ALL.into_iter().filter(|(name, _)| !name.contains("Jump"));
    for (name, _) in loops {
      let clip = rig.clip(name).unwrap();
      let n = 200;
      let poses: Vec<_> = (0..n).map(|i| rig.pose(&[Layer { clip, time: i as f32 / n as f32 * rig.clips[clip].duration, weight: 1. }])).collect();
      for &bone in &points {
        let at = |i: usize| poses[i % n][bone].column(3).xyz();
        // How much its velocity changes from one step to the next.
        let bend = |i: usize| (at(i + 1) - at(i) * 2. + at(i + n - 1)).norm();
        let seam = (n - 3..n + 3).map(bend).fold(0., f32::max);
        let most = (3..n - 3).map(bend).fold(0., f32::max);
        assert!(seam < 1.2 * most + 1e-4, "{name} {}: {seam} at the ends, {most} at most elsewhere", rig.bones[bone].name);
      }
    }
  }

  #[test]
  fn a_moving_jump_differs_from_a_standing_one() {
    // Speed on the ground, then in the air.
    for (from, then, crouched, motion) in [
      (0., 0., false, Motion::JumpStart),
      (0., 2.5, false, Motion::JumpStart),
      (2.5, 0., false, Motion::JumpStart),
      (2.5, 11.3, false, Motion::JumpStart),
      (11.3, 2.5, false, Motion::RunJump),
      (0., 0., true, Motion::JumpStart),
    ] {
      let mut gait = gait();
      (0..60).for_each(|_| gait.advance(Movement { crouched, ..on_ground(from) }, 1. / 60.));
      jump(&mut gait, then, 0.);
      assert!(weight(&gait, motion) > 0.95, "{motion:?} from {from} m/s");
    }
  }
}
