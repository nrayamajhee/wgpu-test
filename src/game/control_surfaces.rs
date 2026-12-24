//! The shuttle's moving flaps and rudder. See [`ControlSurfaces`].

use nalgebra::{Similarity3, UnitQuaternion, Vector3};

use crate::renderer::Part;
use crate::scene::Scene;

/// The flap on each wing and the tail's rudder, swinging about their hinges as
/// the shuttle is steered: only for looks, as [`crate::game::flight::Flight`]
/// does the turning.
#[derive(Default)]
pub struct ControlSurfaces {
  /// Each one's part: the node drawing it, which surface it is, and its place
  /// at rest, its own x along the hinge.
  parts: Vec<(String, usize, Similarity3<f32>)>,
  /// How far (rad) each of [`Self::NAMES`] is turned.
  angles: [f64; 3],
}

impl ControlSurfaces {
  /// Their nodes in the model.
  const NAMES: [&'static str; 3] = ["flap_left", "flap_right", "rudder"];

  /// Those among the model's `parts`; `node` names the scene's node for each.
  pub fn new(parts: &[Part], node: impl Fn(usize) -> String) -> Self {
    let surface = |part: &Part| Self::NAMES.iter().position(|name| *name == part.name);
    let parts = parts.iter().enumerate().filter_map(|(i, p)| Some((node(i), surface(p)?, p.transform))).collect();
    Self { parts, angles: [0.; 3] }
  }

  /// How far (rad) each should be turned to turn the shuttle by `turn`
  /// (`-1..=1` about its right, up and tail). A flap turned up, below zero,
  /// pushes its wing down: both pitch the nose up, one of them rolls it.
  fn wanted(turn: Vector3<f64>) -> [f64; 3] {
    /// The most (rad) for pitch, yaw and roll each.
    const MOST: [f64; 3] = [0.26, 0.4, 0.3];
    /// The most (rad) a flap turns for pitch and roll together.
    const FLAP: f64 = 0.44;
    let [pitch, yaw, roll] = [0, 1, 2].map(|i| turn[i].clamp(-1., 1.) * MOST[i]);
    [(-pitch - roll).clamp(-FLAP, FLAP), (-pitch + roll).clamp(-FLAP, FLAP), -yaw]
  }

  /// Turns them on for `dt` (s) toward turning the shuttle by `turn`.
  pub fn step(&mut self, turn: Vector3<f64>, dt: f64) {
    /// How quickly (1/s) they get there: 0.1 s for most of the way.
    const QUICKNESS: f64 = 10.;
    for (angle, wanted) in self.angles.iter_mut().zip(Self::wanted(turn)) {
      *angle += (wanted - *angle) * (1. - (-QUICKNESS * dt).exp());
    }
  }

  /// Draws them as they are now.
  pub fn animate(&self, scene: &mut Scene) {
    for (node, surface, rest) in &self.parts {
      let turn = UnitQuaternion::from_axis_angle(&Vector3::x_axis(), self.angles[*surface] as f32);
      scene.set_local_transform(node, rest * turn);
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::game::Shuttle;
  use crate::scene::Group;

  #[test]
  fn the_flaps_and_the_rudder_swing_the_way_it_turns() {
    let parts = Shuttle::test_parts();
    // How far the back edge of each surface moves right and up from rest (m,
    // near enough: the model is about its real size).
    let moved = |turn: Vector3<f64>| {
      let mut scene = Scene::new();
      let mut surfaces = ControlSurfaces::new(&parts, |i| format!("part_{i}"));
      for (i, _) in parts.iter().enumerate() {
        scene.add_group(Group::new(format!("part_{i}"))).unwrap();
      }
      for _ in 0..120 {
        surfaces.step(turn, 1. / 120.);
      }
      surfaces.animate(&mut scene);
      ControlSurfaces::NAMES.map(|name| {
        let (i, part) = parts.iter().enumerate().find(|(_, p)| p.name == name).expect(name);
        let back = nalgebra::Point3::new(0., 0., 1.);
        let now = scene.local_transform(&format!("part_{i}")).unwrap();
        (now.cast::<f32>() * back - part.transform * back).xy()
      })
    };
    let [left, right, rudder] = moved(Vector3::zeros());
    assert!([left, right, rudder].iter().all(|d| d.norm() < 1e-4), "at rest");
    let [left, right, rudder] = moved(Vector3::x());
    assert!(left.y > 0.2 && right.y > 0.2 && rudder.norm() < 1e-4, "nose up: both up");
    let [left, right, rudder] = moved(Vector3::z());
    assert!(left.y > 0.2 && right.y < -0.2 && rudder.norm() < 1e-4, "bank left: the left one up, the right one down");
    let [left, right, rudder] = moved(Vector3::y());
    assert!(rudder.x < -0.2 && left.norm() < 1e-4 && right.norm() < 1e-4, "nose left: the rudder left");
  }
}
