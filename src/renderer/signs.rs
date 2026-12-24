//! Key prompts and names standing in the world, such as "F Enter" over the car: see
//! [`Signs`] and `signs.wgsl`.

use nalgebra::Vector3;
use wasm_bindgen::JsValue;
use web_sys::{
  gpu_buffer_usage, GpuCommandEncoder, GpuLoadOp, GpuRenderPassColorAttachment, GpuRenderPassDescriptor, GpuStoreOp, GpuTextureView, GpuBindGroup, GpuBindGroupDescriptor, GpuBindGroupEntry, GpuBlendComponent,
  GpuBlendFactor, GpuBlendOperation, GpuBlendState, GpuBuffer, GpuBufferBinding, GpuBufferDescriptor, GpuColorTargetState,
  GpuDevice, GpuFilterMode, GpuFragmentState, GpuMipmapFilterMode,
  GpuPrimitiveState, GpuPrimitiveTopology, GpuQueue, GpuRenderPipeline, GpuRenderPipelineDescriptor,
  GpuSamplerDescriptor, GpuShaderModuleDescriptor, GpuTextureFormat, GpuVertexState,
};

use super::font::Font;
use super::{as_bytes, EyeView, Mipmapper};
use crate::utils::iter_to_array;

/// Most letters and keys drawn at once; the rest are left out.
const MAX_QUADS: usize = 256;
/// Floats per letter or key (`Quad` in `signs.wgsl`: four `vec4`s).
const QUAD_FLOATS: usize = 16;

/// A prompt in the world: lines each of a white key with its letter cut out, and
/// what it does; or lines of a name, with no keys.
#[derive(Clone, Debug)]
pub struct Sign {
  pub lines: Vec<(Option<char>, String)>,
  /// Where the middle of its last line is (world, m).
  pub at: Vector3<f64>,
  /// Directions of its text and of its top: across the view and up it.
  pub right: Vector3<f64>,
  pub up: Vector3<f64>,
  /// Size (m) of a key.
  pub size: f64,
  /// How opaque it is (`0..=1`).
  pub opacity: f64,
}

impl Sign {
  /// Sizes in keys: of the picture of a key with its shadow, from one line to the
  /// next, between key and label, and of an em of the label and of the key's
  /// letter alike.
  const KEY: f64 = 1.25;
  const LINE: f64 = 1.3;
  const GAP: f64 = 0.3;
  pub const TEXT: f64 = 0.76;

  /// Its letters and keys, seen from `eye`, as `signs.wgsl` takes them.
  fn quads(&self, font: &Font, eye: Vector3<f64>) -> Vec<f32> {
    let texts: Vec<_> = self.lines.iter().map(|(_, label)| font.lay_out(label)).collect();
    let widest = texts.iter().map(|(_, width)| *width).fold(0., f64::max) * Self::TEXT;
    // The keys are in line, with the longest line in the middle. Without one, each
    // line is in the middle.
    let left = -(1. + Self::GAP + widest) / 2.;
    let mut data = Vec::new();
    // A square `size` wide with its left at `x` and its middle `y` up, in keys.
    let mut square = |x: f64, y: f64, size: f64, widths: (f64, f64), cell: [f32; 4]| {
      let corner = self.at - eye + (self.right * x + self.up * (y + size / 2.)) * self.size;
      let (across, down) = (self.right * size * self.size, -self.up * size * self.size);
      for (v, w) in [(corner, self.opacity), (across, widths.0), (down, widths.1)] {
        data.extend([v.x as f32, v.y as f32, v.z as f32, w as f32]);
      }
      data.extend(cell);
    };
    for (i, ((key, _), (glyphs, width))) in self.lines.iter().zip(&texts).enumerate() {
      let y = (self.lines.len() - 1 - i) as f64 * Self::LINE;
      let start = if key.is_some() { left + 1. + Self::GAP } else { -width * Self::TEXT / 2. };
      if let Some(key) = key {
        square(left + (1. - Self::KEY) / 2., y, Self::KEY, (Self::KEY, Font::CELL_SIZE * Self::TEXT), font.centered(*key));
      }
      for glyph in glyphs {
        square(start + glyph.left * Self::TEXT, y, Font::CELL_SIZE * Self::TEXT, (0., 0.), glyph.cell);
      }
    }
    data
  }
}

/// Draws the [`Sign`]s over everything else, clouds too: they stand among big things
/// that would hide them. That's straight into the canvas, as letters have smooth edges
/// without more samples.
pub struct Signs {
  pipeline: GpuRenderPipeline,
  buffer: GpuBuffer,
  /// The frame's uniforms, then the signs' own.
  groups: [GpuBindGroup; 2],
  font: Font,
  shown: Vec<Sign>,
  /// Letters and keys uploaded for the frame.
  count: u32,
}

impl Signs {
  pub fn new(device: &GpuDevice, mipmapper: &Mipmapper, format: GpuTextureFormat, frame: &GpuBuffer) -> Result<Self, JsValue> {
    let module = device.create_shader_module(&GpuShaderModuleDescriptor::new(include_str!("signs.wgsl")));
    let mut vertex = GpuVertexState::new(&module);
    vertex.entry_point("vs_main");
    let blend = |from| {
      let mut part = GpuBlendComponent::new();
      part.src_factor(from).dst_factor(GpuBlendFactor::OneMinusSrcAlpha).operation(GpuBlendOperation::Add);
      part
    };
    let mut target = GpuColorTargetState::new(format);
    target.blend(&GpuBlendState::new(&blend(GpuBlendFactor::One), &blend(GpuBlendFactor::SrcAlpha)));
    let mut fragment = GpuFragmentState::new(&module, &iter_to_array([target]));
    fragment.entry_point("fs_main");
    let mut descriptor = GpuRenderPipelineDescriptor::new(&"auto".into(), &vertex);
    descriptor
      .label("Signs pipeline")
      .fragment(&fragment)
      .primitive(GpuPrimitiveState::new().topology(GpuPrimitiveTopology::TriangleList));
    let pipeline = device.create_render_pipeline(&descriptor);
    let buffer = device.create_buffer(&GpuBufferDescriptor::new(
      (MAX_QUADS * QUAD_FLOATS * 4) as f64,
      gpu_buffer_usage::STORAGE | gpu_buffer_usage::COPY_DST,
    ));
    let font = Font::new(device, mipmapper)?;
    let sampler = device.create_sampler_with_descriptor(
      GpuSamplerDescriptor::new()
        .mag_filter(GpuFilterMode::Linear)
        .min_filter(GpuFilterMode::Linear)
        .mipmap_filter(GpuMipmapFilterMode::Linear),
    );
    let group = |index: u32, entries: &[GpuBindGroupEntry]| {
      device.create_bind_group(&GpuBindGroupDescriptor::new(
        &iter_to_array(entries.iter().map(JsValue::from)),
        &pipeline.get_bind_group_layout(index),
      ))
    };
    let groups = [
      group(0, &[GpuBindGroupEntry::new(0, &GpuBufferBinding::new(frame))]),
      group(1, &[
        GpuBindGroupEntry::new(0, &GpuBufferBinding::new(&buffer)),
        GpuBindGroupEntry::new(1, &font.texture.create_view()),
        GpuBindGroupEntry::new(2, &sampler),
      ]),
    ];
    Ok(Self { pipeline, buffer, groups, font, shown: Vec::new(), count: 0 })
  }

  /// Draws `signs` from now on; none draws nothing.
  pub fn set(&mut self, signs: Vec<Sign>) {
    self.shown = signs;
  }

  /// Uploads them as seen from `view`.
  pub fn prepare(&mut self, queue: &GpuQueue, view: &EyeView) {
    let mut data: Vec<f32> = self.shown.iter().flat_map(|sign| sign.quads(&self.font, view.origin)).collect();
    data.truncate(MAX_QUADS * QUAD_FLOATS);
    self.count = (data.len() / QUAD_FLOATS) as u32;
    if self.count > 0 {
      queue.write_buffer_with_u32_and_u8_array(&self.buffer, 0, as_bytes(&data));
    }
  }

  /// Draws them over `target`, the canvas.
  pub fn draw(&self, encoder: &GpuCommandEncoder, target: &GpuTextureView) {
    if self.count == 0 {
      return;
    }
    let attachment = GpuRenderPassColorAttachment::new(GpuLoadOp::Load, GpuStoreOp::Store, target);
    let pass = encoder.begin_render_pass(&GpuRenderPassDescriptor::new(&iter_to_array([JsValue::from(&attachment)])));
    pass.set_pipeline(&self.pipeline);
    pass.set_bind_group(0, Some(&self.groups[0]));
    pass.set_bind_group(1, Some(&self.groups[1]));
    pass.draw(self.count * 6);
    pass.end();
  }
}
