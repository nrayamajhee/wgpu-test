//! WebGPU rendering: setup, pipelines, meshes, geometry, materials, textures,
//! glTF loading and the orbit camera ([`Viewport`]).
//!
//! Pipelines (see the book's *Rendering* chapter, `docs/rendering.md`):
//! - **PBR** (`pbr.wgsl`): every regular mesh (opaque, cutout, transparent,
//!   depth pre-passes); lit by scene [lights](crate::lights) and the sky, seen
//!   through the air.
//! - **Cube map** (`shader_cube.wgsl`): stars, sun and sky at infinite depth.
//! - **Atmosphere** (`atmosphere_luts.wgsl`): compute, the sky's lookup tables
//!   and reflected environment cube.
//! - **Shadows** (`shadow.wgsl`): cascaded depth maps for sun/moon shadows; see
//!   [`shadows`].
//! - **Contact shading** (`contact.wgsl`): compute, half-resolution screen-space
//!   contact occlusion; see [`contact`].
//! - **Clouds** (`clouds.wgsl`, `cloud_noise.wgsl`): compute weather, shade,
//!   ray-march and temporal resolve, then fullscreen composite; see [`clouds`].
//! - **Grass** (`grass_cull.wgsl`, `grass.wgsl`, `grass_bake.wgsl`): compute
//!   culls instanced clumps into indirect draws; see [`grass`].
//! - **Skinning** (`skin.wgsl`): compute, poses animated meshes' vertices; see
//!   [`skin`].
//! - **Overlays** (`wireframe.wgsl`, `trajectory.wgsl`, `collision.wgsl`,
//!   `signs.wgsl`): triangle wireframe, predicted flight path, collision shapes and
//!   key prompts; see [`collision`].
//! - **Mipmap** (`mipmap.wgsl`): internal, downsamples texture mip levels.
//!
//! The canvas is rendered through an `-srgb` view, so shaders output linear
//! color and the GPU encodes it.

mod atmosphere;
mod caustics;
mod clouds;
mod collision;
mod contact;
mod exposure;
mod font;
mod geometry;
mod gltf;
mod grass;
mod layouts;
mod material;
mod mesh;
mod msaa;
mod objects;
mod quality;
mod rig;
mod shadows;
mod signs;
mod skin;
mod target_flight;
mod textures;
mod trajectory;
mod viewport;
mod water;

pub use atmosphere::Atmosphere;
pub use clouds::{CloudLayer, USUAL_CLOUDS_SIZE};
pub use geometry::Geometry;
pub use grass::{pack_clump, GRASS_FLOATS, GRASS_LAYER, GRASS_REACH, GRASS_TILE_CAPACITY};
#[cfg(test)]
pub use grass::unpack_clump;
pub use material::{Material, MaterialType, ProceduralBump, TextureSource, Wear};
#[allow(unused_imports)]
pub use mesh::{bounding_sphere, interleave_pbr, Floats, Indices, Mesh, CUBEMAP_UNIFORM_SIZE, PBR_UNIFORM_SIZE, PBR_VERTEX_FLOATS};
pub use quality::{CloudQuality, Detail, Frost, Graded, GrassQuality, Level, Quality, ShadowQuality};
pub use rig::{blend_rotations, Layer, Model, Part, Rig};
pub use signs::Sign;
pub use target_flight::TargetFlight;
pub use trajectory::TrajectoryLines;
#[cfg(test)]
pub use trajectory::MAX_ARROWS;
pub use textures::{Mipmapper, TextureCache, GROUND_MAP_SIZE};
pub use viewport::{EyeView, Viewport, ViewportFlight};
pub use water::Underwater;

use std::cell::RefCell;

use crate::scene::Scene;
use atmosphere::{with_atmosphere, AtmosphereTables, Sunlight};
use caustics::Caustics;
use clouds::{CloudView, Clouds};
use contact::ContactShading;
use exposure::Exposure;
use grass::Grass;
use layouts::Layouts;
use msaa::Msaa;
use shadows::Shadows;
use skin::Skin;
use water::Murk;
use crate::lights::{Light, MAX_LAMPS, MAX_SUNS};
use crate::utils::iter_to_array;
use gloo_utils::format::JsValueSerdeExt;
use gloo_utils::window;
use js_sys::{ArrayBuffer, Float32Array, Uint8Array};
use nalgebra::{Isometry3, Point3, Similarity3, Vector3, Vector4};
use serde::Serialize;
use wasm_bindgen::JsCast;
use wasm_bindgen::JsValue;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
  gpu_buffer_usage, gpu_texture_usage, GpuAdapter, GpuAddressMode, GpuBindGroup,
  GpuBindGroupDescriptor, GpuBindGroupEntry, GpuBindGroupLayout, GpuBlendComponent,
  GpuBlendFactor, GpuBlendOperation, GpuBlendState, GpuBuffer, GpuBufferBinding,
  GpuBufferDescriptor, GpuCanvasAlphaMode, GpuCanvasConfiguration, GpuCanvasContext,
  GpuColorTargetState, GpuCompareFunction, GpuComputePipeline, GpuCullMode, GpuDepthStencilState, GpuDevice,
  GpuFilterMode, GpuFragmentState, GpuFrontFace, GpuIndexFormat, GpuLoadOp, GpuMipmapFilterMode,
  GpuPrimitiveState, GpuPrimitiveTopology, GpuRenderPassColorAttachment,
  GpuRenderPassDepthStencilAttachment, GpuRenderPassDescriptor, GpuRenderPipeline,
  GpuRenderPipelineDescriptor, GpuSampler, GpuSamplerDescriptor, GpuShaderModuleDescriptor,
  GpuStoreOp, GpuTexture, GpuTextureDescriptor, GpuTextureFormat, GpuTextureViewDescriptor,
  GpuVertexAttribute, GpuVertexBufferLayout, GpuVertexFormat,
  GpuVertexState, GpuMultisampleState, GpuPipelineLayout, gpu_color_write, HtmlCanvasElement, Response,
};

/// Size in bytes of the per-frame uniform block (`Frame` in `pbr.wgsl`):
/// view-projection, camera position, ambient, counts, [`MAX_SUNS`] suns and
/// [`MAX_LAMPS`] lamps (two and four `vec4`s each), camera forward, then
/// the shadow cascades (a matrix each, four `vec4`s of cascade data) and the
/// [`NearbyGround`], the [`Room`] and [`Underwater`].
const FRAME_UNIFORM_SIZE: usize =
  4 * (16 + 4 * 3 + 8 * MAX_SUNS + 16 * MAX_LAMPS + 4 + 16 * shadows::CASCADES + 16 + 8 + 24 + 16);

/// `pbr.wgsl` with all it needs.
const PBR_SHADER: &str = concat!(with_atmosphere!("pbr.wgsl"), include_str!("water.wgsl"));

/// Its entry points for [`Renderer::create_depth_pipeline`].
const PBR_DEPTH: (&str, &str) = ("vs_depth", "fs_depth");

/// A building's inside, where the light of the sky and the ground only comes in by
/// its doorway: an arched hall with the doorway in one end.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Room {
  /// Where the middle of the doorway's sill is: +X out of it, +Y up.
  pub at: Isometry3<f64>,
  /// Half its width, the heights of its eaves and roof, and its length (m).
  pub size: [f64; 4],
  /// Exponent of its roof's superellipse.
  pub round: f64,
  /// Half the doorway's width, and its height (m).
  pub door: (f64, f64),
  /// How far the door is open (`0..=1`).
  pub open: f64,
}

impl Room {
  /// Share of the light at the door that ends up all about inside: what comes in is
  /// spread over the walls, and thrown back and forth until they've taken it.
  fn bounced(&self) -> f64 {
    /// Share of the light its insides throw back.
    const WHITE: f64 = 0.7;
    /// What gets in round a shut door, so it's not pitch black.
    const LEAK: f64 = 0.05;
    let [half, eaves, top, length] = self.size;
    let door = 2. * self.door.0 * self.door.1 * self.open;
    // The roof's about as long across as an ellipse's half.
    let round = 2. * eaves + std::f64::consts::PI * ((half * half + (top - eaves).powi(2)) / 2.).sqrt();
    let inside = (2. * half + round) * length + 4. * half * (eaves + top) / 2.;
    let share = door / inside;
    (share * WHITE / (1. - WHITE * (1. - share))).max(LEAK)
  }

  /// Whether `at`, from its sill, is in it.
  fn holds(&self, at: &Point3<f32>) -> bool {
    let [half, _, top, length] = self.size.map(|m| m as f32);
    (-length..0.).contains(&at.x) && at.z.abs() < half && (-1. ..top).contains(&at.y)
  }

  /// As `Frame` in `pbr.wgsl` has it, seen from `view`.
  fn uniforms(&self, view: &EyeView) -> [f32; 24] {
    let to_room = view.pose(&Similarity3::from_isometry(self.at, 1.)).inverse().to_homogeneous();
    let mut data = [0.; 24];
    data[..16].copy_from_slice(to_room.as_slice());
    data[16..20].copy_from_slice(&self.size.map(|m| m as f32));
    data[20..].copy_from_slice(&[self.door.0 * self.open, self.door.1, self.round, self.bounced()].map(|x| x as f32));
    data
  }
}

/// The ground under the player: a patch small enough to have one color.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NearbyGround {
  /// World-space position of the ground patch (m).
  pub point: Point3<f64>,
  /// Linear RGB albedo of the ground patch.
  pub color: [f32; 3],
  /// Share of direct sunlight reaching the patch (`0.0..=1.0`).
  pub sunlit: f32,
}

/// Depth buffer format shared by all depth-tested pipelines and shadow maps
/// (32-bit float for Reversed-Z precision on the main pass).
const DEPTH_FORMAT: GpuTextureFormat = GpuTextureFormat::Depth32float;

/// Writes color but no alpha, so the canvas stays opaque.
const OPAQUE_COLOR: u32 = gpu_color_write::RED | gpu_color_write::GREEN | gpu_color_write::BLUE;

/// A vertex buffer's stride (bytes) and its attributes: `(format, byte offset, location)`.
type BufferLayout<'a> = (f64, &'a [(GpuVertexFormat, f64, u32)]);

/// One interleaved buffer per mesh (see `mesh::PBR_VERTEX_FLOATS`): a single
/// bind per draw instead of one per attribute.
const PBR_BUFFERS: &[BufferLayout] = &[(
  (mesh::PBR_VERTEX_FLOATS * 4) as f64,
  &[
    (GpuVertexFormat::Float32x3, 0., 0),  // position
    (GpuVertexFormat::Float32x3, 12., 1), // normal
    (GpuVertexFormat::Float32x4, 24., 2), // tangent
    (GpuVertexFormat::Float32x2, 40., 3), // uv
    (GpuVertexFormat::Float32x3, 48., 4), // color
    (GpuVertexFormat::Float32x2, 60., 5), // surface (roughness, metallic)
  ],
)];

/// The main pass's pipelines for meshes, all for the same number of samples.
struct Pipelines {
  /// Line pipeline for the wireframe overlay (`wireframe.wgsl`).
  wireframe: GpuRenderPipeline,
  /// Skybox (cube map) pipeline.
  cubemap: GpuRenderPipeline,
  /// PBR mesh pipeline (back-face culled).
  pbr: GpuRenderPipeline,
  /// PBR mesh pipeline with alpha blending, back-face culling, and depth writes disabled (front faces).
  transparent: GpuRenderPipeline,
  /// PBR mesh pipeline with culling disabled, for opaque double-sided surfaces:
  /// see-through texels are left out.
  double_sided: GpuRenderPipeline,
  /// PBR mesh pipeline with alpha blending, front-face culling, and depth writes disabled (back faces of double-sided transparent meshes).
  transparent_back: GpuRenderPipeline,
  /// Depth-only pre-pass for the front faces of double-sided transparent meshes.
  transparent_depth: GpuRenderPipeline,
  /// Depth-only pipeline for the back faces of double-sided transparent meshes.
  transparent_back_depth: GpuRenderPipeline,
  /// The same two for a view that's partly under water: each only where it's
  /// seen from its own side. Apart, as they cost the GPU its early depth test.
  split_depth: GpuRenderPipeline,
  split_back_depth: GpuRenderPipeline,
}

/// Owns the canvas, GPU device, pipelines, render targets and shared GPU state.
pub struct Renderer {
  /// Full-window canvas being drawn to.
  canvas: HtmlCanvasElement,
  /// WebGPU context of `canvas`; provides the swap-chain texture.
  context: GpuCanvasContext,
  /// Logical GPU device.
  device: GpuDevice,
  /// Every mesh's uniforms.
  objects: objects::Objects,
  /// `-srgb` view format of the canvas, used as the render target format.
  surface_format: GpuTextureFormat,
  exposure: Exposure,
  /// Where the last frame was seen from (world).
  last_eye: Point3<f64>,
  /// What the main pass draws meshes with.
  pipelines: Pipelines,
  /// What those bind.
  layouts: Layouts,
  /// Group 0 for `pipeline_pbr_transparent_back_depth` (frame uniforms only).
  frame_bind_group_transparent_back_depth: GpuBindGroup,
  /// Group 0 for `pipeline_pbr_transparent_depth` (frame uniforms only).
  frame_bind_group_transparent_depth: GpuBindGroup,
  /// Depth-only pipeline for opaque meshes near the camera, feeding [`ContactShading`].
  pipeline_near_depth: GpuRenderPipeline,
  /// Group 0 for `pipeline_near_depth` (frame uniforms only).
  frame_bind_group_near_depth: GpuBindGroup,
  /// Screen-space contact shading pass; see [`ContactShading`] and [`Renderer::set_contact_shading`].
  contact: ContactShading,
  /// Whether contact shading runs; see [`Renderer::set_contact_shading`].
  contact_shading: bool,
  /// See [`Renderer::set_grass_quality`].
  grass_quality: GrassQuality,
  /// How well shadows are drawn; see [`Renderer::set_shadow_quality`].
  shadow_quality: ShadowQuality,
  /// What the main pass draws into, if it's antialiased.
  msaa: Option<Msaa>,
  /// Largest canvas side (px) the GPU takes.
  most_pixels: u32,
  /// The sea around the eye, if any of the view may be under it; see
  /// [`Renderer::set_underwater`].
  underwater: Option<Underwater>,
  murk: Murk,
  caustics: Caustics,
  /// Group 0 for `pipeline_wireframe` (frame uniforms only).
  frame_bind_group_wireframe: GpuBindGroup,
  /// Whether PBR meshes get a wireframe overlay;
  /// see [`Renderer::set_wireframe`].
  wireframe: bool,
  /// The shuttle's predicted path; see [`Renderer::set_trajectory`].
  trajectory: trajectory::Trajectory,
  signs: signs::Signs,
  /// The physics shapes; see [`Renderer::set_collision_view`].
  collision: collision::CollisionView,
  /// Whether [`Self::collision`] is drawn.
  collision_view: bool,
  /// What the next frame's collision view draws besides the colliders.
  collision_support: Option<collision::Support>,
  /// See [`Renderer::set_occlusion_view`].
  occlusion_view: bool,
  /// Opaque ball `(centre, radius)` that hides what's behind it, e.g. the
  /// planet below its lowest ground; see [`Renderer::set_occluder`].
  occluder: Option<(Point3<f64>, f64)>,
  /// The air as set, in the world; drawn relative to the eye.
  air: Atmosphere,
  /// What the last [`Renderer::render`] did; see [`RenderStats`].
  stats: RenderStats,
  /// Poses skinned meshes; see [`Skin`].
  pipeline_skin: GpuComputePipeline,
  /// Depth/stencil target sized to the canvas. Kept alive for `depth_attachment`.
  depth_texture: GpuTexture,
  /// Color attachment; its view is swapped each frame.
  color_attachment: GpuRenderPassColorAttachment,
  /// Depth attachment, cleared each frame.
  depth_attachment: GpuRenderPassDepthStencilAttachment,
  /// Reused render pass descriptor.
  render_pass_descriptor: GpuRenderPassDescriptor,
  /// Shared trilinear, anisotropic, repeating sampler.
  sampler: GpuSampler,
  /// PBR group 0 uniforms: camera, lights, shadow cascades and nearby ground.
  frame_buffer: GpuBuffer,
  /// PBR group 0 for `pipeline_pbr` (frame uniforms, sampler, environment,
  /// shadows, atmosphere, contact map, cloud shade).
  frame_bind_group: GpuBindGroup,
  /// PBR group 0 for `pipeline_pbr_double_sided`.
  frame_bind_group_double_sided: GpuBindGroup,
  /// PBR group 0 for `pipeline_pbr_transparent`.
  frame_bind_group_transparent: GpuBindGroup,
  /// PBR group 0 for `pipeline_pbr_transparent_back`.
  frame_bind_group_transparent_back: GpuBindGroup,
  /// The night sky: the scene's skybox once loaded, a black 1×1 cube until
  /// then.
  stars: GpuTexture,
  /// The map of the ground's colors, filled by [`Self::set_ground_colors`].
  ground_colors: GpuTexture,
  /// Ground patch under the player for bounce light; see [`Renderer::set_nearby_ground`].
  nearby_ground: Option<NearbyGround>,
  room: Option<Room>,
  /// The planet's air lookup tables and reflected environment cube.
  atmosphere: AtmosphereTables,
  /// Group 2 of the skybox pipeline: the air in front of the stars.
  sky_bind_group: GpuBindGroup,
  /// Cascaded shadow maps for the active shadow caster (sun, or moon after sunset).
  shadows: Shadows,
  /// See [`Renderer::set_clouds`].
  clouds: Clouds,
  /// Uploaded textures by source, so shared images upload once.
  textures: RefCell<TextureCache>,
  /// Mip level generation.
  mipmapper: Mipmapper,
  /// The grass around the eye.
  grass: RefCell<Grass>,
}

impl Renderer {
  /// Creates a `Depth32float` texture and a Reversed-Z clearing attachment (`0.0` = far).
  fn create_depth_texture(
    device: &GpuDevice,
    width: u32,
    height: u32,
  ) -> (GpuTexture, GpuRenderPassDepthStencilAttachment) {
    let depth_texture = device.create_texture(&GpuTextureDescriptor::new(
      DEPTH_FORMAT,
      &iter_to_array([width, height]),
      gpu_texture_usage::RENDER_ATTACHMENT | gpu_texture_usage::TEXTURE_BINDING,
    ));
    let mut depth_attachment =
      GpuRenderPassDepthStencilAttachment::new(&depth_texture.create_view());
    depth_attachment
      .depth_clear_value(0.)
      .depth_load_op(GpuLoadOp::Clear)
      .depth_store_op(GpuStoreOp::Store);
    (depth_texture, depth_attachment)
  }

  /// Builds a triangle-list render pipeline with `layout` (`"auto"` if none), entry
  /// points `vs_main` / `fragment`, for targets of `samples` a pixel.
  ///
  /// `depth` is `(compare, write)`; `None` disables depth testing.
  /// When `blend` is `true`, standard source-over alpha blending is enabled.
  pub fn create_pipeline(
    device: &GpuDevice,
    label: &str,
    shader: &str,
    fragment: &str,
    buffers: &[BufferLayout],
    target: GpuTextureFormat,
    cull: GpuCullMode,
    depth: Option<(GpuCompareFunction, bool)>,
    blend: bool,
    layout: Option<&GpuPipelineLayout>,
    samples: u32,
  ) -> GpuRenderPipeline {
    let module = device.create_shader_module(&GpuShaderModuleDescriptor::new(shader));
    let mut vertex = GpuVertexState::new(&module);
    vertex.entry_point("vs_main");
    vertex.buffers(&iter_to_array(buffers.iter().map(|(stride, attributes)| {
      GpuVertexBufferLayout::new(
        *stride,
        &iter_to_array(
          attributes
            .iter()
            .map(|&(format, offset, location)| GpuVertexAttribute::new(format, offset, location)),
        ),
      )
    })));
    let mut color_target = GpuColorTargetState::new(target);
    // Cutouts' alpha is how much of the pixel they cover (`coverage` in
    // `pbr.wgsl`), which mustn't show the page through the canvas.
    let cutout = samples > 1 && fragment == "fs_cutout";
    if cutout {
      color_target.write_mask(OPAQUE_COLOR);
    }
    if blend {
      let mut color_blend = GpuBlendComponent::new();
      color_blend
        .src_factor(GpuBlendFactor::SrcAlpha)
        .dst_factor(GpuBlendFactor::OneMinusSrcAlpha)
        .operation(GpuBlendOperation::Add);
      let mut alpha_blend = GpuBlendComponent::new();
      alpha_blend
        .src_factor(GpuBlendFactor::One)
        .dst_factor(GpuBlendFactor::OneMinusSrcAlpha)
        .operation(GpuBlendOperation::Add);
      color_target.blend(&GpuBlendState::new(&alpha_blend, &color_blend));
    }
    let mut fragment_state = GpuFragmentState::new(&module, &iter_to_array([color_target]));
    fragment_state.entry_point(fragment);
    let mut descriptor = GpuRenderPipelineDescriptor::new(&layout.map_or("auto".into(), JsValue::from), &vertex);
    descriptor
      .label(label)
      .fragment(&fragment_state)
      .multisample(GpuMultisampleState::new().count(samples).alpha_to_coverage_enabled(cutout))
      .primitive(
        GpuPrimitiveState::new()
          .front_face(GpuFrontFace::Ccw)
          .cull_mode(cull)
          .topology(GpuPrimitiveTopology::TriangleList),
      );
    if let Some((compare, write)) = depth {
      descriptor.depth_stencil(
        GpuDepthStencilState::new(DEPTH_FORMAT)
          .depth_compare(compare)
          .depth_write_enabled(write),
      );
    }
    device.create_render_pipeline(&descriptor)
  }

  /// Line pipeline for the wireframe overlay: no vertex buffers (the shader
  /// reads indices and positions from storage), depth tested but not written.
  fn create_wireframe_pipeline(device: &GpuDevice, target: GpuTextureFormat, layout: &GpuPipelineLayout, samples: u32) -> GpuRenderPipeline {
    let module = device.create_shader_module(&GpuShaderModuleDescriptor::new(concat!(include_str!("tone.wgsl"), include_str!("wireframe.wgsl"))));
    let mut vertex = GpuVertexState::new(&module);
    vertex.entry_point("vs_main");
    let mut fragment = GpuFragmentState::new(&module, &iter_to_array([GpuColorTargetState::new(target)]));
    fragment.entry_point("fs_main");
    let mut descriptor = GpuRenderPipelineDescriptor::new(layout, &vertex);
    descriptor
      .label("Wireframe pipeline")
      .multisample(GpuMultisampleState::new().count(samples))
      .fragment(&fragment)
      .primitive(GpuPrimitiveState::new().topology(GpuPrimitiveTopology::LineList))
      .depth_stencil(
        GpuDepthStencilState::new(DEPTH_FORMAT)
          .depth_compare(GpuCompareFunction::GreaterEqual)
          .depth_write_enabled(false),
      );
    device.create_render_pipeline(&descriptor)
  }

  /// Depth-only pipeline for `shader`'s `entries` (vertex and fragment): writes the
  /// depth of the nearest face `cull` leaves. The fragment one only runs with a
  /// color `target` in the pass, its writes masked off.
  fn create_depth_pipeline(
    device: &GpuDevice,
    label: &str,
    shader: &str,
    (vertex_entry, fragment_entry): (&str, &str),
    buffers: &[BufferLayout],
    target: Option<GpuTextureFormat>,
    cull: GpuCullMode,
    layout: &GpuPipelineLayout,
    samples: u32,
  ) -> GpuRenderPipeline {
    let module = device.create_shader_module(&GpuShaderModuleDescriptor::new(shader));
    let mut vertex = GpuVertexState::new(&module);
    vertex.entry_point(vertex_entry);
    vertex.buffers(&iter_to_array(buffers.iter().map(|(stride, attributes)| {
      GpuVertexBufferLayout::new(
        *stride,
        &iter_to_array(
          attributes
            .iter()
            .map(|&(format, offset, location)| GpuVertexAttribute::new(format, offset, location)),
        ),
      )
    })));
    let mut descriptor = GpuRenderPipelineDescriptor::new(layout, &vertex);
    descriptor.multisample(GpuMultisampleState::new().count(samples));
    if let Some(target) = target {
      let mut color_target = GpuColorTargetState::new(target);
      color_target.write_mask(0);
      let mut fragment = GpuFragmentState::new(&module, &iter_to_array([color_target]));
      fragment.entry_point(fragment_entry);
      descriptor.fragment(&fragment);
    }
    descriptor
      .label(label)
      .primitive(
        GpuPrimitiveState::new()
          .front_face(GpuFrontFace::Ccw)
          .cull_mode(cull)
          .topology(GpuPrimitiveTopology::TriangleList),
      )
      .depth_stencil(
        GpuDepthStencilState::new(DEPTH_FORMAT)
          .depth_compare(GpuCompareFunction::Greater)
          .depth_write_enabled(true),
      );
    device.create_render_pipeline(&descriptor)
  }

  /// The main pass's pipelines for meshes, for targets of `samples` a pixel.
  fn create_pipelines(device: &GpuDevice, layouts: &Layouts, format: GpuTextureFormat, samples: u32) -> Pipelines {
    // Greater-or-equal, as the near meshes' depth is there already.
    let pbr = Self::create_pipeline(
      device,
      "PBR pipeline",
      PBR_SHADER,
      "fs_main",
      PBR_BUFFERS,
      format,
      GpuCullMode::Back,
      Some((GpuCompareFunction::GreaterEqual, true)),
      false,
      Some(&layouts.pbr),
      samples,
    );
    let double_sided = Self::create_pipeline(
      device,
      "PBR double-sided pipeline",
      PBR_SHADER,
      "fs_cutout",
      PBR_BUFFERS,
      format,
      GpuCullMode::None,
      Some((GpuCompareFunction::GreaterEqual, true)),
      false,
      Some(&layouts.pbr),
      samples,
    );
    // Greater-or-equal: front faces of double-sided transparent meshes pass
    // exactly where their depth pre-pass left the nearest layer.
    let transparent = Self::create_pipeline(
      device,
      "PBR transparent front pipeline",
      PBR_SHADER,
      "fs_main",
      PBR_BUFFERS,
      format,
      GpuCullMode::Back,
      Some((GpuCompareFunction::GreaterEqual, false)),
      true,
      Some(&layouts.pbr),
      samples,
    );
    let transparent_depth = Self::create_depth_pipeline(
      device,
      "PBR transparent depth pre-pass pipeline",
      PBR_SHADER,
      PBR_DEPTH,
      PBR_BUFFERS,
      Some(format),
      GpuCullMode::Back,
      &layouts.depth,
      samples,
    );
    let transparent_back = Self::create_pipeline(
      device,
      "PBR transparent back pipeline",
      PBR_SHADER,
      "fs_main",
      PBR_BUFFERS,
      format,
      GpuCullMode::Front,
      Some((GpuCompareFunction::GreaterEqual, false)),
      true,
      Some(&layouts.pbr),
      samples,
    );
    let transparent_back_depth = Self::create_depth_pipeline(
      device,
      "PBR transparent back depth pipeline",
      PBR_SHADER,
      PBR_DEPTH,
      PBR_BUFFERS,
      Some(format),
      GpuCullMode::Front,
      &layouts.depth,
      samples,
    );
    let split = |label, cull| {
      let entries = ("vs_split", "fs_split");
      Self::create_depth_pipeline(device, label, PBR_SHADER, entries, PBR_BUFFERS, Some(format), cull, &layouts.depth, samples)
    };
    let split_depth = split("Waterline depth pipeline", GpuCullMode::Back);
    let split_back_depth = split("Waterline back depth pipeline", GpuCullMode::Front);
    // Skybox sits at depth 0 (Reversed-Z far plane): drawn wherever nothing else
    // is, in any order, without writing depth.
    let cubemap = Self::create_pipeline(
      device,
      "Cube map pipeline",
      with_atmosphere!("shader_cube.wgsl"),
      "fs_main",
      &[(12., &[(GpuVertexFormat::Float32x3, 0., 0)])],
      format,
      GpuCullMode::Front,
      Some((GpuCompareFunction::GreaterEqual, false)),
      false,
      Some(&layouts.sky),
      samples,
    );
    let wireframe = Self::create_wireframe_pipeline(device, format, &layouts.wireframe, samples);
    Pipelines { pbr, double_sided, transparent, transparent_back, transparent_depth, transparent_back_depth, split_depth, split_back_depth, cubemap, wireframe }
  }

  /// Creates a window-sized canvas (not yet attached to the DOM), requests a
  /// GPU device and builds all pipelines. `antialiased`:
  /// see [`Self::set_antialiased`].
  ///
  /// # Errors
  /// If WebGPU is unsupported or adapter/device/context acquisition fails.
  pub async fn new(antialiased: bool) -> Result<Self, JsValue> {
    let canvas = window()
      .document()
      .unwrap()
      .create_element("canvas")?
      .dyn_into::<HtmlCanvasElement>()?;
    let gpu = window().navigator().gpu();
    let adapter = JsFuture::from(gpu.request_adapter())
      .await?
      .dyn_into::<GpuAdapter>()?;
    let device = JsFuture::from(adapter.request_device())
      .await?
      .dyn_into::<GpuDevice>()?;
    let context = canvas
      .get_context("webgpu")?
      .unwrap()
      .dyn_into::<GpuCanvasContext>()?;
    let (width, height) = get_window_dimension();
    canvas.set_width(width);
    canvas.set_height(height);

    let canvas_format = gpu.get_preferred_canvas_format();
    let surface_format = match canvas_format {
      GpuTextureFormat::Bgra8unorm => GpuTextureFormat::Bgra8unormSrgb,
      GpuTextureFormat::Rgba8unorm => GpuTextureFormat::Rgba8unormSrgb,
      other => other,
    };
    let mut ctx_config = GpuCanvasConfiguration::new(&device, canvas_format);
    ctx_config
      .alpha_mode(GpuCanvasAlphaMode::Premultiplied)
      .view_formats(&iter_to_array([JsValue::from(surface_format)]));
    context.configure(&ctx_config);
    let samples = if antialiased { Msaa::SAMPLES } else { 1 };
    let msaa = antialiased.then(|| Msaa::new(&device, Exposure::FORMAT, (width, height)));

    let mut color_attachment = GpuRenderPassColorAttachment::new(
      GpuLoadOp::Clear,
      GpuStoreOp::Store,
      &context.get_current_texture().create_view(),
    );
    color_attachment.clear_value(&JsValue::from_serde(&Color::rgb(0., 0., 0.)).unwrap());
    let (depth_texture, depth_attachment) = Self::create_depth_texture(&device, width, height);
    let mut render_pass_descriptor =
      GpuRenderPassDescriptor::new(&iter_to_array([JsValue::from(&color_attachment)]));
    render_pass_descriptor.depth_stencil_attachment(&depth_attachment);

    let layouts = Layouts::new(&device);
    let pipelines = Self::create_pipelines(&device, &layouts, Exposure::FORMAT, samples);
    let pipeline_near_depth = Self::create_depth_pipeline(
      &device,
      "Near depth pipeline",
      PBR_SHADER,
      PBR_DEPTH,
      PBR_BUFFERS,
      None,
      GpuCullMode::Back,
      &layouts.depth,
      1,
    );

    let mut sampler_desc = GpuSamplerDescriptor::new();
    sampler_desc
      .address_mode_u(GpuAddressMode::Repeat)
      .address_mode_v(GpuAddressMode::Repeat)
      .mag_filter(GpuFilterMode::Linear)
      .min_filter(GpuFilterMode::Linear)
      .mipmap_filter(GpuMipmapFilterMode::Linear)
      .max_anisotropy(8);
    let sampler = device.create_sampler_with_descriptor(&sampler_desc);

    let frame_buffer = device.create_buffer(&GpuBufferDescriptor::new(
      FRAME_UNIFORM_SIZE as f64,
      gpu_buffer_usage::UNIFORM | gpu_buffer_usage::COPY_DST,
    ));
    let mipmapper = Mipmapper::new(&device);
    let stars = TextureCache::solid(&device, [0, 0, 0, 255], true, 6);
    let ground_colors = textures::ground_colors(&device, &mipmapper);
    let atmosphere = AtmosphereTables::new(&device, &stars, &ground_colors);
    let sky_bind_group = atmosphere.sky_bind_group(&device, &pipelines.cubemap);
    let shadows = Shadows::new(&device, ShadowQuality::default().resolution as u32);
    let contact = ContactShading::new(&device, &depth_texture);
    let exposure = Exposure::new(&device, surface_format, &depth_texture);
    let murk = Murk::new(&device, &layouts, Exposure::FORMAT, &depth_texture);
    let mut clouds = Clouds::new(&device, Exposure::FORMAT);
    clouds.bind(&device, &atmosphere, &depth_texture);
    let caustics = Caustics::new(&device);
    let frame_group = |pipeline| {
      Self::frame_bind_group(&device, pipeline, &frame_buffer, &sampler, &atmosphere, &shadows, &contact, &clouds, &caustics)
    };
    let frame_bind_group = frame_group(&pipelines.pbr);
    let frame_bind_group_double_sided = frame_group(&pipelines.double_sided);
    let frame_bind_group_transparent = frame_group(&pipelines.transparent);
    let frame_bind_group_transparent_back = frame_group(&pipelines.transparent_back);
    let mut grass = Grass::new(&device, Exposure::FORMAT, samples);
    grass.frame_groups = Some(grass.pipelines().map(frame_group));
    let mut trajectory = trajectory::Trajectory::new(&device, surface_format);
    trajectory.bind(&device, &frame_buffer);
    let signs = signs::Signs::new(&device, &mipmapper, surface_format, &frame_buffer)?;
    let collision = collision::CollisionView::new(&device, Exposure::FORMAT, &frame_buffer, samples);
    let frame_bind_group_wireframe = device.create_bind_group(&GpuBindGroupDescriptor::new(
      &iter_to_array([JsValue::from(&GpuBindGroupEntry::new(
        0,
        &GpuBufferBinding::new(&frame_buffer),
      ))]),
      &pipelines.wireframe.get_bind_group_layout(0),
    ));
    let frame_bind_group_transparent_depth = device.create_bind_group(&GpuBindGroupDescriptor::new(
      &iter_to_array([JsValue::from(&GpuBindGroupEntry::new(
        0,
        &GpuBufferBinding::new(&frame_buffer),
      ))]),
      &pipelines.transparent_depth.get_bind_group_layout(0),
    ));

    let frame_bind_group_transparent_back_depth = device.create_bind_group(&GpuBindGroupDescriptor::new(
      &iter_to_array([JsValue::from(&GpuBindGroupEntry::new(
        0,
        &GpuBufferBinding::new(&frame_buffer),
      ))]),
      &pipelines.transparent_back_depth.get_bind_group_layout(0),
    ));

    let frame_bind_group_near_depth = device.create_bind_group(&GpuBindGroupDescriptor::new(
      &iter_to_array([JsValue::from(&GpuBindGroupEntry::new(
        0,
        &GpuBufferBinding::new(&frame_buffer),
      ))]),
      &pipeline_near_depth.get_bind_group_layout(0),
    ));

    let pipeline_skin = Skin::pipeline(&device);

    let most_pixels = device.limits().max_texture_dimension_2d();

    Ok(Self {
      canvas,
      context,
      objects: objects::Objects::new(&device),
      device,
      surface_format,
      exposure,
      last_eye: Point3::origin(),
      pipelines,
      layouts,
      frame_bind_group_transparent_depth,
      frame_bind_group_transparent_back_depth,
      pipeline_near_depth,
      frame_bind_group_near_depth,
      contact,
      contact_shading: false,
      grass_quality: GrassQuality::default(),
      shadow_quality: ShadowQuality::default(),
      msaa,
      most_pixels,
      underwater: None,
      murk,
      caustics,
      frame_bind_group_wireframe,
      wireframe: false,
      trajectory,
      signs,
      collision,
      collision_view: false,
      collision_support: None,
      occlusion_view: false,
      occluder: None,
      air: Atmosphere::default(),
      stats: RenderStats::default(),
      pipeline_skin,
      depth_texture,
      color_attachment,
      depth_attachment,
      render_pass_descriptor,
      sampler,
      frame_buffer,
      frame_bind_group,
      frame_bind_group_double_sided,
      frame_bind_group_transparent,
      frame_bind_group_transparent_back,
      stars,
      ground_colors,
      nearby_ground: None,
      room: None,
      atmosphere,
      sky_bind_group,
      shadows,
      clouds,
      textures: RefCell::new(TextureCache::default()),
      mipmapper,
      grass: RefCell::new(grass),
    })
  }

  /// Builds PBR bind group 0 for `pipeline`.
  fn frame_bind_group(
    device: &GpuDevice,
    pipeline: &GpuRenderPipeline,
    frame_buffer: &GpuBuffer,
    sampler: &GpuSampler,
    atmosphere: &AtmosphereTables,
    shadows: &Shadows,
    contact: &ContactShading,
    clouds: &Clouds,
    caustics: &Caustics,
  ) -> GpuBindGroup {
    let mut entries = vec![
      GpuBindGroupEntry::new(0, &GpuBufferBinding::new(frame_buffer)),
      GpuBindGroupEntry::new(1, sampler),
      GpuBindGroupEntry::new(2, atmosphere.environment_cube()),
      GpuBindGroupEntry::new(3, &shadows.array_view),
      GpuBindGroupEntry::new(4, &shadows.sampler),
    ];
    entries.extend(atmosphere.surface_entries());
    entries.push(GpuBindGroupEntry::new(14, &contact.map));
    entries.push(GpuBindGroupEntry::new(15, &clouds.shade_cube));
    entries.push(GpuBindGroupEntry::new(16, &caustics.view));
    device.create_bind_group(&GpuBindGroupDescriptor::new(
      &iter_to_array(entries.iter().map(JsValue::from)),
      &pipeline.get_bind_group_layout(0),
    ))
  }

  /// Shows and reflects `stars` (a cube texture) as the night sky.
  fn set_stars(&mut self, stars: GpuTexture) {
    let air = self.atmosphere.air;
    self.atmosphere = AtmosphereTables::new(&self.device, &stars, &self.ground_colors);
    self.atmosphere.air = air;
    self.sky_bind_group = self.atmosphere.sky_bind_group(&self.device, &self.pipelines.cubemap);
    self.stars = stars;
    self.clouds.bind(&self.device, &self.atmosphere, &self.depth_texture);
    self.renew_frame_groups();
  }

  /// Makes PBR group 0 again, after something in it was replaced.
  fn renew_frame_groups(&mut self) {
    let frame_group = |pipeline| {
      Self::frame_bind_group(
        &self.device, pipeline, &self.frame_buffer, &self.sampler, &self.atmosphere, &self.shadows, &self.contact,
        &self.clouds, &self.caustics,
      )
    };
    self.frame_bind_group = frame_group(&self.pipelines.pbr);
    self.frame_bind_group_double_sided = frame_group(&self.pipelines.double_sided);
    self.frame_bind_group_transparent = frame_group(&self.pipelines.transparent);
    self.frame_bind_group_transparent_back = frame_group(&self.pipelines.transparent_back);
    let grass = self.grass.borrow().pipelines().map(frame_group);
    self.grass.get_mut().frame_groups = Some(grass);
  }

  /// Puts grass tile `key` in: [`GRASS_FLOATS`] floats a clump, positioned from
  /// `origin`, which is from the planet's centre in its frame (see
  /// [`Self::set_grass_frame`]), scattered with `share` of the grass's thickest;
  /// below 0, with all of it, to be drawn as it is from `-share` m off, wherever it is.
  pub fn put_grass(&self, key: u64, origin: [f64; 3], share: f32, clumps: &Floats) {
    self.grass.borrow_mut().put(&self.device.queue(), key, origin, share, clumps);
  }

  /// Whether grass tile `key` is in.
  pub fn has_grass(&self, key: u64) -> bool {
    self.grass.borrow().has(key)
  }

  /// Takes grass tile `key` out.
  pub fn drop_grass(&self, key: u64) {
    self.grass.borrow_mut().drop_tile(key);
  }

  /// Takes all grass out.
  pub fn clear_grass(&self) {
    self.grass.borrow_mut().clear();
  }

  /// The planet's centre and rotation, which grass tiles are placed by.
  pub fn set_grass_frame(&self, center: Vector3<f64>, rotation: nalgebra::UnitQuaternion<f64>) {
    self.grass.borrow_mut().set_frame(center, rotation);
  }

  /// Shows each clump of grass in a color for its layer (see
  /// [`grass::Grass::set_lod_view`]).
  pub fn set_grass_lod_view(&self, on: bool) {
    self.grass.borrow_mut().set_lod_view(on);
  }

  /// The room to keep the light outside out of.
  pub fn set_room(&mut self, room: Option<Room>) {
    self.room = room;
  }

  /// The ground under the player, for the light it reflects onto things there.
  pub fn set_nearby_ground(&mut self, ground: Option<NearbyGround>) {
    self.nearby_ground = ground;
  }

  /// The map of the ground's colors (see [`Self::set_ground_colors`]).
  fn ground_colors(&self) -> &GpuTexture {
    &self.ground_colors
  }

  /// Has the next frame work out anew what shiny surfaces reflect.
  fn refresh_reflections(&self) {
    self.atmosphere.stale.set(true);
  }

  /// Turns the shade where things touch on or off: a waste of time when nothing
  /// is near the camera.
  pub fn set_contact_shading(&mut self, on: bool) {
    self.contact_shading = on;
  }

  /// How well the sun (or the moon) casts shadows. Off, no shadow maps are
  /// drawn and everything it lights is lit; mountains still shade the land, and
  /// clouds the ground.
  pub fn set_shadow_quality(&mut self, quality: ShadowQuality) {
    if quality == self.shadow_quality {
      return;
    }
    let was_on = std::mem::replace(&mut self.shadow_quality, quality).on();
    if quality.resolution as u32 != self.shadows.map_size() {
      self.shadows.set_map_size(&self.device, quality.resolution as u32);
      self.renew_frame_groups();
    } else if !was_on {
      // The far maps are from before they were off.
      self.shadows.forget();
    }
  }

  /// Smooths edges with MSAA, or not. Everything the main pass draws with is made
  /// again for the other number of samples, which takes a moment, so only when it
  /// changes; meshes stay as they are ([`Layouts`]).
  pub fn set_antialiased(&mut self, on: bool) {
    if on == self.antialiased() {
      return;
    }
    if let Some(old) = self.msaa.take() {
      old.destroy();
    }
    let (device, format) = (&self.device, Exposure::FORMAT);
    self.msaa = on.then(|| Msaa::new(device, format, (self.canvas.width(), self.canvas.height())));
    let samples = if on { Msaa::SAMPLES } else { 1 };
    self.pipelines = Self::create_pipelines(device, &self.layouts, format, samples);
    self.grass.get_mut().set_samples(device, format, samples);
    self.collision = collision::CollisionView::new(device, format, &self.frame_buffer, samples);
    self.color_attachment = GpuRenderPassColorAttachment::new(
      GpuLoadOp::Clear,
      GpuStoreOp::Store,
      &self.context.get_current_texture().create_view(),
    );
    self.color_attachment.clear_value(&JsValue::from_serde(&Color::rgb(0., 0., 0.)).unwrap());
    self.renew_frame_groups();
  }

  /// Whether edges are smoothed with MSAA.
  pub fn antialiased(&self) -> bool {
    self.msaa.is_some()
  }

  /// How the grass is drawn, or whether it's left out (the **Settings** menu's
  /// **Grass**).
  pub fn set_grass_quality(&mut self, quality: GrassQuality) {
    self.grass_quality = quality;
  }

  /// Surrounds the planet with `air`, lit by the scene's first sun.
  pub fn set_atmosphere(&mut self, air: Atmosphere) {
    self.air = air;
  }

  /// How finely the clouds are drawn (the **Settings** menu's **Clouds**).
  pub fn set_cloud_quality(&mut self, quality: CloudQuality) {
    self.clouds.quality = quality;
  }

  /// Puts a layer of clouds in the air (`None`: clear skies), leaving out those
  /// within `clear_around` metres of the camera.
  pub fn set_clouds(&mut self, layer: Option<CloudLayer>, clear_around: f32) {
    self.clouds.set(layer, clear_around);
  }

  /// Lets the wind carry the clouds for `seconds`.
  pub fn pass_clouds(&mut self, seconds: f32) {
    self.clouds.pass(seconds);
  }

  /// Whether there are clouds to draw: a layer is set and the climate's usual
  /// clouds have been uploaded.
  pub fn clouds_ready(&self) -> bool {
    self.clouds.showing().is_some()
  }

  /// Uploads the climate's usual cloud cover and height map: 6 faces of
  /// [`USUAL_CLOUDS_SIZE`]² RGBA texels `(cover, towers, _, _)` in the
  /// planet's own frame; see [`CloudLayer`].
  pub fn set_usual_clouds(&self, pixels: &[u8]) {
    self.clouds.set_usual(&self.device.queue(), pixels);
  }

  /// Shared trilinear, anisotropic, repeating sampler.
  pub fn texture_sampler(&self) -> &GpuSampler {
    &self.sampler
  }
  /// The canvas being rendered to.
  pub fn canvas(&self) -> &HtmlCanvasElement {
    &self.canvas
  }
  /// The GPU device, for creating resources.
  pub fn device(&self) -> &GpuDevice {
    &self.device
  }
  /// PBR pipeline matching `(double_sided, transparent)` (for bind group layouts).
  pub fn pipeline_pbr_for(&self, double_sided: bool, transparent: bool) -> &GpuRenderPipeline {
    if transparent {
      &self.pipelines.transparent
    } else if double_sided {
      &self.pipelines.double_sided
    } else {
      &self.pipelines.pbr
    }
  }
  /// Front-face culled PBR pipeline used for the back-face pass of
  /// double-sided transparent meshes (drawn before front faces).
  pub fn pipeline_pbr_transparent_back(&self) -> &GpuRenderPipeline {
    &self.pipelines.transparent_back
  }
  /// Depth pre-pass pipeline for double-sided transparent meshes (its group 1
  /// holds only the object uniforms).
  pub fn pipeline_pbr_transparent_depth(&self) -> &GpuRenderPipeline {
    &self.pipelines.transparent_depth
  }
  /// PBR frame bind group matching `pipeline_pbr_for(double_sided, transparent)`.
  fn frame_bind_group_for(&self, double_sided: bool, transparent: bool) -> &GpuBindGroup {
    if transparent {
      &self.frame_bind_group_transparent
    } else if double_sided {
      &self.frame_bind_group_double_sided
    } else {
      &self.frame_bind_group
    }
  }
  /// Cube map pipeline (for bind group layouts).
  pub fn pipeline_cubemap(&self) -> &GpuRenderPipeline {
    &self.pipelines.cubemap
  }
  /// Skinning pipeline.
  pub fn skin_pipeline(&self) -> &GpuComputePipeline {
    &self.pipeline_skin
  }
  /// Uploaded-texture cache.
  pub fn texture_cache(&self) -> &RefCell<TextureCache> {
    &self.textures
  }
  /// Mip level generator.
  pub fn mipmapper(&self) -> &Mipmapper {
    &self.mipmapper
  }

  /// The shadow cascade pipeline (for casters' bind group layouts).
  pub fn shadow_pipeline(&self) -> &GpuRenderPipeline {
    self.shadows.pipeline()
  }

  /// Casts sun shadows over camera depths `near..far` (metres along the view
  /// direction): call each frame, e.g. reaching farther the higher the camera.
  pub fn set_shadow_range(&mut self, near: f32, far: f32) {
    self.shadows.set_range(near, far);
  }

  /// The bodies moving this frame, each a world centre and a radius that
  /// holds it: shadow maps that would otherwise be reused from last frame
  /// are redrawn where they are, so their shadows keep up.
  pub fn set_moving_casters(&mut self, moving: Vec<(nalgebra::Vector3<f64>, f32)>) {
    self.shadows.set_moving(moving);
  }

  /// Draws `lines` over the world from the next frame: the shuttle's
  /// predicted path. Empty draws nothing.
  pub fn set_trajectory(&mut self, lines: TrajectoryLines) {
    self.trajectory.set(lines);
  }

  /// Stands `signs` in the world from the next frame.
  pub fn set_signs(&mut self, signs: Vec<Sign>) {
    self.signs.set(signs);
  }

  /// Skips drawing meshes wholly hidden behind an opaque ball `(centre,
  /// radius)` from the camera, such as the planet's lowest possible ground.
  pub fn set_occluder(&mut self, occluder: Option<(Point3<f64>, f64)>) {
    self.occluder = occluder;
  }

  /// Counts and timings from the last [`Self::render`].
  pub fn stats(&self) -> RenderStats {
    self.stats
  }

  /// Draws every triangle edge of all but the sky over them, to see the
  /// planet's level of detail and what models are made of. Each mesh's bind group for it is made on
  /// first use.
  pub fn set_wireframe(&mut self, on: bool) {
    self.wireframe = on;
  }

  /// Draws the edges of every collider over the scene: the player's, the
  /// shuttle's and the terrain's.
  /// `support` is drawn with them in blue: what holds the player up below its
  /// collider ([`Player::legs`](crate::game::Player::legs)).
  pub fn set_collision_view(&mut self, on: bool, support: Option<collision::Support>) {
    self.collision_view = on;
    self.collision_support = support;
  }

  /// Shows ambient occlusion (terrain openness, contact shading and material
  /// AO) on every PBR mesh as grayscale: white is fully open, black is fully
  /// occluded. Grass renders plain white so ground occlusion shows through;
  /// the skybox and clouds are drawn as usual.
  pub fn set_occlusion_view(&mut self, on: bool) {
    self.occlusion_view = on;
  }

  /// The sea around the camera while it's under water, or right at its surface:
  /// what's seen from inside it is then seen through it, and the back faces of
  /// double-sided transparent meshes are drawn there. From above, the ocean's are
  /// its far side (with a second sun glint) and the undersides of seam skirts,
  /// which shade dark. Also switches to the skirts that hide seams from that side
  /// ([`Mesh::with_skirts_both_ways`]). At the surface that's all by the pixel.
  pub fn set_underwater(&mut self, sea: Option<Underwater>) {
    self.underwater = sea;
  }

  /// Renders one frame of `scene` from `viewport` and updates [`Self::stats`].
  ///
  /// Adopts the scene's cube map (if any) as the night sky, sorts and culls
  /// meshes in eye-relative 32-bit coordinates, uploads frame and changed
  /// per-mesh uniforms, then runs compute passes (atmosphere LUTs, clouds,
  /// grass culling, skinning), shadow cascades, optional near-depth and contact
  /// shading, the main pass (opaque, skybox, grass, transparent back/front with
  /// depth pre-passes, wireframe, collision view) and the cloud composite.
  pub fn render(&mut self, scene: &Scene, viewport: &Viewport) {
    let started = now_ms();
    let mut stats = RenderStats::default();
    // Everything from here on is relative to the eye, in 32 bits.
    let view = viewport.eye_view();
    let mut meshes: Vec<(&Mesh, Similarity3<f32>)> = scene.meshes().into_iter().map(|(m, t)| (m, view.pose(&t))).collect();
    // Opaque meshes grouped by pipeline, so it changes as rarely as possible,
    // and nearest first within each group: what they hide then fails the depth
    // test before it's shaded. In the mountains, slope behind slope fills the
    // view, and drawn in any order each was shaded in full.
    let group = |m: &Mesh| (m.material_type != MaterialType::CubeMap, m.double_sided);
    meshes.sort_by(|(a, at), (b, bt)| {
      group(a).cmp(&group(b)).then(at.isometry.translation.vector.norm_squared().total_cmp(&bt.isometry.translation.vector.norm_squared()))
    });
    if let Some(stars) = meshes.iter().find_map(|(m, _)| m.environment.as_ref()) {
      if *stars != self.stars {
        self.set_stars(stars.clone());
      }
    }
    // The strongest sun first: that one lights the sky. Others are moonlight.
    let mut lights: Vec<(&Light, Similarity3<f32>)> = scene.lights().into_iter().map(|(l, t)| (l, view.pose(&t))).collect();
    let strength = |light: &Light| if let Light::Sun(s) = light { s.intensity } else { 0. };
    lights.sort_by(|(a, _), (b, _)| strength(b).total_cmp(&strength(a)));
    let suns: Vec<_> = lights
      .iter()
      .filter_map(|(light, transform)| match light {
        Light::Sun(s) => Some((transform.isometry.rotation * s.direction.into_inner(), s)),
        _ => None,
      })
      .collect();
    let sunlight = suns.first().map_or(Sunlight { toward: Vector3::y(), color: [0.; 3] }, |(direction, s)| Sunlight {
      toward: -direction,
      color: [s.color.r, s.color.g, s.color.b].map(|c| c * s.intensity),
    });
    // One light casts shadows, through cascades fitted to this view: the sun,
    // or the moon once the sun has set here. The far cascades are re-rendered
    // every other frame.
    let near_eye = |p: Point3<f32>| view.point(p.cast());
    let air = Atmosphere { center: near_eye(self.air.center), ..self.air };
    // Gone somewhere else at once, eyes have had time to get used to it.
    const FAR: f64 = 1_000.;
    let eye = viewport.eye_position();
    if (eye - std::mem::replace(&mut self.last_eye, eye)).norm() > FAR {
      self.exposure.settle();
    }
    self.atmosphere.air = Atmosphere {
      exposure: self.exposure.advance(&self.device.queue(), started, air.in_air(view.eye_position())),
      center: air.center,
      moon: (near_eye(self.air.moon.0), self.air.moon.1),
      clouds: self.atmosphere.air.clouds,
      ..self.air
    };
    let sun_up = self.atmosphere.air.sun_is_up(view.eye_position(), sunlight.toward);
    let caster = usize::from(!sun_up && suns.len() > 1);
    let (near, far) = self.shadows.range();
    let cascades = suns
      .get(caster)
      .filter(|_| self.shadow_quality.on())
      .map(|(direction, _)| {
        self.shadows.advance(shadows::fit_cascades(&view.frustum, *direction, near, far, view.origin, self.shadows.map_size(), self.shadow_quality.maps as usize), view.origin)
      });
    // The web of light under waves, if it can be seen, and there's a sun or moon up.
    let up = view.eye_position() - self.atmosphere.air.center;
    let shines = suns.iter().any(|(direction, s)| direction.dot(&up) < 0. && s.intensity > 0.);
    let webbed = self.underwater.filter(|sea| shines && sea.shows_caustics());
    if let Some(sea) = webbed {
      if self.caustics.make(&self.device) {
        self.renew_frame_groups();
      }
      self.caustics.follow(sea.at, self.air.turn);
    }
    self.write_frame_uniforms(&lights, &view, cascades.as_ref().map(|(c, _)| c), caster);

    // Which meshes the camera can see: inside the view, and not hidden
    // behind the occluder, nor only there for their shadow. The skybox is
    // always drawn.
    let culling = Culling::new(&view, self.occluder.map(|(c, r)| (view.point(c), r as f32)));
    let visible: Vec<bool> = meshes
      .iter()
      .map(|(m, t)| {
        m.material_type == MaterialType::CubeMap
          || !m.only_shadow && culling.sees(t * Point3::from(m.bounds.0), m.bounds.1 * t.scaling())
      })
      .collect();

    // The uniforms of what's drawn, into a map or on screen. Queue writes land before
    // the command buffer runs, so the shadow and main passes both see this frame's.
    let queue = self.device.queue();
    let mut data = Vec::with_capacity(48);
    let cast = |mesh: &Mesh, at: &Similarity3<f32>| cascades.as_ref().is_some_and(|(cascades, fresh)| self.shadows.draws(cascades, *fresh, mesh, at));
    for ((mesh, transform), seen) in meshes.iter().zip(&visible) {
      if !seen && !cast(mesh, transform) {
        continue;
      }
      data.clear();
      match mesh.material_type {
        MaterialType::CubeMap => data.extend_from_slice((view.view_proj * transform.isometry.rotation.to_homogeneous()).as_slice()),
        MaterialType::Pbr => {
          let (c, e) = (mesh.color, mesh.emissive);
          data.extend_from_slice(transform.to_homogeneous().as_slice());
          data.extend([c.r, c.g, c.b, c.a]);
          data.extend([mesh.metallic, mesh.roughness, mesh.normal_scale, mesh.occlusion_strength]);
          data.extend([e.r, e.g, e.b, mesh.triplanar_scale]);
          let mut bump = mesh.bump.uniforms();
          // Flags (`OBJECT_FLAT` in `pbr.wgsl`): flat normals.
          bump[7] = f32::from(u8::from(mesh.flat_normals));
          data.extend(bump);
          data.extend(mesh.texture_origin);
          data.extend([mesh.reflectance, 0., 0., 0.]);
          data.extend(mesh.wear);
        }
      }
      mesh.uniforms.set(&data);
    }
    stats.uniform_writes = self.objects.write(&queue);

    let canvas_view = self
      .context
      .get_current_texture()
      .create_view_with_descriptor(GpuTextureViewDescriptor::new().format(self.surface_format));
    // Drawn in real light, and shown on the canvas at the end. Antialiased, it's
    // drawn into more samples and averaged into that.
    match &self.msaa {
      Some(msaa) => self.color_attachment.view(&msaa.color_view).resolve_target(&self.exposure.view).store_op(GpuStoreOp::Discard),
      None => self.color_attachment.view(&self.exposure.view),
    };
    self
      .render_pass_descriptor
      .color_attachments(&iter_to_array([JsValue::from(&self.color_attachment)]));
    let command_encoder = self.device.create_command_encoder();
    let size = (self.canvas.width(), self.canvas.height());
    // Surfaces are shaded by the clouds only once there are any.
    let layer = self.clouds.showing();
    self.atmosphere.air.clouds = layer.map(|l| (l.bottom, l.top));
    self.atmosphere.update(&queue, &command_encoder, &sunlight, &view.frustum, size);
    let moon = suns.get(1).map_or((Vector3::y(), [0.; 3]), |(direction, s)| {
      (-direction, [s.color.r, s.color.g, s.color.b].map(|c| c * s.intensity))
    });
    let air = &self.atmosphere.air;
    let cloud_view = CloudView {
      view_proj: view.view_proj,
      eye: view.eye_position(),
      center: air.center,
      radius: air.radius,
      turn: air.turn,
      moon,
    };
    self.clouds.prepare(&queue, &command_encoder, &cloud_view);
    if self.grass_quality.on() {
      self.grass.get_mut().prepare(&queue, &command_encoder, &view, now_ms() / 1000., 1., &self.grass_quality);
    }
    self.trajectory.prepare(&queue, &view, size);
    self.signs.prepare(&queue, &view);
    self.collision.prepare(&self.device, &view, self.collision_view.then_some(scene), self.collision_support.take());
    // Pose animated meshes before anything draws them.
    if meshes.iter().any(|(m, _)| m.skin.as_ref().is_some_and(Skin::is_stale)) {
      let pass = command_encoder.begin_compute_pass();
      pass.set_pipeline(&self.pipeline_skin);
      for skin in meshes.iter().filter_map(|(m, _)| m.skin.as_ref()) {
        skin.dispatch(&queue, &pass);
      }
      pass.end();
    }
    if let Some(sea) = webbed {
      self.caustics.draw(&queue, &command_encoder, sea.seconds);
    }
    // Shadow maps next; the main pass reads them.
    if let Some((cascades, fresh)) = &cascades {
      stats.shadow_draws = self.shadows.render(&command_encoder, cascades, *fresh, &meshes);
    }
    // Depth of what's near, and the contact shading from that.
    self.depth_attachment.depth_load_op(GpuLoadOp::Clear);
    if self.contact_shading {
      let mut near_pass = GpuRenderPassDescriptor::new(&js_sys::Array::new());
      near_pass.depth_stencil_attachment(&self.depth_attachment);
      let pass = command_encoder.begin_render_pass(&near_pass);
      pass.set_pipeline(&self.pipeline_near_depth);
      pass.set_bind_group(0, Some(&self.frame_bind_group_near_depth));
      let eye = view.eye_position();
      for ((mesh, transform), _) in meshes.iter().zip(&visible).filter(|(_, v)| **v) {
        // Meshes with see-through parts aren't in it, nor is what they'd hide.
        let solid = mesh.material_type == MaterialType::Pbr && !mesh.transparent && !mesh.double_sided;
        let away = (transform * Point3::from(mesh.bounds.0) - eye).norm() - mesh.bounds.1 * transform.scaling();
        if !solid || mesh.index_count == 0 || away > ContactShading::REACH {
          continue;
        }
        let group = mesh.near_depth_bind_group.get_or_init(|| {
          self.create_bind_group(
            &self.pipeline_near_depth.get_bind_group_layout(1),
            &[GpuBindGroupEntry::new(0, &mesh.uniforms.binding(mesh::PBR_UNIFORM_SIZE))],
          )
        });
        pass.set_bind_group(1, Some(group));
        for (slot, buffer) in mesh.vertex_buffers.iter().enumerate() {
          pass.set_vertex_buffer(slot as u32, Some(buffer));
        }
        pass.set_index_buffer(&mesh.index_buffer, GpuIndexFormat::Uint32);
        pass.draw_indexed(mesh.index_count);
      }
      // The nearest grass too, so it shades the ground as the player does.
      if self.grass_quality.on() {
        self.grass.borrow().draw_depth(&pass);
      }
      pass.end();
      self.contact.update(&queue, &command_encoder, &view.frustum, Viewport::NEAR as f32);
      self.depth_attachment.depth_load_op(GpuLoadOp::Load);
    }
    let depth = self.msaa.as_ref().map_or(&self.depth_attachment, |msaa| &msaa.depth_attachment);
    self.render_pass_descriptor.depth_stencil_attachment(depth);
    let pass = command_encoder.begin_render_pass(&self.render_pass_descriptor);
    let (width, height) = (self.canvas.width(), self.canvas.height());
    pass.set_viewport(0., 0., width as f32, height as f32, 0., 1.);
    pass.set_scissor_rect(0, 0, width, height);

    // Pipeline and frame bind group are set only when they change.
    let bound = std::cell::Cell::new(None::<*const GpuRenderPipeline>);
    let bind = |pipeline: &GpuRenderPipeline, frame: Option<&GpuBindGroup>| {
      if bound.get() != Some(pipeline as *const _) {
        bound.set(Some(pipeline as *const _));
        pass.set_pipeline(pipeline);
        if let Some(frame) = frame {
          pass.set_bind_group(0, Some(frame));
        }
      }
    };
    let draw_mesh = |mesh: &Mesh| {
      for (slot, buffer) in mesh.vertex_buffers.iter().enumerate() {
        pass.set_vertex_buffer(slot as u32, Some(buffer));
      }
      pass.set_index_buffer(&mesh.index_buffer, GpuIndexFormat::Uint32);
      pass.draw_indexed(mesh.index_count);
    };
    // Which sides of the sea are in view. Each has its own seam skirts: seen from
    // the other they're walls, so with both in view the depth passes sort them out.
    let below = self.underwater.is_some();
    let above = self.underwater.is_none_or(|sea| !sea.is_below());
    let split = self.underwater.is_some_and(|sea| sea.is_split());
    let from_above = above || split;
    let depth_of = |back: bool| match (split, back) {
      (false, false) => &self.pipelines.transparent_depth,
      (false, true) => &self.pipelines.transparent_back_depth,
      (true, false) => &self.pipelines.split_depth,
      (true, true) => &self.pipelines.split_back_depth,
    };
    let draw_seen = |mesh: &Mesh, below: bool, skirts: bool| {
      for (slot, buffer) in mesh.vertex_buffers.iter().enumerate() {
        pass.set_vertex_buffer(slot as u32, Some(buffer));
      }
      pass.set_index_buffer(&mesh.index_buffer, GpuIndexFormat::Uint32);
      let (first, count) = mesh.indices_seen(below, skirts);
      pass.draw_indexed_with_instance_count_and_first_index(count, 1, first);
    };
    let shown = || meshes.iter().zip(&visible).filter(|(_, v)| **v).map(|(m, _)| m);

    // Draw order, so double-sided transparent surfaces (e.g. ocean) never
    // blend back faces on top of front faces:
    //   1. Opaque meshes + skybox
    //   2. Back faces of double-sided transparent meshes (CullMode::Front)
    //   3. Front faces of all transparent meshes (CullMode::Back), after a
    //      depth pre-pass of the double-sided ones.
    for (mesh, _) in shown().filter(|(m, _)| !m.transparent) {
      match mesh.material_type {
        MaterialType::CubeMap => {
          bind(&self.pipelines.cubemap, None);
          pass.set_bind_group(0, Some(&mesh.bind_groups[0]));
          pass.set_bind_group(1, Some(&mesh.bind_groups[1]));
          pass.set_bind_group(2, Some(&self.sky_bind_group));
          // The cube map's group 0 isn't the frame's: rebind after it.
          bound.set(None);
        }
        MaterialType::Pbr => {
          bind(
            self.pipeline_pbr_for(mesh.double_sided, false),
            Some(self.frame_bind_group_for(mesh.double_sided, false)),
          );
          pass.set_bind_group(1, Some(&mesh.bind_groups[0]));
        }
      }
      draw_mesh(mesh);
      stats.drawn += 1;
    }
    // Grass, opaque too, its draws counted on the GPU.
    if self.grass_quality.on() {
      self.grass.borrow().draw(&pass);
    }
    bound.set(None);

    // Pass 2a: Depth of the back faces of double-sided transparent meshes, so
    // pass 2b shades only their nearest layer.
    let back_faces = || shown().filter(|(m, _)| below && m.transparent && m.double_sided && m.bind_groups.len() > 1);
    for (mesh, _) in back_faces() {
      bind(depth_of(true), Some(&self.frame_bind_group_transparent_back_depth));
      let group = mesh.back_depth_bind_group.get_or_init(|| {
        self.create_bind_group(
          &self.pipelines.transparent_back_depth.get_bind_group_layout(1),
          &[GpuBindGroupEntry::new(0, &mesh.uniforms.binding(mesh::PBR_UNIFORM_SIZE))],
        )
      });
      pass.set_bind_group(1, Some(group));
      draw_seen(mesh, true, true);
    }

    // Pass 2b: Back faces of double-sided transparent meshes.
    for (mesh, _) in back_faces() {
      bind(&self.pipelines.transparent_back, Some(&self.frame_bind_group_transparent_back));
      pass.set_bind_group(1, Some(&mesh.bind_groups[1]));
      draw_seen(mesh, true, true);
    }

    // Pass 3a: Depth of the front faces of double-sided transparent meshes, so
    // pass 3b shades only their nearest layer (no skirts seen through the sea).
    for (mesh, _) in shown().filter(|(m, _)| m.transparent && m.double_sided && m.bind_groups.len() > 2) {
      bind(depth_of(false), Some(&self.frame_bind_group_transparent_depth));
      pass.set_bind_group(1, Some(&mesh.bind_groups[2]));
      draw_seen(mesh, false, from_above);
    }

    // Pass 3b: Front faces of all transparent meshes. From below, the back
    // faces have already filled the seams.
    for (mesh, _) in shown().filter(|(m, _)| m.transparent) {
      bind(&self.pipelines.transparent, Some(&self.frame_bind_group_transparent));
      pass.set_bind_group(1, Some(&mesh.bind_groups[0]));
      draw_seen(mesh, false, from_above);
      stats.drawn += 1;
    }

    // Wireframe overlay. Last, so the water's depth hides the seabed's lines
    // and only the surface on top has any.
    if self.wireframe {
      bind(&self.pipelines.wireframe, Some(&self.frame_bind_group_wireframe));
      for (mesh, _) in shown().filter(|(m, _)| m.material_type == MaterialType::Pbr && m.index_count > 0) {
        let group = mesh.wireframe_bind_group.get_or_init(|| {
          self.create_bind_group(
            &self.pipelines.wireframe.get_bind_group_layout(1),
            &[
              GpuBindGroupEntry::new(0, &mesh.uniforms.binding(mesh::PBR_UNIFORM_SIZE)),
              GpuBindGroupEntry::new(1, &GpuBufferBinding::new(&mesh.index_buffer)),
              GpuBindGroupEntry::new(2, &GpuBufferBinding::new(&mesh.vertex_buffers[0])),
            ],
          )
        });
        pass.set_bind_group(1, Some(group));
        // Two line ends for each index.
        let (first, count) = mesh.indices_seen(!above, true);
        pass.draw_with_instance_count_and_first_vertex(count * 2, 1, first * 2);
      }
      if self.grass_quality.on() {
        self.grass.borrow().draw_lines(&pass);
      }
    }

    self.collision.draw(&pass);

    pass.end();
    // The clouds go behind what's drawn, by its depth, and the sky is measured by it.
    if let Some(msaa) = &self.msaa {
      self.depth_attachment.depth_load_op(GpuLoadOp::Clear);
      msaa.copy_depth(&command_encoder, &self.depth_attachment);
    }
    // Clouds stay drawn in debug views.
    self.clouds.draw(&command_encoder, &self.exposure.view);
    if below && !self.occlusion_view {
      self.murk.draw(&command_encoder, &self.exposure.view, &self.frame_bind_group);
    }
    let waterline = self.underwater.filter(|_| !self.occlusion_view).and_then(|sea| sea.waterline(&view.frustum, size));
    self.exposure.show(&queue, &command_encoder, &canvas_view, waterline);
    // Over the clouds, which would hide what's there to fly by.
    self.trajectory.draw(&command_encoder, &canvas_view, &self.depth_texture);
    self.signs.draw(&command_encoder, &canvas_view);
    queue.submit(&iter_to_array([command_encoder.finish()]));
    self.exposure.fetch();
    stats.meshes = meshes.len() as u32;
    stats.culled = visible.iter().filter(|v| !**v).count() as u32;
    stats.encode_ms = now_ms() - started;
    self.stats = stats;
  }


  /// Packs camera, lights, shadow cascades, debug/contact flags and nearby
  /// ground into `frame_buffer` (layout of `Frame` in `pbr.wgsl`). Lights
  /// beyond [`MAX_SUNS`] / [`MAX_LAMPS`] are dropped.
  fn write_frame_uniforms(
    &self,
    lights: &[(&Light, Similarity3<f32>)],
    view: &EyeView,
    cascades: Option<&[shadows::Cascade; shadows::CASCADES]>,
    caster: usize,
  ) {
    let mut suns = Vec::with_capacity(MAX_SUNS * 8);
    let mut lamps = Vec::with_capacity(MAX_LAMPS * 16);
    let indoors = |at: Vector3<f32>| self.room.is_some_and(|room| room.holds(&(view.pose(&Similarity3::from_isometry(room.at, 1.)).inverse() * Point3::from(at))));
    for (light, transform) in lights {
      match light {
        Light::Sun(s) if suns.len() < MAX_SUNS * 8 => {
          let d = transform.isometry.rotation * s.direction.into_inner();
          let c = s.color;
          suns.extend([d.x, d.y, d.z, 0.]);
          suns.extend([c.r * s.intensity, c.g * s.intensity, c.b * s.intensity, 0.]);
        }
        // One this many times as far as it reaches lights but a speck.
        Light::Lamp(lamp) if lamp.lit && lamps.len() < MAX_LAMPS * 16 && transform.isometry.translation.vector.norm() < 40. * lamp.range => {
          let at = transform.isometry.translation.vector;
          lamps.extend(lamp.uniforms(at, transform.isometry.rotation, indoors(at)));
        }
        _ => {}
      }
    }
    let eye = view.eye_position();
    let max_mip = self.atmosphere.max_mip();

    let mut data = Vec::with_capacity(FRAME_UNIFORM_SIZE / 4);
    data.extend_from_slice(view.view_proj.as_slice());
    data.extend([eye.x, eye.y, eye.z, if self.antialiased() { 1. } else { 0. }]);
    data.extend([0., 0., 0., if self.occlusion_view { 1. } else { 0. }]);
    data.extend([(suns.len() / 8) as f32, (lamps.len() / 16) as f32, max_mip, caster as f32]);
    suns.resize(MAX_SUNS * 8, 0.);
    lamps.resize(MAX_LAMPS * 16, 0.);
    data.extend(suns);
    data.extend(lamps);
    let forward = view.forward;
    data.extend([forward.x, forward.y, forward.z, if self.contact_shading { 1. } else { 0. }]);
    data.extend(self.shadows.frame_uniforms(cascades, self.shadow_quality));
    match self.nearby_ground {
      Some(NearbyGround { point, color: [r, g, b], sunlit }) => {
        let p = view.point(point);
        data.extend([p.x, p.y, p.z, sunlit, r, g, b, 1.])
      }
      None => data.extend([0.; 8]),
    }
    data.extend(self.room.map_or([0.; 24], |room| room.uniforms(view)));
    data.extend(Underwater::uniforms(self.underwater, self.caustics.axes));
    debug_assert_eq!(data.len() * 4, FRAME_UNIFORM_SIZE);
    self.device.queue().write_buffer_with_u32_and_buffer_source(
      &self.frame_buffer,
      0,
      &Float32Array::from(&data[..]),
    );
  }

  /// Resizes the canvas and what's drawn into for a page of `size` pixels
  /// ([`AppState::size`](crate::ui::AppState::size)) at `quality`'s scale, if
  /// different from the current size. Call every frame. CSS stretches the canvas
  /// over the page.
  pub fn fit(&mut self, size: (u32, u32), quality: &Quality) {
    let (width, height) = quality.canvas_size(size, self.most_pixels);
    if (width, height) == (self.canvas.width(), self.canvas.height()) {
      return;
    }
    self.canvas.set_width(width);
    self.canvas.set_height(height);
    let (depth_texture, depth_attachment) = Self::create_depth_texture(&self.device, width, height);
    self.depth_texture = depth_texture;
    self.depth_attachment = depth_attachment;
    if let Some(old) = self.msaa.take() {
      old.destroy();
      self.msaa = Some(Msaa::new(&self.device, Exposure::FORMAT, (width, height)));
    }
    self.contact = ContactShading::new(&self.device, &self.depth_texture);
    self.exposure.fit(&self.device, &self.depth_texture);
    self.murk.fit(&self.device, &self.depth_texture);
    self.clouds.bind(&self.device, &self.atmosphere, &self.depth_texture);
    self.renew_frame_groups();
  }

  /// Creates a bind group from `entries` for `layout`.
  pub fn create_bind_group(
    &self,
    layout: &GpuBindGroupLayout,
    entries: &[GpuBindGroupEntry],
  ) -> GpuBindGroup {
    self.device.create_bind_group(&GpuBindGroupDescriptor::new(
      &iter_to_array(entries.iter().map(JsValue::from)),
      layout,
    ))
  }

  /// Uniforms for one mesh.
  pub fn object_slot(&self) -> objects::ObjectSlot {
    self.objects.slot()
  }

  /// Creates a `VERTEX | STORAGE` buffer initialised with `data` (size padded
  /// to 4 bytes; storage usage lets wireframe and skinning shaders read/write it).
  pub fn create_buffer(&self, data: &[f32]) -> GpuBuffer {
    let byte_len = data.len() * 4;
    let size = (byte_len + 3) & !3;
    let buffer = self.device.create_buffer(
      // Storage too: the wireframe overlay reads positions in its vertex shader.
      GpuBufferDescriptor::new(size as f64, gpu_buffer_usage::VERTEX | gpu_buffer_usage::STORAGE)
        .mapped_at_creation(true),
    );
    let write_array = Float32Array::new(&buffer.get_mapped_range());
    write_array.set(&Float32Array::from(data), 0);
    buffer.unmap();
    buffer
  }

  /// Creates a vertex buffer from a JS array (e.g. one a worker posted): one
  /// JS-side copy into the mapped buffer.
  pub fn create_buffer_js(&self, data: &Float32Array) -> GpuBuffer {
    let size = (data.byte_length() as usize + 3) & !3;
    let buffer = self.device.create_buffer(
      GpuBufferDescriptor::new(size as f64, gpu_buffer_usage::VERTEX | gpu_buffer_usage::STORAGE)
        .mapped_at_creation(true),
    );
    Float32Array::new(&buffer.get_mapped_range()).set(data, 0);
    buffer.unmap();
    buffer
  }

  /// Creates an index buffer from a JS array; see [`Self::create_buffer_js`].
  pub fn create_index_buffer_js(&self, data: &js_sys::Uint32Array) -> GpuBuffer {
    let size = (data.byte_length() as usize + 3) & !3;
    let buffer = self.device.create_buffer(
      GpuBufferDescriptor::new(
        size as f64,
        gpu_buffer_usage::INDEX | gpu_buffer_usage::COPY_DST | gpu_buffer_usage::STORAGE,
      )
      .mapped_at_creation(true),
    );
    js_sys::Uint32Array::new(&buffer.get_mapped_range()).set(data, 0);
    buffer.unmap();
    buffer
  }

  /// Creates a `u32` index buffer initialised with `data`.
  pub fn create_index_buffer(&self, data: &[u32]) -> GpuBuffer {
    let size = data.len() * 4;
    let size = (size + 3) & !3;
    let buffer = self.device.create_buffer(
      GpuBufferDescriptor::new(
        size as f64,
        // Storage too: the wireframe overlay reads indices in its vertex shader.
        gpu_buffer_usage::INDEX | gpu_buffer_usage::COPY_DST | gpu_buffer_usage::STORAGE,
      )
      .mapped_at_creation(true),
    );
    let write_array = js_sys::Uint32Array::new(&buffer.get_mapped_range());
    write_array.set(&js_sys::Uint32Array::from(data), 0);
    buffer.unmap();
    buffer
  }

  /// Fetches URL `src` as raw bytes (e.g. a `.glb`).
  ///
  /// # Errors
  /// If the request fails.
  pub async fn fetch_bytes(src: &str) -> Result<Vec<u8>, JsValue> {
    let res = JsFuture::from(window().fetch_with_str(src))
      .await?
      .dyn_into::<Response>()?;
    let buf = JsFuture::from(res.array_buffer()?)
      .await?
      .dyn_into::<ArrayBuffer>()?;
    Ok(Uint8Array::new(&buf).to_vec())
  }
}

/// Browser window inner `(width, height)` in CSS pixels.
pub fn get_window_dimension() -> (u32, u32) {
  let window = window();
  (
    window
      .inner_width()
      .expect("Window has no width")
      .as_f64()
      .expect("Width isn't f64") as u32,
    window
      .inner_height()
      .expect("Window has no height")
      .as_f64()
      .expect("Height isn't f64") as u32,
  )
}

/// Linear RGBA color (typically in `0.0..=1.0`).
/// Serializes to a WebGPU `GPUColor` dictionary.
#[derive(Serialize, Clone, Copy, Debug)]
pub struct Color {
  /// Red.
  pub r: f32,
  /// Green.
  pub g: f32,
  /// Blue.
  pub b: f32,
  /// Alpha.
  pub a: f32,
}

impl Color {
  /// Opaque color.
  pub const fn rgb(r: f32, g: f32, b: f32) -> Self {
    Self { r, g, b, a: 1. }
  }

  /// Color with explicit alpha (`0.0` transparent .. `1.0` opaque).
  #[allow(dead_code)]
  pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Self {
    Self { r, g, b, a }
  }
}

/// Pixel dimensions of an image or texture.
#[derive(Serialize, Clone, Copy)]
pub struct Rect {
  /// Width in pixels.
  pub width: u32,
  /// Height in pixels.
  pub height: u32,
}

/// What one [`Renderer::render`] did, for the performance overlay.
#[derive(Clone, Copy, Debug, Default)]
pub struct RenderStats {
  /// Meshes in the scene.
  pub meshes: u32,
  /// Meshes drawn in the main pass (opaque, skybox, and transparent fronts).
  pub drawn: u32,
  /// Meshes skipped: outside the view or behind the occluder.
  pub culled: u32,
  /// Draws into the shadow cascades.
  pub shadow_draws: u32,
  /// Per-mesh uniform buffers rewritten (the rest were unchanged).
  pub uniform_writes: u32,
  /// Main-thread time to record and submit the frame (ms).
  pub encode_ms: f64,
}

/// Which meshes the camera can see: a bounding sphere must reach inside the
/// view's side and near planes, and not lie wholly behind the occluder.
struct Culling {
  /// Inward planes `(normal, d)`: inside where `normal · p + d ≥ 0`.
  planes: [(Vector3<f32>, f32); 5],
  /// Camera position in the same eye-relative frame (origin).
  eye: Point3<f32>,
  /// Occluder centre, radius, and the eye's tangent distance to it.
  occluder: Option<(Point3<f32>, f32, f32)>,
}

impl Culling {
  /// Extracts the 5 Reversed-Z frustum planes (4 sides + near; no far plane)
  /// from `view` and precomputes the horizon distance of `occluder`, if any.
  fn new(view: &EyeView, occluder: Option<(Point3<f32>, f32)>) -> Self {
    let m = view.view_proj;
    let row = |i: usize| Vector4::new(m[(i, 0)], m[(i, 1)], m[(i, 2)], m[(i, 3)]);
    let plane = |v: Vector4<f32>| {
      let n = Vector3::new(v.x, v.y, v.z);
      let len = n.norm().max(1e-12);
      (n / len, v.w / len)
    };
    let (r0, r1, r2, r3) = (row(0), row(1), row(2), row(3));
    // Reversed-Z, infinite far: the near plane is z ≤ w; there's no far plane.
    let planes = [plane(r3 + r0), plane(r3 - r0), plane(r3 + r1), plane(r3 - r1), plane(r3 - r2)];
    let eye = view.eye_position();
    let occluder = occluder.and_then(|(c, r)| {
      let d2 = (c - eye).norm_squared();
      // From inside the ball nothing is hidden by it.
      (d2 > r * r).then(|| (c, r, (d2 - r * r).sqrt()))
    });
    Self { planes, eye, occluder }
  }

  /// Whether the bounding sphere at `center` with `radius` intersects the view
  /// frustum and is not wholly hidden behind the occluder.
  fn sees(&self, center: Point3<f32>, radius: f32) -> bool {
    if self.planes.iter().any(|(n, d)| n.dot(&center.coords) + d < -radius) {
      return false;
    }
    !self.hidden(center, radius)
  }

  /// Whether the sphere is wholly behind the occluder: inside the cone the
  /// occluder fills from the eye, and farther than its horizon (every ray in
  /// that cone meets the ball before the horizon distance).
  fn hidden(&self, center: Point3<f32>, radius: f32) -> bool {
    let Some((c, r, horizon)) = self.occluder else {
      return false;
    };
    let to_object = center - self.eye;
    let dist = to_object.norm();
    if dist <= radius || dist - radius <= horizon {
      return false;
    }
    let to_occluder = c - self.eye;
    let cone = (r / to_occluder.norm()).asin();
    let spread = (radius / dist).asin();
    let angle = to_object.angle(&to_occluder);
    angle + spread < cone
  }
}

/// `values` as bytes, for uploading from wasm memory.
fn as_bytes(values: &[f32]) -> &[u8] {
  // SAFETY: f32 has no padding or invalid bit patterns as bytes, u8 has
  // alignment 1, and the length covers exactly the same memory.
  unsafe { std::slice::from_raw_parts(values.as_ptr().cast::<u8>(), std::mem::size_of_val(values)) }
}

/// Monotonic clock in milliseconds (`performance.now()`; 0 off wasm).
fn now_ms() -> f64 {
  #[cfg(target_arch = "wasm32")]
  {
    web_sys::window().and_then(|w| w.performance()).map_or(0., |p| p.now())
  }
  #[cfg(not(target_arch = "wasm32"))]
  {
    0.
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  /// Culling with no view planes (everything in view), the eye 1 km above a
  /// 10 km ball.
  fn above_a_planet() -> Culling {
    let (center, radius) = (Point3::origin(), 10_000.);
    let eye = Point3::new(0., radius + 1000., 0.);
    Culling {
      planes: [(Vector3::zeros(), 1.); 5],
      eye,
      occluder: Some((center, radius, ((eye - center).norm_squared() - radius * radius).sqrt())),
    }
  }

  #[test]
  fn the_far_side_of_the_planet_is_skipped() {
    let c = above_a_planet();
    // Just below the eye, and out at the horizon (~4.6 km): seen.
    assert!(c.sees(Point3::new(0., 10_000., 0.), 50.));
    assert!(c.sees(Point3::new(4_500., 9_000., 0.), 100.));
    // The antipode, and well past the horizon: hidden.
    assert!(!c.sees(Point3::new(0., -10_000., 0.), 500.));
    assert!(!c.sees(Point3::new(10_000., -2_000., 0.), 200.));
    // A patch past the horizon but big enough to peek over it: seen.
    assert!(c.sees(Point3::new(10_000., -2_000., 0.), 9_000.));
  }

  #[test]
  fn outside_a_view_plane_is_skipped() {
    let mut c = above_a_planet();
    // Only what's on the +x side of x = 0 is in view.
    c.planes[0] = (Vector3::x(), 0.);
    assert!(c.sees(Point3::new(100., 10_500., 0.), 1.));
    assert!(c.sees(Point3::new(-0.5, 10_500., 0.), 1.), "straddling the plane");
    assert!(!c.sees(Point3::new(-100., 10_500., 0.), 1.));
  }

  #[test]
  fn interleaved_vertices_match_the_shaders() {
    assert!(include_str!("wireframe.wgsl").contains(&format!("const VERTEX_FLOATS: u32 = {PBR_VERTEX_FLOATS}u;")));
    let v = interleave_pbr(&[[1., 2., 3.], [4., 5., 6.]], &[[0., 0., 1.]; 2], &[], &[[0.5, 0.25]; 2], &[], &[]);
    assert_eq!(v.len(), 2 * PBR_VERTEX_FLOATS);
    // Second vertex: position, normal, default tangent, uv, default color and surface.
    assert_eq!(
      &v[PBR_VERTEX_FLOATS..],
      &[4., 5., 6., 0., 0., 1., 0., 0., 0., 0., 0.5, 0.25, 1., 1., 1., 1., 1.]
    );
  }

  #[test]
  fn uniforms_upload_as_their_bytes() {
    let values = [1.0f32, -2.5];
    let bytes = as_bytes(&values);
    assert_eq!(bytes.len(), 8);
    assert_eq!(&bytes[4..], &(-2.5f32).to_ne_bytes());
  }
}
