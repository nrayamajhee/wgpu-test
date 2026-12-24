//! Explicit binding layouts for the pipelines that meshes keep bind groups for.
//!
//! An `"auto"` layout belongs to its one pipeline, and so do bind groups made
//! for it. These are shared, so switching MSAA can replace the pipelines
//! ([`Renderer::set_antialiased`](super::Renderer::set_antialiased)) while the
//! meshes' bind groups stay as they are.

use wasm_bindgen::JsValue;
use web_sys::{
  gpu_shader_stage, GpuBindGroupLayoutDescriptor, GpuBindGroupLayoutEntry, GpuBufferBindingLayout, GpuBufferBindingType,
  GpuDevice, GpuPipelineLayout, GpuPipelineLayoutDescriptor, GpuSamplerBindingLayout, GpuSamplerBindingType,
  GpuTextureBindingLayout, GpuTextureSampleType, GpuTextureViewDimension,
};

use crate::utils::iter_to_array;

/// What a shader binds at a slot.
#[derive(Clone, Copy)]
enum Slot {
  Uniform,
  /// Read-only storage.
  Storage,
  Sampler,
  ShadowSampler,
  Texture(GpuTextureViewDimension),
  /// A flat texture for one stage only, by its flag: each may have 16.
  TextureFor(u32),
  Depth,
  ShadowMaps,
}

/// The layouts, each matching the `@group`s of the shader it's named after.
pub struct Layouts {
  /// `pbr.wgsl`, shaded.
  pub pbr: GpuPipelineLayout,
  /// `pbr.wgsl`, depth only.
  pub depth: GpuPipelineLayout,
  /// `shader_cube.wgsl`.
  pub sky: GpuPipelineLayout,
  /// `water.wgsl`'s own pass, with the frame of `pbr.wgsl`.
  pub water: GpuPipelineLayout,
  /// `wireframe.wgsl`.
  pub wireframe: GpuPipelineLayout,
}

impl Layouts {
  pub fn new(device: &GpuDevice) -> Self {
    use GpuTextureViewDimension::{Cube, N2d, N3d};
    use Slot::{Depth, Sampler, ShadowMaps, ShadowSampler, Storage, Texture, TextureFor, Uniform};
    let layout = |groups: &[&[(u32, Slot)]]| Self::layout(device, groups);
    let flat = Texture(N2d);
    let frame = [
      (0, Uniform), (1, Sampler), (2, Texture(Cube)), (3, ShadowMaps), (4, ShadowSampler), (5, Uniform), (6, Sampler),
      (7, flat), (8, TextureFor(gpu_shader_stage::VERTEX)), (9, flat), (10, Texture(N3d)), (11, Texture(N3d)), (12, flat), (13, Texture(Cube)),
      (14, flat), (15, Texture(Cube)), (16, TextureFor(gpu_shader_stage::FRAGMENT)),
    ];
    let object = [(0, Uniform), (1, Sampler), (2, flat), (3, flat), (4, flat), (5, flat), (6, flat)];
    Self {
      pbr: layout(&[&frame, &object]),
      water: layout(&[&frame, &[(0, Depth)]]),
      depth: layout(&[&[(0, Uniform)], &[(0, Uniform)]]),
      sky: layout(&[
        &[(0, Uniform)],
        &[(0, Sampler), (1, Texture(Cube))],
        &[(0, Uniform), (1, Sampler), (2, flat), (3, flat), (5, flat)],
      ]),
      wireframe: layout(&[&[(0, Uniform)], &[(0, Uniform), (1, Storage), (2, Storage)]]),
    }
  }

  fn layout(device: &GpuDevice, groups: &[&[(u32, Slot)]]) -> GpuPipelineLayout {
    let groups = groups.iter().map(|slots| {
      let entries = iter_to_array(slots.iter().map(|&(binding, slot)| JsValue::from(Self::entry(binding, slot))));
      JsValue::from(device.create_bind_group_layout(&GpuBindGroupLayoutDescriptor::new(&entries)))
    });
    device.create_pipeline_layout(&GpuPipelineLayoutDescriptor::new(&iter_to_array(groups)))
  }

  fn entry(binding: u32, slot: Slot) -> GpuBindGroupLayoutEntry {
    let stages = if let Slot::TextureFor(stage) = slot { stage } else { gpu_shader_stage::VERTEX | gpu_shader_stage::FRAGMENT };
    let mut entry = GpuBindGroupLayoutEntry::new(binding, stages);
    let (mut buffer, mut sampler, mut texture) =
      (GpuBufferBindingLayout::new(), GpuSamplerBindingLayout::new(), GpuTextureBindingLayout::new());
    match slot {
      Slot::Uniform => entry.buffer(buffer.type_(GpuBufferBindingType::Uniform)),
      Slot::Storage => entry.buffer(buffer.type_(GpuBufferBindingType::ReadOnlyStorage)),
      Slot::Sampler => entry.sampler(sampler.type_(GpuSamplerBindingType::Filtering)),
      Slot::ShadowSampler => entry.sampler(sampler.type_(GpuSamplerBindingType::Comparison)),
      Slot::Texture(dimension) => entry.texture(texture.view_dimension(dimension).sample_type(GpuTextureSampleType::Float)),
      Slot::TextureFor(_) => entry.texture(texture.view_dimension(GpuTextureViewDimension::N2d).sample_type(GpuTextureSampleType::Float)),
      Slot::Depth => entry.texture(texture.sample_type(GpuTextureSampleType::Depth)),
      Slot::ShadowMaps => entry
        .texture(texture.view_dimension(GpuTextureViewDimension::N2dArray).sample_type(GpuTextureSampleType::Depth)),
    };
    entry
  }
}
