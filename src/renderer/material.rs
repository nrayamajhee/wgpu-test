//! Surface descriptions. See [`Material`].

use std::rc::Rc;

use crate::renderer::Color;

/// Which pipeline draws a mesh.
#[derive(PartialEq, Clone, Copy, Debug)]
pub enum MaterialType {
  /// Lit glTF metallic-roughness shading (`pbr.wgsl`). The default.
  Pbr,
  /// Six-face cube texture, drawn as the skybox (`shader_cube.wgsl`). Also
  /// becomes the PBR environment reflected by every surface.
  CubeMap,
}

/// Where a texture's image comes from.
///
/// Uploaded textures are cached by source, so meshes sharing a source (same
/// URL, or clones of the same `Rc`) share one GPU texture.
#[derive(Clone)]
pub enum TextureSource {
  /// Image URL to fetch.
  Url(String),
  /// Encoded image bytes (PNG, JPEG, WebP, …), e.g. embedded in a glTF.
  Bytes(Rc<[u8]>),
  /// Raw RGBA8 pixel buffer `(width, height, pixels)` uploaded synchronously
  /// with a full GPU mip chain (e.g. procedural normal maps).
  Rgba {
    /// Width in pixels.
    width: u32,
    /// Height in pixels.
    height: u32,
    /// Packed `width * height * 4` RGBA8 bytes.
    pixels: Rc<[u8]>,
  },
}

/// Procedural bump mapping evaluated per pixel in the PBR shader (fBM height →
/// bumped normal, like Blender's *Noise Texture → Bump*). Applies to triplanar
/// meshes (the planet layers), in mesh-local units (metres for the planet).
///
/// The height is normalized fBM gradient noise in `0..=1`; the bumped normal
/// tilts against its gradient scaled by `distance`, then blends back toward the
/// geometric normal by `strength`. Octaves finer than about two screen pixels
/// fade out, so detail grows as the camera approaches without sparkling.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProceduralBump {
  /// Feature size of the base octave in local units (`> 0`).
  pub size: f32,
  /// Number of fBM octaves (`1..=16`).
  pub octaves: u32,
  /// Amplitude multiplier per octave (`0.0..=1.0`).
  pub persistence: f32,
  /// Frequency multiplier per octave (`>= 1.0`).
  pub lacunarity: f32,
  /// Height of the full `0..=1` noise range in local units: how deep the bumps are.
  pub distance: f32,
  /// Blend from the geometric normal (`0.0`) to the fully bumped normal (`1.0`).
  pub strength: f32,
  /// Noise seed.
  pub seed: u32,
}

impl ProceduralBump {
  /// No bump: leaves the geometric normal untouched.
  pub const NONE: Self = Self {
    size: 1.0,
    octaves: 1,
    persistence: 0.5,
    lacunarity: 2.0,
    distance: 0.0,
    strength: 0.0,
    seed: 0,
  };

  /// Whether this bump perturbs normals at all.
  pub fn is_active(&self) -> bool {
    self.strength > 0.0 && self.distance > 0.0 && self.size > 0.0
  }

  /// Packs the bump into the shader's two `vec4` uniforms:
  /// `[1 / size, octaves, persistence, lacunarity]` and `[strength, distance, seed, 0]`
  /// (the renderer fills the last lane with the material's flat-normals flag).
  pub fn uniforms(&self) -> [f32; 8] {
    if !self.is_active() {
      return [1.0, 1.0, 0.5, 2.0, 0.0, 0.0, 0.0, 0.0];
    }
    [
      1.0 / self.size,
      self.octaves.clamp(1, 16) as f32,
      self.persistence.clamp(0.0, 1.0),
      self.lacunarity.max(1.0),
      self.strength.clamp(0.0, 1.0),
      self.distance,
      (self.seed % 65_536) as f32,
      0.0,
    ]
  }
}

impl Default for ProceduralBump {
  fn default() -> Self {
    Self::NONE
  }
}

/// One picture over the whole of a surface whose textures repeat, that the base
/// color is multiplied by: tyre marks along a runway, say. A small one does for soft
/// marks, where the mesh would need a vertex at every change of shade.
#[derive(Clone)]
pub struct Wear {
  /// Share of the color that's left, linear.
  pub map: TextureSource,
  /// Where its corners are, in the other textures' UVs: `[u0, u1, v0, v1]`.
  pub over: [f32; 4],
}

impl Wear {
  /// Scale and offset from the other textures' UVs to its own.
  pub(super) fn uniforms(wear: Option<&Self>) -> [f32; 4] {
    wear.map_or([0.; 4], |Self { over: [u0, u1, v0, v1], .. }| [1. / (u1 - u0), 1. / (v1 - v0), -u0 / (u1 - u0), -v0 / (v1 - v0)])
  }
}

/// Surface description consumed by [`Mesh::new`](crate::renderer::Mesh::new)
/// and [`Mesh::new_packed`](crate::renderer::Mesh::new_packed).
///
/// PBR values follow glTF metallic-roughness: each factor multiplies its
/// texture, and missing textures act as white (flat for normals). The
/// emissive factor defaults to black, so nothing glows unless set.
/// Colors are linear.
pub struct Material {
  /// Pipeline selection.
  pub material_type: MaterialType,
  /// Base color factor.
  pub color: Color,
  /// Metallic factor: `0` dielectric, `1` metal.
  pub metallic: f32,
  /// Roughness factor: `0` mirror, `1` fully diffuse.
  pub roughness: f32,
  /// Share of light a non-metal reflects head-on (F0; more at glancing
  /// angles): `0.04` for most, as glTF assumes; water `0.02`.
  pub reflectance: f32,
  /// Strength of the normal map's XY perturbation.
  pub normal_scale: f32,
  /// Per-vertex RGB multiplied into the base color (glTF `COLOR_0`).
  /// Empty = white.
  pub vertex_colors: Vec<[f32; 3]>,
  /// Per-vertex `[roughness, metallic]` multipliers blended with `roughness`,
  /// `metallic`, and `metallic_roughness_texture`. Where `metallic` is 0, the second one
  /// scales the procedural bump instead. Empty = `[1.0, 1.0]`.
  pub vertex_pbr: Vec<[f32; 2]>,
  /// Per-vertex UVs shared by all textures. Empty = zeros.
  pub texture_coordinates: Vec<[f32; 2]>,
  /// Base color (albedo) texture, sRGB.
  pub base_color_texture: Option<TextureSource>,
  /// Tangent-space normal map, linear.
  pub normal_texture: Option<TextureSource>,
  /// Roughness in G and metallic in B (glTF packing), linear.
  pub metallic_roughness_texture: Option<TextureSource>,
  /// Ambient occlusion in R, linear. Darkens indirect (ambient and
  /// environment) light only.
  pub occlusion_texture: Option<TextureSource>,
  /// Occlusion effect: `0` none, `1` full.
  pub occlusion_strength: f32,
  /// Emitted light texture, sRGB. Multiplied by `emissive`.
  pub emissive_texture: Option<TextureSource>,
  /// Marks larger than the other textures' tiles. Goes in place of
  /// `emissive_texture`: a shader can't have more textures.
  pub wear: Option<Wear>,
  /// Emissive factor (linear RGB, alpha unused); black = no emission.
  pub emissive: Color,
  /// Disables back-face culling so both sides of triangles are rendered. An
  /// opaque material then also leaves out the see-through parts of its base
  /// color texture (under 40% alpha), e.g. around strands of hair.
  pub double_sided: bool,
  /// Whether it casts sun shadows, if opaque. Not worth it for what lies flat on
  /// the ground: nothing's under it to fall on.
  pub casts_shadows: bool,
  /// When `> 0.0`, samples `base_color_texture` and `metallic_roughness_texture`
  /// via 3-axis triplanar projection from local 3D vertex position at
  /// `triplanar_scale` tiles per local unit (ignoring UVs and `normal_texture`,
  /// eliminating UV seams across spheres/planets).
  pub triplanar_scale: f32,
  /// Per-pixel procedural bump (triplanar meshes only); [`ProceduralBump::NONE`] by default.
  pub bump: ProceduralBump,
  /// Faceted shading from each triangle's screen-space plane instead of vertex
  /// normals (triplanar meshes only), without duplicating vertices per face.
  pub flat_normals: bool,
  /// Six face URLs (+x −x +y −y +z −z), for [`MaterialType::CubeMap`] only.
  pub cubemap_faces: Vec<String>,
}

impl Material {
  /// Plain dielectric of `color`, roughness 0.5.
  pub fn new(color: Color) -> Self {
    Self {
      material_type: MaterialType::Pbr,
      color,
      metallic: 0.,
      roughness: 0.5,
      reflectance: 0.04,
      normal_scale: 1.,
      vertex_colors: vec![],
      vertex_pbr: vec![],
      texture_coordinates: vec![],
      base_color_texture: None,
      normal_texture: None,
      metallic_roughness_texture: None,
      occlusion_texture: None,
      occlusion_strength: 1.,
      emissive_texture: None,
      wear: None,
      emissive: Color::rgb(0., 0., 0.),
      double_sided: false,
      casts_shadows: true,
      triplanar_scale: 0.,
      bump: ProceduralBump::NONE,
      flat_normals: false,
      cubemap_faces: vec![],
    }
  }

  /// Per-vertex color material; `colors` must match the geometry's vertex count.
  pub fn vertex_color(colors: Vec<[f32; 3]>) -> Self {
    Self {
      vertex_colors: colors,
      ..Self::new(Color::rgb(1., 1., 1.))
    }
  }

  /// Base color texture fetched from URL `src`, mapped with per-vertex UVs.
  pub fn textured(src: &str, coordinates: Vec<[f32; 2]>) -> Self {
    Self {
      texture_coordinates: coordinates,
      base_color_texture: Some(TextureSource::Url(src.to_owned())),
      ..Self::new(Color::rgb(1., 1., 1.))
    }
  }

  /// Base color texture decoded from `bytes`, multiplied by `color`.
  pub fn textured_bytes(bytes: impl Into<Rc<[u8]>>, coordinates: Vec<[f32; 2]>, color: Color) -> Self {
    Self {
      texture_coordinates: coordinates,
      base_color_texture: Some(TextureSource::Bytes(bytes.into())),
      ..Self::new(color)
    }
  }

  /// Cube map from six face URLs, ordered +x −x +y −y +z −z.
  pub fn cubemap(src_set: [&str; 6]) -> Self {
    Self {
      material_type: MaterialType::CubeMap,
      cubemap_faces: src_set.iter().map(|s| s.to_string()).collect(),
      ..Self::new(Color::rgb(1., 1., 1.))
    }
  }

  /// Sets the metallic factor.
  pub fn with_metallic(mut self, metallic: f32) -> Self {
    self.metallic = metallic;
    self
  }

  /// Reflects `reflectance` of the light head-on, where not metal (see
  /// [`Material::reflectance`]).
  pub fn with_reflectance(mut self, reflectance: f32) -> Self {
    self.reflectance = reflectance;
    self
  }

  /// Sets the roughness factor.
  pub fn with_roughness(mut self, roughness: f32) -> Self {
    self.roughness = roughness;
    self
  }

  /// Sets the base color (albedo) texture, multiplied by `color` and vertex colors.
  pub fn with_base_color_texture(mut self, source: TextureSource) -> Self {
    self.base_color_texture = Some(source);
    self
  }

  /// Sets the normal map and its strength.
  pub fn with_normal_texture(mut self, source: TextureSource, scale: f32) -> Self {
    self.normal_texture = Some(source);
    self.normal_scale = scale;
    self
  }

  /// Sets the metallic-roughness texture (roughness in G, metallic in B).
  pub fn with_metallic_roughness_texture(mut self, source: TextureSource) -> Self {
    self.metallic_roughness_texture = Some(source);
    self
  }

  /// Sets the occlusion texture (R channel) and its strength.
  pub fn with_occlusion_texture(mut self, source: TextureSource, strength: f32) -> Self {
    self.occlusion_texture = Some(source);
    self.occlusion_strength = strength;
    self
  }

  /// Sets the emissive factor, e.g. to make an untextured surface glow.
  pub fn with_emissive(mut self, emissive: Color) -> Self {
    self.emissive = emissive;
    self
  }

  /// Sets the emissive texture (multiplied by the emissive factor, which
  /// defaults to black, so set both).
  pub fn with_emissive_texture(mut self, source: TextureSource) -> Self {
    self.emissive_texture = Some(source);
    self
  }

  /// Renders both front and back faces when `double_sided` is `true`.
  pub fn with_double_sided(mut self, double_sided: bool) -> Self {
    self.double_sided = double_sided;
    self
  }

  /// Enables seamless 3-axis triplanar projection for base color and
  /// metallic-roughness textures at `scale` tiles per local unit (ignoring UVs
  /// and `normal_texture`).
  pub fn with_triplanar(mut self, scale: f32) -> Self {
    self.triplanar_scale = scale;
    self
  }

  /// Sets the per-pixel [`ProceduralBump`] (used by triplanar meshes).
  pub fn with_bump(mut self, bump: ProceduralBump) -> Self {
    self.bump = bump;
    self
  }

  /// Enables shader-derived per-triangle (faceted) normals (triplanar meshes only).
  pub fn with_flat_normals(mut self, flat: bool) -> Self {
    self.flat_normals = flat;
    self
  }

  /// Sets the base color alpha (`0.0` fully transparent, `1.0` opaque).
  /// Values below `1.0` automatically select the alpha-blended PBR pipeline.
  pub fn with_alpha(mut self, alpha: f32) -> Self {
    self.color.a = alpha;
    self
  }

  /// Whether this material requires alpha blending (`color.a < 1.0`).
  pub fn is_transparent(&self) -> bool {
    self.color.a < 1.
  }
}
