//! Grass, drawn as GPU instances: one per clump of blades that the planet's
//! workers scattered (see `world::planet::grass` and the book's *Grass*
//! chapter).
//!
//! - **Tiles.** Each scattered tile's clumps go into one slot of a big pool
//!   ([`GRASS_TILE_CAPACITY`] clumps a slot), positioned from the tile's own
//!   origin. Each frame, every slot in use gets that origin relative to the
//!   eye (worked out in 64 bits), so the clumps never need to be moved.
//! - **Culling** (`grass_cull.wgsl`, compute). Every clump is looked at every
//!   frame: thinned with distance (the clumps of a tile are in a random order,
//!   so this draws only the first so many, wider), left out if it's outside
//!   the view, and drawn as one of two looks, each counted into an indirect
//!   draw, by straight-line distance from the eye alone, however high it is:
//!
//!   | Look | Distance   | Drawn as                                    |
//!   |------|------------|---------------------------------------------|
//!   | 0    | to 50 m    | full clumps: 11 curved blades of 4 segments |
//!   | 1    | 50 m on    | simple clumps: 5 wider blades of 2 segments |
//!
//!   That's at [`Level::High`](super::Level); at lower levels simple
//!   clumps take over sooner. Thinning leaves so few clumps far off that real
//!   blades cost no more there than flat cards of painted ones, which looked it.
//!
//!   Within [`GrassQuality::thick`] every clump is drawn; past it a share falling with
//!   the square of the distance, widened (both ways) by as much, up to
//!   [`GrassQuality::widest`], so the ground is as thickly covered from above as from the
//!   side out to 100 m. Past 500 m the ground's own color carries the grass on.
//!   Whole tiles out of view or past the reach, and the clumps of a tile past
//!   the most any of it draws, are passed over before being read.
//!
//!   As thinning cuts a tile's count, the last kept clump shrinks away smoothly
//!   rather than popping; over the final [`GrassQuality::fade`] m of its reach, the
//!   furthest clumps shrink into the ground.
//! - **Look** (`grass.wgsl`). Blades bend in the wind (gusts rolling over the
//!   land, each blade fluttering on its own) and away from the player. They take
//!   the color of the ground they grow on, are lit like it (sun, sky, cloud,
//!   contact, and cascaded shadows, the air in front) and let some sunlight
//!   through.
//! - **Textures** (`grass_bake.wgsl`). A blade's color and normal map, baked once
//!   on the GPU at startup.

use std::collections::HashMap;

use nalgebra::{UnitQuaternion, Vector3};
use wasm_bindgen::JsValue;
use web_sys::{
  gpu_buffer_usage, gpu_texture_usage, GpuAddressMode, GpuBindGroup, GpuBindGroupDescriptor, GpuBindGroupEntry,
  GpuBuffer, GpuBufferBinding, GpuBufferDescriptor, GpuColorTargetState, GpuCommandEncoder, GpuCompareFunction,
  GpuComputePipeline, GpuComputePipelineDescriptor, GpuCullMode, GpuDepthStencilState, GpuDevice, GpuFilterMode,
  GpuFragmentState, GpuFrontFace, GpuIndexFormat, GpuMipmapFilterMode, GpuPrimitiveState, GpuPrimitiveTopology,
  GpuProgrammableStage, GpuQueue, GpuRenderPassEncoder, GpuRenderPipeline, GpuRenderPipelineDescriptor,
  GpuSampler, GpuSamplerDescriptor, GpuShaderModule, GpuShaderModuleDescriptor, GpuTextureDescriptor,
  GpuTextureFormat, GpuTextureView, GpuTextureViewDescriptor, GpuTextureViewDimension, GpuVertexAttribute,
  GpuVertexBufferLayout, GpuVertexFormat, GpuVertexState,
};

use super::atmosphere::with_atmosphere;
use super::{as_bytes, EyeView, Floats, GrassQuality, DEPTH_FORMAT};
use web_sys::GpuMultisampleState;
use crate::utils::iter_to_array;

/// Floats per scattered clump: position (from its tile's origin), and its look
/// packed into the bits of the fourth ([`pack_clump`]).
pub const GRASS_FLOATS: usize = 4;

/// Packs a clump's `height` (m, `0.2..2`), linear `color` and how `open` to
/// the sky the ground under it is (`0..1`) into the bits of one float, for
/// `grass_cull.wgsl`: the color's square root in 8 bits a channel, the height
/// in 5 and the openness in 3. Some bit patterns are NaNs, which is fine as
/// long as they're only ever copied (into arrays, across to the GPU), never
/// computed with.
pub fn pack_clump(height: f32, color: [f32; 3], open: f32) -> f32 {
  let [r, g, b] = color.map(|c| (c.clamp(0., 1.).sqrt() * 255.).round() as u32);
  let h = ((height - HEIGHTS.0) / (HEIGHTS.1 - HEIGHTS.0) * 31.).round().clamp(0., 31.) as u32;
  let o = (open.clamp(0., 1.) * 7.).round() as u32;
  f32::from_bits(r | g << 8 | b << 16 | h << 24 | o << 29)
}

/// What [`pack_clump`] packed: height, linear color, openness.
#[cfg(test)]
pub fn unpack_clump(packed: f32) -> (f32, [f32; 3], f32) {
  let bits = packed.to_bits();
  let channel = |shift: u32| ((bits >> shift) & 255) as f32 / 255.;
  let color = [0, 8, 16].map(|s| channel(s).powi(2));
  let height = HEIGHTS.0 + ((bits >> 24) & 31) as f32 / 31. * (HEIGHTS.1 - HEIGHTS.0);
  (height, color, (bits >> 29) as f32 / 7.)
}

/// Range of clump heights (m) [`pack_clump`] holds; must match `grass_cull.wgsl`.
const HEIGHTS: (f32, f32) = (0.2, 2.0);
/// Most clumps in one tile; must match `TILE_CAPACITY` in `grass_cull.wgsl`.
pub const GRASS_TILE_CAPACITY: usize = 1280;
/// Most tiles at once: the planet keeps about a thousand. With
/// [`GRASS_TILE_CAPACITY`] clumps each, the pool takes 42 MB.
const MAX_TILES: usize = 2048;
/// Distance (m) the first layer of tiles reaches; each after reaches twice as
/// far as the last, but the last, which reaches [`GRASS_REACH`]. At least twice any
/// [`GrassQuality::thick`], so each layer's tiles hold as many clumps as are drawn
/// where it starts.
pub const GRASS_LAYER: f32 = 50.;
/// Furthest (m) from the eye that any level draws grass.
pub const GRASS_REACH: f32 = 500.;
/// Ways grass is drawn: full clumps and simple ones.
const LOOKS: usize = 2;
/// Clumps drawn each way at most. In the lushest grassland, all round the eye,
/// about 80,000 full clumps, then about 30,000 for each doubling of the
/// distance.
const CAPACITY: [u32; LOOKS] = [131_072, 131_072];
/// Base horizontal lean per metre of blade height at `wind = 1` (before gusts).
const WIND: f32 = 0.22;
/// Repeat period (m) for tile coordinates in planet space; must match
/// `GUST_CELL * GUST_CELLS` (`16 * 64`) in `grass_cull.wgsl`.
const PLACE_PERIOD: f64 = 1024.;
/// Side of the baked textures (texels); must match `grass_bake.wgsl`.
const TEXTURE_SIZE: u32 = 256;
/// Floats per vertex of the clump meshes: position, normal, uv, extra, lean.
const VERTEX_FLOATS: usize = 12;
/// Bytes of a clump as culled (`Shown` in `grass_cull.wgsl`).
const SHOWN_BYTES: u64 = 32;

/// A mesh within the shared vertex and index buffers.
#[derive(Clone, Copy, Debug)]
struct Part {
  first_index: u32,
  index_count: u32,
  base_vertex: u32,
}

/// A tile's slot in the pool.
struct Slot {
  index: u32,
  /// The tile's origin, from the planet's centre in the planet's frame.
  origin: [f64; 3],
  count: u32,
  /// The share of the grass's thickest it was scattered with, or, below 0, the distance
  /// (m, negated) it's drawn as if from.
  share: f32,
}

/// The grass renderer; see the module docs.
pub struct Grass {
  pool: GpuBuffer,
  tiles: GpuBuffer,
  uniform: GpuBuffer,
  draws: GpuBuffer,
  cull_pass: GpuComputePipeline,
  clamp_pass: GpuComputePipeline,
  cull_group: GpuBindGroup,
  clamp_group: GpuBindGroup,
  blades: GpuRenderPipeline,
  /// The nearest layer's clumps, depth only (see [`Self::draw_depth`]).
  depth: GpuRenderPipeline,
  /// Group 1 of each way of drawing: its part of the culled clumps.
  look_groups: [GpuBindGroup; LOOKS],
  /// What those bind, to make them again ([`Self::set_samples`]).
  shown: GpuBuffer,
  textures: [GpuTextureView; 2],
  sampler: GpuSampler,
  draw_module: GpuShaderModule,
  /// Group 1 of `depth`: the nearest layer's part.
  depth_group: GpuBindGroup,
  /// The blades' edges, for the wireframe overlay (see [`Self::draw_lines`]).
  lines: GpuRenderPipeline,
  /// Group 1 of `lines` for each way of drawing.
  line_groups: [GpuBindGroup; LOOKS],
  /// Both ends of each triangle's edges: twice as many as `indices`.
  line_indices: GpuBuffer,
  /// As `draws`, for `line_indices`: the culling's counts are copied in.
  line_draws: GpuBuffer,
  /// Group 0 of `blades`, `depth` and `lines`: the frame's, made by the renderer.
  pub(super) frame_groups: Option<[GpuBindGroup; 3]>,
  vertices: GpuBuffer,
  indices: GpuBuffer,
  parts: [Part; LOOKS],
  slots: HashMap<u64, Slot>,
  free: Vec<u32>,
  /// Slots ever used: the culling looks at these.
  top: u32,
  /// The planet's centre and rotation: tiles are in its frame.
  center: Vector3<f64>,
  rotation: UnitQuaternion<f64>,
  /// Whether this frame culled anything to draw.
  active: bool,
  /// Whether each clump shows its layer in color (see [`Grass::set_lod_view`]).
  lod_view: bool,
}

impl Grass {
  /// Allocates GPU buffers, compiles culling and draw pipelines, bakes the
  /// blade's textures, and uploads the clump meshes for a canvas in `format`.
  pub fn new(device: &GpuDevice, format: GpuTextureFormat, samples: u32) -> Self {
    let buffer = |size: u64, usage: u32| device.create_buffer(&GpuBufferDescriptor::new(size as f64, usage));
    let storage = gpu_buffer_usage::STORAGE | gpu_buffer_usage::COPY_DST;
    let pool = buffer((MAX_TILES * GRASS_TILE_CAPACITY * GRASS_FLOATS * 4) as u64, storage);
    let tiles = buffer((MAX_TILES * 8 * 4) as u64, storage);
    let uniform = buffer(UNIFORM_FLOATS as u64 * 4, gpu_buffer_usage::UNIFORM | gpu_buffer_usage::COPY_DST);
    let draws = buffer(LOOKS as u64 * 5 * 4, storage | gpu_buffer_usage::INDIRECT | gpu_buffer_usage::COPY_SRC);
    let line_draws = buffer(LOOKS as u64 * 5 * 4, gpu_buffer_usage::COPY_DST | gpu_buffer_usage::INDIRECT);
    let shown_total: u32 = CAPACITY.iter().sum();
    let shown = buffer(shown_total as u64 * SHOWN_BYTES, gpu_buffer_usage::STORAGE);

    let module = |code: &str| device.create_shader_module(&GpuShaderModuleDescriptor::new(code));
    let cull_module = module(concat!(include_str!("noise.wgsl"), include_str!("grass_cull.wgsl")));
    let compute = |module: &GpuShaderModule, entry: &str| {
      let mut stage = GpuProgrammableStage::new(module);
      stage.entry_point(entry);
      let mut descriptor = GpuComputePipelineDescriptor::new(&"auto".into(), &stage);
      descriptor.label(&format!("Grass {entry} pipeline"));
      device.create_compute_pipeline(&descriptor)
    };
    let cull_pass = compute(&cull_module, "cull_grass");
    let clamp_pass = compute(&cull_module, "clamp_draws");
    let group = |layout: &web_sys::GpuBindGroupLayout, entries: Vec<GpuBindGroupEntry>| {
      device.create_bind_group(&GpuBindGroupDescriptor::new(&iter_to_array(entries.iter().map(JsValue::from)), layout))
    };
    let whole = |binding: u32, b: &GpuBuffer| GpuBindGroupEntry::new(binding, &GpuBufferBinding::new(b));
    let cull_group = group(
      &cull_pass.get_bind_group_layout(0),
      vec![whole(0, &uniform), whole(1, &tiles), whole(2, &pool), whole(3, &draws), whole(4, &shown)],
    );
    let clamp_group = group(&clamp_pass.get_bind_group_layout(0), vec![whole(0, &uniform), whole(3, &draws)]);

    let draw_module = module(concat!(with_atmosphere!("pbr.wgsl"), include_str!("water.wgsl"), include_str!("grass.wgsl")));
    let blades = Self::pipeline(device, &draw_module, "fs_blade", Some(format), samples);
    let depth = Self::pipeline(device, &draw_module, "fs_grass_depth", None, 1);
    let lines = Self::pipeline(device, &draw_module, "fs_grass_line", Some(format), samples);

    let (albedo, normals) = Self::bake(device);
    let mut sampler = GpuSamplerDescriptor::new();
    sampler
      .address_mode_u(GpuAddressMode::ClampToEdge)
      .address_mode_v(GpuAddressMode::ClampToEdge)
      .mag_filter(GpuFilterMode::Linear)
      .min_filter(GpuFilterMode::Linear)
      .mipmap_filter(GpuMipmapFilterMode::Linear)
      .max_anisotropy(4);
    let sampler: GpuSampler = device.create_sampler_with_descriptor(&sampler);
    let mut near = GpuBufferBinding::new(&shown);
    near.offset(0.).size((CAPACITY[0] as u64 * SHOWN_BYTES) as f64);
    let depth_group =
      group(&depth.get_bind_group_layout(1), vec![GpuBindGroupEntry::new(20, &near), whole(21, &uniform)]);
    let look_groups = Self::look_groups(device, &blades, &shown, &uniform, Some(([&albedo, &normals], &sampler)));
    let line_groups = Self::look_groups(device, &lines, &shown, &uniform, None);

    let (vertex_data, index_data, parts) = meshes();
    let vertices = buffer((vertex_data.len() * 4) as u64, gpu_buffer_usage::VERTEX | gpu_buffer_usage::COPY_DST);
    let indices = buffer((index_data.len() * 4) as u64, gpu_buffer_usage::INDEX | gpu_buffer_usage::COPY_DST);
    let line_indices = buffer((index_data.len() * 2 * 4) as u64, gpu_buffer_usage::INDEX | gpu_buffer_usage::COPY_DST);
    let queue = device.queue();
    queue.write_buffer_with_u32_and_u8_array(&vertices, 0, as_bytes(&vertex_data));
    let bits = |indices: &[u32]| indices.iter().map(|&i| f32::from_bits(i)).collect::<Vec<f32>>();
    queue.write_buffer_with_u32_and_u8_array(&indices, 0, as_bytes(&bits(&index_data)));
    let edges: Vec<u32> = index_data.chunks(3).flat_map(|t| [t[0], t[1], t[1], t[2], t[2], t[0]]).collect();
    queue.write_buffer_with_u32_and_u8_array(&line_indices, 0, as_bytes(&bits(&edges)));

    Self {
      pool,
      tiles,
      uniform,
      draws,
      cull_pass,
      clamp_pass,
      cull_group,
      clamp_group,
      blades,
      depth,
      look_groups,
      depth_group,
      lines,
      line_groups,
      line_indices,
      line_draws,
      shown,
      textures: [albedo, normals],
      sampler,
      draw_module,
      frame_groups: None,
      vertices,
      indices,
      parts,
      slots: HashMap::new(),
      free: Vec::new(),
      top: 0,
      center: Vector3::zeros(),
      rotation: UnitQuaternion::identity(),
      active: false,
      lod_view: false,
    }
  }

  /// Draws into targets of `samples` a pixel in `format` from now on. Group 0
  /// ([`Self::pipelines`]) is to be made again.
  pub fn set_samples(&mut self, device: &GpuDevice, format: GpuTextureFormat, samples: u32) {
    self.blades = Self::pipeline(device, &self.draw_module, "fs_blade", Some(format), samples);
    self.lines = Self::pipeline(device, &self.draw_module, "fs_grass_line", Some(format), samples);
    let [albedo, normals] = &self.textures;
    self.look_groups =
      Self::look_groups(device, &self.blades, &self.shown, &self.uniform, Some(([albedo, normals], &self.sampler)));
    self.line_groups = Self::look_groups(device, &self.lines, &self.shown, &self.uniform, None);
  }

  /// Group 1 of `pipeline` for each look, nearest first: its part of `shown`, and the
  /// blade's textures if it's drawn with them.
  fn look_groups(
    device: &GpuDevice,
    pipeline: &GpuRenderPipeline,
    shown: &GpuBuffer,
    uniform: &GpuBuffer,
    textures: Option<([&GpuTextureView; 2], &GpuSampler)>,
  ) -> [GpuBindGroup; LOOKS] {
    let mut offset = 0u64;
    [0, 1].map(|look| {
      let size = CAPACITY[look] as u64 * SHOWN_BYTES;
      let mut part = GpuBufferBinding::new(shown);
      part.offset(offset as f64).size(size as f64);
      offset += size;
      let mut entries = vec![GpuBindGroupEntry::new(20, &part), GpuBindGroupEntry::new(21, &GpuBufferBinding::new(uniform))];
      if let Some(([albedo, normals], sampler)) = textures {
        entries.extend([
          GpuBindGroupEntry::new(22, albedo),
          GpuBindGroupEntry::new(23, normals),
          GpuBindGroupEntry::new(24, sampler),
        ]);
      }
      device.create_bind_group(&GpuBindGroupDescriptor::new(
        &iter_to_array(entries.iter().map(JsValue::from)),
        &pipeline.get_bind_group_layout(1),
      ))
    })
  }

  /// The pipelines group 0 is made for: blades, depth, then lines.
  pub(super) fn pipelines(&self) -> [&GpuRenderPipeline; 3] {
    [&self.blades, &self.depth, &self.lines]
  }

  /// A pipeline drawing clumps with fragment entry `fragment`: double-sided,
  /// depth tested and written like any opaque surface; into `format`,
  /// of `samples` a pixel, or depth only. `fs_grass_line` instead draws lines
  /// over what's there.
  fn pipeline(
    device: &GpuDevice,
    module: &GpuShaderModule,
    fragment: &str,
    format: Option<GpuTextureFormat>,
    samples: u32,
  ) -> GpuRenderPipeline {
    let mut vertex = GpuVertexState::new(module);
    let lines = fragment == "fs_grass_line";
    vertex.entry_point(if lines { "vs_grass_line" } else { "vs_grass" });
    let attributes = [
      (GpuVertexFormat::Float32x3, 0., 0),
      (GpuVertexFormat::Float32x3, 12., 1),
      (GpuVertexFormat::Float32x2, 24., 2),
      (GpuVertexFormat::Float32x2, 32., 3),
      (GpuVertexFormat::Float32x2, 40., 4),
    ];
    vertex.buffers(&iter_to_array([GpuVertexBufferLayout::new(
      (VERTEX_FLOATS * 4) as f64,
      &iter_to_array(attributes.iter().map(|&(format, offset, location)| GpuVertexAttribute::new(format, offset, location))),
    )]));
    let targets = iter_to_array(format.map(GpuColorTargetState::new));
    let mut fragment_state = GpuFragmentState::new(module, &targets);
    fragment_state.entry_point(fragment);
    let mut descriptor = GpuRenderPipelineDescriptor::new(&"auto".into(), &vertex);
    descriptor
      .label(&format!("Grass {fragment} pipeline"))
      .fragment(&fragment_state)
      .multisample(GpuMultisampleState::new().count(samples))
      .primitive(
        GpuPrimitiveState::new()
          .front_face(GpuFrontFace::Ccw)
          .cull_mode(GpuCullMode::None)
          .topology(if lines { GpuPrimitiveTopology::LineList } else { GpuPrimitiveTopology::TriangleList }),
      )
      .depth_stencil(
        GpuDepthStencilState::new(DEPTH_FORMAT)
          .depth_compare(GpuCompareFunction::GreaterEqual)
          .depth_write_enabled(!lines),
      );
    device.create_render_pipeline(&descriptor)
  }

  /// Bakes the color and normal textures, every mip level: see `grass_bake.wgsl`.
  fn bake(device: &GpuDevice) -> (GpuTextureView, GpuTextureView) {
    let module = device.create_shader_module(&GpuShaderModuleDescriptor::new(concat!(
      include_str!("noise.wgsl"),
      include_str!("grass_bake.wgsl")
    )));
    let mut stage = GpuProgrammableStage::new(&module);
    stage.entry_point("bake");
    let mut descriptor = GpuComputePipelineDescriptor::new(&"auto".into(), &stage);
    descriptor.label("Grass bake pipeline");
    let pipeline = device.create_compute_pipeline(&descriptor);
    let levels = TEXTURE_SIZE.ilog2() + 1;
    let texture = || {
      let mut descriptor = GpuTextureDescriptor::new(
        GpuTextureFormat::Rgba8unorm,
        &iter_to_array([TEXTURE_SIZE, TEXTURE_SIZE]),
        gpu_texture_usage::STORAGE_BINDING | gpu_texture_usage::TEXTURE_BINDING,
      );
      descriptor.mip_level_count(levels);
      device.create_texture(&descriptor)
    };
    let (albedo, normals) = (texture(), texture());
    let level = |texture: &web_sys::GpuTexture, level: u32| {
      texture.create_view_with_descriptor(
        GpuTextureViewDescriptor::new().dimension(GpuTextureViewDimension::N2d).base_mip_level(level).mip_level_count(1),
      )
    };
    let encoder = device.create_command_encoder();
    let pass = encoder.begin_compute_pass();
    pass.set_pipeline(&pipeline);
    for l in 0..levels {
      let group = device.create_bind_group(&GpuBindGroupDescriptor::new(
        &iter_to_array([
          JsValue::from(&GpuBindGroupEntry::new(0, &level(&albedo, l))),
          JsValue::from(&GpuBindGroupEntry::new(1, &level(&normals, l))),
        ]),
        &pipeline.get_bind_group_layout(0),
      ));
      pass.set_bind_group(0, Some(&group));
      let n = (TEXTURE_SIZE >> l).max(1).div_ceil(8);
      pass.dispatch_workgroups_with_workgroup_count_y(n, n);
    }
    pass.end();
    device.queue().submit(&iter_to_array([encoder.finish()]));
    let whole = |texture: &web_sys::GpuTexture| {
      texture.create_view_with_descriptor(GpuTextureViewDescriptor::new().dimension(GpuTextureViewDimension::N2d))
    };
    (whole(&albedo), whole(&normals))
  }

  /// Where the planet is and how it's turned: tiles are in its frame.
  pub fn set_frame(&mut self, center: Vector3<f64>, rotation: UnitQuaternion<f64>) {
    self.center = center;
    self.rotation = rotation;
  }

  /// Gives each clump a color for how it's drawn in place of its own, still lit
  /// as grass: red full, blue simple. For seeing where they change.
  pub fn set_lod_view(&mut self, on: bool) {
    self.lod_view = on;
  }

  /// Uploads tile `key`'s clumps ([`GRASS_FLOATS`] floats each, from `origin`
  /// relative to the planet's centre), scattered with `share` of the thickest
  /// grass (or all of it, to be drawn as from `-share` m off), replacing any existing slot. Empty `clumps` drops the tile, clumps
  /// past [`GRASS_TILE_CAPACITY`] are truncated, and tiles past [`MAX_TILES`]
  /// are ignored.
  pub fn put(&mut self, queue: &GpuQueue, key: u64, origin: [f64; 3], share: f32, clumps: &Floats) {
    let count = (clumps.len() / GRASS_FLOATS).min(GRASS_TILE_CAPACITY) as u32;
    if count == 0 {
      self.drop_tile(key);
      return;
    }
    let index = match self.slots.get(&key) {
      Some(slot) => slot.index,
      None => match self.free.pop() {
        Some(index) => index,
        None if (self.top as usize) < MAX_TILES => {
          self.top += 1;
          self.top - 1
        }
        None => return,
      },
    };
    let offset = index * (GRASS_TILE_CAPACITY * GRASS_FLOATS * 4) as u32;
    let length = count as usize * GRASS_FLOATS;
    match clumps {
      Floats::Rust(v) => queue.write_buffer_with_u32_and_u8_array(&self.pool, offset, as_bytes(&v[..length])),
      Floats::Js(a) => queue.write_buffer_with_u32_and_buffer_source(&self.pool, offset, &a.subarray(0, length as u32)),
    }
    self.slots.insert(key, Slot { index, origin, count, share });
  }

  /// Whether tile `key` is in.
  pub fn has(&self, key: u64) -> bool {
    self.slots.contains_key(&key)
  }

  /// Frees tile `key`'s slot.
  pub fn drop_tile(&mut self, key: u64) {
    if let Some(slot) = self.slots.remove(&key) {
      self.free.push(slot.index);
    }
  }

  /// Frees every slot.
  pub fn clear(&mut self) {
    self.slots.clear();
    self.free.clear();
    self.top = 0;
  }

  /// Tiles held.
  #[allow(dead_code)]
  pub fn tiles(&self) -> usize {
    self.slots.len()
  }

  /// Culls this frame's clumps for `view` into the indirect draws, `time`
  /// seconds in (for the wind), with wind `wind` (0 calm, 1 a breeze), as
  /// finely as `quality`.
  pub fn prepare(
    &mut self,
    queue: &GpuQueue,
    encoder: &GpuCommandEncoder,
    view: &EyeView,
    time: f64,
    wind: f32,
    quality: &GrassQuality,
  ) {
    self.active = !self.slots.is_empty() && self.frame_groups.is_some();
    if !self.active {
      return;
    }
    let mut tiles = vec![0f32; self.top as usize * 8];
    for slot in self.slots.values() {
      let origin = Vector3::from(slot.origin);
      let eye = (self.center + self.rotation * origin - view.origin).cast::<f32>();
      let place = origin.map(|x| x.rem_euclid(PLACE_PERIOD) as f32);
      let i = slot.index as usize * 8;
      tiles[i..i + 8].copy_from_slice(&[eye.x, eye.y, eye.z, slot.count as f32, place.x, place.y, place.z, slot.share]);
    }
    queue.write_buffer_with_u32_and_u8_array(&self.tiles, 0, as_bytes(&tiles));

    let turn = self.rotation.cast::<f32>().to_rotation_matrix();
    let center = (self.center - view.origin).cast::<f32>();
    let axis = turn * Vector3::y();
    let mut uniform = Vec::with_capacity(UNIFORM_FLOATS);
    uniform.extend_from_slice(view.view_proj.as_slice());
    for column in turn.matrix().column_iter() {
      uniform.extend([column.x, column.y, column.z, 0.]);
    }
    uniform.extend([center.x, center.y, center.z, (time % 3600.) as f32]);
    // Full clumps fade into simple ones over the last of their distance, but at
    // the most they fill their layer to its very end.
    let full = if quality.full >= GRASS_LAYER as f64 { GRASS_REACH as f64 } else { quality.full };
    uniform.extend([quality.reach, quality.fade(), full, quality.shadow_samples].map(|v| v as f32));
    uniform.extend([quality.thick as f32, quality.widest as f32, if self.lod_view { 1. } else { 0. }, 0.]);
    uniform.extend([axis.x, axis.y, axis.z, wind * WIND]);
    uniform.extend([CAPACITY[0], CAPACITY[1], 0, 0].map(f32::from_bits));
    debug_assert_eq!(uniform.len(), UNIFORM_FLOATS);
    queue.write_buffer_with_u32_and_u8_array(&self.uniform, 0, as_bytes(&uniform));

    for (buffer, each) in [(&self.draws, 1), (&self.line_draws, 2)] {
      let draws: Vec<f32> = self
        .parts
        .iter()
        .flat_map(|p| [p.index_count * each, 0, p.first_index * each, p.base_vertex, 0])
        .map(f32::from_bits)
        .collect();
      queue.write_buffer_with_u32_and_u8_array(buffer, 0, as_bytes(&draws));
    }

    let pass = encoder.begin_compute_pass();
    pass.set_pipeline(&self.cull_pass);
    pass.set_bind_group(0, Some(&self.cull_group));
    pass.dispatch_workgroups_with_workgroup_count_y((GRASS_TILE_CAPACITY as u32).div_ceil(64), self.top);
    pass.set_pipeline(&self.clamp_pass);
    pass.set_bind_group(0, Some(&self.clamp_group));
    pass.dispatch_workgroups(1);
    pass.end();
    for look in 0..LOOKS as u32 {
      let count = look * 20 + 4;
      encoder.copy_buffer_to_buffer_with_u32_and_u32_and_u32(&self.draws, count, &self.line_draws, count, 4);
    }
  }

  /// Draws the full clumps' depth (within 50 m at most), in the pass
  /// ahead of the frame that contact shading reads: so clumps shade the ground
  /// between them, and each other, as the player does. The main pass then
  /// shades only the nearest of what's there.
  pub fn draw_depth(&self, pass: &GpuRenderPassEncoder) {
    let Some([_, depth_frame, _]) = self.frame_groups.as_ref().filter(|_| self.active) else {
      return;
    };
    pass.set_vertex_buffer(0, Some(&self.vertices));
    pass.set_index_buffer(&self.indices, GpuIndexFormat::Uint32);
    pass.set_pipeline(&self.depth);
    pass.set_bind_group(0, Some(depth_frame));
    pass.set_bind_group(1, Some(&self.depth_group));
    pass.draw_indexed_indirect_with_u32(&self.draws, 0);
  }

  /// Draws what [`Self::prepare`] culled, in the main pass.
  pub fn draw(&self, pass: &GpuRenderPassEncoder) {
    let Some([blade_frame, ..]) = self.frame_groups.as_ref().filter(|_| self.active) else {
      return;
    };
    pass.set_vertex_buffer(0, Some(&self.vertices));
    pass.set_index_buffer(&self.indices, GpuIndexFormat::Uint32);
    pass.set_pipeline(&self.blades);
    pass.set_bind_group(0, Some(blade_frame));
    for look in 0..LOOKS {
      pass.set_bind_group(1, Some(&self.look_groups[look]));
      pass.draw_indexed_indirect_with_u32(&self.draws, look as u32 * 20);
    }
  }

  /// Draws the edges of the triangles [`Self::draw`] did, over them.
  pub fn draw_lines(&self, pass: &GpuRenderPassEncoder) {
    let Some([.., line_frame]) = self.frame_groups.as_ref().filter(|_| self.active) else {
      return;
    };
    pass.set_vertex_buffer(0, Some(&self.vertices));
    pass.set_index_buffer(&self.line_indices, GpuIndexFormat::Uint32);
    pass.set_pipeline(&self.lines);
    pass.set_bind_group(0, Some(line_frame));
    for look in 0..LOOKS {
      pass.set_bind_group(1, Some(&self.line_groups[look]));
      pass.draw_indexed_indirect_with_u32(&self.line_draws, look as u32 * 20);
    }
  }
}

/// Floats in the culling's uniform block (`Cull` in `grass_cull.wgsl`).
const UNIFORM_FLOATS: usize = 16 + 12 + 4 * 5;

/// A small deterministic random sequence (xorshift), for the meshes.
struct Random(u32);

impl Random {
  fn next(&mut self) -> f32 {
    self.0 ^= self.0 << 13;
    self.0 ^= self.0 >> 17;
    self.0 ^= self.0 << 5;
    (self.0 >> 8) as f32 / (1u32 << 24) as f32
  }
}

/// The meshes ([`VERTEX_FLOATS`] floats a vertex) in one vertex and one index
/// list: a full clump and a simple one.
fn meshes() -> (Vec<f32>, Vec<u32>, [Part; LOOKS]) {
  let (mut vertices, mut indices) = (Vec::new(), Vec::new());
  let mut part = |build: &dyn Fn(&mut Vec<f32>, &mut Vec<u32>)| {
    let (mut v, mut i) = (Vec::new(), Vec::new());
    build(&mut v, &mut i);
    let part = Part {
      first_index: indices.len() as u32,
      index_count: i.len() as u32,
      base_vertex: (vertices.len() / VERTEX_FLOATS) as u32,
    };
    vertices.extend(v);
    indices.extend(i);
    part
  };
  let full = part(&|v, i| clump(11, 4, 1.0, 0x2545_f491, v, i));
  let simple = part(&|v, i| clump(5, 2, 1.8, 0x9e37_79b9, v, i));
  (vertices, indices, [full, simple])
}

/// A clump of `blades` curved, tapering blades of `segments` segments each,
/// `widen` times as wide as a real one, from seed `seed`. Heights are about
/// 0.4–0.7 m; the instance scales them.
fn clump(blades: usize, segments: usize, widen: f32, seed: u32, vertices: &mut Vec<f32>, indices: &mut Vec<u32>) {
  let mut random = Random(seed);
  let up = Vector3::y();
  for _ in 0..blades {
    let (r, a) = (0.14 * random.next().sqrt(), random.next() * std::f32::consts::TAU);
    let base = Vector3::new(r * a.cos(), 0., r * a.sin());
    let facing = random.next() * std::f32::consts::TAU;
    let across = Vector3::new(facing.cos(), 0., facing.sin());
    let forward = across.cross(&up);
    let tall = 0.4 + 0.3 * random.next();
    let lean = tall * (0.12 + 0.38 * random.next());
    let width = (0.018 + 0.012 * random.next()) * widen;
    let phase = random.next();
    let first = (vertices.len() / VERTEX_FLOATS) as u32;
    let at = |t: f32| base + forward * lean * t * t + up * tall * t * (1. - 0.15 * (lean / tall).powi(2) * t);
    let normal_at = |t: f32| {
      let along = (forward * 2. * lean * t + up * tall).normalize();
      across.cross(&along).normalize()
    };
    let mut push = |p: Vector3<f32>, n: Vector3<f32>, u: f32, t: f32| {
      let over = forward * lean * t * t;
      vertices.extend([p.x, p.y, p.z, n.x, n.y, n.z, u, 1. - t, phase, t, over.x, over.z]);
    };
    for k in 0..segments {
      let t = k as f32 / segments as f32;
      let (c, n) = (at(t), normal_at(t));
      let half = 0.5 * width * (1. - t).powf(0.6);
      // Rounded across, like a real blade.
      push(c - across * half, (n - across * 0.35).normalize(), 0., t);
      push(c + across * half, (n + across * 0.35).normalize(), 1., t);
    }
    push(at(1.), normal_at(1.), 0.5, 1.);
    for k in 0..segments as u32 {
      let (l, r) = (first + 2 * k, first + 2 * k + 1);
      if k + 1 < segments as u32 {
        indices.extend([l, r, l + 2, r, r + 2, l + 2]);
      } else {
        indices.extend([l, r, r + 1]);
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn packed_clumps_keep_their_look() {
    for (height, color, open) in [(0.31, [0.05, 0.3, 0.02], 1.0), (1.56, [0.9, 0.8, 0.1], 0.0), (0.9, [0.0, 0.0, 0.0], 0.43)] {
      let packed = pack_clump(height, color, open);
      let (h, c, o) = unpack_clump(packed);
      assert!((h - height).abs() < 0.03, "height {height} came back {h}");
      // 8 bits of the square root: finest in the dark.
      assert!(c.iter().zip(color).all(|(a, b)| (a.sqrt() - b.sqrt()).abs() < 0.003), "color {color:?} came back {c:?}");
      assert!((o - open).abs() <= 1. / 14. + 1e-6, "open {open} came back {o}");
    }
  }

  #[test]
  fn clump_meshes_are_whole_and_stand_up() {
    let (vertices, indices, parts) = meshes();
    let count = vertices.len() / VERTEX_FLOATS;
    assert_eq!(vertices.len() % VERTEX_FLOATS, 0);
    for p in parts {
      assert_eq!(p.index_count % 3, 0);
      for &i in &indices[p.first_index as usize..(p.first_index + p.index_count) as usize] {
        assert!(((i + p.base_vertex) as usize) < count, "index past the vertices");
      }
    }
    // Full clumps: 11 blades of 4 segments (7 triangles each).
    assert_eq!(parts[0].index_count, 11 * 7 * 3);
    assert_eq!(parts[1].index_count, 5 * 3 * 3);
    for v in vertices.chunks_exact(VERTEX_FLOATS) {
      let (p, n, rise) = (Vector3::new(v[0], v[1], v[2]), Vector3::new(v[3], v[4], v[5]), v[9]);
      assert!((n.norm() - 1.).abs() < 1e-4, "normal not unit");
      assert!((0.0..=0.75).contains(&p.y), "height {}", p.y);
      assert!(Vector3::new(p.x, 0., p.z).norm() < 0.5, "reaches {} out", p.norm());
      assert!((0.0..=1.0).contains(&rise));
      // Up the blade, down the texture: feet at its bottom.
      assert!((v[7] - (1. - rise)).abs() < 1e-6);
    }
  }
}
