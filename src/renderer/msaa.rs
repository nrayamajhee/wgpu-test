//! The targets of an antialiased (MSAA) frame. See [`Msaa`].

use web_sys::{
  gpu_texture_usage, GpuBindGroup, GpuBindGroupDescriptor, GpuBindGroupEntry, GpuCommandEncoder, GpuCompareFunction,
  GpuDepthStencilState, GpuDevice, GpuFragmentState, GpuLoadOp, GpuRenderPassDepthStencilAttachment,
  GpuRenderPassDescriptor, GpuRenderPipeline, GpuRenderPipelineDescriptor, GpuShaderModuleDescriptor, GpuStoreOp,
  GpuTexture, GpuTextureDescriptor, GpuTextureFormat, GpuTextureView, GpuVertexState,
};

use super::DEPTH_FORMAT;
use crate::utils::iter_to_array;

/// Color and depth with [`Msaa::SAMPLES`] samples a pixel, which the main pass
/// draws into: the color is averaged into the canvas, and the depth copied out
/// ([`Self::copy_depth`]) for the passes that read it.
pub struct Msaa {
  color: GpuTexture,
  depth: GpuTexture,
  pub color_view: GpuTextureView,
  pub depth_attachment: GpuRenderPassDepthStencilAttachment,
  pipeline: GpuRenderPipeline,
  group: GpuBindGroup,
}

impl Msaa {
  /// The one count besides 1 that WebGPU has.
  pub const SAMPLES: u32 = 4;

  pub fn new(device: &GpuDevice, format: GpuTextureFormat, (width, height): (u32, u32)) -> Self {
    let texture = |format, usage| {
      let mut descriptor = GpuTextureDescriptor::new(format, &iter_to_array([width, height]), usage);
      descriptor.sample_count(Self::SAMPLES);
      device.create_texture(&descriptor)
    };
    let color = texture(format, gpu_texture_usage::RENDER_ATTACHMENT);
    let depth = texture(DEPTH_FORMAT, gpu_texture_usage::RENDER_ATTACHMENT | gpu_texture_usage::TEXTURE_BINDING);
    let mut depth_attachment = GpuRenderPassDepthStencilAttachment::new(&depth.create_view());
    depth_attachment.depth_clear_value(0.).depth_load_op(GpuLoadOp::Clear).depth_store_op(GpuStoreOp::Store);

    let module = device.create_shader_module(&GpuShaderModuleDescriptor::new(include_str!("msaa.wgsl")));
    let mut vertex = GpuVertexState::new(&module);
    vertex.entry_point("vs_main");
    let mut fragment = GpuFragmentState::new(&module, &js_sys::Array::new());
    fragment.entry_point("fs_main");
    let mut descriptor = GpuRenderPipelineDescriptor::new(&"auto".into(), &vertex);
    descriptor.label("MSAA depth copy pipeline").fragment(&fragment).depth_stencil(
      GpuDepthStencilState::new(DEPTH_FORMAT).depth_compare(GpuCompareFunction::Always).depth_write_enabled(true),
    );
    let pipeline = device.create_render_pipeline(&descriptor);
    let group = device.create_bind_group(&GpuBindGroupDescriptor::new(
      &iter_to_array([GpuBindGroupEntry::new(0, &depth.create_view())]),
      &pipeline.get_bind_group_layout(0),
    ));
    Self { color_view: color.create_view(), color, depth, depth_attachment, pipeline, group }
  }

  /// Fills the plain depth buffer behind `to` from this one.
  pub fn copy_depth(&self, encoder: &GpuCommandEncoder, to: &GpuRenderPassDepthStencilAttachment) {
    let mut descriptor = GpuRenderPassDescriptor::new(&js_sys::Array::new());
    descriptor.depth_stencil_attachment(to);
    let pass = encoder.begin_render_pass(&descriptor);
    pass.set_pipeline(&self.pipeline);
    pass.set_bind_group(0, Some(&self.group));
    pass.draw(3);
    pass.end();
  }

  /// Frees its memory now: 32 bytes a pixel is a lot to leave to the garbage
  /// collector while a window's being resized.
  pub fn destroy(&self) {
    self.color.destroy();
    self.depth.destroy();
  }
}
