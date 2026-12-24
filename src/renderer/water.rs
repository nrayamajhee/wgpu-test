//! The view from under water: see [`Underwater`], and `water.wgsl`.

use nalgebra::Vector3;
use wasm_bindgen::JsValue;
use web_sys::{
  GpuBindGroup, GpuBindGroupDescriptor, GpuBindGroupEntry, GpuBlendComponent, GpuBlendFactor, GpuBlendState,
  GpuColorTargetState, GpuCommandEncoder, GpuDevice, GpuFragmentState, GpuLoadOp, GpuRenderPassColorAttachment,
  GpuRenderPassDescriptor, GpuRenderPipeline, GpuRenderPipelineDescriptor, GpuShaderModuleDescriptor, GpuStoreOp,
  GpuTexture, GpuTextureFormat, GpuTextureView, GpuVertexState,
};

use super::caustics::Caustics;
use super::layouts::Layouts;
use super::shadows::CameraFrustum;
use super::Viewport;
use crate::utils::iter_to_array;

/// The sea around an eye that's under it, or at its surface: there each pixel is
/// under water or not by where its own view starts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Underwater {
  /// How deep (m) the eye is; just above the surface it's less than 0.
  depth: f32,
  /// Way the surface by the eye faces, in the world.
  facing: [f32; 3],
  /// Its color in linear RGB: the share of light that deep water sends back.
  color: [f32; 3],
  /// Where the eye is, from the planet's centre in its own frame (m).
  pub(super) at: Vector3<f64>,
  /// How far into the waves it is (s).
  pub(super) seconds: f64,
}

impl Underwater {
  /// How far (m) from the eye the surface can be and still cross the view: that of
  /// the near plane's corners, on a screen up to 3.8 times as wide as high.
  pub const REACH: f32 = 0.3;

  /// For an eye `at` this offset (m) from the planet's centre, in the planet's own
  /// frame, `depth` (m) under a surface that's `facing` this way in the world,
  /// `seconds` into the waves.
  pub fn new(at: Vector3<f64>, depth: f32, facing: Vector3<f32>, color: [f32; 3], seconds: f64) -> Self {
    Self { depth, facing: facing.into(), color, at, seconds }
  }

  /// Whether light that the waves gathered can be in view.
  pub(super) fn shows_caustics(&self) -> bool {
    Caustics::shows(self.depth)
  }

  /// Whether the eye itself is under water.
  pub(super) fn is_below(&self) -> bool {
    self.depth > 0.
  }

  /// Whether the surface may cross the view.
  pub(super) fn is_split(&self) -> bool {
    self.depth.abs() < Self::REACH
  }

  /// Where the surface crosses the canvas of `size` pixels, if it does: from
  /// `at` on as `Drawn` in `exposure.wgsl` has it.
  pub(super) fn waterline(&self, view: &CameraFrustum, size: (u32, u32)) -> Option<[f32; 5]> {
    /// Height of the rim of water on the lens, as a share of the canvas's, and at
    /// least (px).
    const RIM: f32 = 0.028;
    const THINNEST: f32 = 4.;
    /// How level the view may get with the surface before the rim fades: looking
    /// straight down or up a wave takes the line across all of it at once.
    const STEEP: f32 = 0.25;
    let (width, height) = (size.0 as f32, size.1 as f32);
    let facing = Vector3::from(self.facing);
    let near = Viewport::NEAR as f32;
    let up = view.right.cross(&view.forward).dot(&facing) * view.tan_half_fov;
    let right = view.right.dot(&facing) * view.tan_half_fov * view.aspect;
    // How deep (m) the near plane is, `wet_at` in `water.wgsl`: at the canvas's top
    // left, and how much more so a pixel to the right or down.
    let corner = self.depth - near * (view.forward.dot(&facing) - right + up);
    let (x, y) = (-2. * near * right / width, 2. * near * up / height);
    let steepest = x.hypot(y);
    if steepest <= 1e-9 {
      return None;
    }
    let [x, y, at] = [x, y, corner].map(|v| v / steepest);
    let rim = (RIM * height).max(THINNEST);
    let (least, most) = (at + (x * width).min(0.) + (y * height).min(0.), at + (x * width).max(0.) + (y * height).max(0.));
    let upright = steepest * height / (2. * near * view.tan_half_fov);
    (least < rim && most > -1.).then(|| [at, x, y, rim, (upright / STEEP).min(1.)])
  }

  /// The last floats of `Frame` in `pbr.wgsl`, `web` being [`Caustics::axes`]; zeros out
  /// of the water.
  pub(super) fn uniforms(this: Option<Self>, web: [f32; 8]) -> [f32; 16] {
    let Some(Self { depth, facing: [x, y, z], color: [r, g, b], .. }) = this else { return [0.; 16] };
    let [ax, ay, az, au, bx, by, bz, bv] = web;
    [r, g, b, depth, ax, ay, az, au, bx, by, bz, bv, x, y, z, 0.]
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
  fn the_waterline_is_where_the_near_plane_meets_the_surface() {
    let (size, tan) = ((1600, 900), 0.7265);
    let half = Viewport::NEAR as f32 * tan; // of the near plane's height
    let line = |depth: f32, roll: f32, pitch: f32| {
      let turned = nalgebra::Rotation3::from_euler_angles(pitch, 0., roll);
      let view = CameraFrustum {
        eye: nalgebra::Point3::origin(),
        forward: turned * -Vector3::z(),
        right: turned * Vector3::x(),
        tan_half_fov: tan,
        aspect: 16. / 9.,
      };
      Underwater::new(Vector3::zeros(), depth, Vector3::y(), [0.; 3], 0.).waterline(&view, size)
    };
    let under = |[at, x, y, ..]: [f32; 5], px: f32, py: f32| px * x + py * y + at;
    let level = line(0., 0., 0.).unwrap();
    assert!(under(level, 800., 450.).abs() < 1e-2 && (under(level, 0., 460.) - 10.).abs() < 1e-2 && level[4] == 1.);
    // Deeper, it's higher up; rolled, it still goes through the middle, in pixels.
    assert!(under(line(half / 2., 0., 0.).unwrap(), 800., 225.).abs() < 1e-2);
    let rolled = line(0., 0.6, 0.).unwrap();
    assert!(under(rolled, 800., 450.).abs() < 1e-2 && (rolled[1].hypot(rolled[2]) - 1.).abs() < 1e-5);
    // Off the canvas there's none, but its rim's still there just above the top.
    assert!(line(half * 1.01, 0., 0.).is_some() && line(half * 1.2, 0., 0.).is_none() && line(-half * 1.01, 0., 0.).is_none());
    assert!(line(0.1, 0., -1.5).is_none_or(|l| l[4] < 0.5), "fades looking straight down");
  }

  #[test]
  fn the_near_plane_is_where_the_shader_has_it() {
    assert!(include_str!("water.wgsl").contains(&format!("const NEAR_PLANE: f32 = {};", super::super::Viewport::NEAR)));
  }
}
