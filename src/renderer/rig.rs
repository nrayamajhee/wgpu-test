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
  /// Local transform matrix (`T * R * S`) from this bone's space to its parent's.
  pub fn matrix(&self) -> Matrix4<f32> {
    (Translation3::from(self.translation) * self.rotation).to_homogeneous() * Matrix4::new_nonuniform_scaling(&self.scale)
  }
}

/// A node of the model's tree. Every node counts, not only those with
/// vertices attached, since any of them can carry bones.
pub struct Bone {
  /// Name in the file, e.g. `CC_Base_L_Foot_06`.
  #[allow(dead_code)]
  pub name: String,
  /// Index of the parent bone, or `None` for a root node.
  pub parent: Option<usize>,
  /// Local pose relative to the parent without any animation.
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
  /// Index of the bone in [`Rig::bones`].
  pub bone: usize,
  /// Key times (s), ascending.
  pub times: Vec<f32>,
  /// Key values, one per entry in `times`.
  pub keys: Keys,
  /// Whether it eases in and out of every key, rather than passing smoothly
  /// through them.
  pub eased: bool,
}

impl Track {
  /// Most a bone may change its turning speed from one key to the next (radians
  /// per key): more looks like a twitch.
  const ROUGH: f32 = 0.14;
  /// Most times [`Self::smooth`] goes over a track.
  const PASSES: usize = 8;

  /// Returns the four key indices and Catmull-Rom weights around `time`,
  /// clamping to the first or last key outside `times` and wrapping looping
  /// tracks across the seam.
  fn around(&self, time: f32) -> [(usize, f32); 4] {
    let last = self.times.len() - 1;
    let next = self.times.partition_point(|t| *t <= time);
    if next == 0 || next > last {
      return [(if next == 0 { 0 } else { last }, 1.), (0, 0.), (0, 0.), (0, 0.)];
    }
    let (a, b) = (self.times[next - 1], self.times[next]);
    let t = (time - a) / (b - a).max(1e-6);
    let (t2, t3) = (t * t, t * t * t);
    if self.eased {
      let share = 3. * t2 - 2. * t3;
      return [(next - 1, 1. - share), (next, share), (0, 0.), (0, 0.)];
    }
    // A loop goes on past its ends.
    let before = if next > 1 { next - 2 } else if self.is_loop() { last - 1 } else { 0 };
    let after = if next < last { next + 1 } else if self.is_loop() { 1 } else { last };
    [
      (before, -0.5 * t + t2 - 0.5 * t3),
      (next - 1, 1. - 2.5 * t2 + 1.5 * t3),
      (next, 0.5 * t + 2. * t2 - 1.5 * t3),
      (after, -0.5 * t2 + 0.5 * t3),
    ]
  }

  /// Whether this track has at least 3 keys and ends within tolerance of its
  /// starting value.
  fn is_loop(&self) -> bool {
    let last = self.times.len() - 1;
    last > 1
      && match &self.keys {
        Keys::Translation(v) | Keys::Scale(v) => (v[0] - v[last]).norm() < 1e-3,
        Keys::Rotation(v) => v[0].angle_to(&v[last]) < 1e-2,
      }
  }

  /// Smooths a looping rotation track with neighbor averaging (up to
  /// [`Self::PASSES`] passes) until per-key angular-velocity jumps fall below
  /// [`Self::ROUGH`]; no-op for non-looping or non-rotation tracks.
  fn smooth(&mut self) {
    if !self.is_loop() {
      return;
    }
    let Keys::Rotation(keys) = &mut self.keys else { return };
    let n = keys.len() - 1;
    for _ in 0..Self::PASSES {
      let turn = |i: usize| (keys[(i + 1) % n] * keys[i % n].inverse()).scaled_axis();
      let roughest = (0..n).map(|i| (turn(i + 1) - turn(i)).norm()).fold(0., f32::max);
      if roughest < Self::ROUGH {
        break;
      }
      let old = keys.clone();
      for i in 0..n {
        let sides = blend_rotations(&old[(i + n - 1) % n], &old[(i + 1) % n], 0.5);
        keys[i] = blend_rotations(&old[i], &sides, 0.5);
      }
      keys[n] = keys[0];
    }
  }
}

/// A named animation, e.g. `"Walk"`.
pub struct Clip {
  pub name: String,
  /// Length (s).
  pub duration: f32,
  pub tracks: Vec<Track>,
}

impl Clip {
  /// Takes out the twitches that recording or retargeting left in a looping
  /// clip, for the bones that `which` picks by index.
  pub fn smooth(&mut self, which: impl Fn(usize) -> bool) {
    self.tracks.iter_mut().filter(|t| which(t.bone)).for_each(Track::smooth);
  }
}

/// A clip playing as part of a blend.
#[derive(Clone, Copy, Debug)]
pub struct Layer {
  /// Index of the clip; see [`Rig::clip`].
  pub clip: usize,
  /// Playing position (s).
  pub time: f32,
  /// Relative weight in the blend. Layers with `weight <= 0` are ignored.
  pub weight: f32,
}

/// Attaches a mesh's vertices to a [`Rig`]'s bones.
pub struct Binding {
  /// Bone index of each joint the vertices refer to.
  pub joints: Vec<usize>,
  /// For each joint, mesh space → the bone's space in the pose the mesh was
  /// attached in.
  pub inverse_bind: Vec<Matrix4<f32>>,
  /// Up to four joints moving each vertex, as indices into `joints`.
  pub vertex_joints: Vec<[u16; 4]>,
  /// Blend weight for each joint in `vertex_joints` (normally summing to 1).
  pub vertex_weights: Vec<[f32; 4]>,
}

/// One drawable part of a [`Model`].
pub struct Part {
  pub geometry: Geometry,
  pub material: Material,
  /// Name of the node it's on; empty if it has none.
  pub name: String,
  /// Name of its material; empty if it has none.
  pub material_name: String,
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
  /// Builds a rig from `bones` and `clips`, precomputing a parent-before-child
  /// traversal order. `bones` must form an acyclic forest.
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

  /// Which of `binding`'s joints are the bone whose name has `bone` in it, or hang from it.
  fn hanging(&self, binding: &Binding, bone: &str) -> Vec<bool> {
    let hangs = |mut i: usize| loop {
      if self.bones[i].name.contains(bone) {
        break true;
      }
      let Some(parent) = self.bones[i].parent else { break false };
      i = parent;
    };
    binding.joints.iter().map(|joint| hangs(*joint)).collect()
  }

  /// What closes the hole where `part` is cut off at `bone`: the piece of it that joins
  /// what doesn't hang from there, all that does drawn in to the bone's own place. `None`
  /// if none of it does join.
  pub fn stump(&self, part: &Part, bone: &str) -> Option<Part> {
    let binding = part.binding.as_ref()?;
    let hangs = self.hanging(binding, bone);
    let end = self.bones.iter().position(|b| b.name.contains(bone))?;
    let held = |vertex: u32| {
      let of = binding.vertex_joints[vertex as usize].iter().zip(&binding.vertex_weights[vertex as usize]);
      of.map(|(joint, weight)| if hangs[*joint as usize] { 0. } else { *weight }).sum::<f32>() > 0.5
    };
    let indices: Vec<u32> = part.geometry.indices.chunks_exact(3).filter(|corners| corners.iter().any(|v| held(*v))).flatten().copied().collect();
    if indices.is_empty() {
      return None;
    }
    // Every point goes to the bone's origin.
    let drawn_in = Matrix4::from_diagonal(&nalgebra::Vector4::new(0., 0., 0., 1.));
    let of = |i: usize| if hangs[i] { (end, drawn_in) } else { (binding.joints[i], binding.inverse_bind[i]) };
    let (joints, inverse_bind) = (0..hangs.len()).map(of).unzip();
    let (from, geometry) = (&part.material, &part.geometry);
    let material = Material {
      texture_coordinates: from.texture_coordinates.clone(),
      base_color_texture: from.base_color_texture.clone(),
      double_sided: true,
      casts_shadows: false,
      ..Material::new(from.color).with_roughness(0.6)
    };
    Some(Part {
      geometry: Geometry { vertices: geometry.vertices.clone(), normals: geometry.normals.clone(), tangents: geometry.tangents.clone(), indices },
      material,
      name: part.name.clone(),
      material_name: part.material_name.clone(),
      transform: part.transform,
      binding: Some(Binding { joints, inverse_bind, vertex_joints: binding.vertex_joints.clone(), vertex_weights: binding.vertex_weights.clone() }),
    })
  }

  /// Whether `part` goes mostly with the bone whose name has `bone` in it, or with
  /// those that hang from it.
  pub fn hangs_from(&self, part: &Part, bone: &str) -> bool {
    let Some(binding) = &part.binding else { return false };
    let hangs = self.hanging(binding, bone);
    let weights = binding.vertex_joints.iter().flatten().zip(binding.vertex_weights.iter().flatten());
    let (all, hung) = weights.fold((0., 0.), |(all, hung), (joint, weight)| {
      (all + weight, hung + if hangs[*joint as usize] { *weight } else { 0. })
    });
    hung > all / 2.
  }

  /// Index of the clip called `name`.
  pub fn clip(&self, name: &str) -> Option<usize> {
    self.clips.iter().position(|c| c.name == name)
  }

  /// Computes each bone's model-space transform while `layers` play together.
  ///
  /// Active layers (`weight > 0`) are averaged by relative weight. A clip that
  /// leaves a channel alone has it at rest, and counts as that: else a bone only
  /// one clip moves would jump into its pose as soon as it starts to fade in.
  pub fn pose(&self, layers: &[Layer]) -> Vec<Matrix4<f32>> {
    let mut local: Vec<BonePose> = self.bones.iter().map(|b| b.rest).collect();
    // Weight blended into each bone's translation, rotation and scale so far.
    let mut blended = vec![[0f32; 3]; self.bones.len()];
    for layer in layers.iter().filter(|l| l.weight > 0.) {
      for track in &self.clips[layer.clip].tracks {
        let keys = track.around(layer.time);
        let mix = |v: &[Vector3<f32>]| keys.iter().map(|&(i, share)| v[i] * share).sum::<Vector3<f32>>();
        let (pose, total) = (&mut local[track.bone], &mut blended[track.bone]);
        // The running average of the layers so far, this one included.
        let mut share = |channel: usize| {
          total[channel] += layer.weight;
          layer.weight / total[channel]
        };
        match &track.keys {
          Keys::Translation(v) => pose.translation = pose.translation.lerp(&mix(v), share(0)),
          Keys::Rotation(v) => {
            // On the same side as the second key, which is always near.
            let near = v[keys[1].0].coords;
            let sum = keys.iter().filter(|(_, share)| *share != 0.).fold(nalgebra::Vector4::zeros(), |sum, &(i, share)| {
              sum + v[i].coords * if v[i].coords.dot(&near) < 0. { -share } else { share }
            });
            let turned = Unit::try_new(Quaternion::from(sum), 1e-6).unwrap_or(v[keys[1].0]);
            pose.rotation = blend_rotations(&pose.rotation, &turned, share(1));
          }
          Keys::Scale(v) => pose.scale = pose.scale.lerp(&mix(v), share(2)),
        }
      }
    }
    let all: f32 = layers.iter().map(|l| l.weight.max(0.)).sum();
    for ((pose, total), bone) in local.iter_mut().zip(&blended).zip(&self.bones) {
      // How much of the channel is at rest.
      let still = |channel: usize| if total[channel] > 0. { (1. - total[channel] / all).max(0.) } else { 0. };
      pose.translation = pose.translation.lerp(&bone.rest.translation, still(0));
      pose.rotation = blend_rotations(&pose.rotation, &bone.rest.rotation, still(1));
      pose.scale = pose.scale.lerp(&bone.rest.scale, still(2));
    }
    let mut world = vec![Matrix4::identity(); self.bones.len()];
    for &i in &self.order {
      let matrix = local[i].matrix();
      world[i] = self.bones[i].parent.map_or(matrix, |p| world[p] * matrix);
    }
    world
  }
}

/// Normalized linear interpolation (nlerp) `t` of the way from `a` to `b` along
/// the shorter arc, falling back to `*a` if degenerate.
pub fn blend_rotations<T: nalgebra::RealField + Copy>(a: &UnitQuaternion<T>, b: &UnitQuaternion<T>, t: T) -> UnitQuaternion<T> {
  let b = if a.coords.dot(&b.coords) < T::zero() { -b.coords } else { b.coords };
  Unit::try_new(Quaternion::from(a.coords.lerp(&b, t)), nalgebra::convert(1e-6)).unwrap_or(*a)
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::renderer::TextureSource;
  use nalgebra::{Point3, Vector4};

  fn character() -> Model {
    Model::from_gltf(&std::fs::read("gltf/Character.glb").unwrap()).unwrap()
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
  fn the_character_has_a_skeleton_and_its_clips() {
    let model = character();
    assert_eq!(model.parts.len(), 28);
    for part in &model.parts {
      let binding = part.binding.as_ref().expect("skinned");
      let count = part.geometry.vertices.len();
      assert_eq!((binding.vertex_joints.len(), binding.vertex_weights.len()), (count, count));
      assert_eq!(binding.joints.len(), binding.inverse_bind.len());
      assert!(binding.vertex_joints.iter().flatten().all(|j| (*j as usize) < binding.joints.len()));
      assert!(binding.vertex_weights.iter().all(|w| (w.iter().sum::<f32>() - 1.).abs() < 1e-2));
    }
    for (name, _) in crate::game::Motion::ALL {
      let clip = &model.rig.clips[model.rig.clip(name).unwrap()];
      assert!(clip.duration > 0.5 && !clip.tracks.is_empty(), "{name}");
    }
  }

  #[test]
  fn every_blend_of_gaits_is_a_standing_figure() {
    let model = character();
    let clip = |name| model.rig.clip(name).unwrap();
    let layer = |name, time, weight| Layer { clip: clip(name), time, weight };
    let blends = [
      vec![layer("Idle", 0.5, 1.)],
      vec![layer("Walk", 0.3, 1.)],
      vec![layer("Run Female", 0.6, 1.)],
      vec![layer("Idle", 1.2, 0.5), layer("Walk", 0.7, 0.5)],
      vec![layer("Walk", 0.2, 0.4), layer("Run Female", 0.14, 0.6)],
    ];
    for layers in blends {
      let pose = model.rig.pose(&layers);
      let points: Vec<_> = model.parts.iter().flat_map(|p| skinned(p, &pose)).collect();
      let (lo, hi) = points.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| (lo.min(p.y), hi.max(p.y)));
      assert!(lo > -0.1 && lo < 0.2 && hi > 1.5 && hi < 1.75, "{layers:?}: {lo} to {hi}");
      // Arms down, unlike the pose it's modelled in.
      let width = points.iter().fold(0f32, |w, p| w.max(p.x.abs()));
      assert!(width < 0.6, "{layers:?}: {width}");
    }
  }

  #[test]
  fn a_blend_lies_between_its_clips_and_ignores_weightless_ones() {
    let rig = character().rig;
    let foot = rig.bones.iter().position(|b| b.name.starts_with("CC_Base_L_Foot")).unwrap();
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
  fn bones_keep_their_length_and_the_feet_stay_on_the_ground() {
    let model = character();
    let rig = &model.rig;
    let hips = rig.bones.iter().position(|b| b.name.starts_with("CC_Base_Hip")).unwrap();
    let place = |pose: &[Matrix4<f32>], bone: usize| pose[bone].column(3).xyz();
    let lengths = |pose: &[Matrix4<f32>]| -> Vec<f32> {
      (0..pose.len()).map(|i| rig.bones[i].parent.map_or(0., |p| (place(pose, i) - place(pose, p)).norm())).collect()
    };
    let rest = lengths(&rig.pose(&[]));
    for name in ["Idle", "Walk", "Run Female"] {
      let clip = rig.clip(name).unwrap();
      let mut lowest = vec![];
      for step in 0..40 {
        let pose = rig.pose(&[Layer { clip, time: step as f32 / 40. * rig.clips[clip].duration, weight: 1. }]);
        for (i, (now, rest)) in lengths(&pose).iter().zip(&rest).enumerate() {
          // Only the hips move.
          assert!(i == hips || (now - rest).abs() < 1e-4, "{name}: {} {rest} to {now}", rig.bones[i].name);
        }
        lowest.push(model.parts.iter().flat_map(|p| skinned(p, &pose)).fold(f32::MAX, |low, p| low.min(p.y)));
      }
      // A foot is down all the time, except mid-stride when running.
      let flies = name == "Run Female";
      lowest.sort_by(f32::total_cmp);
      let (least, most, down) = (lowest[0], lowest[39], lowest[if flies { 5 } else { 24 }]);
      assert!(least > -0.01 && down < 0.02, "{name}: {least}, {down}");
      assert!(most < if flies { 0.35 } else { 0.02 }, "{name}: {most}");
    }
  }

  #[test]
  fn every_model_loads_with_its_textures_and_is_rigid_without_a_skeleton() {
    for name in ["Airfield", "Character", "Civic", "Hangar", "Moon", "Space Shuttle Discovery"] {
      let model = Model::from_gltf(&std::fs::read(format!("gltf/{name}.glb")).unwrap()).unwrap();
      let textures = model.parts.iter().flat_map(|part| {
        let m = &part.material;
        [&m.base_color_texture, &m.metallic_roughness_texture, &m.normal_texture, &m.occlusion_texture, &m.emissive_texture]
      });
      let images: Vec<_> = textures.flatten().filter_map(|texture| if let TextureSource::Bytes(bytes) = texture { Some(bytes) } else { None }).collect();
      assert!(!images.is_empty(), "{name}");
      // JPEG, or WebP: PNGs are several times as big.
      assert!(images.iter().all(|image| image.starts_with(&[0xff, 0xd8]) || image.get(8..12) == Some(b"WEBP")), "{name}");
      assert_eq!(model.parts.iter().all(|part| part.binding.is_none()), name != "Character", "{name}");
    }
  }
}
