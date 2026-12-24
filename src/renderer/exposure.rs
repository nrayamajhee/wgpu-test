//! The frame in real light, and how much of it is let in, as eyes do. See [`Eyes`]
//! and [`Exposure`].

use std::cell::Cell;
use std::rc::Rc;

use js_sys::Uint32Array;
use wasm_bindgen::JsValue;
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::{
  gpu_buffer_usage, gpu_map_mode, gpu_texture_usage, GpuBindGroup, GpuBindGroupDescriptor, GpuBindGroupEntry, GpuBuffer,
  GpuBufferBinding, GpuBufferDescriptor, GpuColorTargetState, GpuCommandEncoder, GpuComputePipeline,
  GpuComputePipelineDescriptor, GpuDevice, GpuFilterMode, GpuFragmentState, GpuLoadOp, GpuProgrammableStage, GpuQueue,
  GpuRenderPassColorAttachment, GpuRenderPassDescriptor, GpuRenderPipeline, GpuRenderPipelineDescriptor, GpuSampler,
  GpuSamplerDescriptor, GpuShaderModuleDescriptor, GpuStoreOp, GpuTexture, GpuTextureDescriptor, GpuTextureFormat,
  GpuTextureView, GpuVertexState,
};

use super::as_bytes;
use crate::utils::iter_to_array;

/// Bins of the histogram of the light in view, two to a stop from 2^[`DARKEST`]
/// up. Must match `exposure.wgsl`.
const BINS: usize = 64;
const PER_STOP: f32 = 2.;
const DARKEST: f32 = -20.;

/// Eyes getting used to how bright it is: they close quickly in the light, and
/// open slowly in the dark, but never so far that night looks like day.
#[derive(Clone, Copy, Debug)]
pub(super) struct Eyes {
  /// How much the light is multiplied by to be seen.
  exposure: f32,
  /// Readings left to follow at once.
  settling: u8,
  /// What they're opening or closing to.
  target: f32,
}

impl Default for Eyes {
  fn default() -> Self {
    Self { exposure: Self::DAY, target: Self::DAY, settling: Self::SETTLING }
  }
}

impl Eyes {
  /// Exposure of sunlit ground, tuned for `tone_map` so bright colors keep their
  /// saturation, and how bright (log2) a view of that is.
  const DAY: f32 = 0.6;
  const DAY_LIGHT: f32 = -2.5;
  /// How much of a change in the light they make up for. All of it, and a moonlit
  /// night would look like a gray day.
  const ADAPTS: f32 = 0.6;
  /// Least and most exposure: snow in the sun, and a night with no moon.
  const RANGE: (f32, f32) = (0.3, 120.);
  /// Time (s) over which they get most of the way (63%), closing and opening.
  const TIMES: (f32, f32) = (0.2, 1.4);
  /// Readings on their way when the view changes at once are of the old one.
  const SETTLING: u8 = 4;
  /// Shares of the view, its darkest and its brightest, that don't count: the sun
  /// itself, and black corners.
  const IGNORED: (f32, f32) = (0.1, 0.1);

  /// How bright (log2) the view with histogram `bins` is, on average over the stops:
  /// `None` if there's nothing in it but stars.
  fn brightness(bins: &[u32; BINS]) -> Option<f32> {
    let total: f32 = bins.iter().map(|&n| n as f32).sum();
    let (from, to) = (total * Self::IGNORED.0, total * (1. - Self::IGNORED.1));
    let (mut before, mut sum, mut counted) = (0., 0., 0.);
    for (i, &n) in bins.iter().enumerate() {
      let n = n as f32;
      let inside = ((before + n).min(to) - before.max(from)).max(0.);
      sum += inside * (DARKEST + (i as f32 + 0.5) / PER_STOP);
      counted += inside;
      before += n;
    }
    (counted > 0.).then(|| sum / counted)
  }

  /// Takes a reading of the view, from `in_air` (`0..=1`) inside the air. Out in
  /// space it's always day: something there is always in full sun.
  fn read(&mut self, bins: &[u32; BINS], in_air: f32) {
    let light = Self::brightness(bins).unwrap_or(Self::DAY_LIGHT);
    let wanted = (Self::DAY * ((Self::DAY_LIGHT - light) * Self::ADAPTS).exp2()).clamp(Self::RANGE.0, Self::RANGE.1);
    self.target = Self::DAY * (wanted / Self::DAY).powf(in_air);
    if self.settling > 0 {
      self.settling -= 1;
      self.exposure = self.target;
    }
  }

  /// Gets used to the light for `dt` (s).
  fn adapt(&mut self, dt: f32) {
    let time = if self.target < self.exposure { Self::TIMES.0 } else { Self::TIMES.1 };
    self.exposure *= (self.target / self.exposure).powf(1. - (-dt / time).exp());
  }
}

/// What the scene is drawn into, in real light times the exposure (so it fits
/// 16-bit floats by day and by night), the reading taken of it, and the pass that
/// shows it.
pub(super) struct Exposure {
  eyes: Eyes,
  /// Time (ms) of the last frame.
  last: f64,
  texture: GpuTexture,
  pub view: GpuTextureView,
  uniform: GpuBuffer,
  bins: GpuBuffer,
  readback: GpuBuffer,
  measure: GpuComputePipeline,
  show: GpuRenderPipeline,
  /// The same with the sea's surface in view, apart as it takes longer.
  show_waterline: GpuRenderPipeline,
  sampler: GpuSampler,
  groups: [GpuBindGroup; 3],
  /// The latest reading, and whether one's on its way.
  reading: Rc<Cell<Option<[u32; BINS]>>>,
  pending: Rc<Cell<bool>>,
}

impl Exposure {
  /// Format of the light the scene is drawn in.
  pub const FORMAT: GpuTextureFormat = GpuTextureFormat::Rgba16float;
  /// Offset (bytes) of the waterline in `Drawn` of `exposure.wgsl`, after the exposure.
  const WATERLINE_AT: u32 = 4;
  /// Longest frame (s) to get used to the light in.
  const LONGEST: f64 = 0.1;

  /// For a frame as big as `depth`, shown on a canvas of `format`.
  pub fn new(device: &GpuDevice, format: GpuTextureFormat, depth: &GpuTexture) -> Self {
    let module = device.create_shader_module(&GpuShaderModuleDescriptor::new(concat!(include_str!("tone.wgsl"), include_str!("exposure.wgsl"))));
    let mut stage = GpuProgrammableStage::new(&module);
    stage.entry_point("measure");
    let measure = device.create_compute_pipeline(GpuComputePipelineDescriptor::new(&"auto".into(), &stage).label("Exposure meter pipeline"));
    let mut vertex = GpuVertexState::new(&module);
    vertex.entry_point("vs_main");
    let [show, show_waterline] = ["fs_main", "fs_waterline"].map(|entry| {
      let mut fragment = GpuFragmentState::new(&module, &iter_to_array([GpuColorTargetState::new(format)]));
      fragment.entry_point(entry);
      let mut descriptor = GpuRenderPipelineDescriptor::new(&"auto".into(), &vertex);
      descriptor.label("Tone mapping pipeline").fragment(&fragment);
      device.create_render_pipeline(&descriptor)
    });
    let sampler = device.create_sampler_with_descriptor(
      GpuSamplerDescriptor::new().mag_filter(GpuFilterMode::Linear).min_filter(GpuFilterMode::Linear),
    );
    let buffer = |size: usize, usage| device.create_buffer(&GpuBufferDescriptor::new(size as f64, usage));
    let uniform = buffer(32, gpu_buffer_usage::UNIFORM | gpu_buffer_usage::COPY_DST);
    let bins = buffer(4 * BINS, gpu_buffer_usage::STORAGE | gpu_buffer_usage::COPY_SRC | gpu_buffer_usage::COPY_DST);
    let readback = buffer(4 * BINS, gpu_buffer_usage::MAP_READ | gpu_buffer_usage::COPY_DST);
    let (texture, view, groups) = Self::target(device, depth, &uniform, &bins, &sampler, &measure, [&show, &show_waterline]);
    let (reading, pending) = (Rc::default(), Rc::default());
    Self { eyes: Eyes::default(), last: 0., texture, view, uniform, bins, readback, measure, show, show_waterline, sampler, groups, reading, pending }
  }

  fn target(
    device: &GpuDevice,
    depth: &GpuTexture,
    uniform: &GpuBuffer,
    bins: &GpuBuffer,
    sampler: &GpuSampler,
    measure: &GpuComputePipeline,
    [show, show_waterline]: [&GpuRenderPipeline; 2],
  ) -> (GpuTexture, GpuTextureView, [GpuBindGroup; 3]) {
    let texture = device.create_texture(&GpuTextureDescriptor::new(
      Self::FORMAT,
      &iter_to_array([depth.width(), depth.height()]),
      gpu_texture_usage::RENDER_ATTACHMENT | gpu_texture_usage::TEXTURE_BINDING,
    ));
    let view = texture.create_view();
    let deep = depth.create_view();
    let light = || [GpuBindGroupEntry::new(0, &view), GpuBindGroupEntry::new(1, &GpuBufferBinding::new(uniform)), GpuBindGroupEntry::new(2, &deep)];
    let group = |layout, entries: Vec<GpuBindGroupEntry>| {
      device.create_bind_group(&GpuBindGroupDescriptor::new(&iter_to_array(entries.iter().map(JsValue::from)), layout))
    };
    let mut measured = Vec::from(light());
    measured.push(GpuBindGroupEntry::new(3, &GpuBufferBinding::new(bins)));
    let mut near = Vec::from(light());
    near.push(GpuBindGroupEntry::new(4, sampler));
    let groups = [
      group(&measure.get_bind_group_layout(0), measured),
      group(&show.get_bind_group_layout(0), light().into()),
      group(&show_waterline.get_bind_group_layout(0), near),
    ];
    (texture, view, groups)
  }

  /// Fits the frame to `depth`.
  pub fn fit(&mut self, device: &GpuDevice, depth: &GpuTexture) {
    self.texture.destroy();
    (self.texture, self.view, self.groups) = Self::target(
      device,
      depth,
      &self.uniform,
      &self.bins,
      &self.sampler,
      &self.measure,
      [&self.show, &self.show_waterline],
    );
  }

  /// Follows the next few readings at once: the view's of somewhere else.
  pub fn settle(&mut self) {
    self.eyes.settling = Eyes::SETTLING;
  }

  /// The exposure for a frame drawn at `now` (ms), `in_air` (`0..=1`) inside the air.
  pub fn advance(&mut self, queue: &GpuQueue, now: f64, in_air: f32) -> f32 {
    if let Some(bins) = self.reading.take() {
      self.eyes.read(&bins, in_air);
    }
    self.eyes.adapt(((now - self.last) / 1000.).clamp(0., Self::LONGEST) as f32);
    self.last = now;
    queue.write_buffer_with_u32_and_u8_array(&self.uniform, 0, as_bytes(&[self.eyes.exposure]));
    self.eyes.exposure
  }

  /// Shows the finished frame on `canvas`, with the rim of water along `waterline`
  /// ([`Underwater::waterline`](super::water::Underwater::waterline)), and measures
  /// it if the last reading is back: then [`Self::fetch`] once `encoder`'s work is
  /// under way.
  pub fn show(&self, queue: &GpuQueue, encoder: &GpuCommandEncoder, canvas: &GpuTextureView, waterline: Option<[f32; 5]>) {
    if !self.pending.get() {
      encoder.clear_buffer(&self.bins);
      let pass = encoder.begin_compute_pass();
      pass.set_pipeline(&self.measure);
      pass.set_bind_group(0, Some(&self.groups[0]));
      // The grid of `exposure.wgsl`, in workgroups of 8 × 8.
      pass.dispatch_workgroups_with_workgroup_count_y(16, 9);
      pass.end();
      encoder.copy_buffer_to_buffer_with_u32_and_u32_and_u32(&self.bins, 0, &self.readback, 0, 4 * BINS as u32);
    }
    let attachment = GpuRenderPassColorAttachment::new(GpuLoadOp::Clear, GpuStoreOp::Store, canvas);
    let pass = encoder.begin_render_pass(&GpuRenderPassDescriptor::new(&iter_to_array([JsValue::from(&attachment)])));
    if let Some(line) = waterline {
      queue.write_buffer_with_u32_and_u8_array(&self.uniform, Self::WATERLINE_AT, as_bytes(&line));
      pass.set_pipeline(&self.show_waterline);
      pass.set_bind_group(0, Some(&self.groups[2]));
    } else {
      pass.set_pipeline(&self.show);
      pass.set_bind_group(0, Some(&self.groups[1]));
    }
    pass.draw(3);
    pass.end();
  }

  /// Fetches what [`Self::show`] measured, which is there a frame or two later.
  pub fn fetch(&self) {
    if self.pending.replace(true) {
      return;
    }
    let (buffer, reading, pending) = (self.readback.clone(), self.reading.clone(), self.pending.clone());
    spawn_local(async move {
      if JsFuture::from(buffer.map_async(gpu_map_mode::READ)).await.is_ok() {
        let mut bins = [0; BINS];
        Uint32Array::new(&buffer.get_mapped_range()).copy_to(&mut bins);
        reading.set(Some(bins));
        buffer.unmap();
      }
      pending.set(false);
    });
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  /// The histogram of a view with these shares of it this bright (log2).
  fn view(parts: &[(f32, u32)]) -> [u32; BINS] {
    let mut bins = [0; BINS];
    for &(light, n) in parts {
      bins[((light - DARKEST) * PER_STOP) as usize] += n;
    }
    bins
  }

  #[test]
  fn eyes_open_in_the_dark_slowly_and_only_partway() {
    let shader = include_str!("exposure.wgsl");
    for line in [format!("BINS: u32 = {BINS}u"), format!("PER_STOP: f32 = {PER_STOP:.1}"), format!("DARKEST: f32 = {DARKEST:.1}")] {
      assert!(shader.contains(&line), "{line}");
    }
    let settled = |parts: &[(f32, u32)], in_air: f32| {
      let mut eyes = Eyes::default();
      eyes.read(&view(parts), in_air);
      eyes.exposure
    };
    assert!(include_str!("atmosphere.wgsl").contains(&format!("const DAY_EXPOSURE: f32 = {};", Eyes::DAY)));
    let day = settled(&[(Eyes::DAY_LIGHT, 100)], 1.);
    assert!((day / Eyes::DAY - 1.).abs() < 0.15, "{day}");
    // The sun itself is no reason to close, nor are stars to open.
    assert!((settled(&[(Eyes::DAY_LIGHT, 95), (10., 5)], 1.) / day - 1.).abs() < 0.02);
    assert_eq!(settled(&[], 1.), Eyes::DAY);
    // What's a stop darker still looks darker, down to a night with no moon.
    let seen = |light: f32| settled(&[(light, 100)], 1.) * light.exp2();
    let lights: Vec<f32> = (-19..2).map(|l| seen(l as f32)).collect();
    assert!(lights.windows(2).all(|w| w[0] < w[1]), "{lights:?}");
    assert!((0.02..0.15).contains(&(seen(-10.) / seen(Eyes::DAY_LIGHT))), "moonlight");
    assert!((settled(&[(-10., 100)], 0.) - Eyes::DAY).abs() < 1e-3, "in space it's day");

    // Into a dark hangar and out again.
    let mut eyes = Eyes { settling: 0, ..Eyes::default() };
    let mut wait = |light: f32, seconds: f32| {
      eyes.read(&view(&[(light, 100)]), 1.);
      let from = eyes.exposure;
      (0..(seconds * 60.) as usize).for_each(|_| eyes.adapt(1. / 60.));
      (eyes.exposure / from).ln() / (eyes.target / from).ln()
    };
    assert!((0.4..0.6).contains(&wait(-7., 1.)) && wait(-7., 4.) > 0.9);
    assert!(wait(Eyes::DAY_LIGHT, 0.6) > 0.9);
  }
}
