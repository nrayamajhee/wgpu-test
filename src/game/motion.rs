//! Planetary gravity, medium density, and velocity integration. See the book's
//! *Movement* chapter.
//!
//! [`Gravity`] and [`Environment`] describe the planet's inverse-square pull
//! and medium density (thinning atmosphere above sea level, water below it,
//! vacuum above [`Environment::top`]); both are shared by on-foot movement and
//! shuttle [`Flight`](super::flight::Flight) (which also uses [`turn`]).
//!
//! [`step`], [`Body`], and [`Handling`] implement a thrust-gravity-resistance
//! velocity integrator used by the on-foot [`Player`](super::Player). Drag
//! scales with medium density and ground friction acts only while grounded, so
//! a body coasts freely in vacuum. The shuttle uses its own aerodynamic and
//! rocket model in [`super::flight`].

use nalgebra::{Unit, UnitQuaternion, Vector3};

/// Inverse-square gravity toward a planet's centre.
#[derive(Clone, Copy, Debug)]
pub struct Gravity {
  /// World-space coordinates of the planet's centre (m).
  pub center: Vector3<f64>,
  /// Sea-level radius (m), where gravitational pull equals [`Self::surface_g`].
  pub surface_radius: f64,
  /// Gravitational acceleration magnitude at [`Self::surface_radius`] (m/s²).
  pub surface_g: f64,
}

impl Gravity {
  /// Default sea-level gravitational acceleration (m/s²), tuned above Earth's
  /// 9.81 m/s² for snappy jumps.
  pub const SURFACE_G: f64 = 25.0;

  /// Creates a gravity field about `center` with [`Self::SURFACE_G`] at
  /// `surface_radius` (m).
  pub fn new(center: Vector3<f64>, surface_radius: f64) -> Self {
    Self {
      center,
      surface_radius,
      surface_g: Self::SURFACE_G,
    }
  }

  /// Unit vector pointing radially outward from [`Self::center`] at `pos`
  /// ("up"), falling back to `+Y` within `1e-6` m of the centre.
  pub fn up(&self, pos: Vector3<f64>) -> Vector3<f64> {
    (pos - self.center).try_normalize(1e-6).unwrap_or_else(Vector3::y)
  }

  /// Gravitational acceleration vector (m/s²) toward [`Self::center`] at
  /// `pos`, with radial distance clamped to at least 1 m.
  pub fn accel(&self, pos: Vector3<f64>) -> Vector3<f64> {
    let r = (pos - self.center).norm().max(1.0);
    let g = self.surface_g * (self.surface_radius / r).powi(2);
    -self.up(pos) * g
  }

  /// Speed (m/s) of a circular orbit at radius `r` (m, clamped to at least
  /// 1 m) from [`Self::center`], where centripetal acceleration matches
  /// inverse-square gravity.
  #[cfg_attr(not(test), allow(dead_code))]
  pub fn circular_speed(&self, r: f64) -> f64 {
    (self.surface_g * self.surface_radius * self.surface_radius / r.max(1.0)).sqrt()
  }
}

/// Atmosphere and ocean medium density around a planet, relative to sea-level
/// air. Fields may be modified at runtime.
#[derive(Clone, Copy, Debug)]
pub struct Environment {
  /// Air density at sea level relative to standard sea-level air (`1.0` =
  /// normal air, `0.0` = vacuum).
  pub air_density: f64,
  /// Height (m) over which air density falls by a factor of *e* (clamped to at
  /// least 1 m in [`Self::density`]).
  pub scale_height: f64,
  /// Altitude above sea level (m) above which density is `0.0` (space).
  pub top: f64,
  /// Ocean density below sea level, relative to standard sea-level air.
  pub water_density: f64,
}

impl Default for Environment {
  /// Default sky air: sea-level density up to 16 km with a 2 km scale height
  /// (matching [`SkyParams`](crate::world::SkyParams) defaults) and
  /// `water_density = 25.0`.
  fn default() -> Self {
    Self::with_air(16_000.0, 2_000.0)
  }
}

impl Environment {
  /// Standard sea-level air (`1.0`) thinning with `scale_height = top / 2` and
  /// ending at `top` (m), with `water_density = 25.0` below sea level.
  pub fn with_top(top: f64) -> Self {
    Self {
      air_density: 1.0,
      scale_height: top / 2.0,
      top,
      water_density: 25.0,
    }
  }

  /// Like [`Self::with_top`], with an explicit `scale_height` (m).
  pub fn with_air(top: f64, scale_height: f64) -> Self {
    Self { scale_height, ..Self::with_top(top) }
  }

  /// Medium density at `pos` relative to sea-level air: [`Self::water_density`]
  /// below sea level, `0.0` above [`Self::top`], and exponentially thinning
  /// air in between.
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

/// Control authority and resistance parameters for [`step`].
#[derive(Clone, Copy, Debug)]
pub struct Handling {
  /// Acceleration (m/s²) at unit control input (`|push| = 1`) on the ground.
  pub thrust: f64,
  /// Fraction of [`Self::thrust`] available off the ground (`1.0` for engines,
  /// small for legs).
  pub air_control: f64,
  /// Linear drag decay rate (1/s) at unit medium density: free-coasting speed
  /// decays as `exp(-drag * density * t)`, and steady-state speed against drag
  /// alone is `thrust / (drag * density)`.
  pub drag: f64,
  /// Extra tangential decay rate (1/s) applied along the ground while grounded.
  pub ground_friction: f64,
  /// Rate (rad/s at unit medium density) at which forward velocity turns
  /// toward [`Body::nose`] without changing speed; `0.0` disables lift.
  pub lift: f64,
}

/// Instantaneous rigid-body inputs for [`step`].
pub struct Body {
  /// World-space position (m).
  pub position: Vector3<f64>,
  /// World-space linear velocity (m/s).
  pub velocity: Vector3<f64>,
  /// Whether the body is supported by the ground (enables full thrust and
  /// [`Handling::ground_friction`]).
  pub grounded: bool,
  /// Optional unit forward direction used for [`Handling::lift`].
  pub nose: Option<Vector3<f64>>,
}

/// Advances `body`'s velocity over `dt` (s) and returns the new velocity (m/s).
///
/// Applies gravity, optional speed-preserving lift toward [`Body::nose`], and
/// control `push` (direction scaled by input; magnitude `1.0` = full
/// [`Handling::thrust`]) against medium drag and (when grounded) tangential
/// ground friction. Thrust and resistance are integrated analytically so
/// terminal speeds are independent of `dt`.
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

/// Left-multiplies `attitude` by a rotation of `rate * dt` rad about `axis`
/// (world frame). No-op if `rate == 0.0` or `|axis| < 1e-6`.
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
