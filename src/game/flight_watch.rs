//! Keeps an eye on the shuttle's flight for the pilot: its predicted path,
//! drawn as a line, and the panel's [`Telemetry`]. See [`FlightWatch`].

use nalgebra::Vector3;

use crate::game::flight::{Path, Pose, Telemetry, POWERED_BURN};
use crate::game::{Player, Shuttle};
use crate::renderer::TrajectoryLines;
use crate::scene::Scene;

/// Trajectory line color (linear RGBA): cyan.
const LINE: [f32; 4] = [0., 0.8, 1.0, 0.9];
/// Highest-point (apoapsis) marker color (linear RGBA).
const HIGHEST: [f32; 4] = [0.4, 0.9, 1.0, 1.0];
/// Lowest-point (periapsis) marker color (linear RGBA), and that of the lines an
/// [`Airfield`](crate::game::Airfield) draws to fly along.
pub(super) const LOWEST: [f32; 4] = [0.95, 0.95, 0.95, 1.0];
/// Ground-impact marker color (linear RGBA).
const IMPACT: [f32; 4] = [1.0, 0.2, 0.2, 1.0];
/// Escape-trajectory end marker color (linear RGBA).
const ESCAPE: [f32; 4] = [0.6, 0.25, 1.0, 1.0];
/// Marker size (px).
const MARK: f32 = 14.;
/// Approximate cap on sampled points kept per drawn trajectory line.
const MOST_POINTS: usize = 1500;

/// Predicts the shuttle's trajectory every [`Self::EVERY`] s and reads its
/// [`Telemetry`] every frame.
#[derive(Default)]
pub struct FlightWatch {
  /// Seconds elapsed since the last trajectory prediction.
  since: f64,
  /// Cached coasting trajectory (engines cut immediately), which the
  /// [`Telemetry`] reads; drawn only while the engines are off.
  coasting: Option<Path>,
  /// Cached powered trajectory (current throttle held for [`POWERED_BURN`] s,
  /// then coasting), drawn while they push.
  powered: Option<Path>,
  /// Smoothed G-load displayed to the pilot, dampening step-to-step ground
  /// contact jitter.
  g: Option<f64>,
}

impl FlightWatch {
  /// Interval (s) between trajectory recomputations.
  const EVERY: f64 = 0.1;
  /// Smoothing rate (1/s) at which displayed G-load follows instantaneous felt
  /// G.
  const G_RATE: f64 = 4.;

  /// Updates cached predictions and reads [`Telemetry`] and [`TrajectoryLines`]
  /// after `dt` (s).
  ///
  /// Resets cached state and returns `(None, empty)` when the player is not
  /// piloting the shuttle. Recomputes trajectories every [`Self::EVERY`] s when
  /// airborne or faster than 40 m/s (with a powered preview whenever throttle
  /// or reverse exceeds 2% and fuel remains).
  ///
  /// `north` is the planet's world-space north-pole direction, `relief` is the
  /// highest terrain elevation (m) above sea level, and `ground` returns the
  /// surface radius (m, including sea level) from the planet's centre along a
  /// unit direction.
  pub fn update(
    &mut self,
    player: &Player,
    scene: &Scene,
    north: Vector3<f64>,
    relief: f64,
    ground: impl Fn(Vector3<f64>) -> f64,
    dt: f64,
  ) -> (Option<Telemetry>, TrajectoryLines) {
    let pose = player.in_shuttle().then(|| player.shuttle_pose(scene)).flatten();
    let Some(pose) = pose else {
      *self = Self::default();
      return (None, TrajectoryLines::default());
    };
    let flight = player.flight();
    let (gravity, environment) = player.surroundings();
    // Standing or taxiing, there's no path to show.
    let flying = !pose.grounded || pose.velocity.norm() > 40.;
    self.since += dt;
    if self.since >= Self::EVERY || self.coasting.is_none() {
      self.since = 0.;
      self.coasting = flying.then(|| flight.predict(&pose, 0., gravity, environment, relief, &ground));
      let pushing = (flight.throttle > 0.02 || flight.reverse > 0.02) && flight.fuel > 0.;
      self.powered = (flying && pushing).then(|| flight.predict(&pose, POWERED_BURN, gravity, environment, relief, &ground));
    }
    let here = ground((pose.position - gravity.center).normalize());
    let mut telemetry = Telemetry::read(flight, &pose, gravity, north, here, self.coasting.as_ref());
    // An orbit must clear the air (drag brings it down) and the mountains.
    telemetry.lowest_orbit = environment.top.max(relief);
    let g = self.g.map_or(telemetry.g, |g| g + (telemetry.g - g) * (Self::G_RATE * dt).min(1.));
    self.g = Some(g);
    telemetry.g = g;
    // Where it's drawn: between the last two physics steps.
    let drawn = scene.world_transform(Shuttle::NODE).map_or(pose.position, |t| t.isometry.translation.vector);
    (Some(telemetry), self.lines(&pose, drawn))
  }

  /// Converts the path as the throttle is now into [`TrajectoryLines`] anchored at the rendered
  /// position `drawn`.
  ///
  /// Drops points the shuttle has already passed since the last prediction (up
  /// to [`Self::EVERY`] s ago, e.g. ~22 m at 800 km/h) so the line starts at
  /// `drawn` rather than behind the ship. Adds escape, apoapsis/periapsis (> 1
  /// s ahead), and impact markers along it.
  fn lines(&self, pose: &Pose, drawn: Vector3<f64>) -> TrajectoryLines {
    let mut out = TrajectoryLines::default();
    let Some(path) = self.powered.as_ref().or(self.coasting.as_ref()) else {
      return out;
    };
    let step = path.points.len().div_ceil(MOST_POINTS).max(1);
    let mut points: Vec<_> = path.points.iter().step_by(step).map(|(p, _)| *p).collect();
    if let Some(&(last, _)) = path.points.last() {
      points.push(last);
    }
    // Start where the shuttle is now, not where it was predicted from.
    let passed = points.iter().take_while(|p| (*p - drawn).dot(&pose.velocity) <= 0.).count();
    points.drain(..passed.min(points.len().saturating_sub(1)));
    points.insert(0, drawn);
    out.lines.push((points, LINE));
    // Leaving for good: where the prediction leaves it (its highest too, so
    // that one goes).
    if path.escapes {
      if let Some(&(end, _)) = path.points.last() {
        out.marks.push((end, MARK, ESCAPE));
      }
    }
    // The highest and lowest, when they're ahead and not just here.
    if path.highest.1 > 1. && !path.escapes {
      out.marks.push((path.highest.2, MARK, HIGHEST));
    }
    if path.lowest.1 > 1. && path.impact.is_none() {
      out.marks.push((path.lowest.2, MARK, LOWEST));
    }
    if let Some((at, _)) = path.impact {
      out.marks.push((at, MARK, IMPACT));
    }
    out
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use nalgebra::UnitQuaternion;

  #[test]
  fn the_line_starts_at_the_shuttle_not_behind_it() {
    // Predicted 0.1 s ago, 22 m back: points every 10 m from there on.
    let points = (0..20).map(|i| (Vector3::new(-22. + 10. * i as f64, 0., 0.), false)).collect();
    let watch = FlightWatch { coasting: Some(Path { points, ..Default::default() }), ..Default::default() };
    let pose = Pose {
      position: Vector3::zeros(),
      velocity: Vector3::new(222., 0., 0.),
      attitude: UnitQuaternion::identity(),
      grounded: false,
    };
    let drawn = Vector3::new(-1.5, 0., 0.);
    let line = &watch.lines(&pose, drawn).lines[0].0;
    assert_eq!(line[0], drawn, "from where it's drawn");
    assert!(line[1..].iter().all(|p| p.x > drawn.x), "nothing behind it: {:?}", &line[..3]);
    assert_eq!(line.last().unwrap().x, -22. + 190., "to the end");
  }

  #[test]
  fn one_line_follows_the_throttle_with_its_marks_on_it() {
    let path = |y: f64| {
      let at = Vector3::new(100., y, 0.);
      Path { points: vec![(Vector3::zeros(), false), (at, false)], impact: Some((at, 10.)), ..Default::default() }
    };
    let pose = Pose {
      position: Vector3::zeros(),
      velocity: Vector3::new(10., 0., 0.),
      attitude: UnitQuaternion::identity(),
      grounded: false,
    };
    let mut watch = FlightWatch { coasting: Some(path(1.)), powered: Some(path(2.)), ..Default::default() };
    for y in [2., 1.] {
      let drawn = watch.lines(&pose, Vector3::zeros());
      assert_eq!(drawn.lines.len(), 1);
      let end = *drawn.lines[0].0.last().unwrap();
      assert_eq!(end.y, y, "powered while pushing, coasting once it isn't");
      assert_eq!(drawn.marks[0].0, end);
      watch.powered = None;
    }
  }
}
