//! The view from under water: see [`Underwater`], and `water.wgsl`.

use nalgebra::Vector3;
use wasm_bindgen::JsValue;
use web_sys::{
  GpuBindGroup, GpuBindGroupDescriptor, GpuBindGroupEntry, GpuBlendComponent, GpuBlendFactor, GpuBlendState,
  GpuColorTargetState, GpuCommandEncoder, GpuDevice, GpuFragmentState, GpuLoadOp, GpuRenderPassColorAttachment,
  GpuRenderPassDescriptor, GpuRenderPipeline, GpuRenderPipelineDescriptor, GpuShaderModuleDescriptor, GpuStoreOp,
  GpuTexture, GpuTextureFormat, GpuTextureView, GpuVertexState,
};

use super::layouts::Layouts;
use crate::utils::iter_to_array;

/// The sea around an eye that's under it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Underwater {
  /// How deep (m) the eye is.
  depth: f32,
  /// Its color in linear RGB: the share of light that deep water sends back.
  color: [f32; 3],
  /// Where the eye is in each of the two patterns the light under the waves is
  /// made of.
  ripples: [[f32; 3]; 2],
}

impl Underwater {
  /// Size (m) of the piece of the pattern that's repeated: 64 km from the planet's
  /// centre, 32 bits are too coarse for it. Must match `water.wgsl`.
  const REPEAT: f64 = 80.;
  /// How the patterns drift (m/s), each its own way: through the surface more than
  /// along it, wherever on the planet it is, for at least one of them.
  const DRIFT: [[f64; 3]; 2] = [[0.2, 0.2, 0.2], [-0.2, 0.2, -0.2]];

  /// For an eye `at` this offset (m) from the planet's centre, in the planet's own
  /// frame, `depth` (m) under water, `seconds` into the waves.
  pub fn new(at: Vector3<f64>, depth: f32, color: [f32; 3], seconds: f64) -> Self {
    let ripples = Self::DRIFT.map(|drift| (at + Vector3::from(drift) * seconds).map(|x| x.rem_euclid(Self::REPEAT) as f32).into());
    Self { depth, color, ripples }
  }

  /// The last floats of `Frame` in `pbr.wgsl`; zeros out of the water.
  pub(super) fn uniforms(this: Option<Self>) -> [f32; 12] {
    let Some(Self { depth, color: [r, g, b], ripples: [[ax, ay, az], [bx, by, bz]] }) = this else { return [0.; 12] };
    [r, g, b, depth, ax, ay, az, 1., bx, by, bz, 0.]
  }
}

/// The pass that puts the water in front of what's drawn: it's dimmed first, one
/// color more than another, then the water's own light is added.
pub(super) struct Murk {
  pipelines: [GpuRenderPipeline; 2],
  depth: GpuBindGroup,
}

impl Murk {
  /// For a frame of `format` as big as `depth`.
  pub fn new(device: &GpuDevice, layouts: &Layouts, format: GpuTextureFormat, depth: &GpuTexture) -> Self {
    let module = device.create_shader_module(&GpuShaderModuleDescriptor::new(super::PBR_SHADER));
    let pipelines = [("fs_clear", GpuBlendFactor::Zero, GpuBlendFactor::Src), ("fs_glow", GpuBlendFactor::One, GpuBlendFactor::One)].map(
      |(entry, of_new, of_old)| {
        let mut color = GpuBlendComponent::new();
        color.src_factor(of_new).dst_factor(of_old);
        let mut alpha = GpuBlendComponent::new();
        alpha.src_factor(GpuBlendFactor::Zero).dst_factor(GpuBlendFactor::One);
        let mut target = GpuColorTargetState::new(format);
        target.blend(&GpuBlendState::new(&alpha, &color));
        let mut vertex = GpuVertexState::new(&module);
        vertex.entry_point("vs_murk");
        let mut fragment = GpuFragmentState::new(&module, &iter_to_array([target]));
        fragment.entry_point(entry);
        let mut descriptor = GpuRenderPipelineDescriptor::new(&JsValue::from(&layouts.water), &vertex);
        descriptor.label("Underwater pipeline").fragment(&fragment);
        device.create_render_pipeline(&descriptor)
      },
    );
    let depth = Self::group(device, &pipelines[0], depth);
    Self { pipelines, depth }
  }

  fn group(device: &GpuDevice, pipeline: &GpuRenderPipeline, depth: &GpuTexture) -> GpuBindGroup {
    let entry = GpuBindGroupEntry::new(0, &depth.create_view());
    device.create_bind_group(&GpuBindGroupDescriptor::new(&iter_to_array([JsValue::from(&entry)]), &pipeline.get_bind_group_layout(1)))
  }

  /// Fits it to `depth`.
  pub fn fit(&mut self, device: &GpuDevice, depth: &GpuTexture) {
    self.depth = Self::group(device, &self.pipelines[0], depth);
  }

  /// Draws it over `view`, with `frame` as the PBR shader has it.
  pub fn draw(&self, encoder: &GpuCommandEncoder, view: &GpuTextureView, frame: &GpuBindGroup) {
    let attachment = GpuRenderPassColorAttachment::new(GpuLoadOp::Load, GpuStoreOp::Store, view);
    let pass = encoder.begin_render_pass(&GpuRenderPassDescriptor::new(&iter_to_array([JsValue::from(&attachment)])));
    pass.set_bind_group(0, Some(frame));
    pass.set_bind_group(1, Some(&self.depth));
    for pipeline in &self.pipelines {
      pass.set_pipeline(pipeline);
      pass.draw(3);
    }
    pass.end();
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn ripples_repeat_without_a_seam_and_drift_smoothly() {
    let shader = include_str!("water.wgsl");
    assert!(shader.contains(&format!("const REPEAT: f32 = {:.1};", Underwater::REPEAT)));
    assert!(shader.contains(&format!("const NEAR_PLANE: f32 = {};", super::super::Viewport::NEAR)));
    let (_, ripples) = shader.split_once("const RIPPLES: vec2<f32> = vec2(").unwrap();
    for scale in ripples.split_once(')').unwrap().0.split(", ") {
      let cells = scale.parse::<f64>().unwrap() * Underwater::REPEAT;
      assert!((cells - cells.round()).abs() < 1e-9, "{cells} cells don't tile");
    }

    let at = |x: f64, seconds: f64| Underwater::new(Vector3::new(x, 63_700., 12.), 0., [0.; 3], seconds).ripples;
    let apart = |a: [[f32; 3]; 2], b: [[f32; 3]; 2]| {
      let off = |a: f32, b: f32| (a - b).abs().min(Underwater::REPEAT as f32 - (a - b).abs());
      a.iter().flatten().zip(b.iter().flatten()).map(|(a, b)| off(*a, *b)).fold(0., f32::max)
    };
    assert!(at(-5., 1e5).iter().flatten().all(|x| (0. ..=80.).contains(x)));
    // A step of 1 cm, or a frame, moves it that much, even after a day.
    assert!((apart(at(79.995, 86_400.), at(80.005, 86_400.)) - 0.01).abs() < 1e-3);
    assert!(apart(at(0., 86_400.), at(0., 86_400. + 1. / 60.)) < 0.01);
  }
}
