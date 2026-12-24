//! The shuttle's landing gear, swinging in and out of its bays. See
//! [`LandingGear`].

use nalgebra::{Similarity3, Translation3, UnitQuaternion, Vector3};

use crate::renderer::{Layer, Part, Rig};
use crate::scene::Scene;

/// Legs, wheels and doors, moved by the model's own [`Self::CLIP`]: gear up at
/// its start, down at its end, each part with just those two keys. The doors
/// go first, to be out of the wheels' way.
pub struct LandingGear {
  rig: Rig,
  clip: usize,
  /// Places the model in the shuttle's node.
  fit: Similarity3<f64>,
  /// Nodes drawing its moving parts, and the bone each is on.
  parts: Vec<(String, usize)>,
  /// The axles: their bones, and their wheels' radius (m).
  axles: Vec<(usize, f64)>,
  /// How far (s) into the clip it is.
  time: f64,
  /// How fast the wheels roll (m/s), and how far they've turned, over their
  /// radius (m).
  rolling: f64,
  rolled: f64,
}

impl LandingGear {
  const CLIP: &'static str = "Gear";
  /// What the names of the nodes on it start with in the model.
  const PREFIX: &'static str = "gear_";
  const DOORS: &'static str = "gear_door_";
  const WHEELS: &'static str = "gear_wheels_";

  /// The gear of a model with `rig` and `parts`, placed by `fit`; `node` names
  /// the scene's node for each part. It starts down. `None` if the model has
  /// none.
  pub fn new(rig: Rig, parts: &[Part], fit: Similarity3<f64>, node: impl Fn(usize) -> String) -> Option<Self> {
    let clip = rig.clip(Self::CLIP)?;
    let bone = |part: &Part| rig.bones.iter().position(|b| b.name == part.name);
    let moving = parts.iter().enumerate().filter(|(_, p)| p.name.starts_with(Self::PREFIX));
    let on_bones: Vec<_> = moving.filter_map(|(i, p)| Some((node(i), bone(p)?))).collect();
    let mut axles: Vec<(usize, f64)> = Vec::new();
    for part in parts.iter().filter(|p| p.name.starts_with(Self::WHEELS)) {
      let radius = part.geometry.vertices.iter().map(|v| v[1]).fold(0., f32::max) as f64 * fit.scaling();
      let Some(bone) = bone(part) else { continue };
      // The tires reach past the hubs, each a part of its own.
      match axles.iter_mut().find(|(b, _)| *b == bone) {
        Some((_, r)) => *r = r.max(radius),
        None => axles.push((bone, radius)),
      }
    }
    let time = rig.clips[clip].duration as f64;
    Some(Self { rig, clip, fit, parts: on_bones, axles, time, rolling: 0., rolled: 0. })
  }

  /// Whether `part` belongs to the shuttle's skin with the gear up: the hull,
  /// and the closed doors.
  pub fn is_skin(part: &Part) -> bool {
    !part.name.starts_with(Self::PREFIX) || part.name.starts_with(Self::DOORS)
  }

  /// Moves the doors among `parts` shut.
  pub fn shut(rig: &Rig, parts: &mut [Part]) {
    let Some(clip) = rig.clip(Self::CLIP) else { return };
    let pose = rig.pose(&[Layer { clip, time: 0., weight: 1. }]);
    for part in parts.iter_mut().filter(|p| p.name.starts_with(Self::DOORS)) {
      if let Some(bone) = rig.bones.iter().position(|b| b.name == part.name) {
        part.transform = Similarity3::from_isometry(isometry(&pose[bone]), 1.);
      }
    }
  }

  /// How far out it is (`0..=1`).
  pub fn out(&self) -> f64 {
    self.time / self.duration()
  }

  fn duration(&self) -> f64 {
    self.rig.clips[self.clip].duration as f64
  }

  /// Swings it on for `dt` (s), out if `down`, else in, with the shuttle
  /// rolling at `rolling` m/s, or off the ground.
  pub fn step(&mut self, down: bool, rolling: Option<f64>, dt: f64) {
    /// How fast (1/s) the wheels run down in the air.
    const RUN_DOWN: f64 = 0.5;
    self.time = (self.time + if down { dt } else { -dt }).clamp(0., self.duration());
    self.rolling = rolling.unwrap_or(self.rolling * (1. - RUN_DOWN * dt));
  }

  /// All the way out if `down`, else in, at once.
  pub fn settle(&mut self, scene: &mut Scene, down: bool) {
    self.time = if down { self.duration() } else { 0. };
    self.rolling = 0.;
    self.animate(scene, 0.);
  }

  /// The lowest points of the wheels, in the shuttle's node: what it stands on.
  pub fn soles(&self) -> Vec<Vector3<f64>> {
    let pose = self.pose();
    let sole = |&(bone, radius): &(usize, f64)| {
      let axle = isometry(&pose[bone]).translation.vector.cast::<f64>();
      (self.fit * nalgebra::Point3::from(axle)).coords - Vector3::y() * radius
    };
    self.axles.iter().map(sole).collect()
  }

  fn pose(&self) -> Vec<nalgebra::Matrix4<f32>> {
    self.rig.pose(&[Layer { clip: self.clip, time: self.time as f32, weight: 1. }])
  }

  /// Draws it as it is now, `dt` (s) after the last frame.
  pub fn animate(&mut self, scene: &mut Scene, dt: f64) {
    self.rolled += self.rolling * dt;
    let pose = self.pose();
    for (node, bone) in &self.parts {
      let mut place = isometry(&pose[*bone]);
      if let Some((_, radius)) = self.axles.iter().find(|(b, _)| b == bone) {
        let turn = -(self.rolled / radius) % std::f64::consts::TAU;
        place.rotation *= UnitQuaternion::from_axis_angle(&Vector3::x_axis(), turn as f32);
      }
      scene.set_local_transform(node, Similarity3::from_isometry(place, 1.));
    }
  }
}

/// `matrix` without its scale: the gear's bones have none.
fn isometry(matrix: &nalgebra::Matrix4<f32>) -> nalgebra::Isometry3<f32> {
  let turn = UnitQuaternion::from_matrix(&matrix.fixed_view::<3, 3>(0, 0).into_owned());
  nalgebra::Isometry3::from_parts(Translation3::new(matrix[(0, 3)], matrix[(1, 3)], matrix[(2, 3)]), turn)
}
