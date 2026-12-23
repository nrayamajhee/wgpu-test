//! Clouds: ray-marched through a layer of the air, moved by the wind, and
//! where the climate makes them. See [`CloudLayer`] and the book's *Clouds*
//! chapter (`docs/clouds.md`).
//!
//! **Climate stays, weather moves.** The planet's climate is fixed: it gives
//! each place its usual clouds (how often it's clouded over, how tall they grow,
//! and their water content), a small cube map the workers paint
//! ([`USUAL_CLOUDS_SIZE`]). Over that the weather moves: a pattern of noise
//! carried by the wind, west near the equator and east further out, with swirls.
//! The usual cover decides how much of the pattern becomes cloud, so clouds grow
//! over wet land and dissolve over the desert, and anywhere they're overhead for
//! the usual share of the time. Nothing here changes the climate, nor the biomes
//! that follow it.
//!
//! **Weather from the wind's run.** The weather is worked out from how far the
//! wind has blown so far (m), not simulated, so it can be asked about anywhere,
//! at any time. Winds that differ with latitude would stretch the pattern
//! without end, so two phases of it take turns, each fading in and out
//! ([`phases`]).
//!
//! Compute passes in `clouds.wgsl`:
//!
//! | Pass | Does | Size |
//! |---|---|---|
//! | Weather | cloud cover, height, and water everywhere | 256² cube (≤ 1 face/frame, all 6 on refresh) |
//! | Shade | light reaching sea level through clouds | 512² cube (≤ 1 face/frame, all 6 on refresh) |
//! | March | the clouds in view, one pixel of each 2 × 2 a frame | half the canvas |
//! | Resolve | temporal blend of each pixel with previous frames | the canvas |
//!
//! Then they're blended over the scene. The 3D noise they're shaped by is baked
//! at start (`cloud_noise.wgsl`).

use std::cell::Cell;

use nalgebra::{Matrix4, Point3, Translation3, Unit, UnitQuaternion, Vector3};
use wasm_bindgen::JsValue;
use web_sys::{
  gpu_buffer_usage, gpu_texture_usage, GpuAddressMode, GpuBindGroup, GpuBindGroupDescriptor, GpuBindGroupEntry,
  GpuBlendComponent, GpuBlendFactor, GpuBlendOperation, GpuBlendState, GpuBuffer, GpuBufferBinding,
  GpuBufferDescriptor, GpuColorTargetState, GpuCommandEncoder, GpuComputePipeline, GpuComputePipelineDescriptor,
  GpuDevice, GpuFilterMode, GpuFragmentState, GpuImageCopyTexture, GpuImageDataLayout, GpuLoadOp,
  GpuMipmapFilterMode, GpuPrimitiveState, GpuPrimitiveTopology, GpuProgrammableStage, GpuQueue,
  GpuRenderPassColorAttachment, GpuRenderPassDescriptor, GpuRenderPipeline, GpuRenderPipelineDescriptor,
  GpuSampler, GpuSamplerDescriptor, GpuShaderModuleDescriptor, GpuStoreOp, GpuTexture, GpuTextureDescriptor,
  GpuTextureDimension, GpuTextureFormat, GpuTextureView, GpuTextureViewDescriptor, GpuTextureViewDimension,
  GpuVertexState,
};

use super::{as_bytes, CloudQuality};
use super::atmosphere::{with_atmosphere, AtmosphereTables};
use crate::utils::iter_to_array;

/// Width (texels) of each face of the usual-clouds cube map (about 1.6 km/texel).
pub const USUAL_CLOUDS_SIZE: u32 = 64;
/// Width (texels) of each face of the weather cube map (about 390 m/texel).
const WEATHER_SIZE: u32 = 256;
/// Width (texels) of each face of the cloud-shade cube map (about 195 m/texel).
const SHADE_SIZE: u32 = 512;
/// Edge length (texels) of the 3D cloud-shape noise volume (with mipmaps).
const SHAPE_SIZE: u32 = 128;
/// Edge length (texels) of the 3D cloud edge-detail noise volume (with mipmaps).
const DETAIL_SIZE: u32 = 32;
/// Floats in the `Clouds` block of `clouds.wgsl`.
const UNIFORM_FLOATS: usize = 4 * 9 + 16;
/// Metres the wind blows in one phase of the weather: the shorter, the less a
/// phase is stretched by winds that differ with latitude; the longer, the less
/// often it fades.
const PHASE_RUN: f64 = 24_000.;
/// Seconds over which clouds grow in once the usual clouds are known.
const GROW_IN: f32 = 3.;
/// Target frames between updates of each visible map face: clouds move only a
/// metre or so in that time, against ~200 m shade texels.
const FACE_FRAMES: f32 = 6.;
/// Every this many updates is of a face out of view, so it isn't old when it turns into view.
const UNSEEN_EVERY: u32 = 8;
/// Angle (rad) from the centre of a cube face to its corners (`acos(1 / √3)`).
const FACE_REACH: f32 = 0.9553;
/// Compute workgroup side length (texels) for `clouds.wgsl` passes.
const WORKGROUP: u32 = 8;

/// The layer of clouds, as the renderer is told it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CloudLayer {
  /// The planet's axis, in its own frame: the winds blow around it.
  pub axis: Unit<Vector3<f32>>,
  /// How cloudy, relative to the usual: 0 is clear, past 1 nearly overcast.
  pub cover: f32,
  /// Height (m above sea level) of the cloud layer base.
  pub bottom: f32,
  /// Height (m above sea level) of the cloud layer top.
  pub top: f32,
  /// Optical extinction coefficient (1/m) at density 1.
  pub extinction: f32,
  /// Peak wind speed (m/s).
  pub wind: f32,
  /// How much the weather curls: 0 follows the usual clouds, 1 Earth-like.
  pub swirl: f32,
  /// Wavelength (m) of the weather's largest features: how big a cloud gets.
  pub size: f32,
}

/// The two phases of the weather after the wind has blown `run` metres, as the
/// `phase_a` and `phase_b` of `clouds.wgsl`: how far each has blown since its
/// middle, how much it counts (the two add up to 1), and its pattern's seed.
/// Each phase only changes its pattern when it counts for nothing.
fn phases(run: f64) -> [[f32; 4]; 2] {
  [0., 0.5].map(|shift| {
    let x = run / PHASE_RUN + shift;
    let cycle = x.floor();
    let f = x - cycle;
    let which = if shift > 0. { 1 } else { 0 };
    let seed = ((cycle as i64 * 2 + which).rem_euclid(1 << 20)) as f32;
    [((f - 0.5) * PHASE_RUN) as f32, (1. - (2. * f - 1.).abs()) as f32, seed, 0.]
  })
}

/// Angle (radians) by which the wind carries what's at `direction` (the
/// planet's frame) around `axis` over `run` metres, as the shader turns its
/// position to look upwind: trade winds near the equator, westerlies further out.
fn upwind_angle(direction: Vector3<f32>, axis: &Unit<Vector3<f32>>, run: f32, radius: f32) -> f32 {
  let s = direction.normalize().dot(axis);
  (4. * s * s - 1.) * run / radius
}

/// Which faces of a cube map (in the order of `cube_direction` in
/// `clouds.wgsl`) hold any of a layer `top` metres from the centre of a planet
/// `radius` wide that can be seen from `eye` (relative to that centre): those
/// short of the horizon, and of clouds rising over it.
fn visible_faces(eye: Vector3<f32>, radius: f32, top: f32) -> [bool; 6] {
  let distance = eye.norm().max(radius);
  let reach = (radius / distance).min(1.).acos() + (radius / top).min(1.).acos();
  let toward = eye / distance;
  let middles = [Vector3::x(), -Vector3::x(), Vector3::y(), -Vector3::y(), Vector3::z(), -Vector3::z()];
  middles.map(|m| m.dot(&toward).clamp(-1., 1.).acos() < reach + FACE_REACH)
}

/// The GPU side: maps, noise, passes, and what carries over between frames.
pub(super) struct Clouds {
  layer: Option<CloudLayer>,
  /// How finely they're marched through.
  pub quality: CloudQuality,
  /// Clouds within this distance (m) of the camera are left out.
  clear_around: f32,
  /// How far the wind has blown (m).
  run: f64,
  last_run: f64,
  /// Turns the planet's frame into the shapes' noise, carried by the wind
  /// where the camera is.
  drift: UnitQuaternion<f32>,
  frame: u32,
  /// Whether the usual clouds have come in, and how far the clouds have grown since.
  usual_known: Cell<bool>,
  grown: f32,
  /// Every face of the maps is redone next frame.
  refresh: Cell<bool>,
  /// Map faces owed: each face in view is redone about every [`FACE_FRAMES`]
  /// frames, and faces out of view now and then.
  owed: f32,
  /// The face to look at first for the next update, and updates so far.
  next_face: u32,
  updates: u32,
  /// The last frame's view-projection and planet's turn, for moving its clouds.
  before: Option<(Matrix4<f32>, UnitQuaternion<f32>)>,
  buffer: GpuBuffer,
  noise_sampler: GpuSampler,
  usual: GpuTexture,
  usual_cube: GpuTextureView,
  weather_cube: GpuTextureView,
  weather_faces: GpuTextureView,
  /// What [`super::Renderer`]'s surfaces are shaded by.
  pub shade_cube: GpuTextureView,
  shade_faces: GpuTextureView,
  shape: GpuTextureView,
  detail: GpuTextureView,
  weather_pass: GpuComputePipeline,
  shade_pass: GpuComputePipeline,
  march_pass: GpuComputePipeline,
  resolve_pass: GpuComputePipeline,
  composite: GpuRenderPipeline,
  /// Made by [`Self::bind`].
  bound: Option<Bound>,
}

/// What depends on the canvas and the air's tables.
struct Bound {
  size: (u32, u32),
  weather: GpuBindGroup,
  shade: GpuBindGroup,
  march: GpuBindGroup,
  /// By frame parity: which history is read and which written.
  resolve: [GpuBindGroup; 2],
  composite: [GpuBindGroup; 2],
}

impl Clouds {
  /// Clouds for a canvas in `format`.
  pub fn new(device: &GpuDevice, format: GpuTextureFormat) -> Self {
    let buffer = device.create_buffer(&GpuBufferDescriptor::new(
      (UNIFORM_FLOATS * 4) as f64,
      gpu_buffer_usage::UNIFORM | gpu_buffer_usage::COPY_DST,
    ));
    let mut sampler = GpuSamplerDescriptor::new();
    sampler
      .address_mode_u(GpuAddressMode::Repeat)
      .address_mode_v(GpuAddressMode::Repeat)
      .address_mode_w(GpuAddressMode::Repeat)
      .mag_filter(GpuFilterMode::Linear)
      .min_filter(GpuFilterMode::Linear)
      .mipmap_filter(GpuMipmapFilterMode::Linear);
    let noise_sampler = device.create_sampler_with_descriptor(&sampler);

    let cube = |size: u32, usage: u32| {
      device.create_texture(&GpuTextureDescriptor::new(
        GpuTextureFormat::Rgba8unorm,
        &iter_to_array([size, size, 6]),
        usage | gpu_texture_usage::TEXTURE_BINDING,
      ))
    };
    let views = |texture: &GpuTexture| {
      let view = |dimension| texture.create_view_with_descriptor(GpuTextureViewDescriptor::new().dimension(dimension));
      (view(GpuTextureViewDimension::Cube), view(GpuTextureViewDimension::N2dArray))
    };
    let usual = cube(USUAL_CLOUDS_SIZE, gpu_texture_usage::COPY_DST);
    let (usual_cube, _) = views(&usual);
    let (weather_cube, weather_faces) = views(&cube(WEATHER_SIZE, gpu_texture_usage::STORAGE_BINDING));
    let (shade_cube, shade_faces) = views(&cube(SHADE_SIZE, gpu_texture_usage::STORAGE_BINDING));
    let (shape, detail) = Self::bake_noise(device);

    let module = device.create_shader_module(&GpuShaderModuleDescriptor::new(with_atmosphere!("clouds.wgsl")));
    let compute = |entry: &str| {
      let mut stage = GpuProgrammableStage::new(&module);
      stage.entry_point(entry);
      let mut descriptor = GpuComputePipelineDescriptor::new(&"auto".into(), &stage);
      descriptor.label(&format!("Clouds {entry} pipeline"));
      device.create_compute_pipeline(&descriptor)
    };
    Self {
      layer: None,
      quality: CloudQuality::default(),
      clear_around: 0.,
      run: 0.,
      last_run: 0.,
      drift: UnitQuaternion::identity(),
      frame: 0,
      usual_known: Cell::new(false),
      grown: 0.,
      refresh: Cell::new(true),
      owed: 0.,
      next_face: 0,
      updates: 0,
      before: None,
      buffer,
      noise_sampler,
      usual,
      usual_cube,
      weather_cube,
      weather_faces,
      shade_cube,
      shade_faces,
      shape,
      detail,
      weather_pass: compute("weather"),
      shade_pass: compute("shade"),
      march_pass: compute("march"),
      resolve_pass: compute("resolve"),
      composite: Self::composite_pipeline(device, &module, format),
      bound: None,
    }
  }

  /// Bakes the 3D noise the clouds are shaped by, with its mip levels.
  fn bake_noise(device: &GpuDevice) -> (GpuTextureView, GpuTextureView) {
    let module = device.create_shader_module(&GpuShaderModuleDescriptor::new(&format!(
      "{}{}",
      include_str!("noise.wgsl"),
      include_str!("cloud_noise.wgsl")
    )));
    let pipeline = |entry: &str| {
      let mut stage = GpuProgrammableStage::new(&module);
      stage.entry_point(entry);
      let mut descriptor = GpuComputePipelineDescriptor::new(&"auto".into(), &stage);
      descriptor.label(&format!("Cloud noise {entry} pipeline"));
      device.create_compute_pipeline(&descriptor)
    };
    let volume = |size: u32| {
      let mut descriptor = GpuTextureDescriptor::new(
        GpuTextureFormat::Rgba8unorm,
        &iter_to_array([size, size, size]),
        gpu_texture_usage::STORAGE_BINDING | gpu_texture_usage::TEXTURE_BINDING,
      );
      descriptor.dimension(GpuTextureDimension::N3d).mip_level_count(size.ilog2() + 1);
      device.create_texture(&descriptor)
    };
    let level = |texture: &GpuTexture, level: u32| {
      texture.create_view_with_descriptor(
        GpuTextureViewDescriptor::new()
          .dimension(GpuTextureViewDimension::N3d)
          .base_mip_level(level)
          .mip_level_count(1),
      )
    };
    let group = |pipeline: &GpuComputePipeline, entries: &[GpuBindGroupEntry]| {
      device.create_bind_group(&GpuBindGroupDescriptor::new(
        &iter_to_array(entries.iter().map(JsValue::from)),
        &pipeline.get_bind_group_layout(0),
      ))
    };
    let (shape, detail) = (volume(SHAPE_SIZE), volume(DETAIL_SIZE));
    let encoder = device.create_command_encoder();
    let pass = encoder.begin_compute_pass();
    let run = |pipeline: &GpuComputePipeline, group: &GpuBindGroup, size: u32| {
      let n = size.div_ceil(4);
      pass.set_pipeline(pipeline);
      pass.set_bind_group(0, Some(group));
      pass.dispatch_workgroups_with_workgroup_count_y_and_workgroup_count_z(n, n, n);
    };
    let fill_shape = pipeline("shape");
    run(&fill_shape, &group(&fill_shape, &[GpuBindGroupEntry::new(0, &level(&shape, 0))]), SHAPE_SIZE);
    let fill_detail = pipeline("detail");
    run(&fill_detail, &group(&fill_detail, &[GpuBindGroupEntry::new(1, &level(&detail, 0))]), DETAIL_SIZE);
    let halve = pipeline("halve");
    for (texture, size) in [(&shape, SHAPE_SIZE), (&detail, DETAIL_SIZE)] {
      for i in 1..=size.ilog2() {
        let entries = [GpuBindGroupEntry::new(2, &level(texture, i - 1)), GpuBindGroupEntry::new(3, &level(texture, i))];
        run(&halve, &group(&halve, &entries), size >> i);
      }
    }
    pass.end();
    device.queue().submit(&iter_to_array([encoder.finish()]));
    let whole = |texture: &GpuTexture| {
      texture.create_view_with_descriptor(GpuTextureViewDescriptor::new().dimension(GpuTextureViewDimension::N3d))
    };
    (whole(&shape), whole(&detail))
  }

  /// Blends the clouds over the scene: what's behind keeps the share in alpha.
  fn composite_pipeline(device: &GpuDevice, module: &web_sys::GpuShaderModule, format: GpuTextureFormat) -> GpuRenderPipeline {
    let mut vertex = GpuVertexState::new(module);
    vertex.entry_point("vs_composite");
    let mut target = GpuColorTargetState::new(format);
    let mut color = GpuBlendComponent::new();
    color.src_factor(GpuBlendFactor::One).dst_factor(GpuBlendFactor::SrcAlpha).operation(GpuBlendOperation::Add);
    let mut alpha = GpuBlendComponent::new();
    alpha.src_factor(GpuBlendFactor::Zero).dst_factor(GpuBlendFactor::One).operation(GpuBlendOperation::Add);
    target.blend(&GpuBlendState::new(&alpha, &color));
    let mut fragment = GpuFragmentState::new(module, &iter_to_array([target]));
    fragment.entry_point("fs_composite");
    let mut descriptor = GpuRenderPipelineDescriptor::new(&"auto".into(), &vertex);
    descriptor
      .label("Clouds composite pipeline")
      .fragment(&fragment)
      .primitive(GpuPrimitiveState::new().topology(GpuPrimitiveTopology::TriangleList));
    device.create_render_pipeline(&descriptor)
  }

  /// (Re)makes what depends on the canvas size, its `depth` and the air's
  /// `tables`; the clouds start over from the next frame.
  pub fn bind(&mut self, device: &GpuDevice, tables: &AtmosphereTables, depth: &GpuTexture) {
    let size = (depth.width(), depth.height());
    let half = (size.0.div_ceil(2), size.1.div_ceil(2));
    let target = |(width, height): (u32, u32)| {
      device
        .create_texture(&GpuTextureDescriptor::new(
          GpuTextureFormat::Rgba16float,
          &iter_to_array([width, height]),
          gpu_texture_usage::STORAGE_BINDING | gpu_texture_usage::TEXTURE_BINDING,
        ))
        .create_view()
    };
    let (marched, info) = (target(half), target(half));
    let history = [target(size), target(size)];
    let depth = depth.create_view();
    let uniforms = GpuBufferBinding::new(&self.buffer);
    let entry = |binding: u32| -> GpuBindGroupEntry {
      match binding {
        6 => GpuBindGroupEntry::new(6, &uniforms),
        7 => GpuBindGroupEntry::new(7, &self.noise_sampler),
        8 => GpuBindGroupEntry::new(8, &self.shape),
        9 => GpuBindGroupEntry::new(9, &self.detail),
        10 => GpuBindGroupEntry::new(10, &self.usual_cube),
        11 => GpuBindGroupEntry::new(11, &self.weather_cube),
        12 => GpuBindGroupEntry::new(12, &self.weather_faces),
        13 => GpuBindGroupEntry::new(13, &self.shade_faces),
        14 => GpuBindGroupEntry::new(14, &depth),
        17 => GpuBindGroupEntry::new(17, &marched),
        18 => GpuBindGroupEntry::new(18, &info),
        19 => GpuBindGroupEntry::new(19, &marched),
        20 => GpuBindGroupEntry::new(20, &info),
        _ => tables.cloud_entry(binding),
      }
    };
    let group = |pipeline: &GpuComputePipeline, bindings: &[u32], extra: &[GpuBindGroupEntry]| {
      let entries: Vec<_> = bindings.iter().map(|&b| entry(b)).chain(extra.iter().cloned()).collect();
      device.create_bind_group(&GpuBindGroupDescriptor::new(
        &iter_to_array(entries.iter().map(JsValue::from)),
        &pipeline.get_bind_group_layout(0),
      ))
    };
    let resolve = |parity: usize| {
      group(
        &self.resolve_pass,
        &[0, 1, 6, 14, 19, 20],
        &[GpuBindGroupEntry::new(21, &history[1 - parity]), GpuBindGroupEntry::new(22, &history[parity])],
      )
    };
    let composite = |parity: usize| {
      device.create_bind_group(&GpuBindGroupDescriptor::new(
        &iter_to_array([entry(0), GpuBindGroupEntry::new(23, &history[parity])].iter().map(JsValue::from)),
        &self.composite.get_bind_group_layout(0),
      ))
    };
    self.bound = Some(Bound {
      size,
      weather: group(&self.weather_pass, &[0, 1, 6, 10, 12], &[]),
      shade: group(&self.shade_pass, &[0, 1, 6, 7, 8, 9, 11, 13], &[]),
      march: group(&self.march_pass, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 11, 14, 15, 16, 17, 18], &[]),
      resolve: [resolve(0), resolve(1)],
      composite: [composite(0), composite(1)],
    });
    self.before = None;
  }

  /// Sets the layer (`None`: no clouds), leaving those within `clear_around`
  /// metres of the camera out.
  pub fn set(&mut self, layer: Option<CloudLayer>, clear_around: f32) {
    let wanted = layer.map(|l| (l.cover, l.bottom, l.top, l.extinction));
    if self.layer.map(|l| (l.cover, l.bottom, l.top, l.extinction)) != wanted {
      self.refresh.set(true);
    }
    if self.layer.is_none() && layer.is_some() {
      self.before = None;
    }
    self.layer = layer;
    self.clear_around = clear_around;
  }

  /// Lets the wind blow for `seconds`.
  pub fn pass(&mut self, seconds: f32) {
    if let Some(layer) = self.layer {
      self.run += f64::from(layer.wind * seconds);
    }
    if self.usual_known.get() {
      self.grown = (self.grown + seconds / GROW_IN).min(1.);
    }
  }

  /// Uploads the climate's usual clouds as six [`USUAL_CLOUDS_SIZE`]² RGBA8
  /// faces in the planet's frame: `(cover, towers, water / MOST_WATER, unused)`.
  pub fn set_usual(&self, queue: &GpuQueue, pixels: &[u8]) {
    let mut layout = GpuImageDataLayout::new();
    layout.bytes_per_row(USUAL_CLOUDS_SIZE * 4).rows_per_image(USUAL_CLOUDS_SIZE);
    queue.write_texture_with_u8_array_and_u32_sequence(
      &GpuImageCopyTexture::new(&self.usual),
      pixels,
      &layout,
      &iter_to_array([USUAL_CLOUDS_SIZE, USUAL_CLOUDS_SIZE, 6]),
    );
    self.usual_known.set(true);
    self.refresh.set(true);
  }

  /// The layer, once there are clouds to show.
  pub fn showing(&self) -> Option<CloudLayer> {
    self.layer.filter(|_| self.usual_known.get() && self.bound.is_some())
  }

  /// Writes this frame's uniforms and updates the maps. Call before anything
  /// that's shaded by them is drawn.
  pub fn prepare(&mut self, queue: &GpuQueue, encoder: &GpuCommandEncoder, view: &CloudView) {
    let (Some(layer), Some(bound)) = (self.showing(), &self.bound) else {
      return;
    };
    // The noise moves with the wind where the camera is: there the clouds keep
    // their shapes, and further off they slowly change them.
    let turn_inverse = view.turn.inverse();
    let eye = turn_inverse * (view.eye - view.center);
    let step = upwind_angle(eye, &layer.axis, (self.run - self.last_run) as f32, view.radius);
    self.last_run = self.run;
    let carried = UnitQuaternion::from_axis_angle(&layer.axis, step);
    self.drift *= carried;
    // Where what's here now was on the screen last frame.
    let before = self.before.map(|(view_proj, turn)| {
      view_proj
        * Translation3::from(view.center.coords).to_homogeneous()
        * (turn * carried * turn_inverse).to_homogeneous()
    });

    // Only the faces of the maps that can be seen need updating.
    let seen = visible_faces(eye, view.radius, view.radius + layer.top);
    let refresh = self.refresh.take();
    let (face, faces) = if refresh {
      (0, 6)
    } else {
      self.owed += seen.iter().filter(|s| **s).count() as f32 / FACE_FRAMES;
      if self.owed < 1. {
        (0, 0)
      } else {
        self.owed = (self.owed - 1.).min(1.);
        self.updates += 1;
        let unseen = self.updates % UNSEEN_EVERY == 0;
        let face = (0..6).map(|i| (self.next_face + i) % 6).find(|&f| seen[f as usize] != unseen).unwrap_or(self.next_face);
        self.next_face = (face + 1) % 6;
        (face, 1)
      }
    };
    let uniforms = self.uniforms(&layer, view, before.as_ref(), face);
    queue.write_buffer_with_u32_and_u8_array(&self.buffer, 0, as_bytes(&uniforms));
    self.before = Some((view.view_proj, view.turn));
    if faces == 0 {
      return;
    }
    let pass = encoder.begin_compute_pass();
    for (pipeline, group, size) in
      [(&self.weather_pass, &bound.weather, WEATHER_SIZE), (&self.shade_pass, &bound.shade, SHADE_SIZE)]
    {
      pass.set_pipeline(pipeline);
      pass.set_bind_group(0, Some(group));
      let n = size.div_ceil(WORKGROUP);
      pass.dispatch_workgroups_with_workgroup_count_y_and_workgroup_count_z(n, n, faces);
    }
    pass.end();
  }

  /// Draws the clouds over the scene in `target`, the canvas.
  pub fn draw(&mut self, encoder: &GpuCommandEncoder, target: &GpuTextureView) {
    let (Some(_), Some(bound)) = (self.showing(), &self.bound) else {
      return;
    };
    let parity = (self.frame % 2) as usize;
    let (width, height) = bound.size;
    let pass = encoder.begin_compute_pass();
    pass.set_pipeline(&self.march_pass);
    pass.set_bind_group(0, Some(&bound.march));
    pass.dispatch_workgroups_with_workgroup_count_y(width.div_ceil(2).div_ceil(WORKGROUP), height.div_ceil(2).div_ceil(WORKGROUP));
    pass.set_pipeline(&self.resolve_pass);
    pass.set_bind_group(0, Some(&bound.resolve[parity]));
    pass.dispatch_workgroups_with_workgroup_count_y(width.div_ceil(WORKGROUP), height.div_ceil(WORKGROUP));
    pass.end();

    let attachment = GpuRenderPassColorAttachment::new(GpuLoadOp::Load, GpuStoreOp::Store, target);
    let pass = encoder.begin_render_pass(&GpuRenderPassDescriptor::new(&iter_to_array([JsValue::from(&attachment)])));
    pass.set_pipeline(&self.composite);
    pass.set_bind_group(0, Some(&bound.composite[parity]));
    pass.draw(3);
    pass.end();
    self.frame = self.frame.wrapping_add(1);
  }

  /// The `Clouds` block of `clouds.wgsl`.
  fn uniforms(&self, layer: &CloudLayer, view: &CloudView, before: Option<&Matrix4<f32>>, face: u32) -> [f32; UNIFORM_FLOATS] {
    let [a, b] = phases(self.run);
    let (axis, drift) = (layer.axis, self.drift);
    let (moon, [mr, mg, mb]) = view.moon;
    let mut u = [0.; UNIFORM_FLOATS];
    u[..36].copy_from_slice(&[
      axis.x, axis.y, axis.z, layer.cover * self.grown,
      view.radius + layer.bottom, view.radius + layer.top, 1. / (layer.top - layer.bottom).max(1.), layer.extinction,
      a[0], a[1], a[2], a[3],
      b[0], b[1], b[2], b[3],
      drift.i, drift.j, drift.k, drift.w,
      moon.x, moon.y, moon.z, layer.swirl,
      mr, mg, mb, layer.size,
      (self.frame % 1024) as f32, self.clear_around, face as f32, if before.is_some() { 1. } else { 0. },
      self.quality.stride as f32, self.quality.steps as f32, self.quality.light_steps as f32, 0.,
    ]);
    if let Some(before) = before {
      u[36..].copy_from_slice(before.as_slice());
    }
    u
  }
}

/// What the clouds need to know of this frame (positions in the eye-relative
/// world frame).
pub(super) struct CloudView {
  /// Eye-relative world → clip matrix.
  pub view_proj: Matrix4<f32>,
  /// Camera eye position (eye-relative).
  pub eye: Point3<f32>,
  /// Planet centre (eye-relative).
  pub center: Point3<f32>,
  /// Planet sea-level radius (m).
  pub radius: f32,
  /// Planet rotation (planet frame → world).
  pub turn: UnitQuaternion<f32>,
  /// Unit direction toward the moon (world) and its linear RGB light above the air.
  pub moon: (Vector3<f32>, [f32; 3]),
}

#[cfg(test)]
mod tests {
  //! The weather of `clouds.wgsl`, copied to check that it does what it should.
  use super::*;

  const SHADER: &str = include_str!("clouds.wgsl");
  const RADIUS: f32 = crate::world::Planet::RADIUS;

  /// The weather's size: the setting's default (any would do for these tests).
  const WAVELENGTH: f32 = 14_000.0;
  const OCTAVES: u32 = 5;
  const LACUNARITY: f32 = 2.03;
  const PERSISTENCE: f32 = 0.55;
  const SPREAD: f32 = 0.2305;
  const LOGISTIC: f32 = 1.702;

  #[test]
  fn the_copy_matches_the_shader() {
    for (name, value) in [
      ("WEATHER_LACUNARITY", LACUNARITY),
      ("WEATHER_PERSISTENCE", PERSISTENCE),
      ("WEATHER_SPREAD", SPREAD),
      ("WEATHER_LOGISTIC", LOGISTIC),
      ("MOST_WATER", crate::world::Climate::MOST_WATER),
    ] {
      assert!(SHADER.contains(&format!("const {name}: f32 = {value:?};")), "{name}");
    }
    assert!(SHADER.contains(&format!("const WEATHER_OCTAVES: u32 = {OCTAVES}u;")));
    assert!(SHADER.contains(&format!("const NEAR: f32 = {:?};", crate::renderer::Viewport::NEAR)));
    let block = SHADER.split("struct Clouds {").nth(1).and_then(|s| s.split("};").next()).unwrap();
    assert_eq!(block.matches("vec4<f32>").count() * 4 + block.matches("mat4x4<f32>").count() * 16, UNIFORM_FLOATS);
  }

  fn pcg3d(v: [u32; 3]) -> [u32; 3] {
    let mut v = v.map(|x| x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223));
    let mix = |v: &mut [u32; 3]| {
      v[0] = v[0].wrapping_add(v[1].wrapping_mul(v[2]));
      v[1] = v[1].wrapping_add(v[2].wrapping_mul(v[0]));
      v[2] = v[2].wrapping_add(v[0].wrapping_mul(v[1]));
    };
    mix(&mut v);
    v = v.map(|x| x ^ (x >> 16));
    mix(&mut v);
    v
  }

  fn lattice_gradient(cell: [i32; 3], seed: u32) -> Vector3<f32> {
    let s = [seed.wrapping_mul(0x9E37_79B9), seed.wrapping_mul(0x85EB_CA6B), seed.wrapping_mul(0xC2B2_AE35)];
    let h = pcg3d([0, 1, 2].map(|i| (cell[i] as u32) ^ s[i]));
    Vector3::from(h.map(|x| (x >> 8) as f32 * (2. / 16_777_215.) - 1.))
  }

  fn gradient_noise(x: Vector3<f32>, seed: u32) -> f32 {
    let i = x.map(f32::floor);
    let f = x - i;
    let u = f.map(|f| f * f * f * (f * (f * 6. - 15.) + 10.));
    let corner = |dx: i32, dy: i32, dz: i32| {
      let offset = Vector3::new(dx as f32, dy as f32, dz as f32);
      lattice_gradient([i.x as i32 + dx, i.y as i32 + dy, i.z as i32 + dz], seed).dot(&(f - offset))
    };
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let face = |dz| lerp(lerp(corner(0, 0, dz), corner(1, 0, dz), u.x), lerp(corner(0, 1, dz), corner(1, 1, dz), u.x), u.y);
    lerp(face(0), face(1), u.z)
  }

  /// `weather_pattern` without the swirls, which only move it around.
  fn pattern(direction: Vector3<f32>, phase: [f32; 4], axis: &Unit<Vector3<f32>>) -> f32 {
    let from = UnitQuaternion::from_axis_angle(axis, upwind_angle(direction, axis, phase[0], RADIUS)) * direction;
    let mut x = from.normalize() * RADIUS / WAVELENGTH;
    let (mut sum, mut amplitude) = (0., 1.);
    for o in 0..OCTAVES {
      sum += gradient_noise(x, phase[2] as u32 * 7 + o) * amplitude;
      x *= LACUNARITY;
      amplitude *= PERSISTENCE;
    }
    sum / SPREAD
  }

  /// Share of the time the pattern says it's clouded over, from `weather`.
  fn share(direction: Vector3<f32>, run: f64, axis: &Unit<Vector3<f32>>) -> f32 {
    let [a, b] = phases(run);
    let blended = (a[1] * pattern(direction, a, axis) + b[1] * pattern(direction, b, axis)) / (a[1].hypot(b[1]));
    1. / (1. + (-LOGISTIC * blended).exp())
  }

  fn axis() -> Unit<Vector3<f32>> {
    crate::world::SkyParams::axis()
  }

  /// Directions spread over the sphere.
  fn spread_out(n: usize) -> Vec<Vector3<f32>> {
    let golden = std::f32::consts::PI * (3. - 5f32.sqrt());
    (0..n)
      .map(|i| {
        let y = 1. - 2. * (i as f32 + 0.5) / n as f32;
        let r = (1. - y * y).sqrt();
        Vector3::new(r * (golden * i as f32).cos(), y, r * (golden * i as f32).sin())
      })
      .collect()
  }

  #[test]
  fn the_pattern_has_a_spread_of_one() {
    let axis = axis();
    let values: Vec<f32> = spread_out(400)
      .iter()
      .flat_map(|&d| (0..20).map(move |seed| (d, seed)))
      .map(|(d, seed)| pattern(d, [0., 1., seed as f32, 0.], &axis))
      .collect();
    let n = values.len() as f32;
    let mean = values.iter().sum::<f32>() / n;
    let spread = (values.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / n).sqrt();
    println!("mean {mean}, spread {spread} (the shader's: {SPREAD} × that)");
    assert!(mean.abs() < 0.05 && (spread - 1.).abs() < 0.03, "{mean} {spread}");
  }

  /// Over time, every place is clouded over for its usual share of it.
  #[test]
  fn clouds_come_as_often_as_the_climate_says() {
    let axis = axis();
    let places = spread_out(60);
    for cover in [0.1, 0.3, 0.5, 0.7, 0.9] {
      let mut over = 0;
      let mut all = 0;
      for &place in &places {
        for k in 0..250 {
          // Times apart enough for the weather to have changed.
          if share(place, k as f64 * 0.37 * PHASE_RUN, &axis) < cover {
            over += 1;
          }
          all += 1;
        }
      }
      let measured = over as f32 / all as f32;
      println!("usual {cover}: clouded over {measured}");
      assert!((measured - cover).abs() < 0.04, "usual {cover}, measured {measured}");
    }
  }

  #[test]
  fn only_faces_in_view_are_updated() {
    let r = RADIUS;
    let top = r + 480.;
    // From far off, the side facing the camera; on the ground over the middle
    // of +Y, only that face.
    let far = visible_faces(Vector3::new(0., 3. * r, 0.), r, top);
    assert!(far[2] && !far[3] && far.iter().filter(|s| **s).count() == 5, "{far:?}");
    assert_eq!(visible_faces(Vector3::new(0., r + 2., 0.), r, top), [false, false, true, false, false, false]);
    // Near an edge, the face next to it too.
    let edge = visible_faces(Vector3::new(1., 1., 0.).normalize() * (r + 2.), r, top);
    assert_eq!(edge, [true, false, true, false, false, false]);
    // Every texel that can be seen is on a face that's updated.
    for eye in [Vector3::new(0.3, 0.9, 0.2), Vector3::new(-1., 0.2, 0.7)] {
      for altitude in [2., 400., 3_000., 20_000.] {
        let eye = eye.normalize() * (r + altitude);
        let seen = visible_faces(eye, r, top);
        for d in spread_out(4_000) {
          // A cloud top in direction `d` shows above the horizon.
          let point = d * top;
          let to = point - eye;
          let hidden = ray_hits_ball(eye, to, r - 1.);
          let face = face_of(d);
          assert!(hidden || seen[face], "{d:?} from {altitude} m on face {face}");
        }
      }
    }
  }

  fn ray_hits_ball(from: Vector3<f32>, to: Vector3<f32>, radius: f32) -> bool {
    let t = (-from.dot(&to) / to.norm_squared()).clamp(0., 1.);
    (from + to * t).norm() < radius
  }

  fn face_of(d: Vector3<f32>) -> usize {
    let a = d.abs();
    if a.x >= a.y && a.x >= a.z {
      if d.x > 0. { 0 } else { 1 }
    } else if a.y >= a.z {
      if d.y > 0. { 2 } else { 3 }
    } else if d.z > 0. {
      4
    } else {
      5
    }
  }

  #[test]
  fn phases_take_turns_without_a_jump() {
    let mut last = phases(0.);
    for i in 1..20_000 {
      let now = phases(i as f64 * 0.7);
      for (n, l) in now.iter().zip(&last) {
        assert!((n[1] - l[1]).abs() < 0.01, "weights change smoothly");
        // A phase's pattern is replaced only while it counts for nothing.
        if n[2] != l[2] {
          assert!(n[1] < 0.01 && l[1] < 0.01, "{l:?} -> {n:?}");
        }
      }
      assert!((now[0][1] + now[1][1] - 1.).abs() < 1e-4);
      last = now;
    }
  }

  /// Trade winds blow west near the equator, westerlies east at 45°: the
  /// weather here comes from that side.
  #[test]
  fn the_wind_blows_west_in_the_tropics_and_east_further_out() {
    use crate::world::SkyParams;
    let axis = axis();
    let sky = SkyParams::default();
    for (latitude, toward_east) in [(0f32, false), (10., false), (45., true), (60., true)] {
      let side = axis.cross(&Vector3::x()).normalize();
      let place = (axis.into_inner() * latitude.to_radians().sin() + side * latitude.to_radians().cos()).normalize();
      let east = place.cross(&axis).normalize();
      // Local time is later to the east.
      let at = |p: Vector3<f32>| sky.local_time(Vector3::from(crate::world::Planet::CENTER) + p * RADIUS);
      assert!((at(place + east * 0.01) - at(place) + 12.).rem_euclid(24.) - 12. > 0., "east is where it's later");
      let from = UnitQuaternion::from_axis_angle(&axis, upwind_angle(place, &axis, 100., RADIUS)) * place;
      let upwind_is_east = (from - place).dot(&east) > 0.;
      // Wind toward the east comes from the west.
      assert_eq!(upwind_is_east, !toward_east, "at {latitude}°");
    }
  }
}
