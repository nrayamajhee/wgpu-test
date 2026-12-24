//! The light that waves gather under water: see [`Caustics`], and `caustics.wgsl`.

use nalgebra::{UnitQuaternion, Vector3};
use wasm_bindgen::JsValue;
use web_sys::{
  gpu_buffer_usage, gpu_texture_usage, GpuAddressMode, GpuBindGroup, GpuBindGroupDescriptor, GpuBindGroupEntry, GpuBlendComponent,
  GpuBlendFactor, GpuBlendState, GpuBuffer, GpuBufferBinding, GpuBufferDescriptor, GpuColorTargetState, GpuCommandEncoder,
  GpuDevice, GpuFilterMode, GpuFragmentState, GpuIndexFormat, GpuLoadOp, GpuQueue, GpuRenderPassColorAttachment,
  GpuRenderPassDescriptor, GpuRenderPipeline, GpuRenderPipelineDescriptor, GpuSamplerDescriptor, GpuShaderModuleDescriptor,
  GpuStoreOp, GpuTextureDescriptor, GpuTextureFormat, GpuTextureView, GpuTextureViewDescriptor, GpuVertexState,
};

use super::textures::TextureCache;
use super::as_bytes;
use crate::utils::iter_to_array;

/// Draws the web of light under waves into a texture that repeats, for `pbr.wgsl` to
/// look up, and keeps track of where the eye is in it.
pub(super) struct Caustics {
  /// The web at the four depths of `DEPTHS` in `caustics.wgsl`, one a channel, as light
  /// relative to an even surface's. Until it's first needed, even light everywhere.
  pub view: GpuTextureView,
  drawing: Option<Drawing>,
  place: Option<Place>,
  /// The last [`Self::follow`]'s, for `Frame` in `pbr.wgsl`: which ways in the world the
  /// texture's sides go, and where the eye is along each (m).
  pub axes: [f32; 8],
}

/// What's made once the eye is first under water.
struct Drawing {
  pipeline: GpuRenderPipeline,
  surface: GpuBuffer,
  group: GpuBindGroup,
  /// Three corners for each half of a cell.
  indices: GpuBuffer,
  smaller: GpuRenderPipeline,
  /// Each level of the texture, and what makes it from the one before.
  levels: Vec<(GpuTextureView, Option<GpuBindGroup>)>,
}

/// Where the eye is in the pattern. The planet's round and the pattern's flat, so it's
/// unrolled along the eye's way: nowhere stretched, and without a seam.
#[derive(Clone, Copy, Debug)]
struct Place {
  /// From the planet's centre, in its own frame (m).
  at: Vector3<f64>,
  /// Level there, and which way one of the pattern's sides goes.
  across: Vector3<f64>,
  /// How far along each of its sides (m, `0..`[`Caustics::REPEAT`]).
  along: [f64; 2],
}

impl Place {
  fn moved(last: Option<Self>, at: Vector3<f64>) -> Self {
    /// Farther (m) than anything moves in a frame.
    const ELSEWHERE: f64 = 1_000.;
    let up = at.normalize();
    let level = |v: Vector3<f64>| (v - up * v.dot(&up)).normalize();
    match last {
      Some(Self { at: was, across, along: [u, v] }) if (at - was).norm() < ELSEWHERE => {
        let step = at - was;
        let other = was.normalize().cross(&across);
        let along = [u + step.dot(&across), v + step.dot(&other)].map(|x| x.rem_euclid(Caustics::REPEAT));
        Self { at, across: level(across), along }
      }
      _ => Self { at, across: level(if up.x.abs() < 0.8 { Vector3::x() } else { Vector3::y() }), along: [0.; 2] },
    }
  }
}

/// Waves on the piece of surface, as how often each goes up and down across it along
/// either side: whole numbers, so it repeats without a seam. They're from 2.4 m to
/// 0.5 m long, turned by the golden angle from one to the next, which evens out which
/// way they go: with fewer of them, or most going one way, the web looks combed.
const WAVES: [(i32, i32); 24] = [
  (4, -1), (-3, 3), (2, -4), (4, 3), (-5, -2), (5, -3), (0, 6), (-3, -6), (7, 2), (-6, 4), (2, -8), (3, 8),
  (-7, -6), (7, -7), (-3, 10), (-6, -10), (9, 8), (-12, 5), (6, -13), (-2, 15), (-5, -16), (15, -9), (-10, 16), (5, -19),
];

impl Caustics {
  /// Size (m) of the piece of the pattern in the texture. Must match `water.wgsl`.
  const TILE: f64 = 10.;
  /// Size (m) after which both of the ways `water.wgsl` lays that out repeat.
  const REPEAT: f64 = 80.;
  /// Cells across the piece: 8 cm each, 6 to the shortest wave. They're nearly all it
  /// costs, and twice as many look the same. And how many more there are on each side,
  /// as light from there lands in it too: over 1.8 m, while the steepest slope, 0.7,
  /// moves it 1.4 m at the deepest. Must match `caustics.wgsl`.
  const CELLS: u32 = 128;
  const MARGIN: u32 = 24;
  /// Texels across it (1 cm each); `water.wgsl` only looks up the smaller levels.
  const SIZE: u32 = 1024;
  /// Levels of the texture, down to 8 texels: by then the light is even.
  const LEVELS: u32 = 8;
  const FORMAT: GpuTextureFormat = GpuTextureFormat::Rgba16float;
  /// Speed of the waves, against real ones on Earth: those flicker too fast to follow.
  const PACE: f64 = 0.5;
  /// Depth (m) past which none of it is left to see: must be more than that at which
  /// `gathered` in `water.wgsl` has blurred it away, and how far it can be seen.
  const DEEPEST: f32 = 200.;

  pub fn new(device: &GpuDevice) -> Self {
    let even = TextureCache::solid(device, [255; 4], false, 1);
    Self { view: even.create_view(), drawing: None, place: None, axes: [0.; 8] }
  }

  /// Whether any of the web shows to an eye `depth` (m) under water.
  pub fn shows(depth: f32) -> bool {
    depth < Self::DEEPEST
  }

  /// Keeps up with an eye `at` this offset (m) from the planet's centre in the planet's
  /// own frame, which is turned by `turn` in the world.
  pub fn follow(&mut self, at: Vector3<f64>, turn: UnitQuaternion<f32>) {
    let place = Place::moved(self.place, at);
    let across = turn * place.across.cast::<f32>();
    let other = turn * at.normalize().cross(&place.across).cast::<f32>();
    let [u, v] = place.along.map(|x| x as f32);
    self.axes = [across.x, across.y, across.z, u, other.x, other.y, other.z, v];
    self.place = Some(place);
  }

  /// Makes what it's drawn with, if it isn't there yet: then [`Self::view`] is another.
  pub fn make(&mut self, device: &GpuDevice) -> bool {
    if self.drawing.is_some() {
      return false;
    }
    let mut descriptor = GpuTextureDescriptor::new(
      Self::FORMAT,
      &iter_to_array([Self::SIZE, Self::SIZE]),
      gpu_texture_usage::TEXTURE_BINDING | gpu_texture_usage::RENDER_ATTACHMENT,
    );
    descriptor.mip_level_count(Self::LEVELS);
    let texture = device.create_texture(&descriptor);
    let level = |i| texture.create_view_with_descriptor(GpuTextureViewDescriptor::new().base_mip_level(i).mip_level_count(1));
    let sampler = device.create_sampler_with_descriptor(
      GpuSamplerDescriptor::new()
        .address_mode_u(GpuAddressMode::Repeat)
        .address_mode_v(GpuAddressMode::Repeat)
        .mag_filter(GpuFilterMode::Linear)
        .min_filter(GpuFilterMode::Linear),
    );
    let group = |pipeline: &GpuRenderPipeline, entries: &[GpuBindGroupEntry]| {
      device.create_bind_group(&GpuBindGroupDescriptor::new(
        &iter_to_array(entries.iter().map(JsValue::from)),
        &pipeline.get_bind_group_layout(0),
      ))
    };
    let module = device.create_shader_module(&GpuShaderModuleDescriptor::new(include_str!("caustics.wgsl")));
    let pipeline = |(vs, fs): (&str, &str), adds: bool| {
      let mut target = GpuColorTargetState::new(Self::FORMAT);
      if adds {
        let mut add = GpuBlendComponent::new();
        add.src_factor(GpuBlendFactor::One).dst_factor(GpuBlendFactor::One);
        target.blend(&GpuBlendState::new(&add, &add));
      }
      let mut vertex = GpuVertexState::new(&module);
      vertex.entry_point(vs);
      let mut fragment = GpuFragmentState::new(&module, &iter_to_array([target]));
      fragment.entry_point(fs);
      let mut descriptor = GpuRenderPipelineDescriptor::new(&"auto".into(), &vertex);
      descriptor.label("Caustics pipeline").fragment(&fragment);
      device.create_render_pipeline(&descriptor)
    };
    let smaller = pipeline(("vs_smaller", "fs_smaller"), false);
    let pipeline = pipeline(("vs_main", "fs_main"), true);

    let levels = (0..Self::LEVELS)
      .map(|i| (level(i), (i > 0).then(|| group(&smaller, &[GpuBindGroupEntry::new(1, &level(i - 1)), GpuBindGroupEntry::new(2, &sampler)]))))
      .collect();

    let buffer = |bytes: usize, usage: u32| device.create_buffer(&GpuBufferDescriptor::new(bytes as f64, usage | gpu_buffer_usage::COPY_DST));
    let surface = buffer((WAVES.len() + 1) * 16, gpu_buffer_usage::UNIFORM);
    let group = group(&pipeline, &[GpuBindGroupEntry::new(0, &GpuBufferBinding::new(&surface))]);
    let corners = Self::corners();
    let indices = buffer(corners.len() * 4, gpu_buffer_usage::INDEX);
    let bytes: Vec<u8> = corners.iter().flat_map(|i| i.to_le_bytes()).collect();
    device.queue().write_buffer_with_u32_and_u8_array(&indices, 0, &bytes);
    self.view = texture.create_view();
    self.drawing = Some(Drawing { pipeline, surface, group, indices, smaller, levels });
    true
  }

  /// Which corners of the grid each of its triangles has.
  fn corners() -> Vec<u32> {
    let side = Self::CELLS + 2 * Self::MARGIN;
    let cells = (0..side).flat_map(|y| (0..side).map(move |x| y * (side + 1) + x));
    cells.flat_map(|a| [a, a + 1, a + side + 1, a + 1, a + side + 2, a + side + 1]).collect()
  }

  /// `Surface` in `caustics.wgsl`, `seconds` into the waves. Their heights go with the
  /// square of their length, so all bend light as much; together they're scaled to an
  /// RMS curvature of 1 m, which makes `DEPTHS` there mean the same for any waves.
  fn surface(seconds: f64) -> Vec<f32> {
    let per_metre = |(i, j): (i32, i32)| std::f64::consts::TAU / Self::TILE * f64::from(i * i + j * j).sqrt();
    let curvature = (WAVES.len() as f64 / 2.).sqrt();
    let waves = WAVES.iter().enumerate().flat_map(|(n, &(i, j))| {
      let k = per_metre((i, j));
      let turned = (n as f64 * 2.399_963 - Self::PACE * (9.81 * k).sqrt() * seconds).rem_euclid(std::f64::consts::TAU);
      [f64::from(i), f64::from(j), 1. / (k * k * curvature), turned]
    });
    waves.chain([Self::TILE, 0., 0., 0.]).map(|x| x as f32).collect()
  }

  /// Draws the web as it is `seconds` into the waves.
  pub fn draw(&self, queue: &GpuQueue, encoder: &GpuCommandEncoder, seconds: f64) {
    let Some(drawing) = &self.drawing else { return };
    queue.write_buffer_with_u32_and_u8_array(&drawing.surface, 0, as_bytes(&Self::surface(seconds)));
    for (view, from) in &drawing.levels {
      let attachment = GpuRenderPassColorAttachment::new(GpuLoadOp::Clear, GpuStoreOp::Store, view);
      let mut descriptor = GpuRenderPassDescriptor::new(&iter_to_array([JsValue::from(&attachment)]));
      descriptor.label("Caustics");
      let pass = encoder.begin_render_pass(&descriptor);
      if let Some(from) = from {
        pass.set_pipeline(&drawing.smaller);
        pass.set_bind_group(0, Some(from));
        pass.draw(3);
      } else {
        pass.set_pipeline(&drawing.pipeline);
        pass.set_bind_group(0, Some(&drawing.group));
        pass.set_index_buffer(&drawing.indices, GpuIndexFormat::Uint32);
        let side = Self::CELLS + 2 * Self::MARGIN;
        pass.draw_indexed_with_instance_count(side * side * 6, 4);
      }
      pass.end();
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn the_web_repeats_without_a_seam_and_stays_put_as_the_eye_moves() {
    let (drawn, seen) = (include_str!("caustics.wgsl"), include_str!("water.wgsl"));
    for (name, value) in [("WAVES", WAVES.len() as u32), ("CELLS", Caustics::CELLS), ("MARGIN", Caustics::MARGIN)] {
      assert!(drawn.contains(&format!("const {name}: u32 = {value}u;")), "{name}");
    }
    assert!(seen.contains(&format!("const WEB_TILE: f32 = {:.1};", Caustics::TILE)));
    assert!(seen.contains(&format!("const WEB_REPEAT: f32 = {:.1};", Caustics::REPEAT)));
    // The other way it's laid out, turned and shrunk, comes round after as far too.
    let (_, turned) = seen.split_once("const WEB_TURNED: vec2<f32> = vec2(").unwrap();
    for part in turned.split_once(')').unwrap().0.split(", ") {
      let times = part.parse::<f64>().unwrap() * Caustics::REPEAT / Caustics::TILE;
      assert_eq!(times.fract(), 0., "{part}");
    }

    // Light from past the margin can't land in the piece, however the waves meet.
    let deepest: f64 = drawn.split_once("DEPTHS: vec4<f32> = vec4(").unwrap().1.split_once(')').unwrap().0.split(", ").last().unwrap().parse().unwrap();
    let margin = f64::from(Caustics::MARGIN) / f64::from(Caustics::CELLS) * Caustics::TILE;
    for seconds in [0., 7.3, 1e6] {
      let surface = Caustics::surface(seconds);
      for n in 0..100 {
        let at = (f64::from(n % 10) / 10., f64::from(n / 10) / 10.);
        let slope: f64 = surface[..96].chunks(4).map(|w| {
          let [i, j, high, turned] = [w[0], w[1], w[2], w[3]].map(f64::from);
          high * i * std::f64::consts::TAU / Caustics::TILE * (std::f64::consts::TAU * (i * at.0 + j * at.1) + turned).cos()
        }).sum();
        assert!(slope.abs() * deepest < margin, "{slope} at {at:?} after {seconds} s");
      }
    }

    // Walking a kilometre and turning off, what's fixed 5 m away stays where it was in
    // the pattern, to a millimetre a step.
    let there = |place: &Place, p: Vector3<f64>| {
      let off = p - place.at;
      [off.dot(&place.across), off.dot(&place.at.normalize().cross(&place.across))].iter().zip(place.along).map(|(x, along)| x + along).collect::<Vec<_>>()
    };
    let mut at = Vector3::new(-9_470., 62_787., 5_065.);
    let mut place = Place::moved(None, at);
    for step in 0..2_000 {
      let ahead = if step < 1_000 { place.across } else { Vector3::new(0.3, 0.1, -0.8) };
      let near = at + ahead.cross(&at.normalize()) * 5.;
      let before = there(&place, near);
      at += ahead;
      place = Place::moved(Some(place), at);
      for (a, b) in before.iter().zip(there(&place, near)) {
        let off = (a - b).rem_euclid(Caustics::REPEAT);
        assert!(off.min(Caustics::REPEAT - off) < 1e-3, "{off} at step {step}");
      }
      assert!(place.across.dot(&at).abs() < 1e-6 && place.along.iter().all(|x| (0. ..Caustics::REPEAT).contains(x)));
    }
  }
}
