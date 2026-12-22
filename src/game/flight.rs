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

use nalgebra::{UnitQuaternion, Vector3};
use serde::{Deserialize, Serialize};

use crate::game::motion::{self, Environment, Gravity};
use crate::input::InputState;

/// Mass (kg) with empty tanks, and the most fuel it carries.
pub const DRY_MASS: f64 = 80_000.;
pub const FUEL_MASS: f64 = 65_000.;
/// Speed (m/s) the engines throw their exhaust at: with the tanks full, about
/// 2.4 km/s of change in speed. Orbit low over this small planet needs about
/// 1.2 km/s, and escaping it 1.8 km/s, but the thick low air and gravity take
/// their share on the way up: a climb that turns toward the horizon gets there
/// with some left to come back down; straight up wastes most of it.
const EXHAUST_SPEED: f64 = 4_000.;
/// The engines' full push (N): 1.15 times the full shuttle's weight at sea level
/// (gravity 25 m/s²), so a vertical climb is slow until the tanks lighten.
const THRUST: f64 = 1.15 * 25. * (DRY_MASS + FUEL_MASS);
/// Share of [`THRUST`] the engines push back with, reversed on the ground.
const REVERSE_SHARE: f64 = 0.15;
/// Wing area (m²), as the real shuttle's, and sea-level air (kg/m³).
const WING: f64 = 250.;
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
/// How hard the air damps turning (1/s at [`PRESSURE`]), and swings the nose
/// into the airflow (rad/s² per rad of angle of attack and sideslip).
const DAMPING: Vector3<f64> = Vector3::new(2.0, 1.5, 3.0);
const WEATHERVANE: (f64, f64) = (4.0, 3.0);
/// Nose-wheel steering on the ground (rad/s²), and how hard the wheels stop
/// the hull turning in roll and pitch (1/s).
const STEERING: f64 = 1.5;
const WHEELS_HOLD: f64 = 8.;
/// Stability assist: how hard it pulls back to the held attitude (1/s², per
/// radian off) and stops turning (1/s), within the authority there.
const HOLD: f64 = 4.;
const ASSIST: f64 = 4.;
/// How fast the throttle moves (per second): up while W is held, back to idle
/// when let go and down while S is held, in arcade; either way in manual.
const ARCADE: (f64, f64, f64) = (0.5, 0.4, 1.5);
const MANUAL: f64 = 0.5;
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
  /// shuttle slows by itself.
  #[default]
  Arcade,
  /// W and S move it, and it stays wherever it's left.
  Manual,
}

/// The pilot's controls for one step, each `-1..=1`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Controls {
  /// W (+1) and S (-1).
  pub throttle: f64,
  /// About the shuttle's right, up and tail: ↓ (nose up) and ↑, A (left) and
  /// D, ← (bank left) and →.
  pub turn: Vector3<f64>,
}

impl Controls {
  /// W/S throttle, A/D yaw, ↑/↓ pitch, ←/→ roll.
  pub fn from_input(input: &InputState) -> Self {
    let axis = |plus, minus| (input.is_held(plus) as i8 - input.is_held(minus) as i8) as f64;
    Self {
      throttle: axis("KeyW", "KeyS"),
      turn: Vector3::new(axis("ArrowDown", "ArrowUp"), axis("KeyA", "KeyD"), axis("ArrowLeft", "ArrowRight")),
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
  /// Reversed engines, `0..=1` of [`REVERSE_SHARE`]: on the ground only.
  pub reverse: f64,
  /// Fuel left (kg).
  pub fuel: f64,
  /// Turn rates (rad/s) about its right, up and tail: pitch, yaw, roll.
  pub rates: Vector3<f64>,
  /// Stability assist (T): holds the attitude it was let go at, relative to
  /// the horizon, and stops turning about any axis not steered.
  pub assist: bool,
  /// The attitude stability assist holds.
  held: Option<UnitQuaternion<f64>>,
  /// Gear down (G): rolls on wheels; up, it slides on its belly.
  pub gear: bool,
  /// Brakes on: S on the ground moving forward, or stopped at idle.
  pub braking: bool,
  pub mode: ThrottleMode,
  /// Acceleration felt (m/s²) last step: everything but gravity.
  pub felt: Vector3<f64>,
  /// The air last step.
  pub air: Air,
}

impl Default for Flight {
  fn default() -> Self {
    Self {
      throttle: 0.,
      reverse: 0.,
      fuel: FUEL_MASS,
      rates: Vector3::zeros(),
      assist: true,
      held: None,
      gear: true,
      braking: false,
      mode: ThrottleMode::Arcade,
      felt: Vector3::zeros(),
      air: Air::default(),
    }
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

  /// Switches (T, G) and the throttle mode (M), on their key presses.
  pub fn switch(&mut self, input: &InputState, grounded: bool) {
    if input.just_pressed("KeyT") {
      self.assist = !self.assist;
      self.held = None;
    }
    // The gear can't be raised with the shuttle standing on it.
    if input.just_pressed("KeyG") && (!self.gear || !grounded) {
      self.gear = !self.gear;
    }
    if input.just_pressed("KeyM") {
      self.toggle_mode();
    }
  }

  /// Arcade throttle to manual, or back.
  pub fn toggle_mode(&mut self) {
    self.mode = match self.mode {
      ThrottleMode::Arcade => ThrottleMode::Manual,
      ThrottleMode::Manual => ThrottleMode::Arcade,
    };
  }

  /// Moves the throttle, reverse and brakes by `controls` over `dt`.
  /// `forward` is the speed (m/s) along the nose.
  fn work_throttle(&mut self, controls: &Controls, grounded: bool, forward: f64, dt: f64) {
    let w = controls.throttle;
    let mut throttle = self.throttle;
    match self.mode {
      ThrottleMode::Arcade => {
        let (up, idle, down) = ARCADE;
        throttle += if w > 0. { up } else if w < 0. { -down } else { -idle } * dt;
      }
      ThrottleMode::Manual => throttle += w * MANUAL * dt,
    }
    self.throttle = throttle.clamp(0., 1.);
    // S on the ground: brakes while rolling forward, then backs it up once
    // stopped with the throttle closed. W, or leaving the ground, ends that.
    let holding = grounded && w < 0.;
    // Stopped at idle, the brakes hold it, on a slope too.
    let parked = grounded && w == 0. && self.throttle == 0. && self.reverse == 0. && forward.abs() < 2. * STOPPED;
    self.braking = (holding && forward > STOPPED) || parked;
    let backing = holding && self.throttle == 0. && (forward <= STOPPED || self.reverse > 0.);
    self.reverse = (self.reverse + if backing { REVERSE_RATE } else { -REVERSE_RATE } * dt).clamp(0., 1.);
    if !grounded {
      self.reverse = 0.;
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
    let slip = flow.dot(&right).atan2(ahead);
    let lift = lift_coefficient(attack);
    let across = |axis: Vector3<f64>| (axis - flow * flow.dot(&axis)).try_normalize(1e-6).unwrap_or_else(Vector3::zeros);
    let broadside = 1. - ahead.clamp(-1., 1.).powi(2);
    let gear = if self.gear { GEAR_DRAG } else { 0. };
    let drag = HULL_DRAG + gear + LIFT_DRAG * lift * lift.min(LIFT_SLOPE * STALL) + BROADSIDE_DRAG * broadside;
    let force = pressure * WING * (across(up) * lift - across(right) * SIDE_SLOPE * slip - flow * drag);
    Air { force, pressure, attack, slip }
  }

  /// Advances the flight by `dt`: works the throttle, turns the shuttle by
  /// `controls`, the air and stability assist, burns fuel, and returns the new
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

    // With stability assist (or on the ground) the attitude goes round the
    // planet with it: moving over the curved planet turns the horizon, and a
    // nose pointed along an orbit stays along it.
    let mut attitude = pose.attitude;
    if self.assist || pose.grounded {
      attitude = carried(attitude, pose, gravity, dt);
      self.held = self.held.map(|held| carried(held, pose, gravity, dt));
    }

    // Turning: control torque, the air's damping and weathervaning, the
    // wheels, and stability assist on any axis not steered.
    let air = self.air(pose, gravity, environment);
    let bite = (air.pressure / PRESSURE).min(MOST_PRESSURE);
    let mut authority = SURFACES * bite + THRUSTERS;
    if pose.grounded && self.gear {
      // Nose-wheel steering; the wheels keep it from rolling or pitching down.
      authority.y += STEERING;
      authority.x = SURFACES.x * bite;
      authority.z = 0.;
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
    let mut spin = controls.turn.component_mul(&authority) + passive;
    let steering = controls.turn != Vector3::zeros();
    if steering || pose.grounded || !self.assist || self.held.is_none() {
      self.held = Some(attitude);
    }
    if self.assist {
      // How far it's turned from the held attitude, about its own axes.
      let off = self.held.map_or_else(Vector3::zeros, |held| (held.inverse() * attitude).scaled_axis());
      for i in 0..3 {
        if controls.turn[i] == 0. {
          let hold = if steering { 0. } else { HOLD * off[i] };
          let wanted = -hold - ASSIST * self.rates[i];
          spin[i] = passive[i] + (wanted - passive[i]).clamp(-authority[i], authority[i]);
        }
      }
    }
    self.rates += spin * dt;
    let attitude = attitude * UnitQuaternion::from_scaled_axis(self.rates * dt);

    // Forces over mass: engines, air, gravity. Drag never more than stops it.
    let mass = self.mass();
    let push = nose * self.thrust() / mass;
    let mut airborne = air.force / mass * dt;
    let speed = pose.velocity.norm();
    if airborne.norm() > 0.9 * speed && speed > 0. {
      airborne *= 0.9 * speed / airborne.norm();
    }
    let velocity = pose.velocity + (gravity.accel(pose.position) + push) * dt + airborne;
    self.felt = push + airborne / dt;
    self.air = air;

    // Fuel: burned as pushed, refilled landed and stopped with the engines off.
    let burn = (self.throttle + REVERSE_SHARE * self.reverse) * THRUST / EXHAUST_SPEED * dt;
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

  /// Where the shuttle goes from `pose` holding its throttle and attitude for
  /// `burn` seconds (or until the fuel runs out), then coasting nose first,
  /// under gravity and the air:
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
      let thrusting = time < burn && flight.fuel > 0. && flight.throttle > 0.;
      let mass = flight.mass();
      if flight.assist {
        // Stability assist holds the attitude to the horizon.
        pose.attitude = carried(pose.attitude, &pose, gravity, dt);
      } else if !thrusting {
        // Coasting, the air swings the nose into the flow.
        let flow = pose.velocity.try_normalize(1e-6).unwrap_or(nose);
        let turn = UnitQuaternion::rotation_between(&(pose.attitude * -Vector3::z()), &flow);
        pose.attitude = turn.unwrap_or_default() * pose.attitude;
      }
      let nose = pose.attitude * -Vector3::z();
      let air = flight.air(&pose, gravity, environment);
      let push = if thrusting { nose * THRUST * flight.throttle / mass } else { Vector3::zeros() };
      pose.velocity += (gravity.accel(pose.position) + push + air.force / mass) * dt;
      pose.position += pose.velocity * dt;
      if thrusting {
        flight.fuel = (flight.fuel - flight.throttle * THRUST / EXHAUST_SPEED * dt).max(0.);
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
  pub assist: bool,
  pub gear: bool,
  pub braking: bool,
  pub mode: ThrottleMode,
  /// Coasting from here: highest and lowest above sea level (m) and when (s
  /// from now); when it meets the ground, if it does; whether it's an orbit.
  pub highest: Option<(f64, f64)>,
  pub lowest: Option<(f64, f64)>,
  pub impact: Option<f64>,
  pub orbit: bool,
  /// Fast enough to leave the planet for good.
  pub escaping: bool,
}

impl Telemetry {
  /// Reads `flight` at `pose`, with the ground `ground` (m) from the centre
  /// under it and the coasting `path` from there, if predicted.
  pub fn read(flight: &Flight, pose: &Pose, gravity: &Gravity, ground: f64, path: Option<&Path>) -> Self {
    let r = pose.position - gravity.center;
    let up = r.normalize();
    let v = pose.velocity;
    let climb = v.dot(&up);
    let (nose, wing) = (pose.attitude * -Vector3::z(), pose.attitude * Vector3::x());
    let level = |d: Vector3<f64>| d - up * d.dot(&up);
    // North: toward the planet's +Y pole along the ground.
    let north = level(Vector3::y()).try_normalize(1e-9).unwrap_or_else(|| level(Vector3::z()).normalize());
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
      assist: flight.assist,
      gear: flight.gear,
      braking: flight.braking,
      mode: flight.mode,
      highest: path.map(|p| (p.highest.0, p.highest.1)),
      lowest: path.filter(|p| p.impact.is_none()).map(|p| (p.lowest.0, p.lowest.1)),
      impact: path.and_then(|p| p.impact.map(|(_, t)| t)),
      orbit: path.is_some_and(Path::orbits),
      escaping: v.norm_squared() / 2. >= gravity.surface_g * gravity.surface_radius.powi(2) / r.norm(),
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  const R: f64 = 63_700.;

  fn planet() -> (Gravity, Environment) {
    (Gravity::new(Vector3::zeros(), R), Environment::with_air(8_000., 1_000.))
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
  fn arcade_throttle_eases_back_and_manual_stays() {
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
    flight.mode = ThrottleMode::Manual;
    let before = flight.throttle;
    for _ in 0..120 {
      flight.step(&pose, &Controls::default(), &gravity, &env, 1. / 60.);
    }
    assert_eq!(flight.throttle, before, "manual stays put");
  }

  #[test]
  fn taking_off_needs_a_run_and_s_brakes_then_reverses() {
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

    // Back on the ground at speed: S brakes it to a stop, then backs it up.
    let mut flight = Flight::default();
    let mut pose = Pose { velocity: Vector3::new(0., 0., -60.), ..on_ground() };
    let s = Controls { throttle: -1., ..Default::default() };
    let mut stopped_after = None;
    for i in 0..60 * 40 {
      roll(&mut flight, &mut pose, &s, dt);
      if stopped_after.is_none() && pose.velocity.z > -STOPPED {
        stopped_after = Some(i as f64 * dt);
      }
    }
    let stopped = stopped_after.expect("the brakes stop it");
    assert!(stopped > 5. && stopped < 20., "stopped from 216 km/h in {stopped:.1} s");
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
    let mut flight = Flight { assist: false, ..Default::default() };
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
    flight.assist = true;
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
    let fly = |assist: bool| {
      let mut flight = Flight { assist, mode: ThrottleMode::Manual, throttle: 1., ..Flight::default() };
      let mut pose = start;
      for _ in 0..600 {
        let (v, attitude) = flight.step(&pose, &Controls::default(), &gravity, &env, dt);
        pose = Pose { velocity: v, position: pose.position + v * dt, attitude, ..pose };
      }
      pitch(&pose)
    };
    let held = fly(true);
    assert!((held - 0.4).abs() < 0.03, "assist holds the climb: {held:.2} rad");
    let free = fly(false);
    assert!(free < 0.35, "without it the nose follows the path as it bends down: {free:.2} rad");
  }

  #[test]
  fn fuel_burns_lightens_and_runs_out() {
    let (gravity, env) = planet();
    let pose = Pose { grounded: false, position: Vector3::new(0., R + 20_000., 0.), ..on_ground() };
    let mut flight = Flight { mode: ThrottleMode::Manual, throttle: 1., ..Default::default() };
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
    let mut flight = Flight { mode: ThrottleMode::Manual, throttle: 1., gear: false, ..Flight::default() };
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
    assert!(flight.fuel_share() > 0.1, "in orbit after {t:.0} s with {:.0}% fuel left", 100. * flight.fuel_share());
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
    let mut flight = Flight { mode: ThrottleMode::Manual, throttle: 1., ..Default::default() };
    let (v, _) = flight.step(&pose, &Controls::default(), &gravity, &env, 1.);
    assert!(v.y > 0. && v.y < 0.2 * 25., "climbs at {} m/s² with full tanks", v.y);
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
    // stability assist holding the attitude or the air turning it.
    for assist in [true, false] {
      let flight = Flight { assist, ..Flight::default() };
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
      // Low in thick air the assist can't always hold the nose against it:
      // the prediction is a little further off there.
      let within = if assist { 0.1 } else { 0.05 };
      assert!((t - when).abs() < within * when, "assist {assist}: down after {t:.0} s, predicted {when:.0} s");
      let off = (p.position - impact).norm() / (impact - slow.position).norm();
      assert!(off < within, "assist {assist}: {:.0}% off where predicted", off * 100.);
    }
  }
}
