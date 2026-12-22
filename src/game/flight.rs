//! The shuttle's flight: its own controls, engines, fuel, wings and wheels.
//! See [`Flight`] and the book's *Flight* chapter.
//!
//! Everything is a force on a mass: the engines push along the nose and burn
//! fuel (lighter as they do), the wings lift across the airflow in proportion
//! to the air's density, the speed squared and the angle of attack, and stall
//! past [`STALL`]; drag grows the same way. Turning is torque over inertia:
//! control surfaces bite as the air pressure from speed grows, small thrusters
//! turn it a little in space, and in the air it swings into the wind. On the
//! ground it rolls on wheels: freely along the nose, gripping sideways.

use nalgebra::{UnitQuaternion, Vector2, Vector3};
use serde::{Deserialize, Serialize};

use crate::game::motion::{self, Environment, Gravity};
use crate::input::InputState;

/// Mass (kg) with empty tanks, about a space shuttle orbiter's (78 t), and
/// the most fuel it carries.
pub const DRY_MASS: f64 = 80_000.;
pub const FUEL_MASS: f64 = 100_000.;
/// Mass (kg) with full tanks: the engines and wings are sized for it (see
/// [`THRUST`] and [`WING`]), so a bigger tank flies the same, only further.
const FULL_MASS: f64 = DRY_MASS + FUEL_MASS;
/// Speed (m/s) the engines throw their exhaust at: with the tanks full, about
/// 3.2 km/s of change in speed. Orbit low over this small planet needs about
/// 1.2 km/s, and escaping it 1.8 km/s, but the thick low air and gravity take
/// their share on the way up: a climb that turns toward the horizon uses about
/// 1.8 km/s from the runway and leaves enough to come back down, or to try
/// again; straight up wastes much of it.
const EXHAUST_SPEED: f64 = 4_000.;
/// The engines' full push (N): 1.15 times the full shuttle's weight at sea level
/// (gravity 25 m/s²), so a vertical climb is slow until the tanks lighten.
const THRUST: f64 = 1.15 * 25. * FULL_MASS;
/// Share of [`THRUST`] the reverse thrusters push back with: backing up on
/// the ground, slowing down in the air and in space.
const REVERSE_SHARE: f64 = 0.15;
/// Full mass (kg) on each square metre of wing, as the real shuttle's
/// (250 m² for 145 t): sets the takeoff and stall speeds with full tanks.
const WING_LOADING: f64 = 580.;
/// Wing area (m²): 310 m², sized for the full shuttle, and sea-level air
/// (kg/m³).
const WING: f64 = FULL_MASS / WING_LOADING;
const SEA_AIR: f64 = 1.225;
/// Lift per radian of angle of attack, and the angle it stalls at (rad, 18°).
const LIFT_SLOPE: f64 = 3.5;
pub const STALL: f64 = 0.31;
/// Drag: of the bare hull, the lowered gear's, from lifting (per lift²), and of
/// a hull broadside to the air (per sin² of the angle).
const HULL_DRAG: f64 = 0.08;
const GEAR_DRAG: f64 = 0.03;
const LIFT_DRAG: f64 = 0.17;
const BROADSIDE_DRAG: f64 = 1.2;
/// Sideways force per radian of sideslip: the fin and the hull.
const SIDE_SLOPE: f64 = 1.2;
/// Air pressure (Pa) from speed at which control surfaces reach their
/// [`SURFACES`] authority: 150 m/s (540 km/h) at sea level. They bite more
/// above it, up to [`MOST_PRESSURE`] times as much.
const PRESSURE: f64 = 0.5 * SEA_AIR * 150. * 150.;
const MOST_PRESSURE: f64 = 3.;
/// Angular acceleration (rad/s²) at full stick: from the control surfaces at
/// [`PRESSURE`], and from the thrusters anywhere. Pitch, yaw, roll: yaw is
/// the weakest, as on any aircraft.
const SURFACES: Vector3<f64> = Vector3::new(1.2, 0.35, 2.2);
const THRUSTERS: Vector3<f64> = Vector3::new(0.25, 0.1, 0.35);
/// The thrusters' sideways and up/down push (N), off the ground: a gentle
/// nudge (about 0.6 m/s² full, 1.2 m/s² dry), for lining up rather than
/// changing orbit.
const STRAFE: f64 = 0.02 * THRUST;
/// Share of an axis's authority the thrusters must give, turning it, for the
/// panel to show them firing: where the air does little.
const THRUSTERS_SHOWN: f64 = 0.5;
/// How hard the air damps turning (1/s at [`PRESSURE`]), and swings the nose
/// into the airflow (rad/s² per rad of angle of attack and sideslip).
const DAMPING: Vector3<f64> = Vector3::new(2.0, 1.5, 3.0);
const WEATHERVANE: (f64, f64) = (4.0, 3.0);
/// Nose-wheel steering on the ground (rad/s²), and how hard the wheels stop
/// the hull turning in roll and pitch (1/s).
const STEERING: f64 = 1.5;
const WHEELS_HOLD: f64 = 8.;
/// Tightest turn (m, radius) the nose wheel steers on the ground, as a car's:
/// it yaws at most at the speed along the nose over this, so it can't turn
/// standing still (about 8°/s at 20 km/h), and turns the other way rolling
/// backwards.
const MIN_TURN_RADIUS: f64 = 40.;
/// Attitude hold: how hard it pulls back to the held attitude (1/s², per
/// radian off) and stops turning (1/s), within the authority there.
const HOLD: f64 = 4.;
const ASSIST: f64 = 4.;
/// Wing leveler, as a light aircraft's autopilot has: in the
/// [`AttitudeMode::Hold`] mode with roll let go, a held bank under this (rad, 10°) eases back to wings
/// level with the horizon, keeping the pitch and heading. Steeper banks are
/// held as they are.
const LEVEL_BANK: f64 = 10f64.to_radians();
/// How fast it rolls level (rad/s, 3°/s) at most, and how long (s) it takes
/// to take out a bank close to level: the rate eases off to none at level,
/// so it never snaps or overshoots.
const LEVEL_RATE: f64 = 3f64.to_radians();
const LEVEL_EASE: f64 = 1.;
/// With the nose steeper than this above or below the horizon (rad, 75°),
/// the bank means little (none straight up), and it isn't leveled.
const LEVEL_PITCH: f64 = 75f64.to_radians();
/// Slower than this (m/s) the velocity points nowhere much: the
/// [`AttitudeMode::Prograde`] and [`AttitudeMode::Retrograde`] modes hold
/// as [`AttitudeMode::Hold`] does.
const AIM_SPEED: f64 = 1.;
/// With the velocity steeper than this above or below the horizon (rad,
/// 85°), "wings level" means little: aiming along it keeps the roll it has.
const AIM_VERTICAL: f64 = 85f64.to_radians();
/// How fast the throttle moves (per second): up while W is held, back to idle
/// when let go and down while S is held, on auto; either way on hold.
const AUTO: (f64, f64, f64) = (0.5, 0.4, 1.5);
const HOLD_RATE: f64 = 0.5;
/// How fast the reverse thrust comes and goes (per second).
const REVERSE_RATE: f64 = 1.0;
/// Below this speed (m/s) along the nose on the ground, it's stopped: S then
/// reverses.
const STOPPED: f64 = 0.5;
/// Friction over weight on the ground: rolling along the nose, gripping
/// sideways, braking, and sliding on the belly with the gear up.
pub const ROLLING: f64 = 0.015;
pub const GRIP: f64 = 0.9;
pub const BRAKES: f64 = 0.35;
pub const BELLY: f64 = 0.5;
/// Share of the tanks refilled each second, landed and stopped with the
/// engines off.
const REFUEL: f64 = 0.05;

/// How W and S work the throttle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThrottleMode {
  /// W opens it while held, and it eases back to idle when let go, so the
  /// shuttle slows by itself. (Saved as `Arcade` or `Dynamic` before.)
  #[default]
  #[serde(alias = "Arcade", alias = "Dynamic")]
  Auto,
  /// W and S move it, and it holds wherever it's left. (Saved as `Manual`
  /// or `Fixed` before.)
  #[serde(alias = "Manual", alias = "Fixed")]
  Hold,
}

/// What attitude hold (T) holds, once the keys are let go. Every mode but
/// [`Off`](Self::Off) pulls to its target on each axis not steered and stops
/// the spin, within the authority the surfaces and thrusters have there;
/// steering an axis overrides it, and letting go resumes. On the ground the
/// wheels hold it, in every mode alike.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AttitudeMode {
  /// Nothing holds it: in the air the nose weathervanes into the airflow, in
  /// space it keeps whatever spin it had.
  Off,
  /// The attitude let go at, carried with the local horizon as it moves over
  /// the curved planet, with the wing leveler easing small banks level.
  #[default]
  Hold,
  /// The nose along the velocity (relative to the planet), wings level with
  /// the horizon. As [`Hold`](Self::Hold) below [`AIM_SPEED`].
  Prograde,
  /// The nose against the velocity, wings level with the horizon. As
  /// [`Hold`](Self::Hold) below [`AIM_SPEED`].
  Retrograde,
  /// The attitude let go at, fixed among the stars: not carried with the
  /// horizon, and not leveled.
  Inertial,
}

impl AttitudeMode {
  /// Every mode, in the order H cycles through them.
  pub const ALL: [Self; 5] = [Self::Off, Self::Hold, Self::Prograde, Self::Retrograde, Self::Inertial];

  /// The mode H switches to from this one: the next of [`Self::ALL`], round
  /// to the first after the last.
  pub fn next(self) -> Self {
    let i = Self::ALL.iter().position(|&m| m == self).unwrap_or(0);
    Self::ALL[(i + 1) % Self::ALL.len()]
  }

  /// A short name, for the flight panel.
  pub fn label(self) -> &'static str {
    match self {
      Self::Off => "Off",
      Self::Hold => "Hold",
      Self::Prograde => "Pro",
      Self::Retrograde => "Retro",
      Self::Inertial => "Inert",
    }
  }

  /// Whether it holds anything (all but [`Off`](Self::Off)).
  pub fn holds(self) -> bool {
    self != Self::Off
  }

  /// Whether the attitude it holds turns with the local horizon: all that
  /// hold but [`Inertial`](Self::Inertial).
  fn follows_horizon(self) -> bool {
    self.holds() && self != Self::Inertial
  }

  /// What it does at `speed` (m/s): aiming along a velocity too slow to point
  /// anywhere holds as [`Hold`](Self::Hold) does.
  fn at(self, speed: f64) -> Self {
    match self {
      Self::Prograde | Self::Retrograde if speed < AIM_SPEED => Self::Hold,
      mode => mode,
    }
  }

  /// The attitude it aims for from `attitude` with `velocity` under the
  /// local `up`, if it aims along the velocity: the nose along it (or against
  /// it, retrograde), wings level with the horizon. See [`aimed`].
  fn aim(self, attitude: UnitQuaternion<f64>, velocity: Vector3<f64>, up: Vector3<f64>) -> Option<UnitQuaternion<f64>> {
    match self.at(velocity.norm()) {
      Self::Prograde => Some(aimed(attitude, velocity, up)),
      Self::Retrograde => Some(aimed(attitude, -velocity, up)),
      _ => None,
    }
  }
}

/// The pilot's controls for one step, each `-1..=1`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Controls {
  /// W (+1) and S (-1).
  pub throttle: f64,
  /// About the shuttle's right, up and tail: ↓ (nose up) and ↑, A (left) and
  /// D, ← (bank left) and →.
  pub turn: Vector3<f64>,
  /// Thrusters' push along the shuttle's right (E, and Q left) and up (R,
  /// and V down), off the ground.
  pub strafe: Vector2<f64>,
  /// The wheel brakes (C), on the ground.
  pub brake: bool,
}

/// Which thrusters are firing: turning about each axis (where they, not the
/// air, do most of it) and pushing sideways or up and down.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rcs {
  pub pitch: bool,
  pub yaw: bool,
  pub roll: bool,
  pub strafe: bool,
}

impl Rcs {
  /// What's firing, in words ("Pitch · Roll"), or None.
  pub fn label(&self) -> Option<String> {
    let names = [(self.pitch, "Pitch"), (self.yaw, "Yaw"), (self.roll, "Roll"), (self.strafe, "Strafe")];
    let on: Vec<_> = names.iter().filter(|(on, _)| *on).map(|(_, name)| *name).collect();
    (!on.is_empty()).then(|| on.join(" · "))
  }
}

impl Controls {
  /// W/S throttle, A/D yaw, ↑/↓ pitch, ←/→ roll, Q/E and R/V strafe, C
  /// brakes.
  pub fn from_input(input: &InputState) -> Self {
    let axis = |plus, minus| (input.is_held(plus) as i8 - input.is_held(minus) as i8) as f64;
    Self {
      throttle: axis("KeyW", "KeyS"),
      turn: Vector3::new(axis("ArrowDown", "ArrowUp"), axis("KeyA", "KeyD"), axis("ArrowLeft", "ArrowRight")),
      strafe: Vector2::new(axis("KeyE", "KeyQ"), axis("KeyR", "KeyV")),
      brake: input.is_held("KeyC"),
    }
  }
}

/// Where the shuttle is and how it's moving, for a [`Flight::step`].
#[derive(Clone, Copy, Debug)]
pub struct Pose {
  pub position: Vector3<f64>,
  pub velocity: Vector3<f64>,
  pub attitude: UnitQuaternion<f64>,
  /// On its wheels (or belly).
  pub grounded: bool,
}

/// What the air does to the shuttle at a [`Pose`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Air {
  /// Force (N), lift, side force and drag together.
  pub force: Vector3<f64>,
  /// Pressure from speed (Pa).
  pub pressure: f64,
  /// Angle of attack and sideslip (rad).
  pub attack: f64,
  pub slip: f64,
}

/// The shuttle's flight state, decoupled from the player on foot: throttle,
/// fuel, how it's turning, and its switches.
#[derive(Clone, Debug)]
pub struct Flight {
  /// Engines, `0..=1` of full thrust.
  pub throttle: f64,
  /// Reverse thrust, `0..=1` of [`REVERSE_SHARE`]: backing up on the ground,
  /// slowing down in flight.
  pub reverse: f64,
  /// Fuel left (kg).
  pub fuel: f64,
  /// Turn rates (rad/s) about its right, up and tail: pitch, yaw, roll.
  pub rates: Vector3<f64>,
  /// Attitude hold (T): what it holds on any axis not steered, and stops
  /// turning about. See [`AttitudeMode`]; change it with
  /// [`Self::set_attitude`].
  pub attitude: AttitudeMode,
  /// The attitude held, or aimed for.
  held: Option<UnitQuaternion<f64>>,
  /// Whether [`Self::held`] is last step's aim along the velocity
  /// (prograde or retrograde), whose turning the hold follows.
  aiming: bool,
  /// Gear down (G): rolls on wheels; up, it slides on its belly.
  pub gear: bool,
  /// Brakes on: C held on the ground, or stopped there at idle.
  pub braking: bool,
  pub mode: ThrottleMode,
  /// Acceleration felt (m/s²) last step: everything but gravity.
  pub felt: Vector3<f64>,
  /// The air last step.
  pub air: Air,
  /// The thrusters firing last step.
  pub rcs: Rcs,
}

impl Default for Flight {
  fn default() -> Self {
    Self {
      throttle: 0.,
      reverse: 0.,
      fuel: FUEL_MASS,
      rates: Vector3::zeros(),
      attitude: AttitudeMode::default(),
      held: None,
      aiming: false,
      gear: true,
      braking: false,
      mode: ThrottleMode::Auto,
      felt: Vector3::zeros(),
      air: Air::default(),
      rcs: Rcs::default(),
    }
  }
}

/// What of a [`Flight`] a saved game keeps: its tanks and switches. The
/// throttle mode is the pilot's, kept apart.
///
/// Saves from before the [`AttitudeMode`]s kept attitude hold as
/// `"assist": true` or `false`: those load as [`AttitudeMode::Hold`] and
/// [`AttitudeMode::Off`] (see [`SavedFlight`]). It's written as `attitude`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "SavedFlight")]
pub struct FlightState {
  pub fuel: f64,
  pub throttle: f64,
  pub attitude: AttitudeMode,
  pub gear: bool,
}

impl Default for FlightState {
  fn default() -> Self {
    Flight::default().state()
  }
}

/// A [`FlightState`] as read from a save, old or new: anything missing is as
/// [`FlightState::default`], and an old `assist` stands in for a missing
/// `attitude`.
#[derive(Deserialize)]
#[serde(default)]
struct SavedFlight {
  fuel: f64,
  throttle: f64,
  attitude: Option<AttitudeMode>,
  assist: Option<bool>,
  gear: bool,
}

impl Default for SavedFlight {
  fn default() -> Self {
    let state = FlightState::default();
    Self { fuel: state.fuel, throttle: state.throttle, attitude: None, assist: None, gear: state.gear }
  }
}

impl From<SavedFlight> for FlightState {
  fn from(saved: SavedFlight) -> Self {
    let old = saved.assist.map(|on| if on { AttitudeMode::Hold } else { AttitudeMode::Off });
    let attitude = saved.attitude.or(old).unwrap_or_default();
    Self { fuel: saved.fuel, throttle: saved.throttle, attitude, gear: saved.gear }
  }
}

/// Friction over weight on the ground, along the nose and sideways.
#[derive(Clone, Copy, Debug)]
pub struct Grip {
  pub nose: Vector3<f64>,
  pub along: f64,
  pub side: f64,
}

impl Flight {
  /// What a saved game keeps of it.
  pub fn state(&self) -> FlightState {
    FlightState { fuel: self.fuel, throttle: self.throttle, attitude: self.attitude, gear: self.gear }
  }

  /// Back as `state` says, not turning, attitude hold holding whatever attitude
  /// it's in.
  pub fn restore(&mut self, state: &FlightState) {
    *self = Self {
      fuel: state.fuel.clamp(0., FUEL_MASS),
      throttle: state.throttle.clamp(0., 1.),
      attitude: state.attitude,
      gear: state.gear,
      mode: self.mode,
      ..Self::default()
    };
  }

  /// Mass (kg) now.
  pub fn mass(&self) -> f64 {
    DRY_MASS + self.fuel
  }

  /// Share of the tanks left.
  pub fn fuel_share(&self) -> f64 {
    self.fuel / FUEL_MASS
  }

  /// The engines' push along the nose (N): reversed is negative. None with
  /// the tanks dry.
  fn thrust(&self) -> f64 {
    if self.fuel <= 0. {
      return 0.;
    }
    THRUST * (self.throttle - REVERSE_SHARE * self.reverse)
  }

  /// Switches (H, G) and the throttle mode (T), on their key presses. H
  /// cycles the [`AttitudeMode`]s (see [`AttitudeMode::next`]).
  pub fn switch(&mut self, input: &InputState, grounded: bool) {
    if input.just_pressed("KeyH") {
      self.set_attitude(self.attitude.next());
    }
    // The gear can't be raised with the shuttle standing on it.
    if input.just_pressed("KeyG") && (!self.gear || !grounded) {
      self.gear = !self.gear;
    }
    if input.just_pressed("KeyT") {
      self.toggle_mode();
    }
  }

  /// Holds as `mode` says from now: whatever it holds, it takes up from the
  /// attitude it's in.
  pub fn set_attitude(&mut self, mode: AttitudeMode) {
    self.attitude = mode;
    self.held = None;
    self.aiming = false;
  }

  /// Auto throttle to hold, or back.
  pub fn toggle_mode(&mut self) {
    self.mode = match self.mode {
      ThrottleMode::Auto => ThrottleMode::Hold,
      ThrottleMode::Hold => ThrottleMode::Auto,
    };
  }

  /// Moves the throttle, reverse and brakes by `controls` over `dt`.
  /// `forward` is the speed (m/s) along the nose.
  fn work_throttle(&mut self, controls: &Controls, grounded: bool, forward: f64, dt: f64) {
    let w = controls.throttle;
    let mut throttle = self.throttle;
    match self.mode {
      ThrottleMode::Auto => {
        let (up, idle, down) = AUTO;
        throttle += if w > 0. { up } else if w < 0. { -down } else { -idle } * dt;
      }
      ThrottleMode::Hold => throttle += w * HOLD_RATE * dt,
    }
    self.throttle = throttle.clamp(0., 1.);
    // C on the ground: the wheel brakes. Stopped at idle, they hold it, on a
    // slope too.
    let parked = grounded && w == 0. && self.throttle == 0. && self.reverse == 0. && forward.abs() < 2. * STOPPED;
    self.braking = grounded && (controls.brake || parked);
    // S with the throttle closed: reverse thrust, anywhere. On the ground it
    // slows the roll and then backs up; in flight it slows it down. W ends it.
    let backing = w < 0. && self.throttle == 0.;
    self.reverse = (self.reverse + if backing { REVERSE_RATE } else { -REVERSE_RATE } * dt).clamp(0., 1.);
  }

  /// What the air does at `pose` in `environment`, with the gear as it is.
  pub fn air(&self, pose: &Pose, gravity: &Gravity, environment: &Environment) -> Air {
    let density = SEA_AIR * environment.density(gravity, pose.position);
    let speed = pose.velocity.norm();
    let pressure = 0.5 * density * speed * speed;
    if pressure < 1e-6 {
      return Air::default();
    }
    let flow = pose.velocity / speed;
    let (nose, up, right) = (pose.attitude * -Vector3::z(), pose.attitude * Vector3::y(), pose.attitude * Vector3::x());
    let ahead = flow.dot(&nose);
    let attack = (-flow.dot(&up)).atan2(ahead);
    // Off the centre plane, whichever end leads: tail first it is near 0, not
    // ±180° (which flipped sign on rounding and shoved it sideways).
    let slip = flow.dot(&right).clamp(-1., 1.).asin();
    let lift = lift_coefficient(attack);
    let across = |axis: Vector3<f64>| (axis - flow * flow.dot(&axis)).try_normalize(1e-6).unwrap_or_else(Vector3::zeros);
    let broadside = 1. - ahead.clamp(-1., 1.).powi(2);
    let gear = if self.gear { GEAR_DRAG } else { 0. };
    let drag = HULL_DRAG + gear + LIFT_DRAG * lift * lift.min(LIFT_SLOPE * STALL) + BROADSIDE_DRAG * broadside;
    let force = pressure * WING * (across(up) * lift - across(right) * SIDE_SLOPE * slip - flow * drag);
    Air { force, pressure, attack, slip }
  }

  /// Advances the flight by `dt`: works the throttle, turns the shuttle by
  /// `controls`, the air and attitude hold, burns fuel, and returns the new
  /// velocity and attitude. The ground's push and friction come after
  /// (see [`Grip`]).
  pub fn step(
    &mut self,
    pose: &Pose,
    controls: &Controls,
    gravity: &Gravity,
    environment: &Environment,
    dt: f64,
  ) -> (Vector3<f64>, UnitQuaternion<f64>) {
    let nose = pose.attitude * -Vector3::z();
    let forward = pose.velocity.dot(&nose);
    self.work_throttle(controls, pose.grounded, forward, dt);

    // Holding to the horizon (or on the ground) the attitude goes round the
    // planet with it: moving over the curved planet turns the horizon, and a
    // nose pointed along an orbit stays along it. Inertial hold, and no hold,
    // leave it fixed among the stars.
    let mode = self.attitude.at(pose.velocity.norm());
    let mut attitude = pose.attitude;
    if mode.follows_horizon() || pose.grounded {
      attitude = carried(attitude, pose, gravity, dt);
      self.held = self.held.map(|held| carried(held, pose, gravity, dt));
    }

    // Turning: control torque, the air's damping and weathervaning, the
    // wheels, and attitude hold on any axis not steered.
    let air = self.air(pose, gravity, environment);
    let bite = (air.pressure / PRESSURE).min(MOST_PRESSURE);
    // The thrusters are for space: on the ground only the surfaces and wheels.
    let mut authority = SURFACES * bite + if pose.grounded { Vector3::zeros() } else { THRUSTERS };
    // The pilot's turn; rolling backwards the nose wheel steers it the other
    // way, as a car's.
    let mut turn = controls.turn;
    let wheels = pose.grounded && self.gear;
    if wheels {
      // Nose-wheel steering; the wheels keep it from rolling or pitching down.
      authority.y += STEERING;
      authority.z = 0.;
      if forward < 0. {
        turn.y = -turn.y;
      }
    }
    // What the air and the ground do to its turning, without the pilot.
    let mut passive = -DAMPING.component_mul(&self.rates) * bite;
    if pose.grounded {
      // The wheels hold it against the wind.
      passive.z -= WHEELS_HOLD * self.rates.z;
      passive.x -= WHEELS_HOLD * self.rates.x * if controls.turn.x == 0. { 1. } else { f64::from(self.rates.x < 0.) };
      passive.y -= WHEELS_HOLD * self.rates.y * (1. - controls.turn.y.abs());
    } else {
      passive.x -= WEATHERVANE.0 * bite * air.attack;
      passive.y -= WEATHERVANE.1 * bite * air.slip;
    }
    let mut spin = turn.component_mul(&authority) + passive;
    let steering = controls.turn != Vector3::zeros();
    if steering || pose.grounded || !mode.holds() || self.held.is_none() {
      self.held = Some(attitude);
    }
    // How fast (rad/s, about its own axes) the held attitude itself turns:
    // the hold turns with it, not lagging behind.
    let mut following = Vector3::zeros();
    // Prograde and retrograde aim along the velocity, from wherever it is,
    // once let go. As gravity and the air bend the path the aim turns, and
    // the hold follows it.
    let up = gravity.up(pose.position);
    let aim = if steering || pose.grounded { None } else { mode.aim(attitude, pose.velocity, up) };
    if let Some(aim) = aim {
      if let (true, Some(last)) = (self.aiming, self.held) {
        following = (last.inverse() * aim).scaled_axis() / dt;
      }
      self.held = Some(aim);
    }
    self.aiming = aim.is_some();
    // The wing leveler, holding: roll let go in the air at a small bank, the
    // held attitude rolls level at a gentle rate, and the hold follows it.
    if mode == AttitudeMode::Hold && !pose.grounded && controls.turn.z == 0. {
      if let Some(held) = self.held {
        let (rate, held) = level(held, up, dt);
        following.z = rate;
        self.held = Some(held);
      }
    }
    if mode.holds() {
      // How far it's turned from the held attitude, about its own axes.
      let off = self.held.map_or_else(Vector3::zeros, |held| (held.inverse() * attitude).scaled_axis());
      for i in 0..3 {
        if controls.turn[i] == 0. {
          let hold = if steering { 0. } else { HOLD * off[i] };
          let wanted = -hold - ASSIST * (self.rates[i] - following[i]);
          spin[i] = passive[i] + (wanted - passive[i]).clamp(-authority[i], authority[i]);
        }
      }
    }
    // The thrusters show firing on an axis turned where they give most of
    // the turning force (little air).
    let thrusters = |i: usize| {
      let control = spin[i] - passive[i];
      !pose.grounded && THRUSTERS[i] >= THRUSTERS_SHOWN * authority[i] && control.abs() > 0.1 * authority[i]
    };
    let mut rcs = Rcs { pitch: thrusters(0), yaw: thrusters(1), roll: thrusters(2), strafe: false };
    self.rates += spin * dt;
    if wheels {
      // The nose wheel turns it no tighter than its tightest turn.
      let most = forward.abs() / MIN_TURN_RADIUS;
      self.rates.y = self.rates.y.clamp(-most, most);
    }
    let attitude = attitude * UnitQuaternion::from_scaled_axis(self.rates * dt);

    // Forces over mass: engines, air, gravity. Drag never more than stops it.
    let mass = self.mass();
    // Strafing: the thrusters push sideways and up or down, off the ground
    // with fuel left.
    let strafe = controls.strafe.map(|s| s.clamp(-1., 1.));
    rcs.strafe = !pose.grounded && self.fuel > 0. && strafe != Vector2::zeros();
    let sideways = if rcs.strafe { pose.attitude * Vector3::new(strafe.x, strafe.y, 0.) * STRAFE } else { Vector3::zeros() };
    self.rcs = rcs;
    let push = (nose * self.thrust() + sideways) / mass;
    let mut airborne = air.force / mass * dt;
    let speed = pose.velocity.norm();
    if airborne.norm() > 0.9 * speed && speed > 0. {
      airborne *= 0.9 * speed / airborne.norm();
    }
    let velocity = pose.velocity + (gravity.accel(pose.position) + push) * dt + airborne;
    self.felt = push + airborne / dt;
    self.air = air;

    // Fuel: burned as pushed, refilled landed and stopped with the engines off.
    let burn = ((self.throttle + REVERSE_SHARE * self.reverse) * THRUST + sideways.norm()) / EXHAUST_SPEED * dt;
    self.fuel = (self.fuel - burn).max(0.);
    if pose.grounded && pose.velocity.norm() < STOPPED && self.throttle == 0. && self.reverse == 0. {
      self.fuel = (self.fuel + REFUEL * FUEL_MASS * dt).min(FUEL_MASS);
    }
    (velocity, attitude)
  }

  /// Friction on the ground over weight: wheels (rolling along the nose,
  /// gripping sideways, braked by S), or the belly with the gear up.
  pub fn grip(&self, attitude: UnitQuaternion<f64>) -> Grip {
    let nose = attitude * -Vector3::z();
    match (self.gear, self.braking) {
      (false, _) => Grip { nose, along: BELLY, side: BELLY },
      (true, true) => Grip { nose, along: BRAKES, side: GRIP },
      (true, false) => Grip { nose, along: ROLLING, side: GRIP },
    }
  }

  /// Where the shuttle goes from `pose` holding its throttle for `burn`
  /// seconds (or until the fuel runs out), then coasting, under gravity and
  /// the air, the attitude as its [`AttitudeMode`] holds it (taken as
  /// reached at once): to the horizon, leveling small banks (Hold); fixed
  /// (Inertial); along or against the velocity, wings level (Prograde,
  /// Retrograde); or, Off, fixed under power and swung into the airflow
  /// coasting:
  /// until it meets the ground (`ground` gives its distance from the centre
  /// along a direction; `relief` is the highest it gets above sea level), has
  /// gone once round the planet, or [`Path::LONGEST`] seconds pass.
  pub fn predict(
    &self,
    pose: &Pose,
    burn: f64,
    gravity: &Gravity,
    environment: &Environment,
    relief: f64,
    ground: impl Fn(Vector3<f64>) -> f64,
  ) -> Path {
    let mut flight = self.clone();
    let mut pose = Pose { grounded: false, ..*pose };
    let nose = pose.attitude * -Vector3::z();
    let start = pose.position - gravity.center;
    let mut path = Path::default();
    let (mut time, mut swept, mut last) = (0., 0., start);
    path.points.push((pose.position, true));
    let (mut highest, mut lowest) = ((start.norm(), 0., pose.position), (start.norm(), 0., pose.position));
    while time < Path::LONGEST {
      let r = pose.position - gravity.center;
      let speed = pose.velocity.norm().max(1.);
      // Short steps near the ground and in the air, long ones above it.
      let height = (r.norm() - gravity.surface_radius).max(200.);
      let share = if height > environment.top { 0.01 } else { 0.004 };
      let dt = (share * height / speed).clamp(0.05, 2.);
      let thrusting = time < burn && flight.fuel > 0. && (flight.throttle > 0. || flight.reverse > 0.);
      let mass = flight.mass();
      let up = gravity.up(pose.position);
      match flight.attitude.at(pose.velocity.norm()) {
        AttitudeMode::Hold => {
          // Attitude hold keeps the attitude to the horizon, and levels a
          // small bank.
          pose.attitude = carried(pose.attitude, &pose, gravity, dt);
          pose.attitude = level(pose.attitude, up, dt).1;
        }
        // Fixed among the stars.
        AttitudeMode::Inertial => {}
        mode @ (AttitudeMode::Prograde | AttitudeMode::Retrograde) => {
          pose.attitude = mode.aim(pose.attitude, pose.velocity, up).unwrap_or(pose.attitude);
        }
        AttitudeMode::Off => {
          if !thrusting {
            // Coasting, the air swings the nose into the flow.
            let flow = pose.velocity.try_normalize(1e-6).unwrap_or(nose);
            let turn = UnitQuaternion::rotation_between(&(pose.attitude * -Vector3::z()), &flow);
            pose.attitude = turn.unwrap_or_default() * pose.attitude;
          }
        }
      }
      let nose = pose.attitude * -Vector3::z();
      let air = flight.air(&pose, gravity, environment);
      let push = if thrusting { nose * flight.thrust() / mass } else { Vector3::zeros() };
      pose.velocity += (gravity.accel(pose.position) + push + air.force / mass) * dt;
      pose.position += pose.velocity * dt;
      if thrusting {
        flight.fuel = (flight.fuel - (flight.throttle + REVERSE_SHARE * flight.reverse) * THRUST / EXHAUST_SPEED * dt).max(0.);
      }
      time += dt;
      let r = pose.position - gravity.center;
      let up = r.normalize();
      swept += last.angle(&r);
      last = r;
      if r.norm() > highest.0 {
        highest = (r.norm(), time, pose.position);
      }
      if r.norm() < lowest.0 {
        lowest = (r.norm(), time, pose.position);
      }
      path.points.push((pose.position, thrusting));
      let near = r.norm() < gravity.surface_radius + relief + 50.;
      if near && r.norm() <= ground(up) {
        path.impact = Some((pose.position, time));
        break;
      }
      if swept > std::f64::consts::TAU {
        path.round = true;
        break;
      }
    }
    path.highest = (highest.0 - gravity.surface_radius, highest.1, highest.2);
    path.lowest = (lowest.0 - gravity.surface_radius, lowest.1, lowest.2);
    let pull = gravity.surface_g * gravity.surface_radius.powi(2);
    let r = (pose.position - gravity.center).norm();
    path.escapes = path.impact.is_none() && !path.round && pose.velocity.norm_squared() / 2. >= pull / r;
    path
  }
}

/// `attitude` turned over `dt` as the horizon under a shuttle at `pose` turns.
fn carried(attitude: UnitQuaternion<f64>, pose: &Pose, gravity: &Gravity, dt: f64) -> UnitQuaternion<f64> {
  let up = gravity.up(pose.position);
  let radius = (pose.position - gravity.center).norm().max(1.);
  let across = pose.velocity - up * pose.velocity.dot(&up);
  motion::turn(attitude, up.cross(&across), across.norm() / radius, dt)
}

/// `attitude` turned to point its nose along `direction` (relative to the
/// planet), the wings level with the horizon under the local `up`: its up
/// is `up` square to the nose. With `direction` steeper than
/// [`AIM_VERTICAL`], where level means little (nothing straight up), it
/// turns the shortest way there, keeping the roll it has.
fn aimed(attitude: UnitQuaternion<f64>, direction: Vector3<f64>, up: Vector3<f64>) -> UnitQuaternion<f64> {
  let Some(nose) = direction.try_normalize(1e-9) else { return attitude };
  if nose.dot(&up).abs() < AIM_VERTICAL.sin() {
    let roof = (up - nose * nose.dot(&up)).normalize();
    return UnitQuaternion::face_towards(&-nose, &roof);
  }
  let turn = UnitQuaternion::rotation_between(&(attitude * -Vector3::z()), &nose);
  // Straight back the shortest way is any way: over the top.
  let turn = turn.unwrap_or_else(|| UnitQuaternion::from_axis_angle(&(attitude * Vector3::x_axis()), std::f64::consts::PI));
  turn * attitude
}

/// The wing leveler's roll rate (rad/s, about the tail, as [`Flight::rates`])
/// for `attitude` under the local `up`, and `attitude` rolled about its nose
/// by it over `dt`, never past level. None (and `attitude` as it is) banked
/// past [`LEVEL_BANK`] or pitched past [`LEVEL_PITCH`].
fn level(attitude: UnitQuaternion<f64>, up: Vector3<f64>, dt: f64) -> (f64, UnitQuaternion<f64>) {
  let nose = attitude * -Vector3::z();
  if nose.dot(&up).abs() > LEVEL_PITCH.sin() {
    return (0., attitude);
  }
  // Right wing down is positive, as [`Telemetry::bank`]; rolling about the
  // tail by an angle takes as much off it.
  let bank = (-(attitude * Vector3::x()).dot(&up)).atan2((attitude * Vector3::y()).dot(&up));
  if bank.abs() >= LEVEL_BANK {
    return (0., attitude);
  }
  let rate = bank.signum() * LEVEL_RATE.min(bank.abs() / LEVEL_EASE);
  let roll = bank.signum() * (rate.abs() * dt).min(bank.abs());
  (rate, attitude * UnitQuaternion::from_axis_angle(&Vector3::z_axis(), roll))
}

/// Lift per unit of pressure and wing (`C_L`) at angle of attack `attack`
/// (rad): growing with it to the stall, then falling to what a flat plate
/// gives.
pub fn lift_coefficient(attack: f64) -> f64 {
  let a = attack.abs();
  let peak = LIFT_SLOPE * STALL;
  let cl = if a <= STALL {
    LIFT_SLOPE * a
  } else {
    // Past the stall the flow breaks away: down to about half within 9°,
    // then a flat plate's (most at 45°, none broadside).
    let fade = ((a - STALL) / 0.15).min(1.);
    let plate = 0.9 * (2. * a.min(std::f64::consts::FRAC_PI_2)).sin();
    peak * (1. - 0.5 * fade) * (1. - fade) + plate.min(peak * 0.5 + 0.2) * fade
  };
  cl * attack.signum()
}

/// A predicted flight (see [`Flight::predict`]).
#[derive(Clone, Debug, Default)]
pub struct Path {
  /// Points along it (world), and whether the engines are still pushing there.
  pub points: Vec<(Vector3<f64>, bool)>,
  /// Highest and lowest it gets above sea level (m), when (s from now) and
  /// where.
  pub highest: (f64, f64, Vector3<f64>),
  pub lowest: (f64, f64, Vector3<f64>),
  /// Where and when it meets the ground, if it does.
  pub impact: Option<(Vector3<f64>, f64)>,
  /// Whether it went once round the planet.
  pub round: bool,
  /// Whether it leaves for good: it ends neither down nor round, fast enough
  /// there that the planet's pull can't bring it back.
  pub escapes: bool,
}

impl Path {
  /// Longest it's followed (s): an hour, once round all but the highest
  /// orbits.
  pub const LONGEST: f64 = 3600.;

  /// Whether it went round the planet without coming down: an orbit.
  pub fn orbits(&self) -> bool {
    self.round && self.impact.is_none()
  }
}

/// How long (s) the engines are held at the throttle for the powered path.
pub const POWERED_BURN: f64 = 30.;

/// What the flight panel shows: a reading of the shuttle and its flight.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Telemetry {
  /// Speed (m/s), over the ground (along the horizon) and climbing.
  pub speed: f64,
  pub ground_speed: f64,
  pub climb: f64,
  /// Speed (m/s) a circular orbit needs at this height.
  pub orbit_speed: f64,
  /// Lowest height (m above sea level) an orbit can go round at: above the
  /// air and the highest ground. Set by the flight watch, which knows them.
  pub lowest_orbit: f64,
  /// Height (m) above sea level and above the ground under it.
  pub altitude: f64,
  pub above_ground: f64,
  /// Nose above the horizon, bank (right wing down), and heading from north
  /// (degrees).
  pub pitch: f64,
  pub bank: f64,
  pub heading: f64,
  /// Angle of attack (degrees), and stalling past [`STALL`].
  pub attack: f64,
  pub stalled: bool,
  /// Felt acceleration along the shuttle's up, in the planet's surface
  /// gravities.
  pub g: f64,
  pub throttle: f64,
  pub reverse: f64,
  /// Share of the tanks left, and mass (kg).
  pub fuel: f64,
  pub mass: f64,
  /// What attitude hold holds.
  pub attitude: AttitudeMode,
  pub gear: bool,
  pub braking: bool,
  /// On the ground.
  pub grounded: bool,
  pub mode: ThrottleMode,
  /// Coasting from here: highest and lowest above sea level (m) and when (s
  /// from now); when it meets the ground, if it does; whether it's an orbit.
  pub highest: Option<(f64, f64)>,
  pub lowest: Option<(f64, f64)>,
  pub impact: Option<f64>,
  pub orbit: bool,
  /// Fast enough to leave the planet for good.
  pub escaping: bool,
  /// The thrusters firing.
  pub rcs: Rcs,
  /// Speed as a share of the escape speed here (1 and over: escaping; a
  /// circular orbit is about 0.71).
  pub escape_share: f64,
}

impl Telemetry {
  /// Reads `flight` at `pose`, with the planet's north pole toward `north`,
  /// the ground `ground` (m) from the centre under it and the coasting `path`
  /// from there, if predicted.
  pub fn read(flight: &Flight, pose: &Pose, gravity: &Gravity, north: Vector3<f64>, ground: f64, path: Option<&Path>) -> Self {
    let r = pose.position - gravity.center;
    let up = r.normalize();
    let v = pose.velocity;
    let climb = v.dot(&up);
    let (nose, wing) = (pose.attitude * -Vector3::z(), pose.attitude * Vector3::x());
    let level = |d: Vector3<f64>| d - up * d.dot(&up);
    // North: toward the planet's north pole along the ground.
    let north = level(north).try_normalize(1e-9).unwrap_or_else(|| level(north.yzx()).normalize());
    let east = north.cross(&up);
    let flat = level(nose);
    let heading = flat.dot(&east).atan2(flat.dot(&north)).to_degrees().rem_euclid(360.);
    let degrees = |x: f64| x.clamp(-1., 1.).asin().to_degrees();
    let body_up = pose.attitude * Vector3::y();
    let path = path.filter(|p| p.points.len() > 1);
    Self {
      speed: v.norm(),
      ground_speed: level(v).norm() * gravity.surface_radius / r.norm(),
      climb,
      orbit_speed: gravity.circular_speed(r.norm()),
      lowest_orbit: 0.,
      altitude: r.norm() - gravity.surface_radius,
      above_ground: r.norm() - ground,
      pitch: degrees(nose.dot(&up)),
      bank: (-wing.dot(&up)).atan2(body_up.dot(&up)).to_degrees(),
      heading,
      // Too slow for the air to have a direction.
      attack: if v.norm() > 5. { flight.air.attack.to_degrees() } else { 0. },
      stalled: flight.air.attack.abs() > STALL && flight.air.pressure > 50. && !pose.grounded,
      g: flight.felt.dot(&body_up) / gravity.surface_g,
      throttle: flight.throttle,
      reverse: flight.reverse,
      fuel: flight.fuel_share(),
      mass: flight.mass(),
      attitude: flight.attitude,
      gear: flight.gear,
      braking: flight.braking,
      grounded: pose.grounded,
      mode: flight.mode,
      highest: path.map(|p| (p.highest.0, p.highest.1)),
      lowest: path.filter(|p| p.impact.is_none()).map(|p| (p.lowest.0, p.lowest.1)),
      impact: path.and_then(|p| p.impact.map(|(_, t)| t)),
      orbit: path.is_some_and(Path::orbits),
      escaping: v.norm_squared() / 2. >= gravity.surface_g * gravity.surface_radius.powi(2) / r.norm(),
      escape_share: v.norm() / (2. * gravity.surface_g * gravity.surface_radius.powi(2) / r.norm()).sqrt(),
      rcs: flight.rcs,
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  const R: f64 = 63_700.;

  fn planet() -> (Gravity, Environment) {
    (Gravity::new(Vector3::zeros(), R), Environment::default())
  }

  /// Level on the ground at the top of the planet, nose along −Z.
  fn on_ground() -> Pose {
    Pose {
      position: Vector3::new(0., R + 5., 0.),
      velocity: Vector3::zeros(),
      attitude: UnitQuaternion::identity(),
      grounded: true,
    }
  }

  /// One step on the ground: the ground holds it up and its friction acts,
  /// as `keep_above` does in the game.
  fn roll(flight: &mut Flight, pose: &mut Pose, controls: &Controls, dt: f64) {
    let (gravity, env) = planet();
    let (mut v, attitude) = flight.step(pose, controls, &gravity, &env, dt);
    let up = Vector3::y();
    let into = -v.dot(&up).min(0.);
    if into > 0. && pose.grounded {
      v += up * into;
      let grip = flight.grip(attitude);
      let nose = (grip.nose - up * grip.nose.dot(&up)).normalize();
      let along = v.dot(&nose);
      let side = v - up * v.dot(&up) - nose * along;
      let along = along.signum() * (along.abs() - grip.along * into).max(0.);
      let side = side * (1. - grip.side * into / side.norm().max(1e-9)).max(0.);
      v = up * v.dot(&up) + nose * along + side;
    }
    // On the ground it can only pitch up (with the wheels behind).
    pose.attitude = attitude;
    pose.velocity = v;
    pose.position += v * dt;
    pose.grounded = pose.position.y <= R + 5. + 1e-6;
    if pose.grounded {
      pose.position.y = R + 5.;
    }
  }

  #[test]
  fn throttle_modes_saved_under_old_names_still_load() {
    for (saved, mode) in [("\"Arcade\"", ThrottleMode::Auto), ("\"Dynamic\"", ThrottleMode::Auto), ("\"Manual\"", ThrottleMode::Hold), ("\"Fixed\"", ThrottleMode::Hold)] {
      assert_eq!(serde_json::from_str::<ThrottleMode>(saved).unwrap(), mode, "{saved}");
    }
    assert_eq!(serde_json::to_string(&ThrottleMode::Hold).unwrap(), "\"Hold\"");
  }

  #[test]
  fn auto_throttle_eases_back_and_hold_stays() {
    let (gravity, env) = planet();
    let pose = Pose { grounded: false, position: Vector3::new(0., R + 20_000., 0.), ..on_ground() };
    let mut flight = Flight::default();
    let w = Controls { throttle: 1., ..Default::default() };
    for _ in 0..120 {
      flight.step(&pose, &w, &gravity, &env, 1. / 60.);
    }
    assert!((flight.throttle - 1.).abs() < 1e-9, "2 s of W opens it all the way");
    for _ in 0..60 {
      flight.step(&pose, &Controls::default(), &gravity, &env, 1. / 60.);
    }
    assert!((flight.throttle - 0.6).abs() < 0.02, "let go, it eases back: {}", flight.throttle);
    flight.mode = ThrottleMode::Hold;
    let before = flight.throttle;
    for _ in 0..120 {
      flight.step(&pose, &Controls::default(), &gravity, &env, 1. / 60.);
    }
    assert_eq!(flight.throttle, before, "hold stays put");
  }

  #[test]
  fn taking_off_needs_a_run_and_c_brakes_and_s_reverses() {
    let mut flight = Flight::default();
    let mut pose = on_ground();
    let dt = 1. / 60.;
    let w = Controls { throttle: 1., ..Default::default() };
    // Full throttle along the ground, then the nose up once it's fast.
    let mut run = 0.;
    let mut lifted = None;
    for i in 0..60 * 30 {
      let speed = pose.velocity.norm();
      let controls = Controls { turn: Vector3::new(if speed > 120. { 1. } else { 0. }, 0., 0.), ..w };
      let start = pose.position;
      roll(&mut flight, &mut pose, &controls, dt);
      run += (pose.position - start).norm();
      if !pose.grounded && pose.position.y > R + 15. {
        lifted = Some((i as f64 * dt, run, speed));
        break;
      }
    }
    let (time, run, speed) = lifted.expect("it takes off");
    assert!(run > 250. && run < 2_500., "lifted off after {run:.0} m, {time:.1} s, at {:.0} km/h", speed * 3.6);
    assert!(speed > 100., "lifts off at {:.0} km/h", speed * 3.6);

    // Back on the ground at speed: C brakes it to a stop, and it stays.
    let mut flight = Flight::default();
    let mut pose = Pose { velocity: Vector3::new(0., 0., -60.), ..on_ground() };
    let c = Controls { brake: true, ..Default::default() };
    let mut stopped_after = None;
    for i in 0..60 * 40 {
      roll(&mut flight, &mut pose, &c, dt);
      if stopped_after.is_none() && pose.velocity.z > -STOPPED {
        stopped_after = Some(i as f64 * dt);
      }
    }
    let stopped = stopped_after.expect("the brakes stop it");
    assert!(stopped > 5. && stopped < 20., "stopped from 216 km/h in {stopped:.1} s");
    assert!(pose.velocity.norm() < STOPPED && flight.reverse == 0., "and holds it: {:?}", pose.velocity);

    // S instead: reverse thrust slows the roll, without the brakes, then
    // backs it up.
    let mut flight = Flight::default();
    let mut pose = Pose { velocity: Vector3::new(0., 0., -60.), ..on_ground() };
    let s = Controls { throttle: -1., ..Default::default() };
    for _ in 0..60 * 2 {
      roll(&mut flight, &mut pose, &s, dt);
    }
    assert!(flight.reverse > 0.99 && !flight.braking, "reversed, not braking");
    assert!(pose.velocity.z > -60., "slowing: {:?}", pose.velocity);
    for _ in 0..60 * 60 {
      roll(&mut flight, &mut pose, &s, dt);
    }
    assert!(pose.velocity.z > 1., "then it backs up: {:?}", pose.velocity);
  }

  #[test]
  fn it_stalls_past_the_limit_and_lift_turns_a_banked_shuttle() {
    assert!(lift_coefficient(STALL) > lift_coefficient(STALL + 0.15));
    assert!(lift_coefficient(STALL) > lift_coefficient(0.7));
    assert!(lift_coefficient(-0.1) < 0.);
    // Banked 45° at speed: the lift pulls it sideways, toward the low wing.
    let (gravity, env) = planet();
    let flight = Flight { gear: false, ..Default::default() };
    let bank = UnitQuaternion::from_axis_angle(&Vector3::z_axis(), 0.8);
    let pitch = UnitQuaternion::from_axis_angle(&Vector3::x_axis(), 0.1);
    let pose = Pose {
      position: Vector3::new(0., R + 1_000., 0.),
      velocity: Vector3::new(0., 0., -200.),
      attitude: bank * pitch,
      grounded: false,
    };
    let air = flight.air(&pose, &gravity, &env);
    assert!(air.force.x < -1e4, "banked left, it turns left: {:?}", air.force);
  }

  #[test]
  fn it_turns_slower_in_yaw_and_keeps_spinning_without_assist_in_space() {
    let (gravity, env) = planet();
    let pose = Pose { grounded: false, position: Vector3::new(0., R + 20_000., 0.), ..on_ground() };
    let mut flight = Flight { attitude: AttitudeMode::Off, ..Default::default() };
    let all = Controls { turn: Vector3::new(1., 1., 1.), ..Default::default() };
    for _ in 0..30 {
      flight.step(&pose, &all, &gravity, &env, 1. / 60.);
    }
    let rates = flight.rates;
    assert!(rates.y < rates.x && rates.x < rates.z, "yaw weakest: {rates:?}");
    for _ in 0..60 {
      flight.step(&pose, &Controls::default(), &gravity, &env, 1. / 60.);
    }
    assert!((flight.rates - rates).norm() < 1e-9, "no air, no assist: it keeps turning");
    flight.set_attitude(AttitudeMode::Hold);
    for _ in 0..240 {
      flight.step(&pose, &Controls::default(), &gravity, &env, 1. / 60.);
    }
    assert!(flight.rates.norm() < 1e-3, "assist stops it: {:?}", flight.rates);
  }

  #[test]
  fn assist_holds_the_nose_where_it_was_let_go() {
    let (gravity, env) = planet();
    // Climbing at 23° under full thrust, flying along the nose.
    let climb = UnitQuaternion::from_axis_angle(&Vector3::x_axis(), 0.4);
    let start = Pose {
      position: Vector3::new(0., R + 1_500., 0.),
      velocity: climb * Vector3::new(0., 0., -250.),
      attitude: climb,
      grounded: false,
    };
    let pitch = |pose: &Pose| (pose.attitude * -Vector3::z()).dot(&gravity.up(pose.position)).asin();
    let dt = 1. / 60.;
    let fly = |attitude: AttitudeMode| {
      let mut flight = Flight { attitude, mode: ThrottleMode::Hold, throttle: 1., ..Flight::default() };
      let mut pose = start;
      for _ in 0..600 {
        let (v, attitude) = flight.step(&pose, &Controls::default(), &gravity, &env, dt);
        pose = Pose { velocity: v, position: pose.position + v * dt, attitude, ..pose };
      }
      pitch(&pose)
    };
    let held = fly(AttitudeMode::Hold);
    assert!((held - 0.4).abs() < 0.03, "assist holds the climb: {held:.2} rad");
    let free = fly(AttitudeMode::Off);
    assert!(free < 0.35, "without it the nose follows the path as it bends down: {free:.2} rad");
  }

  #[test]
  fn fuel_burns_lightens_and_runs_out() {
    let (gravity, env) = planet();
    let pose = Pose { grounded: false, position: Vector3::new(0., R + 20_000., 0.), ..on_ground() };
    let mut flight = Flight { mode: ThrottleMode::Hold, throttle: 1., ..Default::default() };
    let full = flight.mass();
    let (v0, _) = flight.clone().step(&pose, &Controls::default(), &gravity, &env, 1.);
    let mut seconds = 0.;
    while flight.fuel > 0. && seconds < 200. {
      flight.step(&pose, &Controls::default(), &gravity, &env, 0.1);
      seconds += 0.1;
    }
    assert!(seconds > 50. && seconds < 90., "a full tank lasts {seconds:.0} s at full throttle");
    assert!(flight.mass() < full);
    flight.fuel = 1.;
    let (v1, _) = flight.clone().step(&pose, &Controls::default(), &gravity, &env, 1.);
    assert!((v1 - pose.velocity).norm() > (v0 - pose.velocity).norm(), "lighter, it speeds up faster");
    flight.fuel = 0.;
    let (v2, _) = flight.step(&pose, &Controls::default(), &gravity, &env, 1.);
    assert!(((v2 - pose.velocity) - gravity.accel(pose.position)).norm() < 1e-9, "dry: only gravity");
  }

  #[test]
  fn a_climb_turning_to_the_horizon_reaches_orbit_with_fuel_left() {
    let (gravity, env) = planet();
    let mu = gravity.surface_g * R * R;
    // The orbit through `pose` in vacuum: lowest and highest (m from the
    // centre; infinite if it escapes).
    let orbit = |pose: &Pose| {
      let r = pose.position - gravity.center;
      let energy = pose.velocity.norm_squared() / 2. - mu / r.norm();
      let h = r.cross(&pose.velocity).norm();
      let e = (1. + 2. * energy * h * h / (mu * mu)).max(0.).sqrt();
      let p = h * h / mu;
      (p / (1. + e), if e < 1. { p / (1. - e) } else { f64::INFINITY })
    };
    let mut flight = Flight { mode: ThrottleMode::Hold, throttle: 1., gear: false, ..Flight::default() };
    // Just after take-off, flying level at 600 km/h.
    let mut pose = Pose {
      position: Vector3::new(0., R + 200., 0.),
      velocity: Vector3::new(0., 0., -170.),
      attitude: UnitQuaternion::identity(),
      grounded: false,
    };
    let dt = 1. / 60.;
    let mut t = 0.;
    // Climb at 40°, turning to level by 10 km up, until the highest point is
    // 20 km up; coast up to it; then push along the horizon until the lowest
    // is clear of the air too.
    while orbit(&pose).0 < R + 12_000. {
      assert!(flight.fuel > 0. && t < 900., "ran out after {t:.0} s at {:.0} m", (pose.position - gravity.center).norm() - R);
      let up = gravity.up(pose.position);
      let height = (pose.position - gravity.center).norm() - R;
      let (lowest, highest) = orbit(&pose);
      let climbing = highest < R + 20_000. && lowest < R;
      let coasting = !climbing && pose.velocity.dot(&up) > 5. && lowest < R;
      flight.throttle = if coasting { 0. } else { 1. };
      let pitch = if climbing { (40f64 * (1. - height / 10_000.).max(0.)).to_radians() } else { 0. };
      let ahead = (pose.velocity - up * pose.velocity.dot(&up)).normalize();
      pose.attitude = UnitQuaternion::face_towards(&-(ahead * pitch.cos() + up * pitch.sin()), &up);
      let (v, _) = flight.step(&pose, &Controls::default(), &gravity, &env, dt);
      pose = Pose { velocity: v, position: pose.position + v * dt, ..pose };
      t += dt;
    }
    // The same climb used to leave 27% with 65 t of fuel; 100 t leaves 41%.
    assert!(flight.fuel_share() > 0.35, "in orbit after {t:.0} s with {:.0}% fuel left", 100. * flight.fuel_share());
    flight.throttle = 0.;
    let path = flight.predict(&pose, 0., &gravity, &env, 500., |_| R);
    assert!(path.orbits(), "the path goes round: lowest {:.0} m, highest {:.0} m", path.lowest.0, path.highest.0);
  }

  #[test]
  fn a_vertical_climb_is_slow_with_full_tanks() {
    let (gravity, env) = planet();
    let pose = Pose {
      grounded: false,
      attitude: UnitQuaternion::from_axis_angle(&Vector3::x_axis(), std::f64::consts::FRAC_PI_2),
      ..on_ground()
    };
    let mut flight = Flight { mode: ThrottleMode::Hold, throttle: 1., ..Default::default() };
    let (v, _) = flight.step(&pose, &Controls::default(), &gravity, &env, 1.);
    assert!(v.y > 0. && v.y < 0.2 * 25., "climbs at {} m/s² with full tanks", v.y);
  }

  #[test]
  fn a_path_fast_enough_to_leave_escapes_and_no_other_does() {
    let (gravity, env) = planet();
    let r = R + 12_000.;
    let at = |speed: f64| Pose {
      position: Vector3::new(0., r, 0.),
      velocity: Vector3::new(0., 0., -speed),
      attitude: UnitQuaternion::identity(),
      grounded: false,
    };
    let flight = Flight::default();
    let escape = (2. * gravity.surface_g * R * R / r).sqrt();
    let path = |speed| flight.predict(&at(speed), 0., &gravity, &env, 500., |_| R);
    let away = path(escape * 1.1);
    assert!(away.escapes && away.impact.is_none() && !away.round, "faster than escape it leaves");
    assert!(!path(gravity.circular_speed(r)).escapes, "an orbit stays");
    assert!(!path(600.).escapes, "too slow it comes down");
  }

  #[test]
  fn the_predicted_path_follows_the_flight_and_goes_round_an_orbit() {
    let (gravity, env) = planet();
    let r = R + 12_000.;
    let pose = Pose {
      position: Vector3::new(0., r, 0.),
      velocity: Vector3::new(0., 0., -gravity.circular_speed(r)),
      attitude: UnitQuaternion::identity(),
      grounded: false,
    };
    let flight = Flight::default();
    let path = flight.predict(&pose, 0., &gravity, &env, 500., |_| R);
    assert!(path.orbits(), "an orbit above the air goes round without coming down");
    assert!((path.highest.0 - 12_000.).abs() < 100. && (path.lowest.0 - 12_000.).abs() < 100.);
    let end = path.points.last().unwrap().0;
    assert!((end - pose.position).norm() < 2_000., "once round, back where it started: {end:?}");

    // Too slow: it comes down, and the prediction matches the flight, with
    // attitude hold keeping the attitude or the air turning it.
    // (Inertial hold, its nose fixed among the stars as it falls, loses to
    // the thick air: the prediction, which takes it as held, is no guide
    // there.)
    for attitude in [AttitudeMode::Hold, AttitudeMode::Off, AttitudeMode::Prograde] {
      let flight = Flight { attitude, ..Flight::default() };
      let slow = Pose { velocity: Vector3::new(0., 0., -600.), ..pose };
      let path = flight.predict(&slow, 0., &gravity, &env, 500., |_| R);
      let (impact, when) = path.impact.expect("it comes down");
      let mut flight = flight.clone();
      let mut p = slow;
      let mut t = 0.;
      while (p.position - gravity.center).norm() > R && t < 1_000. {
        let (v, attitude) = flight.step(&p, &Controls::default(), &gravity, &env, 1. / 60.);
        p = Pose { velocity: v, position: p.position + v / 60., attitude, ..p };
        t += 1. / 60.;
      }
      // Low in thick air attitude hold can't always hold the nose against it:
      // the prediction is a little further off there.
      let within = if attitude == AttitudeMode::Off { 0.05 } else { 0.1 };
      assert!((t - when).abs() < within * when, "{attitude:?}: down after {t:.0} s, predicted {when:.0} s");
      let off = (p.position - impact).norm() / (impact - slow.position).norm();
      assert!(off < within, "{attitude:?}: {:.0}% off where predicted", off * 100.);
    }
  }

  /// Flies level at 200 m/s, 1.5 km up, banked `bank` (degrees, right wing
  /// down), with `controls` at each time (s), for `seconds`: the bank, pitch
  /// and heading (degrees, from −Z) at each step.
  fn fly_banked(hold: bool, bank: f64, controls: impl Fn(f64) -> Controls, seconds: f64) -> Vec<(f64, f64, f64)> {
    let (gravity, env) = planet();
    let attitude = if hold { AttitudeMode::Hold } else { AttitudeMode::Off };
    let mut flight = Flight { attitude, gear: false, mode: ThrottleMode::Hold, throttle: 0.3, ..Flight::default() };
    let mut pose = Pose {
      // 750 m up: 22% of sea-level air, where 200 m/s holds its height.
      position: Vector3::new(0., R + 750., 0.),
      velocity: Vector3::new(0., 0., -200.),
      attitude: UnitQuaternion::from_axis_angle(&Vector3::z_axis(), -bank.to_radians()),
      grounded: false,
    };
    let dt = 1. / 60.;
    let mut out = vec![];
    let mut t = 0.;
    while t < seconds {
      let (v, attitude) = flight.step(&pose, &controls(t), &gravity, &env, dt);
      pose = Pose { velocity: v, position: pose.position + v * dt, attitude, ..pose };
      t += dt;
      let reading = Telemetry::read(&flight, &pose, &gravity, Vector3::new(0., 0., -1.), R, None);
      let nose = attitude * -Vector3::z();
      out.push((reading.bank, reading.pitch, nose.x.atan2(-nose.z).to_degrees()));
    }
    out
  }

  #[test]
  fn attitude_hold_levels_small_banks_and_holds_steep_ones() {
    let free = |_| Controls::default();
    // Let go at 6°: it rolls level within a few seconds, gently, keeping
    // the pitch and heading.
    let path = fly_banked(true, 6., free, 8.);
    let &(bank, pitch, heading) = path.last().unwrap();
    assert!(bank.abs() < 0.3, "levels from 6°: {bank:.2}° after 8 s");
    let after = path.iter().position(|r| r.0.abs() < 1.).map(|i| i as f64 / 60.);
    assert!(after.is_some_and(|t| t > 1. && t < 5.), "within 1° after {after:?} s");
    let under = path.iter().map(|r| r.0).fold(0f64, f64::min);
    assert!(under > -0.5, "never overshoots much: {under:.2}°");
    let fastest = path.windows(2).map(|w| (w[1].0 - w[0].0).abs() * 60.).fold(0f64, f64::max);
    assert!(fastest < 4.5, "rolls gently: at most {fastest:.1}°/s");
    assert!(pitch.abs() < 2. && heading.abs() < 3., "pitch {pitch:.2}°, heading {heading:.2}° kept");

    // A steeper bank is held as it is.
    let (bank, ..) = *fly_banked(true, 25., free, 8.).last().unwrap();
    assert!((bank - 25.).abs() < 1.5, "holds 25°: {bank:.2}°");

    // Without attitude hold nothing levels it.
    let (bank, ..) = *fly_banked(false, 6., free, 4.).last().unwrap();
    assert!(bank > 4., "no hold, no leveling: {bank:.2}°");
  }

  #[test]
  fn steering_roll_stops_the_leveling_until_let_go() {
    // Rolling right, gently, for 2 s from 2°: no leveling while steering, so
    // it rolls as it would without attitude hold.
    let right = |t: f64| Controls { turn: Vector3::new(0., 0., if t < 2. { -0.05 } else { 0. }), ..Controls::default() };
    let held = fly_banked(true, 2., right, 8.);
    let free = fly_banked(false, 2., right, 2.);
    let (steered, unheld) = (held[free.len() - 1].0, free.last().unwrap().0);
    assert!(steered > 4. && (steered - unheld).abs() < 0.2, "steered to {steered:.2}°, {unheld:.2}° without hold");
    // Let go, it levels.
    let (bank, ..) = *held.last().unwrap();
    assert!(bank.abs() < 0.5, "let go, it levels: {bank:.2}°");
  }

  #[test]
  fn it_does_not_level_nearly_straight_up() {
    let up = Vector3::y();
    let climb = UnitQuaternion::from_axis_angle(&Vector3::x_axis(), 85f64.to_radians());
    let banked = climb * UnitQuaternion::from_axis_angle(&Vector3::z_axis(), -0.1);
    assert_eq!(level(banked, up, 0.1), (0., banked));
    let banked = UnitQuaternion::from_axis_angle(&Vector3::z_axis(), -0.1);
    let (rate, leveled) = level(banked, up, 0.1);
    assert!(rate > 0. && leveled.angle_to(&UnitQuaternion::identity()) < 0.1, "level flight levels");
  }

  #[test]
  fn on_the_ground_it_turns_only_while_rolling() {
    let dt = 1. / 60.;
    let heading = |pose: &Pose| {
      // Left of −Z positive.
      let nose = pose.attitude * -Vector3::z();
      (-nose.x).atan2(-nose.z)
    };
    // Turning left (A) for 2 s from `velocity` along −Z (m/s; rolling along
    // the nose holds its speed): how far it turned (rad), and its fastest yaw
    // rate (rad/s).
    let turn = |gear: bool, speed: f64| {
      let mut flight = Flight { gear, ..Flight::default() };
      let mut pose = Pose { velocity: Vector3::new(0., 0., -speed), ..on_ground() };
      let a = Controls { turn: Vector3::new(0., 1., 0.), ..Controls::default() };
      let mut fastest = 0f64;
      for _ in 0..120 {
        roll(&mut flight, &mut pose, &a, dt);
        fastest = fastest.max(flight.rates.y.abs());
      }
      (heading(&pose), fastest)
    };
    // Stopped at idle, A turns nothing, with the gear down or up.
    for gear in [true, false] {
      let (turned, fastest) = turn(gear, 0.);
      assert!(turned.abs() < 1e-9 && fastest < 1e-9, "gear {gear}: turned {turned} rad standing still");
    }
    // At 20 km/h, no faster than its tightest turn.
    let (turned, fastest) = turn(true, 5.5);
    let most = 5.5 / MIN_TURN_RADIUS;
    assert!(fastest <= most + 1e-9 && fastest > 0.9 * most, "at 20 km/h: {:.1}°/s", fastest.to_degrees());
    assert!(turned > 0.5 * most * 2., "it turns left: {turned:.2} rad");
    // Fast, the steering's own strength limits it.
    let mut flight = Flight::default();
    let mut pose = Pose { velocity: Vector3::new(0., 0., -60.), ..on_ground() };
    roll(&mut flight, &mut pose, &Controls { turn: Vector3::new(0., 1., 0.), ..Controls::default() }, 0.1);
    let rate = flight.rates.y;
    assert!(rate <= (STEERING + SURFACES.y) * 0.1 + 1e-9 && rate > 0.1 && rate < 0.5 * 60. / MIN_TURN_RADIUS, "at 216 km/h: {rate:.2} rad/s after 0.1 s");
    // Rolling backwards, A turns it the other way.
    let (turned, _) = turn(true, -3.);
    assert!(turned < -0.05, "backing up, A swings the nose right: {turned:.2} rad");
  }
  #[test]
  fn old_saves_with_assist_load_as_hold_or_off() {
    let old = |assist: bool| format!(r#"{{"fuel":1000.0,"throttle":0.5,"assist":{assist},"gear":false}}"#);
    let off: FlightState = serde_json::from_str(&old(false)).unwrap();
    assert_eq!(off, FlightState { fuel: 1000., throttle: 0.5, attitude: AttitudeMode::Off, gear: false });
    let on: FlightState = serde_json::from_str(&old(true)).unwrap();
    assert_eq!(on.attitude, AttitudeMode::Hold);
    // New saves write the mode, not `assist`, and read it back.
    let state = FlightState { attitude: AttitudeMode::Retrograde, ..FlightState::default() };
    let json = serde_json::to_string(&state).unwrap();
    assert!(json.contains(r#""attitude":"Retrograde""#) && !json.contains("assist"), "{json}");
    assert_eq!(serde_json::from_str::<FlightState>(&json).unwrap(), state);
    // Anything missing is as a new flight's.
    assert_eq!(serde_json::from_str::<FlightState>("{}").unwrap(), FlightState::default());
    assert_eq!(FlightState::default().attitude, AttitudeMode::Hold);
  }

  #[test]
  fn h_cycles_the_attitude_modes_in_order() {
    use crate::input::Event;
    let mut flight = Flight::default();
    let mut seen = vec![flight.attitude];
    let mut input = InputState::default();
    for _ in 0..5 {
      input.apply([Event::KeyDown("KeyH".into())]);
      flight.switch(&input, false);
      input.apply([Event::KeyUp("KeyH".into())]);
      flight.switch(&input, false);
      seen.push(flight.attitude);
    }
    use AttitudeMode::*;
    assert_eq!(seen, [Hold, Prograde, Retrograde, Inertial, Off, Hold]);
  }

  /// Flies `flight` from `pose` with the keys let go for `seconds`, in steps
  /// of 1/60 s: where it ends up.
  fn coast(flight: &mut Flight, mut pose: Pose, seconds: f64) -> Pose {
    let (gravity, env) = planet();
    let dt = 1. / 60.;
    for _ in 0..(seconds / dt).round() as usize {
      let (v, attitude) = flight.step(&pose, &Controls::default(), &gravity, &env, dt);
      pose = Pose { velocity: v, position: pose.position + v * dt, attitude, ..pose };
    }
    pose
  }

  /// The angle (degrees) between the nose and `direction`, and the bank
  /// (degrees, right wing down) of `pose`.
  fn nose_off_and_bank(pose: &Pose, direction: Vector3<f64>) -> (f64, f64) {
    let (gravity, _) = planet();
    let nose = pose.attitude * -Vector3::z();
    let reading = Telemetry::read(&Flight::default(), pose, &gravity, Vector3::new(0., 0., -1.), R, None);
    (nose.angle(&direction).to_degrees(), reading.bank)
  }

  #[test]
  fn prograde_turns_the_nose_to_the_velocity_and_levels_the_wings() {
    // Above the air, climbing 10° off a nose held level and banked 20°.
    let start = Pose {
      position: Vector3::new(0., R + 20_000., 0.),
      velocity: UnitQuaternion::from_axis_angle(&Vector3::x_axis(), 10f64.to_radians()) * Vector3::new(0., 0., -1_000.),
      attitude: UnitQuaternion::from_axis_angle(&Vector3::z_axis(), -20f64.to_radians()),
      grounded: false,
    };
    let mut flight = Flight { attitude: AttitudeMode::Prograde, ..Flight::default() };
    let pose = coast(&mut flight, start, 40.);
    let (off, bank) = nose_off_and_bank(&pose, pose.velocity);
    assert!(off < 1. && bank.abs() < 1., "prograde: nose {off:.2}° off the velocity, bank {bank:.2}°");
    // And in the air, where the airflow helps: climbing 20° from level.
    let start = Pose {
      position: Vector3::new(0., R + 1_500., 0.),
      velocity: UnitQuaternion::from_axis_angle(&Vector3::x_axis(), 20f64.to_radians()) * Vector3::new(0., 0., -200.),
      attitude: UnitQuaternion::from_axis_angle(&Vector3::z_axis(), 15f64.to_radians()),
      grounded: false,
    };
    let mut flight = Flight { attitude: AttitudeMode::Prograde, gear: false, ..Flight::default() };
    let pose = coast(&mut flight, start, 10.);
    let (off, bank) = nose_off_and_bank(&pose, pose.velocity);
    assert!(off < 1.5 && bank.abs() < 1., "prograde in the air: nose {off:.2}° off, bank {bank:.2}°");
  }

  #[test]
  fn retrograde_turns_the_nose_against_the_velocity_in_vacuum() {
    // In orbit above the air, nose along the velocity, a little banked.
    let (gravity, _) = planet();
    let r = R + 12_000.;
    let start = Pose {
      position: Vector3::new(0., r, 0.),
      velocity: Vector3::new(0., 0., -gravity.circular_speed(r)),
      attitude: UnitQuaternion::from_axis_angle(&Vector3::z_axis(), 0.1),
      grounded: false,
    };
    let mut flight = Flight { attitude: AttitudeMode::Retrograde, ..Flight::default() };
    let pose = coast(&mut flight, start, 60.);
    let (off, bank) = nose_off_and_bank(&pose, -pose.velocity);
    assert!(off < 1. && bank.abs() < 1., "retrograde: nose {off:.2}° off, bank {bank:.2}°");
    assert!(flight.rates.norm() < 0.02, "and stays there: {:?}", flight.rates);
  }

  #[test]
  fn in_space_the_thrusters_strafe_and_turn_it_and_show_firing() {
    let (gravity, env) = planet();
    let r = R + 12_000.;
    let mut pose = Pose {
      position: Vector3::new(0., r, 0.),
      velocity: Vector3::new(0., 0., -gravity.circular_speed(r)),
      attitude: UnitQuaternion::identity(),
      grounded: false,
    };
    let mut flight = Flight { attitude: AttitudeMode::Off, ..Flight::default() };
    let right = Controls { strafe: Vector2::new(1., 0.), ..Default::default() };
    let (dt, start) = (1. / 60., pose.velocity);
    for _ in 0..(5. / dt) as usize {
      let (v, attitude) = flight.step(&pose, &right, &gravity, &env, dt);
      pose = Pose { velocity: v, position: pose.position + v * dt, attitude, ..pose };
    }
    let sideways = (pose.velocity - start).dot(&(pose.attitude * Vector3::x()));
    assert!((2.0..5.0).contains(&sideways), "a gentle push right: {sideways:.2} m/s in 5 s");
    assert_eq!(flight.rcs, Rcs { strafe: true, ..Rcs::default() });
    assert_eq!(flight.rcs.label().as_deref(), Some("Strafe"));
    // Yawing and rolling in space: the thrusters do it.
    let turn = Controls { turn: Vector3::new(0., 1., 1.), ..Default::default() };
    flight.step(&pose, &turn, &gravity, &env, dt);
    assert_eq!(flight.rcs.label().as_deref(), Some("Yaw · Roll"));
    // Fast low in the air the surfaces do it, and the thrusters don't show.
    let low = Pose { position: Vector3::new(0., R + 100., 0.), velocity: Vector3::new(0., 0., -150.), ..pose };
    let mut flight = Flight { attitude: AttitudeMode::Off, ..Flight::default() };
    flight.step(&low, &turn, &gravity, &env, dt);
    assert_eq!(flight.rcs, Rcs::default());
    // Nor on the ground, where strafing does nothing.
    let parked = Pose { velocity: Vector3::zeros(), grounded: true, ..low };
    let (v, _) = flight.step(&parked, &right, &gravity, &env, dt);
    assert!(!flight.rcs.strafe && v.x.abs() < 1e-9, "no strafing on the ground: {v:?}");
  }

  #[test]
  fn s_fires_the_reverse_thrusters_in_space_and_the_path_shows_it() {
    // In orbit above the air, nose along the velocity, throttle closed.
    let (gravity, env) = planet();
    let r = R + 12_000.;
    let mut pose = Pose {
      position: Vector3::new(0., r, 0.),
      velocity: Vector3::new(0., 0., -gravity.circular_speed(r)),
      attitude: UnitQuaternion::identity(),
      grounded: false,
    };
    let mut flight = Flight { attitude: AttitudeMode::Prograde, ..Flight::default() };
    let back = Controls { throttle: -1., ..Controls::default() };
    let (dt, start) = (1. / 60., pose.velocity.norm());
    for _ in 0..(10. / dt) as usize {
      let (v, attitude) = flight.step(&pose, &back, &gravity, &env, dt);
      pose = Pose { velocity: v, position: pose.position + v * dt, attitude, ..pose };
    }
    assert!(flight.reverse > 0.99, "reversed: {}", flight.reverse);
    let slowed = start - pose.velocity.norm();
    assert!(slowed > 15., "it slows: {slowed:.1} m/s in 10 s");
    // Kept up, the reversed burn brings the orbit down.
    let path = flight.predict(&pose, POWERED_BURN, &gravity, &env, 500., |_| R);
    assert!(path.points.iter().any(|p| p.1) && !path.orbits(), "the powered path slows out of orbit");
  }

  #[test]
  fn inertial_stays_fixed_among_the_stars_as_hold_follows_the_horizon() {
    // A quarter of the way round an orbit above the air, nose along it.
    let (gravity, _) = planet();
    let r = R + 12_000.;
    let speed = gravity.circular_speed(r);
    let start = Pose {
      position: Vector3::new(0., r, 0.),
      velocity: Vector3::new(0., 0., -speed),
      attitude: UnitQuaternion::identity(),
      grounded: false,
    };
    let quarter = std::f64::consts::FRAC_PI_2 * r / speed;
    let fly = |attitude| coast(&mut Flight { attitude, ..Flight::default() }, start, quarter);
    let nose = |pose: &Pose| pose.attitude * -Vector3::z();
    let fixed = fly(AttitudeMode::Inertial);
    let turned = nose(&fixed).angle(&-Vector3::z()).to_degrees();
    assert!(turned < 0.5, "inertial: the nose turned {turned:.2}° among the stars");
    let up = gravity.up(fixed.position);
    assert!(nose(&fixed).dot(&up) > 0.95, "so a quarter round, it points up from the ground");
    let held = fly(AttitudeMode::Hold);
    let (off, bank) = nose_off_and_bank(&held, held.velocity);
    assert!(off < 1. && bank.abs() < 1., "hold: still along the orbit, {off:.2}° off, bank {bank:.2}°");
  }
}
