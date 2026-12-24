//! Directional shadows: **cascaded shadow maps**, filtered with **PCSS** in
//! `pbr.wgsl` (and shared by `grass.wgsl`). See [`Shadows`] and the book's
//! *Rendering* chapter.
//!
//! The view out to the shadow distance is cut into [`CASCADES`] slices, each
//! with its own square depth map rendered from the active shadow caster
//! (the sun, or the moon once the sun has set), so near shadows get fine texels
//! and far ones still get covered. Each slice is wrapped in a bounding sphere
//! (its size depends only on the slice, not on where the camera looks) and the
//! map is snapped to whole world texels, so shadow edges don't shimmer as the
//! camera moves or turns.

use nalgebra::{Matrix4, Point3, Similarity3, UnitQuaternion, Vector3, Vector4};

use crate::renderer::{Mesh, MaterialType, ShadowQuality, DEPTH_FORMAT};
use crate::utils::iter_to_array;
use js_sys::Float32Array;
use wasm_bindgen::JsValue;
use web_sys::{
  gpu_buffer_usage, gpu_texture_usage, GpuAddressMode, GpuBindGroup, GpuBindGroupDescriptor,
  GpuBindGroupEntry, GpuBuffer, GpuBufferBinding, GpuBufferDescriptor, GpuCommandEncoder,
  GpuCompareFunction, GpuCullMode, GpuDepthStencilState, GpuDevice, GpuFilterMode, GpuFrontFace,
  GpuIndexFormat, GpuLoadOp, GpuQueue, GpuPrimitiveState, GpuPrimitiveTopology,
  GpuRenderPassDepthStencilAttachment, GpuRenderPassDescriptor, GpuRenderPipeline,
  GpuRenderPipelineDescriptor, GpuSampler, GpuSamplerDescriptor, GpuShaderModuleDescriptor,
  GpuStoreOp, GpuTexture, GpuTextureDescriptor, GpuTextureView, GpuTextureViewDescriptor,
  GpuTextureViewDimension, GpuVertexAttribute, GpuVertexBufferLayout, GpuVertexFormat,
  GpuVertexState,
};

/// Number of cascades. Must match `CASCADES` in `pbr.wgsl`.
pub const CASCADES: usize = 4;
/// Number of near cascades filtered with full PCSS (blocker search + variable
/// penumbra); the remaining cascades use a fixed 1.5-texel PCF blur. Must match
/// `PCSS_CASCADES` in `pbr.wgsl`.
#[cfg_attr(not(test), allow(dead_code))]
pub const PCSS_CASCADES: usize = 2;
/// Tangent of the sun's apparent angular radius, doubled from the real 0.27°
/// for the glow around it: sets how fast a shadow softens with distance from
/// its caster (≈ 1 cm per metre).
pub const SUN_SOFTNESS: f32 = 0.0093;
/// How much more each cascade's maps pull back toward the sun than the
/// cascade's own size (m): casters outside the view (a mountain behind you
/// toward the sun) still land in the map: past the tallest mountains.
const PULLBACK: f32 = 6000.;
/// Share of the view slice split logarithmically (the rest evenly).
const LOG_SPLIT: f32 = 0.98;
/// Width (texels) under which a caster is left out of a map.
const SPECK: f32 = 4.;
/// First cascade that isn't drawn every frame, and how many frames its map lasts: with
/// nothing moving in it but the view, and with something.
const FAR_FROM: usize = 2;
const LASTS: (u64, u64) = (4, 2);
/// Byte stride between cascade matrices in the cascade buffer (WebGPU's
/// minimum uniform offset alignment).
const CASCADE_STRIDE: u32 = 256;

/// The camera, as the cascades (and atmosphere/contact passes) need it.
#[derive(Clone, Copy, Debug)]
pub struct CameraFrustum {
  /// Camera eye position (eye-relative during rendering).
  pub eye: Point3<f32>,
  /// Unit view direction.
  pub forward: Vector3<f32>,
  /// Unit direction to the right of the view.
  pub right: Vector3<f32>,
  /// Tangent of half the vertical field of view.
  pub tan_half_fov: f32,
  /// Width over height.
  pub aspect: f32,
}

/// One cascade, fitted to a slice of the view.
#[derive(Clone, Copy, Debug)]
pub struct Cascade {
  /// Camera-frame → shadow-map clip space: x, y in `[-1, 1]`, depth in `[0, 1]`
  /// (0 nearest the light).
  pub view_proj: Matrix4<f32>,
  /// Camera depth (m, along the view direction) where this slice starts and ends.
  pub split: (f32, f32),
  /// World width covered by the map (m).
  pub size: f32,
  /// World depth covered by the map, from its light-side end (m).
  pub depth: f32,
  /// Centre of the view slice's bounding sphere (in `camera`'s coordinate frame).
  pub center: Vector3<f32>,
  /// The way the camera looks, and how far (m) along it the centre is.
  pub ahead: (Vector3<f32>, f32),
}

/// Fits [`CASCADES`] cascades to the view between camera depths `near` and
/// `far`, for sunlight travelling along `sun`.
///
/// The camera's frustum is relative to the eye, which is at `origin` in the
/// world: the cascades snap to texels of the world, not of the eye, or their
/// edges would crawl as it moves. `map_size`: a map's width in texels.
/// Only the first `count` are used: the rest have no size.
pub fn fit_cascades(camera: &CameraFrustum, sun: Vector3<f32>, near: f32, far: f32, origin: Vector3<f64>, map_size: u32, count: usize) -> [Cascade; CASCADES] {
  let near = near.max(0.05);
  let far = far.max(near * 1.01);
  let splits: Vec<f32> = (0..=CASCADES)
    .map(|i| {
      let t = (i as f32 / count as f32).min(1.);
      LOG_SPLIT * near * (far / near).powf(t) + (1. - LOG_SPLIT) * (near + (far - near) * t)
    })
    .collect();
  let sun = sun.try_normalize(1e-6).unwrap_or_else(|| -Vector3::y());
  // A fixed light orientation (only the sun's direction), so snapping in
  // its frame stays put as the camera turns.
  let up = if sun.y.abs() < 0.99 { Vector3::y() } else { Vector3::x() };
  let to_light = UnitQuaternion::look_at_rh(&sun, &up);
  let lit_origin = to_light.cast::<f64>() * origin;
  // Squared tangent from the view axis to the slice's corners.
  let k2 = camera.tan_half_fov.powi(2) * (1. + camera.aspect.powi(2));
  std::array::from_fn(|i| {
    let (n, f) = (splits[i], splits[i + 1]);
    if i >= count {
      return Cascade { view_proj: Matrix4::zeros(), split: (f, f), size: 0., depth: 1., center: Vector3::zeros(), ahead: (camera.forward, f) };
    }
    // Smallest sphere around the slice: its centre sits on the view axis,
    // and its radius depends only on the slice.
    let z = ((n + f) / 2. * (1. + k2)).min(f);
    let radius = ((f - z).powi(2) + f * f * k2).sqrt().max(((z - n).powi(2) + n * n * k2).sqrt());
    let center = camera.eye.coords + camera.forward * z;
    // Snap the centre to whole texels in the light's frame.
    let texel = 2. * radius / map_size as f32;
    let mut c = to_light * center;
    let world = |x: f32, at: f64| at + x as f64;
    let snap = |x: f32, at: f64| (((world(x, at) / texel as f64).floor() * texel as f64) - at) as f32;
    c.x = snap(c.x, lit_origin.x);
    c.y = snap(c.y, lit_origin.y);
    let depth = 2. * radius + PULLBACK;
    let view = Matrix4::new_translation(&(Vector3::new(0., 0., -(radius + PULLBACK)) - c)) * to_light.to_homogeneous();
    let proj = Matrix4::new_nonuniform_scaling(&Vector3::new(1. / radius, 1. / radius, -1. / depth));
    Cascade {
      view_proj: proj * view,
      split: (n, f),
      size: 2. * radius,
      depth,
      center,
      ahead: (camera.forward, z),
    }
  })
}

/// Whether a sphere at world `center` with `radius` overlaps `cascade`'s map.
fn overlaps(cascade: &Cascade, center: Point3<f32>, radius: f32) -> bool {
  let p = cascade.view_proj * Vector4::new(center.x, center.y, center.z, 1.);
  let (rx, rz) = (radius * 2. / cascade.size, radius / cascade.depth);
  p.x.abs() <= 1. + rx && p.y.abs() <= 1. + rx && p.z <= 1. + rz && p.z >= -rz
}

/// Cascaded shadow maps for the active directional caster (sun, or moon at
/// night): GPU resources and per-frame state.
pub struct Shadows {
  /// [`CASCADES`]-layer depth array, one layer per cascade.
  texture: GpuTexture,
  /// Width and height of each layer, in texels.
  map_size: u32,
  /// Whole array, bound to the PBR and grass shaders.
  pub array_view: GpuTextureView,
  /// Each layer as a cleared depth attachment.
  attachments: Vec<GpuRenderPassDepthStencilAttachment>,
  /// Hardware-filtered depth comparison sampler for PCF taps.
  pub sampler: GpuSampler,
  /// Depth-only pipeline: positions through `cascade × model`.
  pipeline: GpuRenderPipeline,
  /// Device queue for uploading cascade matrices.
  queue: GpuQueue,
  /// Cascade matrices, one per [`CASCADE_STRIDE`].
  cascade_buffer: GpuBuffer,
  /// Per-cascade group 0 bind groups referencing each slice of `cascade_buffer`.
  cascade_bind_groups: Vec<GpuBindGroup>,
  /// Camera depth range (m) covered, set by [`Shadows::set_range`] (default `(0.1, 1500.0)`).
  range: (f32, f32),
  /// Bodies moving this frame (world centre, radius), set by
  /// [`Shadows::set_moving`]: the far cascades they're in can't be kept.
  moving: Vec<(Vector3<f64>, f32)>,
  /// Which maps to re-render each frame.
  cache: CascadeCache,
}

/// The cascades each shadow map was last rendered with, and which to
/// re-render next; see [`CascadeCache::advance`].
#[derive(Default)]
struct CascadeCache {
  /// The cascades, and where the eye they're relative to was.
  current: Option<([Cascade; CASCADES], Vector3<f64>)>,
  /// Frames advanced, to alternate the far cascades.
  frame: u64,
}

impl CascadeCache {
  /// This frame's cascades from freshly `fitted` ones, and which maps to
  /// re-render. The near cascades always update; the far two take turns,
  /// keeping their map otherwise (it still covers its slice unless the
  /// view moved far, which forces an update). A kept map holds its casters
  /// where they were, so a far cascade with a `moving` body (world centre and
  /// radius) in its slice updates every frame: else a fast shuttle low over the ground is
  /// shaded by its own shadow from a frame before. With one only casting into it, it's
  /// kept half as long as with none.
  /// `fitted` are relative to the eye at `origin`; kept ones are moved there.
  fn advance(
    &mut self,
    fitted: [Cascade; CASCADES],
    origin: Vector3<f64>,
    moving: &[(Vector3<f64>, f32)],
  ) -> ([Cascade; CASCADES], [bool; CASCADES]) {
    self.frame += 1;
    let mut cascades = fitted;
    let mut fresh = [true; CASCADES];
    if let Some((previous, was)) = &self.current {
      let moved = (origin - was).cast::<f32>();
      for i in FAR_FROM..CASCADES {
        let old = Cascade {
          view_proj: previous[i].view_proj * Matrix4::new_translation(&moved),
          center: previous[i].center - moved,
          ..previous[i]
        };
        let (old, new) = (&old, &fitted[i]);
        let drifted = (new.center - old.center).norm() > old.size * 0.05 || (new.size - old.size).abs() > old.size * 0.01;
        let moving = || moving.iter().map(|(at, radius)| ((at - origin).cast::<f32>(), *radius)).filter(|(at, radius)| overlaps(new, Point3::from(*at), *radius));
        // In the slice itself, not only over it: shaded by this map.
        let stirred = moving().any(|(at, radius)| {
          let away = new.ahead.1 + new.ahead.0.dot(&(at - new.center));
          away + radius > new.split.0 && away - radius < new.split.1
        });
        let turn = if moving().next().is_some() { (self.frame + i as u64) % LASTS.1 == 0 } else { (self.frame + 2 * i as u64) % LASTS.0 == 0 };
        if !turn && !drifted && !stirred {
          // Old map, new split: the old map still covers this slice.
          cascades[i] = Cascade { split: new.split, ..*old };
          fresh[i] = false;
        }
      }
    }
    self.current = Some((cascades, origin));
    (cascades, fresh)
  }
}

impl Shadows {
  /// Allocates the [`CASCADES`]-layer depth array of `map_size`² maps, comparison
  /// sampler, depth-only pipeline, and cascade uniform buffers.
  pub fn new(device: &GpuDevice, map_size: u32) -> Self {
    let (texture, array_view, attachments) = Self::maps(device, map_size);
    let mut sampler = GpuSamplerDescriptor::new();
    sampler
      .address_mode_u(GpuAddressMode::ClampToEdge)
      .address_mode_v(GpuAddressMode::ClampToEdge)
      .mag_filter(GpuFilterMode::Linear)
      .min_filter(GpuFilterMode::Linear)
      .compare(GpuCompareFunction::Less);
    let sampler = device.create_sampler_with_descriptor(&sampler);

    let module = device.create_shader_module(&GpuShaderModuleDescriptor::new(include_str!("shadow.wgsl")));
    let mut vertex = GpuVertexState::new(&module);
    // Positions lead each interleaved PBR vertex.
    vertex.entry_point("vs_main").buffers(&iter_to_array([GpuVertexBufferLayout::new(
      (crate::renderer::mesh::PBR_VERTEX_FLOATS * 4) as f64,
      &iter_to_array([GpuVertexAttribute::new(GpuVertexFormat::Float32x3, 0., 0)]),
    )]));
    let mut descriptor = GpuRenderPipelineDescriptor::new(&"auto".into(), &vertex);
    descriptor
      .label("Shadow cascade pipeline")
      .primitive(
        // Terrain patches are open surfaces: both sides cast.
        GpuPrimitiveState::new()
          .front_face(GpuFrontFace::Ccw)
          .cull_mode(GpuCullMode::None)
          .topology(GpuPrimitiveTopology::TriangleList),
      )
      .depth_stencil(
        GpuDepthStencilState::new(DEPTH_FORMAT)
          .depth_compare(GpuCompareFunction::Less)
          .depth_write_enabled(true)
          // Steeper surfaces get more bias, against self-shadowing streaks.
          .depth_bias_slope_scale(1.5),
      );
    let pipeline = device.create_render_pipeline(&descriptor);

    let cascade_buffer = device.create_buffer(&GpuBufferDescriptor::new(
      (CASCADE_STRIDE as usize * CASCADES) as f64,
      gpu_buffer_usage::UNIFORM | gpu_buffer_usage::COPY_DST,
    ));
    let cascade_bind_groups = (0..CASCADES as u32)
      .map(|i| {
        let mut binding = GpuBufferBinding::new(&cascade_buffer);
        binding.offset((i * CASCADE_STRIDE) as f64).size(64.);
        device.create_bind_group(&GpuBindGroupDescriptor::new(
          &iter_to_array([JsValue::from(&GpuBindGroupEntry::new(0, &binding))]),
          &pipeline.get_bind_group_layout(0),
        ))
      })
      .collect();

    Self {
      texture,
      map_size,
      array_view,
      attachments,
      sampler,
      pipeline,
      queue: device.queue(),
      cascade_buffer,
      cascade_bind_groups,
      range: (0.1, 1500.),
      moving: Vec::new(),
      cache: CascadeCache::default(),
    }
  }

  /// Width of each map, in texels.
  pub fn map_size(&self) -> u32 {
    self.map_size
  }

  /// Has every map drawn afresh next frame, after a time without.
  pub fn forget(&mut self) {
    self.cache = CascadeCache::default();
  }

  /// Replaces the maps with ones `map_size` texels wide. The pipeline stays, as
  /// the meshes' bind groups are made for it; what binds [`Self::array_view`] is
  /// to be made again.
  pub fn set_map_size(&mut self, device: &GpuDevice, map_size: u32) {
    self.texture.destroy();
    (self.texture, self.array_view, self.attachments) = Self::maps(device, map_size);
    self.map_size = map_size;
    self.forget();
  }

  /// A depth map of `map_size`² for each cascade: all of them, a view of them
  /// together, and each as an attachment.
  fn maps(device: &GpuDevice, map_size: u32) -> (GpuTexture, GpuTextureView, Vec<GpuRenderPassDepthStencilAttachment>) {
    let texture = device.create_texture(&GpuTextureDescriptor::new(
      DEPTH_FORMAT,
      &iter_to_array([map_size, map_size, CASCADES as u32]),
      gpu_texture_usage::RENDER_ATTACHMENT | gpu_texture_usage::TEXTURE_BINDING,
    ));
    let array_view = texture.create_view_with_descriptor(
      GpuTextureViewDescriptor::new()
        .dimension(GpuTextureViewDimension::N2dArray)
        .array_layer_count(CASCADES as u32),
    );
    let attachments = (0..CASCADES as u32)
      .map(|layer| {
        let view = texture.create_view_with_descriptor(
          GpuTextureViewDescriptor::new()
            .dimension(GpuTextureViewDimension::N2d)
            .base_array_layer(layer)
            .array_layer_count(1),
        );
        let mut attachment = GpuRenderPassDepthStencilAttachment::new(&view);
        attachment
          .depth_clear_value(1.)
          .depth_load_op(GpuLoadOp::Clear)
          .depth_store_op(GpuStoreOp::Store);
        attachment
      })
      .collect();
    (texture, array_view, attachments)
  }

  /// This frame's cascades and which maps to re-render; see [`CascadeCache::advance`].
  pub fn advance(&mut self, fitted: [Cascade; CASCADES], origin: Vector3<f64>) -> ([Cascade; CASCADES], [bool; CASCADES]) {
    self.cache.advance(fitted, origin, &self.moving)
  }

  /// The bodies moving this frame, each a world centre and a radius that
  /// holds it (see [`CascadeCache::advance`]).
  pub fn set_moving(&mut self, moving: Vec<(Vector3<f64>, f32)>) {
    self.moving = moving;
  }

  /// The pipeline whose group 1 a casting mesh's shadow bind group is made for.
  pub fn pipeline(&self) -> &GpuRenderPipeline {
    &self.pipeline
  }

  /// Covers camera depths `near..far` (m) with shadows (e.g. farther out the
  /// higher the camera).
  pub fn set_range(&mut self, near: f32, far: f32) {
    self.range = (near, far);
  }

  /// Current `(near, far)` shadow depth range (m).
  pub fn range(&self) -> (f32, f32) {
    self.range
  }

  /// Whether a caster is drawn into `cascade`'s map.
  fn casts(&self, cascade: &Cascade, center: Point3<f32>, radius: f32) -> bool {
    // The car and the player are detailed, and a speck in the far maps.
    let texels = 2. * radius / cascade.size * self.map_size as f32;
    texels >= SPECK && overlaps(cascade, center, radius)
  }

  /// Whether [`Self::render`] draws `mesh`, which is `at`.
  pub fn draws(&self, cascades: &[Cascade; CASCADES], fresh: [bool; CASCADES], mesh: &Mesh, at: &Similarity3<f32>) -> bool {
    let (center, radius) = (at * Point3::from(mesh.bounds.0), mesh.bounds.1 * at.scaling());
    mesh.shadow_bind_group.is_some() && cascades.iter().zip(fresh).any(|(c, fresh)| fresh && c.size > 0. && self.casts(c, center, radius))
  }

  /// Renders every opaque PBR mesh that overlaps each `fresh` cascade into
  /// its map; returns the draws made.
  pub fn render(
    &self,
    encoder: &GpuCommandEncoder,
    cascades: &[Cascade; CASCADES],
    fresh: [bool; CASCADES],
    meshes: &[(&Mesh, Similarity3<f32>)],
  ) -> u32 {
    let mut data = vec![0f32; CASCADE_STRIDE as usize / 4 * CASCADES];
    for (i, cascade) in cascades.iter().enumerate() {
      let at = i * CASCADE_STRIDE as usize / 4;
      data[at..at + 16].copy_from_slice(cascade.view_proj.as_slice());
    }
    self
      .queue
      .write_buffer_with_u32_and_buffer_source(&self.cascade_buffer, 0, &Float32Array::from(&data[..]));

    // World-space bounds of every caster, once.
    let casters: Vec<(&Mesh, Point3<f32>, f32)> = meshes
      .iter()
      .filter(|(m, _)| m.material_type == MaterialType::Pbr && !m.transparent && m.shadow_bind_group.is_some())
      .map(|(m, t)| (*m, t * Point3::from(m.bounds.0), m.bounds.1 * t.scaling()))
      .collect();

    let mut draws = 0;
    for (i, cascade) in cascades.iter().enumerate().filter(|(i, c)| fresh[*i] && c.size > 0.) {
      let mut descriptor = GpuRenderPassDescriptor::new(&iter_to_array(Vec::<JsValue>::new()));
      descriptor.depth_stencil_attachment(&self.attachments[i]);
      let pass = encoder.begin_render_pass(&descriptor);
      pass.set_pipeline(&self.pipeline);
      pass.set_bind_group(0, Some(&self.cascade_bind_groups[i]));
      for (mesh, center, radius) in &casters {
        if !self.casts(cascade, *center, *radius) {
          continue;
        }
        pass.set_bind_group(1, mesh.shadow_bind_group.as_ref());
        pass.set_vertex_buffer(0, Some(&mesh.vertex_buffers[0]));
        pass.set_index_buffer(&mesh.index_buffer, GpuIndexFormat::Uint32);
        pass.draw_indexed(mesh.index_count);
        draws += 1;
      }
      pass.end();
    }
    draws
  }

  /// The cascade block of the PBR frame uniforms (`Frame` in `pbr.wgsl`):
  /// matrices, split ends, sizes, depths, and `[taps (0: off), map size, softness
  /// (0: the same everywhere), near]`.
  pub fn frame_uniforms(&self, cascades: Option<&[Cascade; CASCADES]>, quality: ShadowQuality) -> Vec<f32> {
    let mut data = Vec::with_capacity(16 * CASCADES + 16);
    match cascades {
      Some(cascades) => {
        for c in cascades {
          data.extend_from_slice(c.view_proj.as_slice());
        }
        data.extend(cascades.iter().map(|c| c.split.1));
        data.extend(cascades.iter().map(|c| c.size));
        data.extend(cascades.iter().map(|c| c.depth));
        let softness = SUN_SOFTNESS * quality.softness as f32;
        data.extend([quality.samples as f32, self.map_size as f32, softness, self.range.0]);
      }
      None => data.resize(16 * CASCADES + 16, 0.),
    }
    data
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  const MAP_SIZE: u32 = 2048;

  fn camera() -> CameraFrustum {
    CameraFrustum {
      eye: Point3::new(100., 10_005., -40.),
      forward: Vector3::new(0.3, -0.2, -1.).normalize(),
      right: Vector3::new(1., 0., 0.3).normalize(),
      tan_half_fov: (std::f32::consts::PI * 0.2).tan(),
      aspect: 16. / 9.,
    }
  }

  /// The 8 corners of the view slice between depths `n` and `f`.
  fn slice_corners(cam: &CameraFrustum, n: f32, f: f32) -> Vec<Point3<f32>> {
    let right = cam.forward.cross(&Vector3::y()).normalize();
    let up = right.cross(&cam.forward);
    let mut corners = Vec::new();
    for z in [n, f] {
      for (sx, sy) in [(-1., -1.), (1., -1.), (-1., 1.), (1., 1.)] {
        let h = z * cam.tan_half_fov;
        corners.push(cam.eye + cam.forward * z + up * (sy * h) + right * (sx * h * cam.aspect));
      }
    }
    corners
  }

  #[test]
  fn fewer_maps_still_reach_as_far() {
    let fit = |count| fit_cascades(&camera(), Vector3::new(0.4, -1., 0.2), 0.1, 700., Vector3::zeros(), MAP_SIZE, count);
    for count in 1..=CASCADES {
      let cascades = fit(count);
      assert!((cascades[count - 1].split.1 - 700.).abs() < 0.1, "{count}");
      for (i, cascade) in cascades.iter().enumerate() {
        assert_eq!(cascade.size > 0., i < count, "{count}: {i}");
        // Past the last, no depth in view is one's own.
        assert!(i < count || cascade.split.0 == cascades[count - 1].split.1);
      }
    }
    // From more maps to fewer and back, none is kept from before.
    let mut cache = CascadeCache::default();
    for count in [4, 4, 1, 4] {
      let (used, fresh) = cache.advance(fit(count), Vector3::zeros(), &[]);
      assert!(used.iter().zip(fresh).enumerate().all(|(i, (c, fresh))| (c.size > 0.) == (i < count) && (fresh || i >= FAR_FROM)));
    }
  }

  #[test]
  fn shader_constants_match() {
    let shader = include_str!("pbr.wgsl");
    assert!(shader.contains(&format!("const CASCADES: u32 = {CASCADES}u;")));
    assert!(shader.contains(&format!("const PCSS_CASCADES: u32 = {PCSS_CASCADES}u;")));
  }

  #[test]
  fn each_cascade_covers_its_whole_view_slice() {
    let cam = camera();
    let cascades = fit_cascades(&cam, Vector3::new(0.4, -1., 0.2), 0.1, 1500., Vector3::zeros(), MAP_SIZE, CASCADES);
    let mut last = 0.1;
    for c in &cascades {
      assert!((c.split.0 - last).abs() < 1e-3 && c.split.1 > c.split.0, "contiguous splits");
      last = c.split.1;
      for p in slice_corners(&cam, c.split.0, c.split.1) {
        let q = c.view_proj * Vector4::new(p.x, p.y, p.z, 1.);
        assert!(q.x.abs() <= 1.001 && q.y.abs() <= 1.001, "corner inside the map: {q:?}");
        assert!(q.z > 0. && q.z < 1., "corner inside the depth range: {}", q.z);
      }
    }
    assert!((last - 1500.).abs() < 0.1);
    assert!(cascades[0].size < cascades[3].size / 20., "near cascades are much finer");
  }

  #[test]
  fn casters_toward_the_sun_land_in_the_map() {
    let cam = camera();
    let sun = Vector3::new(0.4, -1., 0.2).normalize();
    let c = fit_cascades(&cam, sun, 0.1, 1500., Vector3::zeros(), MAP_SIZE, CASCADES)[1];
    // A peak 1 km up-sun of the view still renders into the map, nearer the sun.
    let center = cam.eye + cam.forward * (c.split.0 + c.split.1) / 2.;
    let peak = center - sun * 1000.;
    let q = c.view_proj * Vector4::new(peak.x, peak.y, peak.z, 1.);
    let r = c.view_proj * Vector4::new(center.x, center.y, center.z, 1.);
    assert!(q.z >= 0. && q.z < r.z, "caster depth {} before receiver {}", q.z, r.z);
  }

  #[test]
  fn moving_the_camera_shifts_the_map_by_whole_texels() {
    let sun = Vector3::new(0.4, -1., 0.2);
    let mut cam = camera();
    let a = fit_cascades(&cam, sun, 0.1, 1500., Vector3::zeros(), MAP_SIZE, CASCADES)[2];
    cam.eye += Vector3::new(0.37, 0.11, -0.52);
    let b = fit_cascades(&cam, sun, 0.1, 1500., Vector3::zeros(), MAP_SIZE, CASCADES)[2];
    // A fixed world point moves by a whole number of texels in the map.
    let p = Vector4::new(10., 10_000., 5., 1.);
    let (pa, pb) = (a.view_proj * p, b.view_proj * p);
    for d in [(pb.x - pa.x), (pb.y - pa.y)] {
      let texels = d / 2. * MAP_SIZE as f32;
      assert!((texels - texels.round()).abs() < 0.05, "shift of {texels} texels");
    }
    assert_eq!(a.size, b.size, "sizes don't change with position");
  }

  #[test]
  fn far_cascades_alternate_unless_the_view_moves_far() {
    let (mut cache, sun) = (CascadeCache::default(), Vector3::new(0.4, -1., 0.2));
    let mut advance = |fitted| cache.advance(fitted, Vector3::zeros(), &[]);
    let mut cam = camera();
    let (_, first) = advance(fit_cascades(&cam, sun, 0.1, 1500., Vector3::zeros(), MAP_SIZE, CASCADES));
    assert_eq!(first, [true; CASCADES], "everything renders the first time");
    let mut far_updates = [0; CASCADES];
    for _ in 0..12 {
      cam.eye += Vector3::new(0.05, 0., 0.);
      let (used, fresh) = advance(fit_cascades(&cam, sun, 0.1, 1500., Vector3::zeros(), MAP_SIZE, CASCADES));
      assert!(fresh[0] && fresh[1], "near cascades every frame");
      assert!(!(fresh[2] && fresh[3]), "far cascades take turns");
      for i in 0..CASCADES {
        far_updates[i] += fresh[i] as u32;
      }
      assert!((used[3].split.1 - 1500.).abs() < 0.1, "splits stay current");
    }
    assert_eq!((far_updates[2], far_updates[3]), (3, 3));
    // A sharp turn moves the far slices: both re-render at once.
    cam.forward = Vector3::new(-0.8, -0.2, 0.5).normalize();
    let (_, fresh) = advance(fit_cascades(&cam, sun, 0.1, 1500., Vector3::zeros(), MAP_SIZE, CASCADES));
    assert_eq!(fresh, [true; CASCADES]);
  }

  #[test]
  fn a_moving_body_keeps_its_far_cascade_fresh() {
    let (mut cache, sun) = (CascadeCache::default(), Vector3::new(0.4, -1., 0.2));
    let cam = camera();
    let fitted = || fit_cascades(&cam, sun, 0.1, 1500., Vector3::zeros(), MAP_SIZE, CASCADES);
    cache.advance(fitted(), Vector3::zeros(), &[]);
    // A shuttle-sized body in cascade 2's slice, moving.
    let c2 = fitted()[2];
    let at = (cam.eye + cam.forward * (c2.split.0 + c2.split.1) / 2.).coords.cast::<f64>();
    for _ in 0..6 {
      let (_, fresh) = cache.advance(fitted(), Vector3::zeros(), &[(at, 20.)]);
      assert!(fresh[2], "cascade 2 re-renders every frame while it moves in it");
    }
    // Nearer than the slice it only casts into it: every other frame. Still, it takes
    // turns again.
    let near = (cam.eye + cam.forward * 2.).coords.cast::<f64>();
    let mut updates = |moving: &[_]| (0..8).map(|_| cache.advance(fitted(), Vector3::zeros(), moving).1[2] as u32).sum::<u32>();
    assert_eq!((updates(&[(near, 1.)]), updates(&[])), (4, 2));
  }

  #[test]
  fn culling_keeps_casters_near_the_map_only() {
    let cam = camera();
    let c = fit_cascades(&cam, Vector3::new(0., -1., 0.), 0.1, 1500., Vector3::zeros(), MAP_SIZE, CASCADES)[0];
    let inside = cam.eye + cam.forward * c.split.1 * 0.5;
    assert!(overlaps(&c, inside, 1.));
    assert!(!overlaps(&c, inside + Vector3::x() * 5000., 1.));
  }
}
