//! Moving a mesh's vertices with its bones on the GPU. See [`Skin`].

use std::cell::RefCell;

use nalgebra::Matrix4;
use web_sys::{
  gpu_buffer_usage, GpuBindGroup, GpuBindGroupEntry, GpuBuffer, GpuBufferBinding,
  GpuBufferDescriptor, GpuComputePassEncoder, GpuComputePipeline, GpuComputePipelineDescriptor,
  GpuDevice, GpuProgrammableStage, GpuQueue, GpuShaderModuleDescriptor,
};

use super::as_bytes;
use crate::renderer::rig::Binding;
use crate::renderer::Renderer;

/// Vertices per workgroup; must match `skin.wgsl`.
const WORKGROUP: u32 = 64;

/// A skinned mesh's joints on the GPU.
///
/// A compute pass (`skin.wgsl`) transforms rest-pose positions, normals, and
/// tangents into the mesh's vertex buffer before any render pass draws it.
pub struct Skin {
  /// Bone indices into the rig's pose slice, one per joint.
  joints: Vec<usize>,
  /// Mesh-to-bone inverse bind matrix per joint (same order as `joints`).
  inverse_bind: Vec<Matrix4<f32>>,
  /// Storage buffer holding one `mat4x4<f32>` (`bone * inverse_bind`) per joint.
  buffer: GpuBuffer,
  /// Bind group wiring joints, vertex influences, source vertices, and target buffer.
  bind_group: GpuBindGroup,
  /// Compute workgroups needed to cover every vertex.
  workgroups: u32,
  /// Flattened joint matrices queued by [`Self::set_pose`], not yet uploaded.
  pending: RefCell<Option<Vec<f32>>>,
}

impl Skin {
  /// The compute pipeline shared by every skinned mesh.
  pub fn pipeline(device: &GpuDevice) -> GpuComputePipeline {
    let module = device.create_shader_module(&GpuShaderModuleDescriptor::new(include_str!("skin.wgsl")));
    let mut stage = GpuProgrammableStage::new(&module);
    stage.entry_point("main");
    let mut descriptor = GpuComputePipelineDescriptor::new(&"auto".into(), &stage);
    descriptor.label("Skinning pipeline");
    device.create_compute_pipeline(&descriptor)
  }

  /// Creates skinning state posing interleaved PBR vertices `source` into
  /// `target`, a `STORAGE` vertex buffer of the same size already holding
  /// `source` (attributes past tangent xyz are left untouched by `skin.wgsl`).
  pub fn new(renderer: &Renderer, binding: Binding, source: &[f32], target: &GpuBuffer) -> Self {
    let buffer = renderer.device().create_buffer(&GpuBufferDescriptor::new(
      (binding.joints.len() * 64) as f64,
      gpu_buffer_usage::STORAGE | gpu_buffer_usage::COPY_DST,
    ));
    // Four `u32` joints then four `f32` weights a vertex, sent as raw bits.
    let influences: Vec<f32> = binding
      .vertex_joints
      .iter()
      .zip(&binding.vertex_weights)
      .flat_map(|(j, w)| j.map(|j| f32::from_bits(j as u32)).into_iter().chain(*w))
      .collect();
    let influences = renderer.create_buffer(&influences);
    let source = renderer.create_buffer(source);
    let entries = [&buffer, &influences, &source, target];
    let bind_group = renderer.create_bind_group(
      &renderer.skin_pipeline().get_bind_group_layout(0),
      &entries
        .iter()
        .enumerate()
        .map(|(i, b)| GpuBindGroupEntry::new(i as u32, &GpuBufferBinding::new(b)))
        .collect::<Vec<_>>(),
    );
    Self {
      workgroups: (binding.vertex_joints.len() as u32).div_ceil(WORKGROUP),
      joints: binding.joints,
      inverse_bind: binding.inverse_bind,
      buffer,
      bind_group,
      pending: RefCell::new(None),
    }
  }

  /// Takes the pose `bones` (a model-space matrix per bone of the
  /// [`Rig`](crate::renderer::Rig)) from the next frame on.
  pub fn set_pose(&self, bones: &[Matrix4<f32>]) {
    let matrices = self
      .joints
      .iter()
      .zip(&self.inverse_bind)
      .flat_map(|(joint, inverse)| <[f32; 16]>::try_from((bones[*joint] * inverse).as_slice()).unwrap_or([0.; 16]))
      .collect();
    *self.pending.borrow_mut() = Some(matrices);
  }

  /// Whether a new pose waits for [`Self::dispatch`].
  pub fn is_stale(&self) -> bool {
    self.pending.borrow().is_some()
  }

  /// Uploads the pending pose and dispatches vertex skinning into `pass` (with
  /// [`Self::pipeline`] bound); no-op if no new pose is pending.
  pub fn dispatch(&self, queue: &GpuQueue, pass: &GpuComputePassEncoder) {
    if let Some(matrices) = self.pending.borrow_mut().take() {
      queue.write_buffer_with_u32_and_u8_array(&self.buffer, 0, as_bytes(&matrices));
      pass.set_bind_group(0, Some(&self.bind_group));
      pass.dispatch_workgroups(self.workgroups);
    }
  }
}
