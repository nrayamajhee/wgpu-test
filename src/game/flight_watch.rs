//! Keeps an eye on the shuttle's flight for the pilot: its predicted path,
//! drawn as lines, and the panel's [`Telemetry`]. See [`FlightWatch`].

use nalgebra::Vector3;

use crate::game::flight::{Path, Pose, Telemetry, POWERED_BURN};
use crate::game::{Player, Shuttle};
use crate::renderer::TrajectoryLines;
use crate::scene::Scene;

/// Colors (linear RGBA) of the coasting path, the powered one, and the
/// highest, lowest, impact and escape markers.
const COASTING: [f32; 4] = [0.35, 0.8, 1.0, 0.9];
const POWERED: [f32; 4] = [1.0, 0.55, 0.15, 0.9];
const HIGHEST: [f32; 4] = [0.4, 0.9, 1.0, 1.0];
const LOWEST: [f32; 4] = [0.95, 0.95, 0.95, 1.0];
const IMPACT: [f32; 4] = [1.0, 0.2, 0.2, 1.0];
const ESCAPE: [f32; 4] = [0.6, 0.25, 1.0, 1.0];
/// Marker size (px).
const MARK: f32 = 14.;
/// Most points a drawn path keeps.
const MOST_POINTS: usize = 1500;

/// Predicts where the shuttle goes about ten times a second ([`Self::EVERY`])
/// and reads its instruments every frame.
#[derive(Default)]
pub struct FlightWatch {
  /// Seconds since the last prediction.
  since: f64,
  /// Coasting from the last prediction on, and holding the throttle.
  coasting: Option<Path>,
  powered: Option<Path>,
  /// G-load shown: eased, since the ground's push comes and goes step by
  /// step on bumpy ground.
  g: Option<f64>,
}

impl FlightWatch {
  /// How often (s) the path is predicted again.
  const EVERY: f64 = 0.1;
  /// How fast the shown g-load follows the felt one (1/s).
  const G_RATE: f64 = 4.;

  /// Reads the shuttle `dt` seconds on: the panel's telemetry and the lines to
  /// draw. Nothing while not piloting it. `north` is the planet's north pole's
  /// direction (it's turned). `ground` gives the ground's distance
  /// (m) from the centre along a direction, the sea's included; `relief` is the
  /// highest it rises above sea level.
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

  /// The predicted paths as lines from where the shuttle is drawn (`drawn`),
  /// with markers. A path was predicted up to [`Self::EVERY`] ago, from
  /// where the shuttle was then: its points it has flown past since (22 m in
  /// 0.1 s at 800 km/h) are left out, or the line would start back behind it.
  fn lines(&self, pose: &Pose, drawn: Vector3<f64>) -> TrajectoryLines {
    let mut out = TrajectoryLines::default();
    let mut add = |path: &Path, color: [f32; 4], marks: bool| {
      let step = path.points.len().div_ceil(MOST_POINTS).max(1);
      let mut points: Vec<_> = path.points.iter().step_by(step).map(|(p, _)| *p).collect();
      if let Some(&(last, _)) = path.points.last() {
        points.push(last);
      }
      // Start where the shuttle is now, not where it was predicted from.
      let passed = points.iter().take_while(|p| (*p - drawn).dot(&pose.velocity) <= 0.).count();
      points.drain(..passed.min(points.len().saturating_sub(1)));
      points.insert(0, drawn);
      out.lines.push((points, color));
      if marks {
        // Leaving for good: where the prediction leaves it (its highest
        // too, so that one goes).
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
      }
    };
    if let Some(path) = &self.powered {
      add(path, POWERED, false);
    }
    if let Some(path) = &self.coasting {
      add(path, COASTING, true);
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
}
