//! Contact shading: soft ambient occlusion where surfaces meet or nearly do,
//! such as under the shuttle or between a character's arm and side, which
//! per-vertex terrain occlusion is too coarse to capture. See [`ContactShading`]
//! and the book's *Rendering* chapter.
//!
//! Two compute passes (`contact.wgsl`) read the depth of solid opaque meshes
//! and the nearest grass layer drawn ahead of the main pass, and write a
//! half-resolution openness map (GTAO, filtered across matching depths). Both
//! `pbr.wgsl` and `grass.wgsl` apply it to indirect light (and reflections)
//! alone; direct sunlight casts its own shadows.

use wasm_bindgen::JsValue;
use web_sys::{
  gpu_buffer_usage, gpu_texture_usage, GpuBindGroup, GpuBindGroupDescriptor, GpuBindGroupEntry, GpuBuffer,
  GpuBufferBinding, GpuBufferDescriptor, GpuCommandEncoder, GpuComputePipeline, GpuComputePipelineDescriptor,
  GpuDevice, GpuProgrammableStage, GpuQueue, GpuShaderModuleDescriptor, GpuTexture, GpuTextureDescriptor,
  GpuTextureFormat, GpuTextureView,
};

use super::as_bytes;
use super::shadows::CameraFrustum;
use crate::utils::iter_to_array;

/// Half-resolution contact-shading map and compute passes for one canvas size.
pub(super) struct ContactShading {
  /// Uniform buffer (`View` in `contact.wgsl`: canvas/map sizes, lens, near, reach).
  buffer: GpuBuffer,
  /// First pass (`occlusion` in `contact.wgsl`): samples depth horizons into the rough map.
  occlusion: (GpuComputePipeline, GpuBindGroup),
  /// Second pass (`smooth_out` in `contact.wgsl`): depth-aware 5×5 filter into `map`.
  smooth_out: (GpuComputePipeline, GpuBindGroup),
  /// Half-resolution `Rgba16float` map holding `(openness, view_distance)` in RG (see `contact.wgsl`).
  pub map: GpuTextureView,
  /// Full-resolution canvas and depth buffer size (px).
  size: (u32, u32),
}

impl ContactShading {
  /// Maximum view distance (m) for contact shading; beyond this, the 2 m
  /// occlusion radius shrinks to only a few pixels.
  pub const REACH: f32 = 120.;
  /// Compute workgroup side length (texels); must match `contact.wgsl`.
  const WORKGROUP: u32 = 8;

  /// Creates the half-resolution maps and compute passes bound to `depth`.
  pub fn new(device: &GpuDevice, depth: &GpuTexture) -> Self {
    let size = (depth.width(), depth.height());
    let (width, height) = Self::map_size(size);
    let buffer = device.create_buffer(&GpuBufferDescriptor::new(
      32.,
      gpu_buffer_usage::UNIFORM | gpu_buffer_usage::COPY_DST,
    ));
    let map = || {
      let descriptor = GpuTextureDescriptor::new(
        GpuTextureFormat::Rgba16float,
        &iter_to_array([width, height]),
        gpu_texture_usage::TEXTURE_BINDING | gpu_texture_usage::STORAGE_BINDING,
      );
      device.create_texture(&descriptor).create_view()
    };
    let (rough, smooth) = (map(), map());
    let module = device.create_shader_module(&GpuShaderModuleDescriptor::new(include_str!("contact.wgsl")));
    let pass = |entry: &str, entries: &[GpuBindGroupEntry]| {
      let mut stage = GpuProgrammableStage::new(&module);
      stage.entry_point(entry);
      let mut descriptor = GpuComputePipelineDescriptor::new(&"auto".into(), &stage);
      descriptor.label(&format!("Contact {entry} pipeline"));
      let pipeline = device.create_compute_pipeline(&descriptor);
      let group = device.create_bind_group(&GpuBindGroupDescriptor::new(
        &iter_to_array(entries.iter().map(JsValue::from)),
        &pipeline.get_bind_group_layout(0),
      ));
      (pipeline, group)
    };
    let uniforms = GpuBufferBinding::new(&buffer);
    let occlusion = pass(
      "occlusion",
      &[
        GpuBindGroupEntry::new(0, &uniforms),
        GpuBindGroupEntry::new(1, &depth.create_view()),
        GpuBindGroupEntry::new(3, &rough),
      ],
    );
    let smooth_out = pass(
      "smooth_out",
      &[GpuBindGroupEntry::new(0, &uniforms), GpuBindGroupEntry::new(2, &rough), GpuBindGroupEntry::new(3, &smooth)],
    );
    Self { buffer, occlusion, smooth_out, map: smooth, size }
  }

  /// Size of the map for a canvas of `size` pixels.
  fn map_size((width, height): (u32, u32)) -> (u32, u32) {
    (width.div_ceil(2), height.div_ceil(2))
  }

  /// Uploads camera lens uniforms (`near` in m, matching the Reversed-Z depth
  /// buffer) and dispatches both compute passes to refill [`Self::map`].
  pub fn update(&self, queue: &GpuQueue, encoder: &GpuCommandEncoder, camera: &CameraFrustum, near: f32) {
    let ((width, height), (w, h)) = (self.size, Self::map_size(self.size));
    let uniforms = [
      width as f32, height as f32, w as f32, h as f32,
      camera.tan_half_fov * camera.aspect, camera.tan_half_fov, near, Self::REACH,
    ];
    queue.write_buffer_with_u32_and_u8_array(&self.buffer, 0, as_bytes(&uniforms));
    let pass = encoder.begin_compute_pass();
    for (pipeline, group) in [&self.occlusion, &self.smooth_out] {
      pass.set_pipeline(pipeline);
      pass.set_bind_group(0, Some(group));
      pass.dispatch_workgroups_with_workgroup_count_y(w.div_ceil(Self::WORKGROUP), h.div_ceil(Self::WORKGROUP));
    }
    pass.end();
  }
}
