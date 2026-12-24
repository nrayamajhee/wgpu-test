//! Binary glTF (`.glb`) import. See [`Geometry::from_gltf`] and
//! [`Model::from_gltf`].

use std::rc::Rc;

use gltf::mesh::util::ReadIndices;
use nalgebra::{Matrix4, Quaternion, Similarity, Similarity3, Translation3, UnitQuaternion, Vector3};

use crate::renderer::rig::{Binding, Bone, BonePose, Clip, Keys, Part, Track};
use crate::renderer::{Color, Geometry, Material, Model, Rig, TextureSource};

/// Embedded buffers and images of a glTF file, indexed like the document.
struct Sources {
  /// Buffer contents (only the embedded BIN chunk is supported).
  buffers: Vec<Vec<u8>>,
  /// Encoded images. `Rc` so primitives sharing an image share one GPU upload.
  images: Vec<Rc<[u8]>>,
}

impl Geometry {
  /// Loads every mesh primitive from a binary glTF (`.glb`).
  ///
  /// Returns one `(geometry, material, transform)` per primitive, with node
  /// transforms flattened to model space. Uses the default scene (or all
  /// scenes).
  ///
  /// Reads positions, normals (computed if missing), tangents (computed if
  /// missing and a normal map is used), vertex colors, and the
  /// metallic-roughness material: base color, metallic-roughness, normal,
  /// occlusion and emissive textures with their factors.
  ///
  /// # Limitations
  /// - Only embedded buffers/images; external URIs load as empty.
  /// - One UV set per primitive (the base color texture's, else the normal
  ///   map's, else `TEXCOORD_0`).
  /// - Sampler settings are ignored (textures repeat).
  /// - `alphaMode` `MASK` and `BLEND` both set [`Material::double_sided`], so
  ///   with `baseColorFactor` alpha `1.0` both render as alpha-cutout at a fixed
  ///   `0.4` cutoff (ignoring glTF `alphaCutoff` and `doubleSided`, so opaque ones are
  ///   one-sided unless the caller sets it). Alpha
  ///   blending only triggers when `baseColorFactor` alpha `< 1.0`.
  /// - Non-uniform node scales are approximated as uniform (average of the
  ///   three axis scales).
  ///
  /// # Errors
  /// If the data isn't valid glTF.
  pub fn from_gltf(data: &[u8]) -> Result<Vec<(Self, Material, Similarity3<f32>)>, gltf::Error> {
    let model = Model::from_gltf(data)?;
    Ok(model.parts.into_iter().map(|p| (p.geometry, p.material, p.transform)).collect())
  }
}

impl Model {
  /// Loads a binary glTF (`.glb`) with its skeleton and animations: its parts
  /// as [`Geometry::from_gltf`] does (with the same limitations), skin bindings
  /// (`JOINTS_0`/`WEIGHTS_0`), and every animation's node tracks. Morph targets
  /// are ignored, and [`Rig`] evaluates all tracks with its own interpolation,
  /// except that cubic spline ones are taken to have flat tangents, and ease in
  /// and out of their keys.
  ///
  /// # Errors
  /// If the data isn't valid glTF.
  pub fn from_gltf(data: &[u8]) -> Result<Self, gltf::Error> {
    let gltf::Gltf { document, blob } = gltf::Gltf::from_slice(data)?;

    let buffers: Vec<Vec<u8>> = document
      .buffers()
      .map(|buf| match buf.source() {
        gltf::buffer::Source::Bin => blob.clone().unwrap_or_default(),
        gltf::buffer::Source::Uri(_) => vec![],
      })
      .collect();
    let images = document
      .images()
      .map(|img| match img.source() {
        gltf::image::Source::View { view, .. } => {
          let buf = &buffers[view.buffer().index()];
          buf[view.offset()..view.offset() + view.length()].into()
        }
        gltf::image::Source::Uri { .. } => Rc::from([]),
      })
      .collect();
    let sources = Sources { buffers, images };

    let scenes: Vec<_> = document
      .default_scene()
      .map(|s| vec![s])
      .unwrap_or_else(|| document.scenes().collect());

    let mut parts = Vec::new();
    for scene in scenes {
      for node in scene.nodes() {
        collect_node(&node, &Matrix4::identity(), &sources, &mut parts);
      }
    }
    Ok(Self { parts, rig: load_rig(&document, &sources) })
  }
}

/// Every node as a bone (with the document's indices), and every animation.
fn load_rig(document: &gltf::Document, sources: &Sources) -> Rig {
  let mut bones: Vec<Bone> = document
    .nodes()
    .map(|node| {
      let (t, r, s) = node.transform().decomposed();
      Bone {
        name: node.name().unwrap_or_default().to_owned(),
        parent: None,
        rest: BonePose { translation: t.into(), rotation: rotation(r), scale: s.into() },
      }
    })
    .collect();
  for node in document.nodes() {
    for child in node.children() {
      bones[child.index()].parent = Some(node.index());
    }
  }
  let clips = document
    .animations()
    .map(|animation| {
      let tracks: Vec<Track> = animation.channels().filter_map(|c| load_track(&c, sources)).collect();
      Clip {
        name: animation.name().unwrap_or_default().to_owned(),
        duration: tracks.iter().filter_map(|t| t.times.last().copied()).fold(0., f32::max),
        tracks,
      }
    })
    .collect();
  Rig::new(bones, clips)
}

/// One animated property of one node. `None` for morph weights or bad data.
fn load_track(channel: &gltf::animation::Channel<'_>, sources: &Sources) -> Option<Track> {
  use gltf::animation::{util::ReadOutputs, Interpolation};
  let reader = channel.reader(|buf| sources.buffers.get(buf.index()).map(|v| v.as_slice()));
  let times: Vec<f32> = reader.read_inputs()?.collect();
  // Cubic keys are (in-tangent, value, out-tangent): take the values.
  let (skip, step) = match channel.sampler().interpolation() {
    Interpolation::CubicSpline => (1, 3),
    _ => (0, 1),
  };
  let (keys, count) = match reader.read_outputs()? {
    ReadOutputs::Translations(v) => {
      let v: Vec<_> = v.skip(skip).step_by(step).map(Vector3::from).collect();
      let count = v.len();
      (Keys::Translation(v), count)
    }
    ReadOutputs::Rotations(v) => {
      let v: Vec<_> = v.into_f32().skip(skip).step_by(step).map(rotation).collect();
      let count = v.len();
      (Keys::Rotation(v), count)
    }
    ReadOutputs::Scales(v) => {
      let v: Vec<_> = v.skip(skip).step_by(step).map(Vector3::from).collect();
      let count = v.len();
      (Keys::Scale(v), count)
    }
    ReadOutputs::MorphTargetWeights(_) => return None,
  };
  (!times.is_empty() && count == times.len()).then(|| Track {
    bone: channel.target().node().index(),
    times,
    keys,
    eased: step == 3,
  })
}

/// A glTF `[x, y, z, w]` rotation.
fn rotation([x, y, z, w]: [f32; 4]) -> UnitQuaternion<f32> {
  UnitQuaternion::new_normalize(Quaternion::new(w, x, y, z))
}

/// What attaches `primitive` to `skin`'s joints. `None` if its vertices don't
/// say which joints move them.
fn load_binding(primitive: &gltf::Primitive<'_>, skin: &gltf::Skin<'_>, sources: &Sources) -> Option<Binding> {
  let buffer = |buf: gltf::Buffer<'_>| sources.buffers.get(buf.index()).map(|v| v.as_slice());
  let reader = primitive.reader(buffer);
  let joints: Vec<usize> = skin.joints().map(|j| j.index()).collect();
  let vertex_joints: Vec<[u16; 4]> = reader.read_joints(0)?.into_u16().collect();
  // Exporters that keep only four joints a vertex leave sums short of 1, which
  // would pull those vertices toward the model's origin.
  let vertex_weights: Vec<[f32; 4]> = reader
    .read_weights(0)?
    .into_f32()
    .map(|w| {
      let sum: f32 = w.iter().sum();
      if sum > 1e-6 { w.map(|x| x / sum) } else { [1., 0., 0., 0.] }
    })
    .collect();
  let inverse_bind = match skin.reader(buffer).read_inverse_bind_matrices() {
    Some(matrices) => matrices.map(Matrix4::from).collect(),
    None => vec![Matrix4::identity(); joints.len()],
  };
  (vertex_joints.len() == vertex_weights.len() && inverse_bind.len() == joints.len())
    .then_some(Binding { joints, inverse_bind, vertex_joints, vertex_weights })
}

/// Recursively appends `node`'s primitives (and its children's) to `out`,
/// composing transforms with `parent_transform`.
fn collect_node(
  node: &gltf::Node<'_>,
  parent_transform: &Matrix4<f32>,
  sources: &Sources,
  out: &mut Vec<Part>,
) {
  let local = Matrix4::from_column_slice(node.transform().matrix().as_flattened());
  let transform = parent_transform * local;

  if let Some(mesh) = node.mesh() {
    let (t, r, s) = decompose_matrix(&transform);
    let similarity = Similarity::from_parts(t, r, s);
    for primitive in mesh.primitives() {
      if let Some((geometry, material)) = load_primitive(&primitive, sources) {
        let binding = node.skin().and_then(|skin| load_binding(&primitive, &skin, sources));
        let (name, material_name) = (node.name().unwrap_or_default().to_owned(), primitive.material().name().unwrap_or_default().to_owned());
        out.push(Part { geometry, material, name, material_name, transform: similarity, binding });
      }
    }
  }

  for child in node.children() {
    collect_node(&child, &transform, sources, out);
  }
}

/// The image `texture` shows: WebP ones are named in an extension of their own
/// (`EXT_texture_webp`), as glTF itself knows only PNG and JPEG.
fn image_index(texture: &gltf::Texture<'_>) -> Option<usize> {
  let webp = texture.extension_value("EXT_texture_webp").and_then(|webp| webp.get("source")?.as_u64());
  webp.map(|index| index as usize).or_else(|| Some(texture.source()?.index()))
}

/// Reads one primitive's vertex data and material. `None` if it has no positions.
fn load_primitive(primitive: &gltf::Primitive<'_>, sources: &Sources) -> Option<(Geometry, Material)> {
  let gltf_material = primitive.material();
  let reader = primitive.reader(|buf| sources.buffers.get(buf.index()).map(|v| v.as_slice()));
  let vertices: Vec<[f32; 3]> = reader.read_positions()?.collect();
  let count = vertices.len();

  let indices = match reader.read_indices() {
    Some(ReadIndices::U8(iter)) => iter.map(u32::from).collect(),
    Some(ReadIndices::U16(iter)) => iter.map(u32::from).collect(),
    Some(ReadIndices::U32(iter)) => iter.collect(),
    None => (0..count as u32).collect(),
  };

  let pbr = gltf_material.pbr_metallic_roughness();
  let normal_info = gltf_material.normal_texture();
  let texture = |texture: gltf::Texture<'_>| {
    let bytes = image_index(&texture).and_then(|index| sources.images.get(index)).cloned();
    TextureSource::Bytes(bytes.unwrap_or_default())
  };

  let uv_set = pbr
    .base_color_texture()
    .map(|t| t.tex_coord())
    .or(normal_info.as_ref().map(|t| t.tex_coord()))
    .unwrap_or(0);
  let uvs: Vec<[f32; 2]> = reader
    .read_tex_coords(uv_set)
    .map(|tc| tc.into_f32().collect())
    .unwrap_or_default();

  let mut geometry = Geometry {
    vertices,
    normals: reader.read_normals().map(Iterator::collect).unwrap_or_default(),
    tangents: reader.read_tangents().map(Iterator::collect).unwrap_or_default(),
    indices,
  };
  if geometry.normals.len() != count {
    geometry.compute_normals();
  }
  if normal_info.is_some() && geometry.tangents.len() != count {
    geometry.compute_tangents(&uvs);
  }

  let [r, g, b, a] = pbr.base_color_factor();
  let mut material = Material::new(Color { r, g, b, a })
    .with_metallic(pbr.metallic_factor())
    .with_roughness(pbr.roughness_factor());
  material.texture_coordinates = uvs;
  material.vertex_colors = reader
    .read_colors(0)
    .map(|c| c.into_rgb_f32().collect())
    .unwrap_or_default();
  material.base_color_texture = pbr
    .base_color_texture()
    .map(|t| texture(t.texture()));
  if let Some(t) = pbr.metallic_roughness_texture() {
    material = material.with_metallic_roughness_texture(texture(t.texture()));
  }
  if let Some(t) = normal_info {
    material = material.with_normal_texture(texture(t.texture()), t.scale());
  }
  if let Some(t) = gltf_material.occlusion_texture() {
    material = material.with_occlusion_texture(texture(t.texture()), t.strength());
  }
  if let Some(t) = gltf_material.emissive_texture() {
    material = material.with_emissive_texture(texture(t.texture()));
  }
  material.double_sided = gltf_material.alpha_mode() != gltf::material::AlphaMode::Opaque;
  let [r, g, b] = gltf_material.emissive_factor();
  material = material.with_emissive(Color::rgb(r, g, b));
  Some((geometry, material))
}

/// Splits an affine matrix into translation, rotation and a uniform scale
/// (average of the axis scales; non-uniform scale is approximated).
fn decompose_matrix(m: &Matrix4<f32>) -> (Translation3<f32>, UnitQuaternion<f32>, f32) {
  let translation = Translation3::new(m[(0, 3)], m[(1, 3)], m[(2, 3)]);
  let basis = m.fixed_view::<3, 3>(0, 0).into_owned();
  let scale = (0..3)
    .map(|c| Vector3::from(basis.column(c)).norm())
    .sum::<f32>()
    / 3.;
  let rotation = UnitQuaternion::from_matrix(&(basis / scale));
  (translation, rotation, scale)
}
