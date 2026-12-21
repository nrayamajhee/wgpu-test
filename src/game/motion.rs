//! Movement physics shared by everything the player controls.
//!
//! The player capsule and the shuttle move the same way: controls push with a
//! thrust, [`Gravity`] pulls toward the planet's centre, and **resistance**
//! slows them: drag from the medium they're in (scaled by its density) plus
//! friction while touching the ground. Nothing else stops a body, so in a
//! vacuum it keeps its speed, and a shuttle given the right sideways speed
//! orbits on gravity alone. They differ only in their [`Handling`] numbers
//! and in how their keys map to thrust and attitude (see `player.rs`).
//!
//! The medium is a realtime parameter: [`Environment`] gives the density at a
//! point (a thinning atmosphere above sea level, water below it), and its
//! fields can be changed while the game runs.

use nalgebra::{Unit, UnitQuaternion, Vector3};

/// Inverse-square gravity toward a planet's centre.
#[derive(Clone, Copy, Debug)]
pub struct Gravity {
  pub center: Vector3<f64>,
  /// Sea-level radius (m), where the pull is [`Self::surface_g`].
  pub surface_radius: f64,
  /// Pull at [`Self::surface_radius`] (m/s²).
  pub surface_g: f64,
}

impl Gravity {
  /// Pull at sea level (m/s²): strong enough for snappy jumps.
  pub const SURFACE_G: f64 = 25.0;

  pub fn new(center: Vector3<f64>, surface_radius: f64) -> Self {
    Self {
      center,
      surface_radius,
      surface_g: Self::SURFACE_G,
    }
  }

  /// Unit vector pointing away from the centre at `pos` ("up").
  pub fn up(&self, pos: Vector3<f64>) -> Vector3<f64> {
    (pos - self.center).try_normalize(1e-6).unwrap_or_else(Vector3::y)
  }

  /// Gravitational acceleration at `pos`.
  pub fn accel(&self, pos: Vector3<f64>) -> Vector3<f64> {
    let r = (pos - self.center).norm().max(1.0);
    let g = self.surface_g * (self.surface_radius / r).powi(2);
    -self.up(pos) * g
  }

  /// Speed (m/s) of a circular orbit at distance `r` from the centre:
  /// gravity there exactly bends the path around the planet.
  #[cfg_attr(not(test), allow(dead_code))]
  pub fn circular_speed(&self, r: f64) -> f64 {
    (self.surface_g * self.surface_radius * self.surface_radius / r.max(1.0)).sqrt()
  }
}

/// Atmosphere and ocean around the planet: the density of the medium at a
/// point, relative to sea-level air. Change the fields at any time.
#[derive(Clone, Copy, Debug)]
pub struct Environment {
  /// Air density at sea level (`1` = normal air, `0` = no atmosphere).
  pub air_density: f64,
  /// Height (m) over which the air thins by a factor of `e`.
  pub scale_height: f64,
  /// Height (m) above which there is no air at all (space).
  pub top: f64,
  /// Density of the ocean below sea level.
  pub water_density: f64,
}

impl Default for Environment {
  /// The default sky's air: up to 8 km, thinning by `e` every kilometre (see
  /// `SkyParams` and [`Environment::with_air`]).
  fn default() -> Self {
    Self::with_air(8_000.0, 1_000.0)
  }
}

impl Environment {
  /// Sea-level air thinning by `e` every `top / 2` metres and ending at `top`,
  /// above which is space; water 25× as thick as air.
  pub fn with_top(top: f64) -> Self {
    Self {
      air_density: 1.0,
      scale_height: top / 2.0,
      top,
      water_density: 25.0,
    }
  }

  /// Sea-level air thinning by `e` every `scale_height` metres and ending at
  /// `top`, above which is space.
  pub fn with_air(top: f64, scale_height: f64) -> Self {
    Self { scale_height, ..Self::with_top(top) }
  }

  /// Density of the medium at `pos`: water below sea level, otherwise air
  /// thinning with height, and nothing above [`Self::top`].
  pub fn density(&self, gravity: &Gravity, pos: Vector3<f64>) -> f64 {
    let height = (pos - gravity.center).norm() - gravity.surface_radius;
    if height < 0.0 {
      self.water_density
    } else if height > self.top {
      0.0
    } else {
      self.air_density * (-height / self.scale_height.max(1.0)).exp()
    }
  }
}

/// How a body answers its controls and resistance.
#[derive(Clone, Copy, Debug)]
pub struct Handling {
  /// Acceleration (m/s²) at full control input.
  pub thrust: f64,
  /// Share of [`Self::thrust`] available off the ground (`1` for engines,
  /// small for legs).
  pub air_control: f64,
  /// Drag rate (1/s) in a medium of density `1`: speed decays by
  /// `exp(-drag × density × t)`. With thrust it sets a top speed of
  /// `thrust / (drag × density)`.
  pub drag: f64,
  /// Extra decay rate (1/s) of the along-ground velocity while touching it.
  pub ground_friction: f64,
  /// Rate (rad/s at density `1`) at which the medium turns the velocity
  /// toward the nose, like wings do; `0` for bodies without one.
  pub lift: f64,
}

/// One body's state for a [`step`].
pub struct Body {
  pub position: Vector3<f64>,
  pub velocity: Vector3<f64>,
  pub grounded: bool,
  /// Nose direction, for [`Handling::lift`].
  pub nose: Option<Vector3<f64>>,
}

/// Advances `body`'s velocity by `dt`: control `push` (a direction scaled by
/// input, `|push| ≤ 1` per axis), gravity, lift, then resistance. Returns the
/// new velocity.
pub fn step(
  body: &Body,
  push: Vector3<f64>,
  handling: &Handling,
  gravity: &Gravity,
  environment: &Environment,
  dt: f64,
) -> Vector3<f64> {
  let density = environment.density(gravity, body.position);
  let control = if body.grounded { 1.0 } else { handling.air_control };
  let mut v = body.velocity + gravity.accel(body.position) * dt;

  // Lift: a medium turns the velocity toward the nose (only when moving
  // roughly forward), keeping its speed.
  if let Some(nose) = body.nose {
    let rate = handling.lift * density;
    if rate > 0.0 && v.norm() > 1e-3 && v.dot(&nose) > 0.0 {
      if let Some(turn) = UnitQuaternion::rotation_between(&v, &nose) {
        let max = rate * dt;
        let turn = if turn.angle() > max {
          turn.axis().map_or(turn, |axis| UnitQuaternion::from_axis_angle(&axis, max))
        } else {
          turn
        };
        v = turn * v;
      }
    }
  }

  // Thrust against resistance, solved exactly over the step (so top speeds
  // don't depend on the frame rate): medium drag on all of the velocity,
  // plus ground friction on the part along the ground.
  let thrust = push * handling.thrust * control;
  let up = gravity.up(body.position);
  let drag = handling.drag * density;
  let friction = if body.grounded { handling.ground_friction } else { 0.0 };
  let resist = |v: Vector3<f64>, a: Vector3<f64>, rate: f64| {
    if rate > 1e-6 {
      a / rate + (v - a / rate) * (-rate * dt).exp()
    } else {
      v + a * dt
    }
  };
  let (v_up, a_up) = (up * v.dot(&up), up * thrust.dot(&up));
  resist(v_up, a_up, drag) + resist(v - v_up, thrust - a_up, drag + friction)
}

/// Rotates `attitude` by `rate` (rad/s) about `axis` for `dt`.
pub fn turn(attitude: UnitQuaternion<f64>, axis: Vector3<f64>, rate: f64, dt: f64) -> UnitQuaternion<f64> {
  match Unit::try_new(axis, 1e-6) {
    Some(axis) if rate != 0.0 => UnitQuaternion::from_axis_angle(&axis, rate * dt) * attitude,
    _ => attitude,
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn planet() -> Gravity {
    Gravity::new(Vector3::zeros(), 10_000.0)
  }

  #[test]
  fn circular_orbit_in_vacuum_keeps_its_height_and_speed() {
    let gravity = planet();
    // Air up to 100 m: the orbit is in space.
    let env = Environment::with_top(100.0);
    let r = 11_500.0;
    let mut body = Body {
      position: Vector3::new(r, 0.0, 0.0),
      velocity: Vector3::new(0.0, 0.0, gravity.circular_speed(r)),
      grounded: false,
      nose: None,
    };
    let handling = Handling {
      thrust: 30.0,
      air_control: 1.0,
      drag: 0.2,
      ground_friction: 1.5,
      lift: 1.5,
    };
    let dt = 1.0 / 60.0;
    // One full orbit (~2.6 min), integrated like the game (velocity, then position).
    let period = 2.0 * std::f64::consts::PI * r / gravity.circular_speed(r);
    for _ in 0..(period / dt) as usize {
      body.velocity = step(&body, Vector3::zeros(), &handling, &gravity, &env, dt);
      body.position += body.velocity * dt;
    }
    let height = body.position.norm() - r;
    assert!(height.abs() < 20.0, "orbit drifted by {height} m");
    assert!((body.velocity.norm() - gravity.circular_speed(r)).abs() < 2.0);
  }

  #[test]
  fn resistance_sets_top_speed_and_stops_bodies_on_release() {
    let gravity = planet();
    let env = Environment::default();
    let walker = Handling {
      thrust: 75.0,
      air_control: 0.1,
      drag: 0.42,
      ground_friction: 10.0,
      lift: 0.0,
    };
    let up = Vector3::x();
    let mut body = Body {
      position: up * 10_000.0,
      velocity: Vector3::zeros(),
      grounded: true,
      nose: None,
    };
    let dt = 1.0 / 60.0;
    for _ in 0..120 {
      let v = step(&body, Vector3::z(), &walker, &gravity, &env, dt);
      // The ground holds the body up.
      body.velocity = v - up * v.dot(&up);
    }
    let top = body.velocity.z;
    assert!((top - 75.0 / 10.42).abs() < 0.2, "walking top speed {top}");
    for _ in 0..60 {
      let v = step(&body, Vector3::zeros(), &walker, &gravity, &env, dt);
      body.velocity = v - up * v.dot(&up);
    }
    assert!(body.velocity.norm() < 0.01, "friction stops the walker");
  }

  #[test]
  fn density_thins_with_height_and_thickens_in_water() {
    let gravity = planet();
    let env = Environment::with_top(100.0);
    let at = |h: f64| env.density(&gravity, Vector3::new(10_000.0 + h, 0.0, 0.0));
    assert!((at(0.0) - 1.0).abs() < 1e-4);
    assert!(at(50.0) < 0.4 && at(50.0) > 0.35);
    assert_eq!(at(150.0), 0.0, "space above the atmosphere");
    assert_eq!(at(-5.0), env.water_density);
  }

  #[test]
  fn lift_turns_velocity_toward_the_nose_in_air_only() {
    let gravity = Gravity {
      surface_g: 0.0,
      ..planet()
    };
    let glider = Handling {
      thrust: 0.0,
      air_control: 1.0,
      drag: 0.0,
      ground_friction: 0.0,
      lift: 1.5,
    };
    let nose = Vector3::new(0.0, 0.0, 1.0);
    let v0 = Vector3::new(0.0, 50.0, 50.0);
    let mut env = Environment::default();
    let low = Body {
      position: Vector3::new(10_010.0, 0.0, 0.0),
      velocity: v0,
      grounded: false,
      nose: Some(nose),
    };
    let v = step(&low, Vector3::zeros(), &glider, &gravity, &env, 0.1);
    assert!(v.normalize().dot(&nose) > v0.normalize().dot(&nose), "air turns the path toward the nose");
    assert!((v.norm() - v0.norm()).abs() < 1e-3, "lift keeps the speed");
    env.air_density = 0.0;
    let v = step(&low, Vector3::zeros(), &glider, &gravity, &env, 0.1);
    assert!((v - v0).norm() < 1e-4, "no air, no lift");
  }
}
