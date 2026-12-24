//! The shuttle's flight: its own controls, engines, fuel, wings and wheels.
//! See [`Flight`] and the book's *Flight* chapter.
//!
//! Forces act on a varying mass: the engines push along the nose (and RCS
//! thrusters nudge sideways/vertically) while burning fuel, the wings lift
//! across the airflow in proportion to dynamic pressure and angle of attack
//! (stalling past [`STALL`]), and drag grows with dynamic pressure, lift, and
//! off-nose airflow. Turning combines control surfaces (which bite harder as
//! dynamic pressure rises), attitude thrusters when airborne, and aerodynamic
//! damping and weathervaning. On the ground it rolls on wheels (freely along
//! the nose, gripping sideways) or slides on its belly with the gear up.

use nalgebra::{UnitQuaternion, Vector2, Vector3};
use serde::{Deserialize, Serialize};

use crate::game::motion::{self, Environment, Gravity};
use crate::input::InputState;

/// Mass (kg) with empty tanks, roughly a real space shuttle orbiter's (78 t).
pub const DRY_MASS: f64 = 80_000.;
/// Maximum fuel mass (kg) carried in the tanks.
pub const FUEL_MASS: f64 = 100_000.;
/// Mass (kg) with full tanks: the engines and wings are sized for it (see
/// [`THRUST`] and [`WING`]), so a bigger tank flies the same, only further.
const FULL_MASS: f64 = DRY_MASS + FUEL_MASS;
/// Exhaust velocity (m/s): gives ~3.2 km/s of delta-v with full tanks.
///
/// Low orbit over this small planet needs ~1.2 km/s and escape ~1.8 km/s,
/// while low-altitude drag and gravity losses take their share on ascent: a
/// gravity turn from the runway uses ~1.8 km/s, leaving margin to deorbit or
/// retry; climbing straight up wastes much of it.
const EXHAUST_SPEED: f64 = 4_000.;
/// Full forward engine thrust (N): 1.15× full sea-level weight (at 25 m/s²),
/// so a vertical climb is slow until the tanks lighten.
const THRUST: f64 = 1.15 * 25. * FULL_MASS;
/// Fraction of [`THRUST`] available in reverse: for backing up on the ground
/// and braking in flight or space.
const REVERSE_SHARE: f64 = 0.15;
/// Wing loading (kg/m²) at [`FULL_MASS`], matching the real shuttle (145 t on
/// 250 m²): sets takeoff and stall speeds with full tanks.
const WING_LOADING: f64 = 580.;
/// Wing reference area (m², ~310 m²), sized from [`FULL_MASS`] and
/// [`WING_LOADING`].
const WING: f64 = FULL_MASS / WING_LOADING;
/// Sea-level air density (kg/m³).
pub const SEA_AIR: f64 = 1.225;
/// Lift coefficient slope (1/rad) below [`STALL`].
const LIFT_SLOPE: f64 = 3.5;
/// Angle of attack (rad, ~18°) at which the wings stall and lift begins to
/// drop.
pub const STALL: f64 = 0.31;
/// Parasitic drag coefficient of the bare hull (gear retracted).
const HULL_DRAG: f64 = 0.08;
/// Additional drag coefficient when the landing gear is down.
const GEAR_DRAG: f64 = 0.03;
/// Induced drag factor, multiplied by `C_L²` (capped at peak lift).
const LIFT_DRAG: f64 = 0.17;
/// Extra drag coefficient broadside to the airflow, scaled by `sin²` of the
/// off-nose angle.
const BROADSIDE_DRAG: f64 = 1.2;
/// Side-force coefficient slope (1/rad) per radian of sideslip, from the fin
/// and hull.
const SIDE_SLOPE: f64 = 1.2;
/// Reference dynamic pressure (Pa) at which control surfaces reach
/// [`SURFACES`] authority: 150 m/s (540 km/h) at sea level.
const PRESSURE: f64 = 0.5 * SEA_AIR * 150. * 150.;
/// Upper cap on the dynamic-pressure ratio (`pressure /` [`PRESSURE`]) scaling
/// control-surface authority, damping, and weathervaning.
const MOST_PRESSURE: f64 = 3.;
/// Control-surface angular acceleration (rad/s², pitch/yaw/roll) at full stick
/// and [`PRESSURE`]. Yaw is weakest, as on an aircraft.
const SURFACES: Vector3<f64> = Vector3::new(1.2, 0.35, 2.2);
/// Attitude-thruster angular acceleration (rad/s², pitch/yaw/roll) at full
/// stick while airborne.
const THRUSTERS: Vector3<f64> = Vector3::new(0.25, 0.1, 0.35);
/// RCS translational thrust (N) sideways and up/down while airborne: a gentle
/// nudge (~0.6 m/s² full, ~1.3 m/s² dry) for lining up rather than changing
/// orbit.
const STRAFE: f64 = 0.02 * THRUST;
/// Minimum share of an axis's rotational authority coming from [`THRUSTERS`]
/// for the flight panel to report RCS firing on that axis.
const THRUSTERS_SHOWN: f64 = 0.5;
/// Aerodynamic rotational damping (1/s, pitch/yaw/roll) at [`PRESSURE`].
const DAMPING: Vector3<f64> = Vector3::new(2.0, 1.5, 3.0);
/// Aerodynamic weathervaning acceleration (rad/s² per rad) at [`PRESSURE`]:
/// `(pitch from attack, yaw from sideslip)`.
const WEATHERVANE: (f64, f64) = (4.0, 3.0);
/// Nose-wheel yaw steering acceleration (rad/s²) on the ground with gear down.
const STEERING: f64 = 1.5;
/// Ground rotational damping (1/s) opposing roll, unsteered or nose-down
/// pitch, and unsteered yaw while grounded.
const WHEELS_HOLD: f64 = 8.;
/// Tightest nose-wheel turning radius (m) on the ground: caps yaw rate to
/// `|forward_speed| / MIN_TURN_RADIUS` (~8°/s at 20 km/h), prevents turning in
/// place, and reverses steering direction while rolling backwards.
const MIN_TURN_RADIUS: f64 = 40.;
/// Attitude-hold proportional gain (1/s², angular acceleration per rad of
/// error).
const HOLD: f64 = 4.;
/// Attitude-hold rate-damping gain (1/s) opposing spin relative to the
/// target's rotation rate.
const ASSIST: f64 = 4.;
/// Maximum bank angle (rad, 10°) eased back to wings-level by the wing leveler
/// in [`AttitudeMode::Hold`] when roll is released; steeper banks are held.
const LEVEL_BANK: f64 = 10f64.to_radians();
/// Maximum wing-leveler roll rate (rad/s, 3°/s).
const LEVEL_RATE: f64 = 3f64.to_radians();
/// Wing-leveler easing time constant (s): tapers roll rate as
/// `bank / LEVEL_EASE` near level so it never snaps or overshoots.
const LEVEL_EASE: f64 = 1.;
/// Pitch angle limit (rad, 75°) above or below the horizon beyond which bank
/// is ill-defined and the wing leveler disengages.
const LEVEL_PITCH: f64 = 75f64.to_radians();
/// Minimum speed (m/s) for [`AttitudeMode::Prograde`] and
/// [`AttitudeMode::Retrograde`]; below this they fall back to
/// [`AttitudeMode::Hold`].
const AIM_SPEED: f64 = 1.;
/// Flight-path pitch limit (rad, 85°) beyond which velocity-aiming modes stop
/// leveling the wings and take the shortest rotation to the velocity instead.
const AIM_VERTICAL: f64 = 85f64.to_radians();
/// Throttle change rates (1/s) in [`ThrottleMode::Auto`]: `(up with W, decay
/// toward idle on release, down with S)`.
const AUTO: (f64, f64, f64) = (0.5, 0.4, 1.5);
/// Throttle change rate (1/s) in [`ThrottleMode::Hold`] while W or S is held.
const HOLD_RATE: f64 = 0.5;
/// Reverse-thrust ramp rate (1/s) up when S is held at idle and down on
/// release.
const REVERSE_RATE: f64 = 1.0;
/// Ground speed threshold (m/s) below which an idle shuttle counts as stopped:
/// refuels below `STOPPED`, and auto-engages parking brakes below
/// `2 * STOPPED` along the nose.
const STOPPED: f64 = 0.5;
/// Rolling friction coefficient along the nose on wheels with brakes off.
pub const ROLLING: f64 = 0.015;
/// Lateral wheel friction coefficient (sideways grip) with gear down.
pub const GRIP: f64 = 0.9;
/// Braking friction coefficient along the nose on wheels with brakes on.
pub const BRAKES: f64 = 0.35;
/// Sliding friction coefficient (both along the nose and sideways) on the
/// belly with gear up.
pub const BELLY: f64 = 0.5;
/// Fraction of [`FUEL_MASS`] refilled per second while landed by the pumps
/// ([`Flight::pumps`]), stopped, and with engines off.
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

/// What attitude hold (cycled by H) holds once steering keys are released.
///
/// Every mode except [`Off`](Self::Off) pulls unsteered axes toward its target
/// and damps spin within the available control authority; steering an axis
/// overrides it and releasing resumes. On the ground, aiming and wing-leveling
/// disengage and ground damping holds the hull.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AttitudeMode {
  /// Nothing holds it: in the air the nose weathervanes into the airflow, in
  /// space it keeps whatever spin it had.
  #[default]
  Off,
  /// The attitude let go at, carried with the local horizon as it moves over
  /// the curved planet, with the wing leveler easing small banks level.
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
  pub const ALL: [Self; 5] = [Self::Off, Self::Hold, Self::Prograde, Self::Inertial, Self::Retrograde];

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

/// Pilot control inputs for one step (analog axes in `-1..=1`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Controls {
  /// Throttle input: W (`+1`) and S (`-1`).
  pub throttle: f64,
  /// Rotational input about body right, up, and tail: ↓ (nose up) / ↑, A
  /// (left) / D, ← (bank left) / →.
  pub turn: Vector3<f64>,
  /// Airborne RCS translation along body right (E / Q) and up (R / V).
  pub strafe: Vector2<f64>,
  /// Wheel brakes (Space), active on the ground.
  pub brake: bool,
  /// Nobody's aboard: the engines stay as they were left.
  pub unattended: bool,
}

/// Which RCS thrusters fired on the last step: rotational axes where thrusters
/// (rather than aerodynamic surfaces) supply most of the torque, plus
/// translational strafe.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rcs {
  pub pitch: bool,
  pub yaw: bool,
  pub roll: bool,
  pub strafe: bool,
}

impl Rcs {
  /// Human-readable list of active channels (e.g. `"Pitch · Roll"`), or `None`
  /// if no thrusters fired.
  pub fn label(&self) -> Option<String> {
    let names = [(self.pitch, "Pitch"), (self.yaw, "Yaw"), (self.roll, "Roll"), (self.strafe, "Strafe")];
    let on: Vec<_> = names.iter().filter(|(on, _)| *on).map(|(_, name)| *name).collect();
    (!on.is_empty()).then(|| on.join(" · "))
  }
}

impl Controls {
  /// Reads held flight keys: W/S throttle, ↑/↓ pitch, A/D yaw, ←/→ roll,
  /// Q/E and Space/Shift strafe off the ground, on which Space brakes.
  pub fn from_input(input: &InputState) -> Self {
    let axis = |plus, minus| (input.is_held(plus) as i8 - input.is_held(minus) as i8) as f64;
    Self {
      throttle: axis("KeyW", "KeyS"),
      turn: Vector3::new(axis("ArrowDown", "ArrowUp"), axis("KeyA", "KeyD"), axis("ArrowLeft", "ArrowRight")),
      strafe: Vector2::new(axis("KeyE", "KeyQ"), axis("Space", "ShiftLeft")),
      brake: input.is_held("Space"),
      unattended: false,
    }
  }
}

/// Shuttle kinematics passed into [`Flight::step`], [`Flight::air`], and
/// [`Flight::predict`].
#[derive(Clone, Copy, Debug)]
pub struct Pose {
  /// World-space position (m).
  pub position: Vector3<f64>,
  /// World-space linear velocity (m/s).
  pub velocity: Vector3<f64>,
  /// World-space orientation (local −Z is nose, +Y is up, +X is right).
  pub attitude: UnitQuaternion<f64>,
  /// Whether the hull is resting on the ground (wheels or belly).
  pub grounded: bool,
}

/// Aerodynamic forces and flow angles acting on the shuttle at a [`Pose`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Air {
  /// Net aerodynamic force (N) in world space (lift, side force, and drag).
  pub force: Vector3<f64>,
  /// Dynamic pressure `½ ρ v²` (Pa).
  pub pressure: f64,
  /// Angle of attack (rad); positive when the nose is pitched above the
  /// velocity vector.
  pub attack: f64,
  /// Sideslip angle (rad); positive when the velocity vector is to the
  /// shuttle's right.
  pub slip: f64,
}

/// The shuttle's flight state, decoupled from the player on foot: throttle,
/// fuel, angular rates, switches, and last-step telemetry inputs.
#[derive(Clone, Debug)]
pub struct Flight {
  /// Main engine throttle (`0..=1` of full thrust).
  pub throttle: f64,
  /// Reverse thrust fraction (`0..=1` of [`REVERSE_SHARE`] × [`THRUST`]):
  /// backing up on the ground or slowing down in flight.
  pub reverse: f64,
  /// Fuel remaining (kg, `0..=`[`FUEL_MASS`]).
  pub fuel: f64,
  /// Whether there's fuel to be had where it is: near the airfield, or anywhere on a
  /// planet without one.
  pub pumps: bool,
  /// Mass (kg) of what's aboard: the car, while it's stowed.
  pub cargo: f64,
  /// Body-frame turn rates (rad/s) about right, up, and tail: pitch, yaw, roll.
  pub rates: Vector3<f64>,
  /// Attitude hold mode (cycled by H); change with [`Self::set_attitude`].
  pub attitude: AttitudeMode,
  /// Target world-space attitude currently held or aimed for.
  held: Option<UnitQuaternion<f64>>,
  /// Whether [`Self::held`] came from last step's velocity aim (prograde or
  /// retrograde) so the hold can track its rotation rate.
  aiming: bool,
  /// Landing gear extended (G): rolls on wheels when `true`, slides on belly
  /// when `false`.
  pub gear: bool,
  /// Whether its lamps are on (K).
  pub lights: bool,
  /// Wheel brakes engaged: `true` when grounded and either Space is held or parked
  /// at idle.
  pub braking: bool,
  /// Flown since it last stood parked: left now, it isn't braked till it stops.
  /// One set down with nobody aboard is, or it would slide off a steep slope.
  pub adrift: bool,
  /// Throttle behaviour toggled by T; see [`ThrottleMode`].
  pub mode: ThrottleMode,
  /// Non-gravitational acceleration felt (m/s²) in world space last step
  /// (thrust and air; ground reaction is added afterward by the caller).
  pub felt: Vector3<f64>,
  /// Aerodynamic state computed on the last step.
  pub air: Air,
  /// RCS thrusters that fired on the last step.
  pub rcs: Rcs,
  /// How hard the pilot, or attitude hold for them, turned it on the last step:
  /// `-1..=1` of all there is about right, up, and tail.
  pub steering: Vector3<f64>,
}

impl Default for Flight {
  fn default() -> Self {
    Self {
      throttle: 0.,
      reverse: 0.,
      fuel: FUEL_MASS,
      pumps: true,
      cargo: 0.,
      rates: Vector3::zeros(),
      attitude: AttitudeMode::default(),
      held: None,
      aiming: false,
      gear: true,
      lights: true,
      braking: false,
      adrift: false,
      mode: ThrottleMode::Auto,
      felt: Vector3::zeros(),
      air: Air::default(),
      rcs: Rcs::default(),
      steering: Vector3::zeros(),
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
  /// Fuel remaining (kg).
  pub fuel: f64,
  /// Main engine throttle (`0..=1`).
  pub throttle: f64,
  /// Active attitude-hold mode.
  pub attitude: AttitudeMode,
  /// Whether landing gear is extended.
  pub gear: bool,
  /// Whether its lamps are on.
  pub lights: bool,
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
  lights: bool,
}

impl Default for SavedFlight {
  fn default() -> Self {
    let state = FlightState::default();
    Self { fuel: state.fuel, throttle: state.throttle, attitude: None, assist: None, gear: state.gear, lights: state.lights }
  }
}

impl From<SavedFlight> for FlightState {
  fn from(saved: SavedFlight) -> Self {
    let old = saved.assist.map(|on| if on { AttitudeMode::Hold } else { AttitudeMode::Off });
    let attitude = saved.attitude.or(old).unwrap_or_default();
    Self { fuel: saved.fuel, throttle: saved.throttle, attitude, gear: saved.gear, lights: saved.lights }
  }
}

/// Ground friction coefficients (friction over normal force) along and across
/// the shuttle's nose.
#[derive(Clone, Copy, Debug)]
pub struct Grip {
  /// Unit vector pointing along the shuttle's nose in world space.
  pub nose: Vector3<f64>,
  /// Friction coefficient along [`Self::nose`] (rolling, braking, or belly).
  pub along: f64,
  /// Friction coefficient perpendicular to [`Self::nose`].
  pub side: f64,
}

impl Flight {
  /// Returns the subset of flight state persisted in a saved game.
  pub fn state(&self) -> FlightState {
    FlightState { fuel: self.fuel, throttle: self.throttle, attitude: self.attitude, gear: self.gear, lights: self.lights }
  }

  /// Restores tanks and switches from `state` (clamped to valid ranges),
  /// preserving [`Self::mode`] and resetting spin and transient state.
  pub fn restore(&mut self, state: &FlightState) {
    *self = Self {
      fuel: state.fuel.clamp(0., FUEL_MASS),
      throttle: state.throttle.clamp(0., 1.),
      attitude: state.attitude,
      gear: state.gear,
      lights: state.lights,
      mode: self.mode,
      cargo: self.cargo,
      ..Self::default()
    };
  }

  /// Current total mass (kg): [`DRY_MASS`] plus [`Self::fuel`] and
  /// [`Self::cargo`].
  pub fn mass(&self) -> f64 {
    DRY_MASS + self.fuel + self.cargo
  }

  /// Remaining fuel as a fraction of [`FUEL_MASS`] (`0..=1`).
  pub fn fuel_share(&self) -> f64 {
    self.fuel / FUEL_MASS
  }

  /// Net engine force along the nose (N); negative when reversing, `0` when
  /// out of fuel.
  fn thrust(&self) -> f64 {
    if self.fuel <= 0. {
      return 0.;
    }
    THRUST * (self.throttle - REVERSE_SHARE * self.reverse)
  }

  /// Applies discrete switch presses from `input`: H cycles [`AttitudeMode`],
  /// G toggles landing gear (cannot be raised while `grounded`), T toggles
  /// [`ThrottleMode`], and K the lamps.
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
    if input.just_pressed("KeyK") {
      self.lights = !self.lights;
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
      _ if controls.unattended => {}
      ThrottleMode::Auto => {
        let (up, idle, down) = AUTO;
        throttle += if w > 0. { up } else if w < 0. { -down } else { -idle } * dt;
      }
      ThrottleMode::Hold => throttle += w * HOLD_RATE * dt,
    }
    self.throttle = throttle.clamp(0., 1.);
    // Space on the ground: the wheel brakes. Stopped at idle, they hold it, on a
    // slope too.
    let parked = grounded && w == 0. && self.throttle == 0. && self.reverse == 0. && forward.abs() < 2. * STOPPED;
    self.braking = grounded && (controls.brake || parked);
    // S with the throttle closed: reverse thrust, anywhere. On the ground it
    // slows the roll and then backs up; in flight it slows it down. W ends it.
    let backing = w < 0. && self.throttle == 0.;
    if !controls.unattended {
      self.reverse = (self.reverse + if backing { REVERSE_RATE } else { -REVERSE_RATE } * dt).clamp(0., 1.);
    }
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

  /// Advances flight state by `dt` (s) and returns the new `(velocity,
  /// attitude)`.
  ///
  /// Updates throttle, reverse thrust, and brakes; integrates angular rates
  /// from `controls`, aerodynamics, ground damping, and attitude hold; applies
  /// engine, RCS, aerodynamic, and gravitational accelerations; and burns or
  /// refills fuel. Ground reaction and friction are applied afterward by the
  /// caller (see [`Self::grip`]).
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
    // On the ground the wheels do much of it: the surfaces go by the stick.
    self.steering = if pose.grounded { controls.turn } else { (spin - passive).component_div(&authority) };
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

    // Fuel: burned as pushed, refilled landed by the pumps and stopped with the engines off.
    let burn = ((self.throttle + REVERSE_SHARE * self.reverse) * THRUST + sideways.norm()) / EXHAUST_SPEED * dt;
    self.fuel = (self.fuel - burn).max(0.);
    if self.pumps && pose.grounded && pose.velocity.norm() < STOPPED && self.throttle == 0. && self.reverse == 0. {
      self.fuel = (self.fuel + REFUEL * FUEL_MASS * dt).min(FUEL_MASS);
    }
    (velocity, attitude)
  }

  /// Ground friction coefficients for the current gear and brake state at
  /// `attitude`: rolling or braked (Space / parked) along the nose with lateral
  /// grip on wheels, or belly sliding with the gear up.
  pub fn grip(&self, attitude: UnitQuaternion<f64>) -> Grip {
    let nose = attitude * -Vector3::z();
    match (self.gear, self.braking) {
      (false, _) => Grip { nose, along: BELLY, side: BELLY },
      (true, true) => Grip { nose, along: BRAKES, side: GRIP },
      (true, false) => Grip { nose, along: ROLLING, side: GRIP },
    }
  }

  /// Integrates a predicted trajectory from `pose`, holding current throttle
  /// and reverse for `burn` seconds (or until fuel runs out) and then coasting.
  ///
  /// Models gravity, aerodynamics, fuel burn, and the active [`AttitudeMode`]
  /// (assuming target attitudes are reached immediately): horizon-following
  /// with wing-leveling ([`AttitudeMode::Hold`]), fixed among the stars
  /// ([`AttitudeMode::Inertial`]), aligned with or against velocity with wings
  /// level ([`AttitudeMode::Prograde`] / [`AttitudeMode::Retrograde`]), or
  /// fixed while thrusting and aligned into the airflow while coasting
  /// ([`AttitudeMode::Off`]).
  ///
  /// Stops on ground impact (`ground` returns terrain/sea radius (m) from the
  /// planet's centre along a unit direction; `relief` is the highest elevation
  /// above sea level), after sweeping one full orbit (`2π` rad), or after
  /// [`Path::LONGEST`] s.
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
    let mut climbing = pose.velocity.dot(&gravity.up(pose.position)) > 0.;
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
      let climbs = pose.velocity.dot(&up) > 0.;
      if climbing && !climbs && path.next_top.is_none() {
        path.next_top = Some(time);
      }
      climbing = climbs;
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
    path.duration = time;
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

/// Computes the wing-leveler roll rate (rad/s, about the tail, as in
/// [`Flight::rates`]) and rolls `attitude` toward wings-level over `dt` (s)
/// without overshooting.
///
/// Returns `(0.0, attitude)` when banked by at least [`LEVEL_BANK`] or pitched
/// steeper than [`LEVEL_PITCH`].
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

/// Predicted flight trajectory returned by [`Flight::predict`].
#[derive(Clone, Debug, Default)]
pub struct Path {
  /// Sampled world-space positions (m) and whether engines are firing there.
  pub points: Vec<(Vector3<f64>, bool)>,
  /// Highest point reached: `(altitude above sea level (m), time from now (s),
  /// world position)`.
  pub highest: (f64, f64, Vector3<f64>),
  /// Lowest point reached: `(altitude above sea level (m), time from now (s),
  /// world position)`.
  pub lowest: (f64, f64, Vector3<f64>),
  /// Ground impact `(world position, time from now (s))`, if the path hits
  /// terrain.
  pub impact: Option<(Vector3<f64>, f64)>,
  /// Whether the path swept one full revolution (`2π` rad) around the planet.
  pub round: bool,
  /// Whether the shuttle escapes: ends with neither impact nor full orbit and
  /// non-negative orbital energy at the final point.
  pub escapes: bool,
  /// How far ahead (s) the path was predicted: one lap when [`Self::orbits`].
  pub duration: f64,
  /// Time (s) from now it next stops climbing and starts down. Unlike
  /// [`Self::highest`], never just where it already is.
  pub next_top: Option<f64>,
}

impl Path {
  /// Maximum prediction horizon (s): one hour, once round all but the highest
  /// orbits.
  pub const LONGEST: f64 = 3600.;

  /// Whether the path completed a full orbit without impacting the ground.
  pub fn orbits(&self) -> bool {
    self.round && self.impact.is_none()
  }
}

/// Duration (s) the engines are held at current throttle for the powered
/// trajectory preview.
pub const POWERED_BURN: f64 = 30.;

/// Instrument snapshot displayed by the flight panel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Telemetry {
  /// Total speed (m/s) relative to the planet.
  pub speed: f64,
  /// Ground speed (m/s): horizontal speed projected onto sea-level radius.
  pub ground_speed: f64,
  /// Vertical climb rate (m/s); negative when descending.
  pub climb: f64,
  /// Circular orbit speed (m/s) at the current altitude.
  pub orbit_speed: f64,
  /// Minimum safe orbit altitude (m above sea level), clearing atmosphere and
  /// terrain; initialized to `0.0` by [`Self::read`] and set by
  /// [`crate::game::FlightWatch`].
  pub lowest_orbit: f64,
  /// Altitude (m) above sea level.
  pub altitude: f64,
  /// Height (m) above the ground (or sea) directly underneath.
  pub above_ground: f64,
  /// Nose pitch above the local horizon (deg, `-90..=90`).
  pub pitch: f64,
  /// Roll bank angle (deg, `-180..=180`); positive is right wing down.
  pub bank: f64,
  /// Compass heading clockwise from north (deg, `0..360`).
  pub heading: f64,
  /// Angle of attack (deg); reported as `0.0` below 5 m/s.
  pub attack: f64,
  /// Whether the wings are stalled (airborne, `|attack| >` [`STALL`], dynamic
  /// pressure > 50 Pa).
  pub stalled: bool,
  /// Felt load factor along body up in units of the planet's surface gravity
  /// (smoothed by [`crate::game::FlightWatch`]).
  pub g: f64,
  /// Main engine throttle (`0..=1`).
  pub throttle: f64,
  /// Reverse thrust fraction (`0..=1` of reverse capacity).
  pub reverse: f64,
  /// Remaining fuel fraction (`0..=1`).
  pub fuel: f64,
  /// Current total mass (kg).
  pub mass: f64,
  /// Active [`AttitudeMode`].
  pub attitude: AttitudeMode,
  /// Whether landing gear is extended.
  pub gear: bool,
  /// Whether its lamps are on.
  pub lights: bool,
  /// Whether wheel brakes are engaged.
  pub braking: bool,
  /// Whether the shuttle is on the ground.
  pub grounded: bool,
  /// Active [`ThrottleMode`].
  pub mode: ThrottleMode,
  /// Coasting apoapsis `(altitude above sea level (m), time from now (s))`, if
  /// predicted.
  pub highest: Option<(f64, f64)>,
  /// Coasting periapsis `(altitude above sea level (m), time from now (s))`,
  /// if predicted and not impacting.
  pub lowest: Option<(f64, f64)>,
  /// Seconds until coasting ground impact, if the coasting path hits terrain.
  pub impact: Option<f64>,
  /// Whether the coasting path completes an orbit without impacting. It may
  /// still dip into the air and come down on a later lap: see
  /// [`Self::safe_orbit`].
  pub orbit: bool,
  /// Time (s) one lap takes, if [`Self::orbit`].
  pub lap: Option<f64>,
  /// Time (s) until the coasting path next goes over a top.
  pub next_top: Option<f64>,
  /// Acceleration (m/s²) the engines would give at full throttle; `0` when
  /// out of fuel.
  pub push: f64,
  /// Speed (m/s) the remaining fuel can still add.
  pub delta_v: f64,
  /// Speed (m/s) still gained while S closes the throttle from where it is.
  pub wind_down: f64,
  /// Whether current speed is at least local escape speed.
  pub escaping: bool,
  /// RCS thrusters firing on the last step.
  pub rcs: Rcs,
  /// Current speed divided by local escape speed (`>= 1` escapes; a circular
  /// orbit is ~0.71).
  pub escape_share: f64,
}

impl Telemetry {
  /// Whether the coasting path goes round clear of the air and the mountains
  /// ([`Self::lowest_orbit`]), so it stays up.
  pub fn safe_orbit(&self) -> bool {
    self.orbit && self.lowest.is_some_and(|(height, _)| height >= self.lowest_orbit)
  }

  /// Reads a telemetry snapshot from `flight` at `pose`.
  ///
  /// `north` is the planet's world-space north-pole direction, `ground` is the
  /// surface radius (m) from the planet's centre directly underneath, and
  /// `path` is the optional coasting [`Path`] prediction. Leaves
  /// [`Self::lowest_orbit`] at `0.0` for the caller to populate.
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
    let push = if flight.fuel > 0. { THRUST / flight.mass() } else { 0. };
    let closing = match flight.mode {
      ThrottleMode::Auto => AUTO.2,
      ThrottleMode::Hold => HOLD_RATE,
    };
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
      lights: flight.lights,
      braking: flight.braking,
      grounded: pose.grounded,
      mode: flight.mode,
      highest: path.map(|p| (p.highest.0, p.highest.1)),
      lowest: path.filter(|p| p.impact.is_none()).map(|p| (p.lowest.0, p.lowest.1)),
      impact: path.and_then(|p| p.impact.map(|(_, t)| t)),
      orbit: path.is_some_and(Path::orbits),
      lap: path.filter(|p| p.orbits()).map(|p| p.duration),
      next_top: path.and_then(|p| p.next_top),
      push,
      delta_v: EXHAUST_SPEED * (flight.mass() / (flight.mass() - flight.fuel)).ln(),
      wind_down: push * flight.throttle.powi(2) / (2. * closing),
      escaping: v.norm_squared() / 2. >= gravity.surface_g * gravity.surface_radius.powi(2) / r.norm(),
      escape_share: v.norm() / (2. * gravity.surface_g * gravity.surface_radius.powi(2) / r.norm()).sqrt(),
      rcs: flight.rcs,
    }
  }
}

#[cfg(test)]
pub mod tests {
  use super::*;

  const R: f64 = 63_700.;

  fn planet() -> (Gravity, Environment) {
    (Gravity::new(Vector3::zeros(), R), Environment::default())
  }

  /// Level on the ground at the top of the planet, nose along −Z.
  pub fn on_ground() -> Pose {
    Pose {
      position: Vector3::new(0., R + 5., 0.),
      velocity: Vector3::zeros(),
      attitude: UnitQuaternion::identity(),
      grounded: true,
    }
  }

  /// One step on the ground: the ground holds it up and its friction acts,
  /// as `keep_above` does in the game.
  pub fn roll(flight: &mut Flight, pose: &mut Pose, controls: &Controls, dt: f64) {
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
  fn taking_off_needs_a_run_and_space_brakes_and_s_reverses() {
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

    // Back on the ground at speed: Space brakes it to a stop, and it stays.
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
    let laden = Flight { cargo: 5_000., ..flight.clone() };
    let (v, _) = laden.clone().step(&pose, &Controls::default(), &gravity, &env, 1.);
    assert!(laden.mass() == flight.mass() + 5_000. && (v - pose.velocity).norm() < (v1 - pose.velocity).norm(), "and slower with something aboard");
    flight.fuel = 0.;
    let (v2, _) = flight.step(&pose, &Controls::default(), &gravity, &env, 1.);
    assert!(((v2 - pose.velocity) - gravity.accel(pose.position)).norm() < 1e-9, "dry: only gravity");
    for (pumps, filled) in [(false, 0.), (true, REFUEL * FUEL_MASS)] {
      let mut parked = Flight { fuel: 0., pumps, ..Default::default() };
      parked.step(&on_ground(), &Controls::default(), &gravity, &env, 1.);
      assert_eq!(parked.fuel, filled, "pumps: {pumps}");
    }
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

  /// Flies level at 200 m/s, 750 m up, banked `bank` (degrees, right wing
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
    assert_eq!(off, FlightState { fuel: 1000., throttle: 0.5, attitude: AttitudeMode::Off, gear: false, lights: true });
    let on: FlightState = serde_json::from_str(&old(true)).unwrap();
    assert_eq!(on.attitude, AttitudeMode::Hold);
    // New saves write the mode, not `assist`, and read it back.
    let state = FlightState { attitude: AttitudeMode::Retrograde, ..FlightState::default() };
    let json = serde_json::to_string(&state).unwrap();
    assert!(json.contains(r#""attitude":"Retrograde""#) && !json.contains("assist"), "{json}");
    assert_eq!(serde_json::from_str::<FlightState>(&json).unwrap(), state);
    // Anything missing is as a new flight's.
    assert_eq!(serde_json::from_str::<FlightState>("{}").unwrap(), FlightState::default());
    assert_eq!(FlightState::default().attitude, AttitudeMode::Off);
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
    assert_eq!(seen, [Off, Hold, Prograde, Inertial, Retrograde, Off]);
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
