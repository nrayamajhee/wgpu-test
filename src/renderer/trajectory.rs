//! The shuttle's predicted path, drawn over the world: see [`Trajectory`] and
//! `trajectory.wgsl`.

use nalgebra::Vector3;
use wasm_bindgen::JsValue;
use web_sys::{
  gpu_buffer_usage, GpuBindGroup, GpuBindGroupDescriptor, GpuBindGroupEntry, GpuBlendComponent, GpuBlendFactor,
  GpuBlendOperation, GpuBlendState, GpuBuffer, GpuBufferBinding, GpuBufferDescriptor, GpuColorTargetState,
  GpuCompareFunction, GpuDepthStencilState, GpuDevice, GpuFragmentState, GpuPrimitiveState, GpuPrimitiveTopology,
  GpuCommandEncoder, GpuLoadOp, GpuQueue, GpuRenderPassColorAttachment, GpuRenderPassDepthStencilAttachment,
  GpuRenderPassDescriptor, GpuRenderPipeline, GpuRenderPipelineDescriptor, GpuShaderModule, GpuShaderModuleDescriptor,
  GpuStoreOp, GpuTexture, GpuTextureFormat, GpuTextureView, GpuVertexState,
};

use super::{as_bytes, EyeView, DEPTH_FORMAT};
use crate::utils::iter_to_array;

/// Maximum line segments uploaded per frame; excess segments are truncated.
const MAX_SEGMENTS: usize = 4096;
/// Maximum round markers uploaded per frame; excess markers are truncated.
const MAX_MARKS: usize = 16;
/// Floats per segment (`Segment` in `trajectory.wgsl`: two `vec4` endpoints and RGBA color).
const SEGMENT_FLOATS: usize = 12;
/// Floats per marker (`Mark` in `trajectory.wgsl`: `vec4(position, diameter)` and RGBA color).
const MARK_FLOATS: usize = 8;
/// Screen-space line width (px).
const WIDTH: f32 = 3.;

/// Lines and markers to draw, in world positions (m); see
/// [`Renderer::set_trajectory`](super::Renderer::set_trajectory).
#[derive(Clone, Debug, Default)]
pub struct TrajectoryLines {
  /// Polylines in world coordinates (m), each paired with a linear RGBA color.
  pub lines: Vec<(Vec<Vector3<f64>>, [f32; 4])>,
  /// Point markers: `(world position (m), diameter (px), linear RGBA color)`.
  pub marks: Vec<(Vector3<f64>, f32, [f32; 4])>,
}

/// Draws [`TrajectoryLines`]: constant-width lines and round markers, depth
/// tested and alpha-blended over the finished frame, clouds and all.
pub struct Trajectory {
  /// Render pipeline for screen-space line quads (`vs_line` / `fs_line`).
  line: GpuRenderPipeline,
  /// Render pipeline for round marker quads (`vs_mark` / `fs_mark`).
  mark: GpuRenderPipeline,
  /// Screen uniform buffer (`[width, height, line_width, fade_distance]`).
  uniform: GpuBuffer,
  /// Storage buffer holding up to [`MAX_SEGMENTS`] eye-relative segments.
  segments: GpuBuffer,
  /// Storage buffer holding up to [`MAX_MARKS`] eye-relative markers.
  marks: GpuBuffer,
  /// Bind groups `[line_frame, line_own, mark_frame, mark_own]`, created by [`Self::bind`].
  groups: Option<[GpuBindGroup; 4]>,
  /// Polylines and markers to draw, in world coordinates (m).
  shown: TrajectoryLines,
  /// `(segments, marks)` uploaded for the current frame.
  counts: (u32, u32),
}

impl Trajectory {
  /// Allocates line/marker pipelines and storage buffers for a canvas in `format`.
  pub fn new(device: &GpuDevice, format: GpuTextureFormat) -> Self {
    let buffer = |size: usize, usage: u32| device.create_buffer(&GpuBufferDescriptor::new(size as f64, usage));
    let storage = gpu_buffer_usage::STORAGE | gpu_buffer_usage::COPY_DST;
    let module = device.create_shader_module(&GpuShaderModuleDescriptor::new(include_str!("trajectory.wgsl")));
    Self {
      line: Self::pipeline(device, &module, "line", format),
      mark: Self::pipeline(device, &module, "mark", format),
      uniform: buffer(16, gpu_buffer_usage::UNIFORM | gpu_buffer_usage::COPY_DST),
      segments: buffer(MAX_SEGMENTS * SEGMENT_FLOATS * 4, storage),
      marks: buffer(MAX_MARKS * MARK_FLOATS * 4, storage),
      groups: None,
      shown: TrajectoryLines::default(),
      counts: (0, 0),
    }
  }

  /// A pipeline drawing with `vs_{kind}` and `fs_{kind}`: blended, depth
  /// tested but not written.
  fn pipeline(device: &GpuDevice, module: &GpuShaderModule, kind: &str, format: GpuTextureFormat) -> GpuRenderPipeline {
    let mut vertex = GpuVertexState::new(module);
    vertex.entry_point(&format!("vs_{kind}"));
    let mut color = GpuBlendComponent::new();
    color
      .src_factor(GpuBlendFactor::SrcAlpha)
      .dst_factor(GpuBlendFactor::OneMinusSrcAlpha)
      .operation(GpuBlendOperation::Add);
    let mut alpha = GpuBlendComponent::new();
    alpha.src_factor(GpuBlendFactor::One).dst_factor(GpuBlendFactor::OneMinusSrcAlpha).operation(GpuBlendOperation::Add);
    let mut target = GpuColorTargetState::new(format);
    target.blend(&GpuBlendState::new(&alpha, &color));
    let mut fragment = GpuFragmentState::new(module, &iter_to_array([target]));
    fragment.entry_point(&format!("fs_{kind}"));
    let mut descriptor = GpuRenderPipelineDescriptor::new(&"auto".into(), &vertex);
    descriptor
      .label(&format!("Trajectory {kind} pipeline"))
      .fragment(&fragment)
      .primitive(GpuPrimitiveState::new().topology(GpuPrimitiveTopology::TriangleList))
      .depth_stencil(
        GpuDepthStencilState::new(DEPTH_FORMAT)
          .depth_compare(GpuCompareFunction::GreaterEqual)
          .depth_write_enabled(false),
      );
    device.create_render_pipeline(&descriptor)
  }

  /// Binds the frame uniforms (the leading view-projection) from `frame`.
  pub fn bind(&mut self, device: &GpuDevice, frame: &GpuBuffer) {
    let group = |pipeline: &GpuRenderPipeline, index: u32, entries: &[GpuBindGroupEntry]| {
      device.create_bind_group(&GpuBindGroupDescriptor::new(
        &iter_to_array(entries.iter().map(JsValue::from)),
        &pipeline.get_bind_group_layout(index),
      ))
    };
    let frame_entry = [GpuBindGroupEntry::new(0, &GpuBufferBinding::new(frame))];
    let own = [
      GpuBindGroupEntry::new(0, &GpuBufferBinding::new(&self.uniform)),
      GpuBindGroupEntry::new(1, &GpuBufferBinding::new(&self.segments)),
      GpuBindGroupEntry::new(2, &GpuBufferBinding::new(&self.marks)),
    ];
    // "auto" layouts hold only what each entry point reads.
    let line_own = [own[0].clone(), own[1].clone()];
    let mark_own = [own[0].clone(), own[2].clone()];
    self.groups = Some([
      group(&self.line, 0, &frame_entry),
      group(&self.line, 1, &line_own),
      group(&self.mark, 0, &frame_entry),
      group(&self.mark, 1, &mark_own),
    ]);
  }

  /// Draws `lines` from now on; empty draws nothing.
  pub fn set(&mut self, lines: TrajectoryLines) {
    self.shown = lines;
  }

  /// Uploads eye-relative segments, markers, and screen uniforms for `view` on
  /// a `size`-pixel canvas (lines fade over at least 2 km or the farthest segment
  /// start).
  pub fn prepare(&mut self, queue: &GpuQueue, view: &EyeView, size: (u32, u32)) {
    let near = |p: &Vector3<f64>| (p - view.origin).cast::<f32>();
    let mut segments = Vec::new();
    let mut farthest = 1f32;
    'lines: for (points, color) in &self.shown.lines {
      for pair in points.windows(2) {
        if segments.len() >= MAX_SEGMENTS * SEGMENT_FLOATS {
          break 'lines;
        }
        let (a, b) = (near(&pair[0]), near(&pair[1]));
        farthest = farthest.max(a.norm());
        segments.extend([a.x, a.y, a.z, 0., b.x, b.y, b.z, 0.]);
        segments.extend(color);
      }
    }
    let mut marks = Vec::new();
    for (at, size, color) in self.shown.marks.iter().take(MAX_MARKS) {
      let at = near(at);
      marks.extend([at.x, at.y, at.z, *size]);
      marks.extend(color);
    }
    self.counts = ((segments.len() / SEGMENT_FLOATS) as u32, (marks.len() / MARK_FLOATS) as u32);
    if !segments.is_empty() {
      queue.write_buffer_with_u32_and_u8_array(&self.segments, 0, as_bytes(&segments));
    }
    if !marks.is_empty() {
      queue.write_buffer_with_u32_and_u8_array(&self.marks, 0, as_bytes(&marks));
    }
    // Lines fade beyond about the farthest point's distance.
    let uniform = [size.0 as f32, size.1 as f32, WIDTH, farthest.max(2_000.)];
    queue.write_buffer_with_u32_and_u8_array(&self.uniform, 0, as_bytes(&uniform));
  }

  /// Draws the uploaded lines, then markers, over `target`, the canvas, where nothing
  /// in the frame's `depth` is before them; no-op before [`Self::bind`] or when empty.
  pub fn draw(&self, encoder: &GpuCommandEncoder, target: &GpuTextureView, depth: &GpuTexture) {
    let (Some(groups), (segments, marks)) = (&self.groups, self.counts) else { return };
    if segments + marks == 0 {
      return;
    }
    let attachment = GpuRenderPassColorAttachment::new(GpuLoadOp::Load, GpuStoreOp::Store, target);
    let mut descriptor = GpuRenderPassDescriptor::new(&iter_to_array([JsValue::from(&attachment)]));
    descriptor.depth_stencil_attachment(&GpuRenderPassDepthStencilAttachment::new(&depth.create_view()).depth_read_only(true));
    let pass = encoder.begin_render_pass(&descriptor);
    if segments > 0 {
      pass.set_pipeline(&self.line);
      pass.set_bind_group(0, Some(&groups[0]));
      pass.set_bind_group(1, Some(&groups[1]));
      pass.draw(segments * 6);
    }
    if marks > 0 {
      pass.set_pipeline(&self.mark);
      pass.set_bind_group(0, Some(&groups[2]));
      pass.set_bind_group(1, Some(&groups[3]));
      pass.draw(marks * 6);
    }
    pass.end();
  }
}
