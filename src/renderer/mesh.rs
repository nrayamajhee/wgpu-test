//! GPU-uploaded drawables. See [`Mesh`].
//!
//! Flow: build a [`Geometry`] + [`Material`] → [`Mesh::new`] uploads them (or
//! [`Mesh::new_packed`] for pre-interleaved worker data) → add the mesh to a
//! [`Group`](crate::scene::Group).

use std::cell::{OnceCell, RefCell};

use wasm_bindgen::JsValue;
use web_sys::{
  GpuBindGroup, GpuBindGroupEntry, GpuBuffer, GpuBufferBinding, GpuTexture,
  GpuTextureViewDescriptor, GpuTextureViewDimension,
};

use crate::renderer::rig::Part;
use crate::renderer::skin::Skin;
use crate::renderer::{
  Color, Geometry, Material, MaterialType, ProceduralBump, Renderer, TextureSource,
};

/// Size in bytes of a PBR mesh's uniform block (`Object` in `pbr.wgsl`): model
/// matrix, base color, `[metallic, roughness, normal_scale, occlusion_strength]`,
/// emissive (`.w` = `triplanar_scale`), the two [`ProceduralBump`] vectors (the
/// last lane holds the flat-normals flag), texture sampling origin and repeat
/// period ([`Mesh::with_texture_origin`]), and `[reflectance, 0, 0, 0]`.
pub const PBR_UNIFORM_SIZE: f64 = 176.;
/// Size in bytes of a cube map mesh's uniform block: one `mat4x4<f32>`.
pub const CUBEMAP_UNIFORM_SIZE: f64 = 64.;

/// Floats per vertex in a PBR mesh's single interleaved vertex buffer:
/// position (3), normal (3), tangent (4), UV (2), color (3) and surface
/// `[roughness, metallic]` (2). Must match `VERTEX_FLOATS` in `wireframe.wgsl`.
pub const PBR_VERTEX_FLOATS: usize = 17;

/// Floats ready for upload: built in Rust, or a JS array as a worker posted
/// it (copied straight into the GPU buffer, never through wasm memory).
pub enum Floats {
  /// Owned Rust buffer.
  Rust(Vec<f32>),
  /// JS typed array transferred from a Web Worker (wasm only).
  #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
  Js(js_sys::Float32Array),
}

impl Floats {
  /// Number of `f32` elements.
  pub fn len(&self) -> usize {
    match self {
      Self::Rust(v) => v.len(),
      Self::Js(a) => a.length() as usize,
    }
  }
}

/// Triangle indices ready for upload; see [`Floats`].
pub enum Indices {
  /// Owned Rust buffer.
  Rust(Vec<u32>),
  /// JS typed array transferred from a Web Worker (wasm only).
  #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
  Js(js_sys::Uint32Array),
}

impl Indices {
  /// Number of `u32` indices.
  pub fn len(&self) -> usize {
    match self {
      Self::Rust(v) => v.len(),
      Self::Js(a) => a.length() as usize,
    }
  }
}

/// Interleaves per-vertex attributes into [`PBR_VERTEX_FLOATS`]-float
/// vertices. An attribute without one entry per vertex takes its default
/// (up normal, no tangent, zero UV, white, full roughness and metallic).
pub fn interleave_pbr(
  positions: &[[f32; 3]],
  normals: &[[f32; 3]],
  tangents: &[[f32; 4]],
  uvs: &[[f32; 2]],
  colors: &[[f32; 3]],
  surface: &[[f32; 2]],
) -> Vec<f32> {
  fn at<const N: usize>(items: &[[f32; N]], i: usize, n: usize, default: [f32; N]) -> [f32; N] {
    if items.len() == n {
      items[i]
    } else {
      default
    }
  }
  let n = positions.len();
  let mut out = Vec::with_capacity(n * PBR_VERTEX_FLOATS);
  for (i, p) in positions.iter().enumerate() {
    out.extend_from_slice(p);
    out.extend_from_slice(&at(normals, i, n, [0., 1., 0.]));
    out.extend_from_slice(&at(tangents, i, n, [0.; 4]));
    out.extend_from_slice(&at(uvs, i, n, [0.; 2]));
    out.extend_from_slice(&at(colors, i, n, [1.; 3]));
    out.extend_from_slice(&at(surface, i, n, [1.; 2]));
  }
  out
}

/// Default texel for a missing base color, metallic-roughness, occlusion or
/// emissive texture (emissive is gated by its black default factor).
const WHITE: [u8; 4] = [255, 255, 255, 255];
/// Default texel for a missing normal map: +Z, i.e. unperturbed.
const FLAT_NORMAL: [u8; 4] = [128, 128, 255, 255];

/// GPU resources for one drawable.
///
/// # Buffers and bind groups by pipeline
/// | | PBR | Cube map |
/// |---|---|---|
/// | `vertex_buffers` | one interleaved buffer: position, normal, tangent, UV, color, surface PBR | position (slot 0) |
/// | `bind_groups` | `[group 1]` (or `[front, back, front_depth]` when double-sided & transparent): uniforms, sampler, 5 textures | `[group 0, group 1]`: uniforms; sampler + cube |
///
/// PBR group 0 (camera, lights, environment) is owned by the [`Renderer`].
/// Every vertex buffer is full-length; missing data is filled with defaults.
pub struct Mesh {
  /// Number of vertices.
  pub vertext_count: u32,
  /// Number of indices.
  pub index_count: u32,
  /// Indices at either end used from one side only (see
  /// [`Self::with_skirts_both_ways`]).
  pub skirt_indices: u32,
  /// Selects the pipeline.
  pub material_type: MaterialType,
  /// Base color factor, written to uniforms every frame (mutable at runtime).
  pub color: Color,
  /// Metallic factor, written to uniforms every frame.
  pub metallic: f32,
  /// See [`Material::reflectance`](super::Material::reflectance).
  pub reflectance: f32,
  /// Roughness factor, written to uniforms every frame.
  pub roughness: f32,
  /// Normal map strength, written to uniforms every frame.
  pub normal_scale: f32,
  /// Occlusion strength, written to uniforms every frame.
  pub occlusion_strength: f32,
  /// Emissive factor, written to uniforms every frame.
  pub emissive: Color,
  /// Whether back-face culling is disabled for this mesh.
  pub double_sided: bool,
  /// Whether the wireframe overlay draws this mesh ([`Material::wireframe`]).
  pub wireframe: bool,
  /// Whether this mesh uses the alpha-blended PBR pipeline and transparent pass.
  pub transparent: bool,
  /// Triplanar texture tiling density (`> 0.0` enables seamless 3-axis projection).
  pub triplanar_scale: f32,
  /// See [`Mesh::with_texture_origin`].
  pub texture_origin: [f32; 4],
  /// Per-pixel procedural bump, written to uniforms every frame.
  pub bump: ProceduralBump,
  /// Shader-derived faceted normals, written to uniforms every frame.
  pub flat_normals: bool,
  /// Vertex buffers in slot order (see table above): PBR meshes have one,
  /// interleaved ([`PBR_VERTEX_FLOATS`] floats a vertex).
  pub vertex_buffers: Vec<GpuBuffer>,
  /// `u32` triangle indices.
  pub index_buffer: GpuBuffer,
  /// Per-mesh uniforms, rewritten by the renderer each frame.
  pub uniform_buffer: GpuBuffer,
  /// Mesh-owned bind groups (see table above).
  pub bind_groups: Vec<GpuBindGroup>,
  /// For cube maps: the cube texture, used by the renderer as the PBR
  /// environment.
  pub environment: Option<GpuTexture>,
  /// Local bounding sphere `(centre, radius)`, for camera frustum, occluder,
  /// shadow cascade and contact-shading culling.
  pub bounds: ([f32; 3], f32),
  /// Group 1 of the shadow cascade pipeline (the object uniforms), for opaque
  /// PBR meshes: they cast sun shadows.
  pub shadow_bind_group: Option<GpuBindGroup>,
  /// Group 1 of the wireframe overlay (uniforms, indices, positions), made
  /// the first time the overlay draws this mesh.
  pub wireframe_bind_group: OnceCell<GpuBindGroup>,
  /// Group 1 of the back faces' depth pre-pass (the object uniforms), made the
  /// first time this mesh is seen from below.
  pub back_depth_bind_group: OnceCell<GpuBindGroup>,
  /// Group 1 of the depth pre-pass for contact shading (the object uniforms),
  /// made the first time the camera is near this mesh.
  pub near_depth_bind_group: OnceCell<GpuBindGroup>,
  /// The uniforms last written to `uniform_buffer`: the renderer skips the
  /// write when nothing changed (most meshes, most frames).
  pub last_uniforms: RefCell<Vec<f32>>,
  /// Moves the vertices with a skeleton's bones; see [`Mesh::new_skinned`].
  pub skin: Option<Skin>,
}

impl Mesh {
  /// Uploads `geometry` and `material` to the GPU, fetching/decoding any
  /// textures (shared via the renderer's texture cache).
  ///
  /// # Errors
  /// If a texture fails to fetch or decode.
  pub async fn new(
    renderer: &Renderer,
    geometry: &Geometry,
    material: &Material,
  ) -> Result<Self, JsValue> {
    let count = geometry.vertices.len();
    let index_buffer = renderer.create_index_buffer(&geometry.indices);

    let (vertex_buffers, uniform_buffer, bind_groups, environment) = match material.material_type {
      MaterialType::CubeMap => {
        let texture = renderer.cubemap_texture(&material.cubemap_faces).await?;
        let uniform_buffer = renderer.create_uniform_buffer(CUBEMAP_UNIFORM_SIZE);
        let layout = |i| renderer.pipeline_cubemap().get_bind_group_layout(i);
        let uniforms = renderer.create_bind_group(
          &layout(0),
          &[GpuBindGroupEntry::new(0, &GpuBufferBinding::new(&uniform_buffer))],
        );
        let cube_view = texture.create_view_with_descriptor(
          GpuTextureViewDescriptor::new().dimension(GpuTextureViewDimension::Cube),
        );
        let textures = renderer.create_bind_group(
          &layout(1),
          &[
            GpuBindGroupEntry::new(0, renderer.texture_sampler()),
            GpuBindGroupEntry::new(1, &cube_view),
          ],
        );
        (
          vec![renderer.create_buffer(&flatten(&geometry.vertices))],
          uniform_buffer,
          vec![uniforms, textures],
          Some(texture),
        )
      }
      MaterialType::Pbr => {
        let vertex_buffers = vec![renderer.create_buffer(&Self::interleave(geometry, material))];

        let texture = |source, srgb, default| async move {
          match source {
            Some(source) => renderer.texture(source, srgb).await,
            None => Ok(renderer.solid_texture(default, srgb)),
          }
        };
        let base_color = texture(material.base_color_texture.as_ref(), true, WHITE).await?;
        let normal = texture(material.normal_texture.as_ref(), false, FLAT_NORMAL).await?;
        let metallic_roughness =
          texture(material.metallic_roughness_texture.as_ref(), false, WHITE).await?;
        let occlusion = texture(material.occlusion_texture.as_ref(), false, WHITE).await?;
        let emissive = texture(material.emissive_texture.as_ref(), true, WHITE).await?;

        let (uniform_buffer, bind_groups) = Self::pbr_bind_groups(
          renderer,
          material.double_sided,
          material.is_transparent(),
          &base_color,
          &normal,
          &metallic_roughness,
          &occlusion,
          &emissive,
        );
        (vertex_buffers, uniform_buffer, bind_groups, None)
      }
    };

    let shadow_bind_group = Self::shadow_bind_group(renderer, material, &uniform_buffer);
    Ok(Self {
      vertext_count: count as u32,
      index_count: geometry.indices.len() as u32,
      skirt_indices: 0,
      material_type: material.material_type,
      color: material.color,
      metallic: material.metallic,
      roughness: material.roughness,
      reflectance: material.reflectance,
      normal_scale: material.normal_scale,
      occlusion_strength: material.occlusion_strength,
      emissive: material.emissive,
      double_sided: material.double_sided,
      wireframe: material.wireframe,
      transparent: material.is_transparent(),
      triplanar_scale: material.triplanar_scale,
      texture_origin: [0.; 4],
      bump: material.bump,
      flat_normals: material.flat_normals,
      vertex_buffers,
      index_buffer,
      uniform_buffer,
      shadow_bind_group,
      wireframe_bind_group: OnceCell::new(),
      back_depth_bind_group: OnceCell::new(),
      near_depth_bind_group: OnceCell::new(),
      last_uniforms: RefCell::new(Vec::new()),
      bind_groups,
      environment,
      bounds: bounding_sphere(&geometry.vertices),
      skin: None,
    })
  }

  /// Uploads `part` of a model. If bones move it, its vertices come out in
  /// model space once [`Mesh::set_pose`] is called, so draw it without
  /// `part.transform`.
  ///
  /// # Errors
  /// As [`Mesh::new`].
  pub async fn new_skinned(renderer: &Renderer, part: Part) -> Result<Self, JsValue> {
    let mut mesh = Self::new(renderer, &part.geometry, &part.material).await?;
    if let Some(binding) = part.binding {
      let source = Self::interleave(&part.geometry, &part.material);
      mesh.skin = Some(Skin::new(renderer, binding, &source, &mesh.vertex_buffers[0]));
    }
    Ok(mesh)
  }

  /// Puts it in the pose `bones` ([`Skin::set_pose`]), if bones move it, with
  /// [`Self::bounds`] round it there: seated, a head is far from where it is
  /// standing, and would be left out in a view of the seat only.
  pub fn set_pose(&mut self, bones: &[nalgebra::Matrix4<f32>]) {
    if let Some(skin) = &self.skin {
      self.bounds = skin.set_pose(bones);
    }
  }

  /// Synchronously uploads a PBR mesh from vertices already interleaved
  /// ([`PBR_VERTEX_FLOATS`] floats each, see [`interleave_pbr`]) and their
  /// local bounding sphere `(centre, radius)`: e.g. a terrain patch a worker
  /// built, uploaded in one copy.
  ///
  /// [`TextureSource::Rgba`] maps on `base_color_texture`, `normal_texture`,
  /// and `metallic_roughness_texture` are uploaded synchronously; missing or
  /// non-`Rgba` textures (and occlusion/emissive) use 1×1 defaults.
  /// `material`'s per-vertex attributes are ignored (they're in `vertices`).
  pub fn new_packed(
    renderer: &Renderer,
    vertices: &Floats,
    indices: &Indices,
    bounds: ([f32; 3], f32),
    material: &Material,
  ) -> Self {
    let vertex_buffer = match vertices {
      Floats::Rust(v) => renderer.create_buffer(v),
      Floats::Js(a) => renderer.create_buffer_js(a),
    };
    let index_buffer = match indices {
      Indices::Rust(v) => renderer.create_index_buffer(v),
      Indices::Js(a) => renderer.create_index_buffer_js(a),
    };
    let white_srgb = renderer.solid_texture(WHITE, true);
    let white_lin = renderer.solid_texture(WHITE, false);
    let texture = |source: &Option<TextureSource>, srgb: bool, default: &GpuTexture| match source {
      Some(TextureSource::Rgba {
        width,
        height,
        pixels,
      }) => renderer.rgba_texture(*width, *height, pixels, srgb),
      _ => default.clone(),
    };
    let base_color = texture(&material.base_color_texture, true, &white_srgb);
    let normal = texture(&material.normal_texture, false, &renderer.solid_texture(FLAT_NORMAL, false));
    let metallic_roughness = texture(&material.metallic_roughness_texture, false, &white_lin);
    let (uniform_buffer, bind_groups) = Self::pbr_bind_groups(
      renderer,
      material.double_sided,
      material.is_transparent(),
      &base_color,
      &normal,
      &metallic_roughness,
      &white_lin,
      &white_srgb,
    );
    let shadow_bind_group = Self::shadow_bind_group(renderer, material, &uniform_buffer);
    Self {
      vertext_count: (vertices.len() / PBR_VERTEX_FLOATS) as u32,
      index_count: indices.len() as u32,
      skirt_indices: 0,
      material_type: MaterialType::Pbr,
      color: material.color,
      metallic: material.metallic,
      roughness: material.roughness,
      reflectance: material.reflectance,
      normal_scale: material.normal_scale,
      occlusion_strength: material.occlusion_strength,
      emissive: material.emissive,
      double_sided: material.double_sided,
      wireframe: material.wireframe,
      transparent: material.is_transparent(),
      triplanar_scale: material.triplanar_scale,
      texture_origin: [0.; 4],
      bump: material.bump,
      flat_normals: material.flat_normals,
      vertex_buffers: vec![vertex_buffer],
      index_buffer,
      uniform_buffer,
      bind_groups,
      environment: None,
      bounds,
      shadow_bind_group,
      wireframe_bind_group: OnceCell::new(),
      back_depth_bind_group: OnceCell::new(),
      near_depth_bind_group: OnceCell::new(),
      last_uniforms: RefCell::new(Vec::new()),
      skin: None,
    }
  }

  /// Samples the triplanar textures and bumps at `offset` (m) plus the local
  /// position, with both repeating every `period` metres: a mesh far from its
  /// textures' origin gives its own origin less whole periods, which keeps
  /// the numbers small enough for 32 bits.
  pub fn with_texture_origin(mut self, offset: [f32; 3], period: f32) -> Self {
    self.texture_origin = [offset[0], offset[1], offset[2], period];
    self
  }

  /// Marks the indices as two equally long sets of seam skirts around
  /// `surface_indices`: the first hides seams seen from above, the last those
  /// seen from below.
  pub fn with_skirts_both_ways(mut self, surface_indices: u32) -> Self {
    self.skirt_indices = (self.index_count - surface_indices) / 2;
    self
  }

  /// Indices to draw for the surface seen from above or `below`, with the
  /// skirts for that side or without any: `(first, count)`.
  pub fn indices_seen(&self, below: bool, skirts: bool) -> (u32, u32) {
    index_range(self.index_count, self.skirt_indices, below, skirts)
  }

  /// `geometry` and `material`'s per-vertex attributes as one interleaved
  /// PBR vertex list, computing normals if `geometry` has none.
  fn interleave(geometry: &Geometry, material: &Material) -> Vec<f32> {
    let computed;
    let normals = if geometry.normals.len() == geometry.vertices.len() {
      &geometry.normals
    } else {
      let mut g = Geometry {
        vertices: geometry.vertices.clone(),
        normals: vec![],
        tangents: vec![],
        indices: geometry.indices.clone(),
      };
      g.compute_normals();
      computed = g.normals;
      &computed
    };
    interleave_pbr(
      &geometry.vertices,
      normals,
      &geometry.tangents,
      &material.texture_coordinates,
      &material.vertex_colors,
      &material.vertex_pbr,
    )
  }

  /// The shadow pass's bind group for an opaque PBR `material` (its shader
  /// reads only the model matrix from `uniform_buffer`); `None` otherwise.
  fn shadow_bind_group(renderer: &Renderer, material: &Material, uniform_buffer: &GpuBuffer) -> Option<GpuBindGroup> {
    (matches!(material.material_type, MaterialType::Pbr) && !material.is_transparent()).then(|| {
      renderer.create_bind_group(
        &renderer.shadow_pipeline().get_bind_group_layout(1),
        &[GpuBindGroupEntry::new(0, &GpuBufferBinding::new(uniform_buffer))],
      )
    })
  }

  /// Creates the per-mesh PBR uniform buffer and bind group(s) for group 1.
  /// Double-sided transparent meshes allocate three bind groups: `[0]` for the
  /// front-face pass (`CullMode::Back`), `[1]` for the back-face pass
  /// (`CullMode::Front`), and `[2]` for the front-face depth pre-pass
  /// (uniforms only).
  #[allow(clippy::too_many_arguments)]
  fn pbr_bind_groups(
    renderer: &Renderer,
    double_sided: bool,
    transparent: bool,
    base_color: &GpuTexture,
    normal: &GpuTexture,
    metallic_roughness: &GpuTexture,
    occlusion: &GpuTexture,
    emissive: &GpuTexture,
  ) -> (GpuBuffer, Vec<GpuBindGroup>) {
    let uniform_buffer = renderer.create_uniform_buffer(PBR_UNIFORM_SIZE);
    let make_group = |pipeline: &web_sys::GpuRenderPipeline| {
      renderer.create_bind_group(
        &pipeline.get_bind_group_layout(1),
        &[
          GpuBindGroupEntry::new(0, &GpuBufferBinding::new(&uniform_buffer)),
          GpuBindGroupEntry::new(1, renderer.texture_sampler()),
          GpuBindGroupEntry::new(2, &base_color.create_view()),
          GpuBindGroupEntry::new(3, &normal.create_view()),
          GpuBindGroupEntry::new(4, &metallic_roughness.create_view()),
          GpuBindGroupEntry::new(5, &occlusion.create_view()),
          GpuBindGroupEntry::new(6, &emissive.create_view()),
        ],
      )
    };
    let mut groups = vec![make_group(renderer.pipeline_pbr_for(double_sided, transparent))];
    if transparent && double_sided {
      groups.push(make_group(renderer.pipeline_pbr_transparent_back()));
      // Depth pre-pass: its shader reads only the object uniforms.
      groups.push(renderer.create_bind_group(
        &renderer.pipeline_pbr_transparent_depth().get_bind_group_layout(1),
        &[GpuBindGroupEntry::new(0, &GpuBufferBinding::new(&uniform_buffer))],
      ));
    }
    (uniform_buffer, groups)
  }
}

/// See [`Mesh::indices_seen`].
fn index_range(total: u32, skirt: u32, below: bool, skirts: bool) -> (u32, u32) {
  match (skirts, below) {
    (false, _) => (skirt, total - 2 * skirt),
    (true, false) => (0, total - skirt),
    (true, true) => (skirt, total - skirt),
  }
}

/// Sphere around `vertices`: their box's centre, out to the farthest one.
pub fn bounding_sphere(vertices: &[[f32; 3]]) -> ([f32; 3], f32) {
  if vertices.is_empty() {
    return ([0.; 3], 0.);
  }
  let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
  for v in vertices {
    for i in 0..3 {
      lo[i] = lo[i].min(v[i]);
      hi[i] = hi[i].max(v[i]);
    }
  }
  let center = [0, 1, 2].map(|i| (lo[i] + hi[i]) / 2.);
  let radius = vertices
    .iter()
    .map(|v| (0..3).map(|i| (v[i] - center[i]).powi(2)).sum::<f32>())
    .fold(0f32, f32::max)
    .sqrt();
  (center, radius)
}

/// Flattens `[f32; N]` items into a plain `f32` list for upload.
fn flatten<const N: usize>(items: &[[f32; N]]) -> Vec<f32> {
  items.iter().flatten().copied().collect()
}

