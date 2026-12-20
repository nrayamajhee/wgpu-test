//! Skeletons and animation clips. See [`Rig`].
//!
//! Clips are blended the way three.js's `AnimationMixer` does it (the
//! *skinning blending* example): every clip keeps playing, and each has a
//! weight that fades up or down, so moving from one to another never jumps.

use nalgebra::{Matrix4, Quaternion, Similarity3, Translation3, Unit, UnitQuaternion, Vector3};

use crate::renderer::{Geometry, Material};

/// Position, rotation and scale of a bone relative to its parent.
#[derive(Clone, Copy, Debug)]
pub struct BonePose {
  pub translation: Vector3<f32>,
  pub rotation: UnitQuaternion<f32>,
  pub scale: Vector3<f32>,
}

impl BonePose {
  pub fn matrix(&self) -> Matrix4<f32> {
    (Translation3::from(self.translation) * self.rotation).to_homogeneous() * Matrix4::new_nonuniform_scaling(&self.scale)
  }
}

/// A node of the model's tree. Every node counts, not only those with
/// vertices attached, since any of them can carry bones.
pub struct Bone {
  /// Name in the file, e.g. `mixamorig:LeftFoot`.
  #[allow(dead_code)]
  pub name: String,
  /// Index of the parent bone.
  pub parent: Option<usize>,
  /// Pose without any animation.
  pub rest: BonePose,
}

/// What a [`Track`] animates, with one value per key.
pub enum Keys {
  Translation(Vec<Vector3<f32>>),
  Rotation(Vec<UnitQuaternion<f32>>),
  Scale(Vec<Vector3<f32>>),
}

/// One property of one bone over time.
pub struct Track {
  /// Index of the bone.
  pub bone: usize,
  /// Key times (s), ascending.
  pub times: Vec<f32>,
  pub keys: Keys,
}

impl Track {
  /// The keys around `time` and how far it is from the first to the second.
  fn span(&self, time: f32) -> (usize, usize, f32) {
    let next = self.times.partition_point(|t| *t <= time);
    if next == 0 {
      return (0, 0, 0.);
    }
    if next == self.times.len() {
      return (next - 1, next - 1, 0.);
    }
    let (a, b) = (self.times[next - 1], self.times[next]);
    (next - 1, next, (time - a) / (b - a).max(1e-6))
  }
}

/// A named animation, e.g. `"Walk"`.
pub struct Clip {
  pub name: String,
  /// Length (s).
  pub duration: f32,
  pub tracks: Vec<Track>,
}

/// A clip playing as part of a blend.
#[derive(Clone, Copy, Debug)]
pub struct Layer {
  /// Index of the clip; see [`Rig::clip`].
  pub clip: usize,
  /// Playing position (s).
  pub time: f32,
  /// Share of the blend. A blend's weights should add up to 1.
  pub weight: f32,
}

/// Attaches a mesh's vertices to a [`Rig`]'s bones.
pub struct Binding {
  /// Bone index of each joint the vertices refer to.
  pub joints: Vec<usize>,
  /// For each joint, mesh space → the bone's space in the pose the mesh was
  /// attached in.
  pub inverse_bind: Vec<Matrix4<f32>>,
  /// The joints moving each vertex, as indices into `joints`.
  pub vertex_joints: Vec<[u16; 4]>,
  /// How much each of them moves it.
  pub vertex_weights: Vec<[f32; 4]>,
}

/// One drawable part of a [`Model`].
pub struct Part {
  pub geometry: Geometry,
  pub material: Material,
  /// Places `geometry` in the model, in its rest pose.
  pub transform: Similarity3<f32>,
  /// How bones move it; `None` if the part is rigid.
  pub binding: Option<Binding>,
}

/// A model with its skeleton and animations; see [`Model::from_gltf`].
pub struct Model {
  pub parts: Vec<Part>,
  pub rig: Rig,
}

/// A skeleton and the clips that animate it.
pub struct Rig {
  pub bones: Vec<Bone>,
  pub clips: Vec<Clip>,
  /// Bone indices, parents before children.
  order: Vec<usize>,
}

impl Rig {
  pub fn new(bones: Vec<Bone>, clips: Vec<Clip>) -> Self {
    let depth = |mut i: usize| {
      let mut depth = 0;
      while let Some(parent) = bones[i].parent {
        (i, depth) = (parent, depth + 1);
      }
      depth
    };
    let mut order: Vec<usize> = (0..bones.len()).collect();
    order.sort_by_key(|i| depth(*i));
    Self { bones, clips, order }
  }

  /// Index of the clip called `name`.
  pub fn clip(&self, name: &str) -> Option<usize> {
    self.clips.iter().position(|c| c.name == name)
  }

  /// Each bone's transform in model space while `layers` play together.
  pub fn pose(&self, layers: &[Layer]) -> Vec<Matrix4<f32>> {
    let mut local: Vec<BonePose> = self.bones.iter().map(|b| b.rest).collect();
    // Weight blended into each bone's translation, rotation and scale so far.
    let mut blended = vec![[0f32; 3]; self.bones.len()];
    for layer in layers.iter().filter(|l| l.weight > 0.) {
      for track in &self.clips[layer.clip].tracks {
        let (a, b, t) = track.span(layer.time);
        let (pose, total) = (&mut local[track.bone], &mut blended[track.bone]);
        // The running average of the layers so far, this one included.
        let mut share = |channel: usize| {
          total[channel] += layer.weight;
          layer.weight / total[channel]
        };
        match &track.keys {
          Keys::Translation(v) => pose.translation = pose.translation.lerp(&v[a].lerp(&v[b], t), share(0)),
          Keys::Rotation(v) => {
            pose.rotation = blend_rotations(&pose.rotation, &blend_rotations(&v[a], &v[b], t), share(1));
          }
          Keys::Scale(v) => pose.scale = pose.scale.lerp(&v[a].lerp(&v[b], t), share(2)),
        }
      }
    }
    let mut world = vec![Matrix4::identity(); self.bones.len()];
    for &i in &self.order {
      let matrix = local[i].matrix();
      world[i] = self.bones[i].parent.map_or(matrix, |p| world[p] * matrix);
    }
    world
  }
}

/// `t` of the way from `a` to `b`, the short way round.
pub fn blend_rotations(a: &UnitQuaternion<f32>, b: &UnitQuaternion<f32>, t: f32) -> UnitQuaternion<f32> {
  let b = if a.coords.dot(&b.coords) < 0. { -b.coords } else { b.coords };
  Unit::try_new(Quaternion::from(a.coords.lerp(&b, t)), 1e-6).unwrap_or(*a)
}

#[cfg(test)]
mod tests {
  use super::*;
  use nalgebra::{Point3, Vector4};

  fn soldier() -> Model {
    Model::from_gltf(&std::fs::read("gltf/Soldier.glb").unwrap()).unwrap()
  }

  /// `part`'s vertices moved by its bones: what `skin.wgsl` computes.
  fn skinned(part: &Part, bones: &[Matrix4<f32>]) -> Vec<Point3<f32>> {
    let binding = part.binding.as_ref().unwrap();
    let joints: Vec<_> = binding.joints.iter().zip(&binding.inverse_bind).map(|(j, m)| bones[*j] * m).collect();
    part
      .geometry
      .vertices
      .iter()
      .zip(binding.vertex_joints.iter().zip(&binding.vertex_weights))
      .map(|(v, (j, w))| {
        let v = Vector4::new(v[0], v[1], v[2], 1.);
        let p: Vector4<f32> = (0..4).map(|k| joints[j[k] as usize] * v * w[k]).sum();
        Point3::from(p.xyz())
      })
      .collect()
  }

  #[test]
  fn the_soldier_has_a_skeleton_and_the_three_gaits() {
    let model = soldier();
    assert_eq!(model.parts.len(), 2);
    for part in &model.parts {
      let binding = part.binding.as_ref().expect("skinned");
      let count = part.geometry.vertices.len();
      assert_eq!((binding.vertex_joints.len(), binding.vertex_weights.len()), (count, count));
      assert_eq!(binding.joints.len(), binding.inverse_bind.len());
      assert!(binding.vertex_joints.iter().flatten().all(|j| (*j as usize) < binding.joints.len()));
      assert!(binding.vertex_weights.iter().all(|w| (w.iter().sum::<f32>() - 1.).abs() < 1e-2));
    }
    for name in ["Idle", "Walk", "Run"] {
      let clip = &model.rig.clips[model.rig.clip(name).unwrap()];
      assert!(clip.duration > 0.5 && !clip.tracks.is_empty(), "{name}");
    }
  }

  #[test]
  fn every_blend_of_gaits_is_a_standing_figure() {
    let model = soldier();
    let clip = |name| model.rig.clip(name).unwrap();
    let layer = |name, time, weight| Layer { clip: clip(name), time, weight };
    let blends = [
      vec![layer("Idle", 0.5, 1.)],
      vec![layer("Walk", 0.3, 1.)],
      vec![layer("Run", 0.6, 1.)],
      vec![layer("Idle", 1.2, 0.5), layer("Walk", 0.7, 0.5)],
      vec![layer("Walk", 0.2, 0.4), layer("Run", 0.14, 0.6)],
    ];
    for layers in blends {
      let points = skinned(&model.parts[0], &model.rig.pose(&layers));
      let (lo, hi) = points.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| (lo.min(p.y), hi.max(p.y)));
      assert!(lo > -0.1 && lo < 0.2 && hi > 1.5 && hi < 1.95, "{layers:?}: {lo} to {hi}");
      // Arms down, unlike the T-pose it's modelled in (1.85 m across).
      let width = points.iter().fold(0f32, |w, p| w.max(p.x.abs()));
      assert!(width < 0.6, "{layers:?}: {width}");
    }
  }

  #[test]
  fn a_blend_lies_between_its_clips_and_ignores_weightless_ones() {
    let rig = soldier().rig;
    let foot = rig.bones.iter().position(|b| b.name.ends_with("LeftFoot")).unwrap();
    let at = |layers: &[Layer]| rig.pose(layers)[foot].column(3).xyz();
    let idle = Layer { clip: rig.clip("Idle").unwrap(), time: 0.4, weight: 1. };
    let walk = Layer { clip: rig.clip("Walk").unwrap(), time: 0.2, weight: 1. };
    let share = |l: Layer, weight| Layer { weight, ..l };
    assert!((at(&[idle, share(walk, 0.)]) - at(&[idle])).norm() < 1e-6);
    let (a, b) = (at(&[idle]), at(&[walk]));
    let middle = at(&[share(idle, 0.5), share(walk, 0.5)]);
    assert!((a - b).norm() > 0.05);
    assert!((middle - (a + b) / 2.).norm() < 0.35 * (a - b).norm(), "{a} {b} {middle}");
  }

  #[test]
  fn a_model_without_a_skeleton_is_rigid() {
    let bytes = std::fs::read("gltf/Character.glb").unwrap();
    let model = Model::from_gltf(&bytes).unwrap();
    assert!(model.rig.clips.is_empty() && model.parts.iter().all(|p| p.binding.is_none()));
  }
}
