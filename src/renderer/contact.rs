//! Contact shading: the soft shade where things touch or nearly do, like under
//! the shuttle or between someone's arm and side, which the land's own shading
//! (worked out per vertex, for hills and valleys) is far too coarse for.
//!
//! Two compute passes (`contact.wgsl`) read the depth of the opaque meshes near
//! the camera, drawn ahead of the main pass, and write a half-resolution map of
//! how open each pixel is. `pbr.wgsl` takes that off the indirect light alone:
//! the sun casts its own shadows.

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

/// The map and the passes that fill it, for one canvas size.
pub(super) struct ContactShading {
  buffer: GpuBuffer,
  occlusion: (GpuComputePipeline, GpuBindGroup),
  smooth_out: (GpuComputePipeline, GpuBindGroup),
  /// How open each pixel is, and how far away (see `contact.wgsl`).
  pub map: GpuTextureView,
  size: (u32, u32),
}

impl ContactShading {
  /// How far (m) from the camera there is any. Past it a couple of metres are
  /// only a few pixels.
  pub const REACH: f32 = 120.;
  const WORKGROUP: u32 = 8;

  /// Shading for a canvas with the depth buffer `depth`.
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

  /// Fills the map from the depth buffer, for the view of `camera`.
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
