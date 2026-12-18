//! The environment: skybox, global lighting, an icosphere (`S=4` water, `S=6` land)
//! [`PlanetPreview`] for the World Builder UI, and two camera/entity-driven
//! **Icosphere Triangle Quadtree (Geodesic Quadtree)** planetary layers — solid
//! terrain and translucent PBR water — for gameplay. See [`Planet`] and
//! [`PlanetParams`].

use std::collections::VecDeque;
use std::rc::Rc;

use genmesh::generators::IcoSphere;
use nalgebra::{vector, Point3, Similarity3, Translation3, UnitQuaternion, Vector3};
use noise::{Fbm, MultiFractal, NoiseFn, OpenSimplex};
use rapier3d::{dynamics::RigidBodyBuilder, geometry::ColliderBuilder};
use serde::{Deserialize, Serialize};
use wasm_bindgen::JsValue;

use super::Backdrop;
use crate::lights::{Ambient, Sun};
use crate::renderer::{Color, Geometry, Material, Mesh, ProceduralBump, Renderer, TextureSource};
use crate::scene::{Group, Scene};

/// Reusable [`Fbm<OpenSimplex>`] noise configuration (`Seed`, `Size`, `Details`,
/// `Persistence`, `Lacunarity`) shared across terrain and water displacement and normal maps.
///
/// - `size` (cell size): larger values widen the gradient spacing (coarser
///   features); smaller values yield finer detail. Powers of 2 align cleanly
///   with power-of-2 texture resolutions.
/// - `details` (`octaves`): number of FBM octaves (`1..=16`), each additional
///   octave doubling frequency (2× lacunarity) to add finer-scale layers.
/// - `persistence`: amplitude multiplier per octave (`0.0..=1.0`, passed
///   directly to [`Fbm::set_persistence`]). Higher values keep finer octaves
///   stronger for a rougher look.
/// - `lacunarity`: frequency multiplier per octave (`1.0..=16.0`, default `2.0`).
///   Higher values spread octaves further apart in scale (sparser, more
///   contrasted detail); lower values pack them closer (smoother blending).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NoiseParams {
  /// Random seed for [`OpenSimplex`].
  pub seed: u32,
  /// Cell spacing controlling coarseness (powers of 2 recommended).
  pub size: f64,
  /// Number of FBM octaves (`1..=16`).
  pub details: usize,
  /// FBM octave persistence (`0.0..=1.0`); higher values boost finer octaves.
  pub persistence: f64,
  /// Frequency multiplier between successive octaves (`1.0..=16.0`).
  pub lacunarity: f64,
}

impl Default for NoiseParams {
  fn default() -> Self {
    Self {
      seed: 1,
      size: 16.0,
      details: 5,
      persistence: 0.5,
      lacunarity: 2.0,
    }
  }
}

impl NoiseParams {
  /// Supported `lacunarity` range.
  pub const LACUNARITY_RANGE: (f64, f64) = (1.0, 16.0);

  /// `lacunarity` clamped to [`Self::LACUNARITY_RANGE`].
  fn clamped_lacunarity(&self) -> f64 {
    self.lacunarity.clamp(Self::LACUNARITY_RANGE.0, Self::LACUNARITY_RANGE.1)
  }

  /// Maximum number of octaves (`details`) any noise layer evaluates.
  pub const MAX_DETAILS: usize = 16;

  /// Largest cell `size` for noise evaluated on the planet sphere: features about
  /// as large as the planet itself (~67 km on a 10 km-radius planet).
  pub const MAX_PLANET_SIZE: f64 = 640.0;

  /// Approximate surface feature size in metres of planet-sphere noise with cell `size`.
  pub fn planet_feature_m(size: f64) -> f64 {
    size / SPHERE_NOISE_SPAN * Planet::RADIUS as f64
  }

  /// Builds a configured [`Fbm<OpenSimplex>`] and its amplitude normalization
  /// divisor for a domain of `domain_span` units (e.g., `128.0` for normal map
  /// texels or `96.0` for 3D unit-sphere displacement).
  fn build_fbm(&self, domain_span: f64) -> (Fbm<OpenSimplex>, f64) {
    let octaves = self.details.clamp(1, NoiseParams::MAX_DETAILS);
    let freq = domain_span / self.size.max(1.0);
    let persistence = self.persistence.clamp(0.0, 1.0);
    let fbm = Fbm::<OpenSimplex>::new(self.seed)
      .set_octaves(octaves)
      .set_frequency(freq)
      .set_lacunarity(self.clamped_lacunarity())
      .set_persistence(persistence);
    let rms: f64 = (0..octaves)
      .map(|i| persistence.powi(2 * i as i32))
      .sum::<f64>()
      .sqrt()
      .max(1.0);
    // OpenSimplex typically peaks around ~0.65; RMS normalization scaled by
    // 0.65 keeps Strength values in metres closely aligned with actual peaks.
    (fbm, rms * 0.65)
  }
}

/// One elevation-band color and PBR surface stop in the lithosphere biome palette.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BiomeStop {
  /// Elevation percentage (`-100..=100`% of displacement strength; `0` = sea level).
  pub altitude: f32,
  /// sRGB color (`[r, g, b]`, `0..=255`).
  pub color: [u8; 3],
  /// PBR roughness (`0.04` glossy .. `1.0` diffuse) for this biome band.
  pub roughness: f32,
  /// PBR metallic (`0.0` dielectric .. `1.0` metal) for this biome band.
  pub metallic: f32,
}

impl Default for BiomeStop {
  fn default() -> Self {
    Self {
      altitude: 0.0,
      color: [128, 128, 128],
      roughness: 0.6,
      metallic: 0.0,
    }
  }
}

/// Converts sRGB `0..=255` RGB bytes to linear `0.0..=1.0` floats.
fn srgb_u8_to_linear(rgb: [u8; 3]) -> [f32; 3] {
  rgb.map(|c| (c as f32 / 255.0).powf(2.2))
}

/// Default 6-band elevation biome palette (ocean deep → underwater → shoreline →
/// green → highland → snowcap), expressed as `-100..=100`% of displacement strength.
pub const DEFAULT_BIOME_PALETTE: [BiomeStop; 6] = [
  BiomeStop {
    altitude: -40.0,
    color: [14, 72, 78],
    roughness: 0.6,
    metallic: 0.0,
  },
  BiomeStop {
    altitude: -3.0,
    color: [122, 110, 84],
    roughness: 0.3,
    metallic: 0.0,
  },
  BiomeStop {
    altitude: 0.0,
    color: [194, 174, 128],
    roughness: 0.42,
    metallic: 0.1,
  },
  BiomeStop {
    altitude: 4.0,
    color: [42, 92, 46],
    roughness: 0.5,
    metallic: 0.0,
  },
  BiomeStop {
    altitude: 20.0,
    color: [118, 108, 98],
    roughness: 0.65,
    metallic: 0.36,
  },
  BiomeStop {
    altitude: 40.0,
    color: [235, 240, 245],
    roughness: 0.04,
    metallic: 0.12,
  },
];

/// Spherical tectonic terrain parameters, in two tiers (the second builds on
/// the first):
///
/// 1. **Plate boundaries** — spherical Voronoi plate layout and its domain-warped
///    boundary mask (`seed`, `plate_count`, `land_ratio`, `edge_twist`,
///    `boundary_width`). The mask decides *where* ridges, rifts, trenches, and
///    mid-ocean ridges form. Each plate also tilts from edge to edge by
///    boundary type (`tilt`, see [`TerrainSampler::edge_offset`]).
/// 2. **Boundary ridges** — ridged noise applied only inside that mask, rendering
///    bumps (convergent mountains, arcs, mid-ocean ridges) and holes (rifts,
///    trenches) (`ridge`, `mountain_height`, `rift_depth`), relative to the
///    planet's displacement strength.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TectonicParams {
  // --- Tier 1: Plate Boundaries (Voronoi mask) ---
  /// Deterministic seed controlling plate centers, land/ocean shuffle, and Euler spin axes.
  pub seed: u32,
  /// Number of spherical Voronoi tectonic plates (`4..=48`).
  pub plate_count: usize,
  /// Target fraction of continental plates (`0.0..=1.0`).
  pub land_ratio: f32,
  /// How twisted plate edges are (`0.0` straight Voronoi edges .. `1.0` deeply
  /// folded). Bend width follows plate spacing, so a value looks the same at
  /// any plate count (see [`TectonicParams::boundary_warp`]).
  pub edge_twist: f32,
  /// Angular/chord half-width of tectonic boundary belts (`0.04..=0.45`).
  pub boundary_width: f32,
  /// How strongly each plate leans toward its edges (`0.0` flat plates ..
  /// `1.0` full tilt): continents rise toward colliding edges and sink toward
  /// quiet or separating ones, so coastlines form inside plates.
  pub tilt: f32,

  // --- Tier 2: Boundary Ridges (ridged noise inside the boundary mask) ---
  /// Boundary ridged noise (`Seed`, `Size`, `Details`, `Persistence`).
  pub ridge: NoiseParams,
  /// Convergent mountain belt, volcanic arc, and mid-ocean ridge bump amplitude (`0.0..=1.0`).
  pub mountain_height: f32,
  /// Divergent rift valley and subduction trench hole depth (`0.0..=1.0`).
  pub rift_depth: f32,
}

impl TectonicParams {
  /// Tangent warp amplitude at `edge_twist = 1`.
  const MAX_WARP: f32 = 0.5;
  /// Bend width as a fraction of the mean plate spacing.
  const BEND_PER_SPACING: f64 = 0.21;

  /// Boundary domain warp `(cell size, amplitude)` for this twist and plate
  /// count: amplitude grows with `edge_twist`, while the bend width tracks the
  /// mean plate spacing (`√(4π / plates)` on the unit sphere).
  fn boundary_warp(&self) -> (f64, f32) {
    let plates = self.plate_count.clamp(4, MAX_PLATES) as f64;
    let spacing = (4.0 * std::f64::consts::PI / plates).sqrt();
    let size = Self::BEND_PER_SPACING * spacing * SPHERE_NOISE_SPAN;
    (size, self.edge_twist.clamp(0.0, 1.0) * Self::MAX_WARP)
  }
}

impl Default for TectonicParams {
  /// Earth-like defaults, fitted to Earth's hypsometric curve (see the
  /// `default_terrain_matches_earth_hypsometry` test): 16 plates, ~45%
  /// continental crust of which tilt drowns shelves to leave ~29% land,
  /// narrow mountain belts, and shallow-relief trenches.
  fn default() -> Self {
    Self {
      seed: 34,
      plate_count: 16,
      land_ratio: 0.45,
      edge_twist: 0.54,
      tilt: 0.75,
      boundary_width: 0.04,

      ridge: NoiseParams {
        seed: 1,
        size: 23.0,
        details: 4,
        persistence: 0.55,
        lacunarity: 2.0,
      },
      mountain_height: 0.5,
      rift_depth: 0.2,
    }
  }
}

/// Normal map settings: a per-pixel procedural bump evaluated in the PBR
/// shader from planet-local position (see [`ProceduralBump`]).
///
/// The bump height is the same fBM as every other noise layer ([`NoiseParams`]:
/// `Seed`, `Size`, `Details`, `Persistence`, `Lacunarity`), scaled by a single
/// `strength` like displacement: the bump depth is `strength × feature size`,
/// so a given strength looks equally pronounced at any `Size`.
///
/// Octaves finer than about two screen pixels fade out, so detail keeps
/// appearing as the camera approaches instead of sparkling.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BumpParams {
  /// Bump height noise (`size` in planet-sphere units, like displacement).
  pub noise: NoiseParams,
  /// Bump depth relative to the base feature size (`0.0` flat ..= `2.0` deep).
  pub strength: f32,
}

impl BumpParams {
  /// Smallest noise `size` (about 10 cm features).
  pub const MIN_SIZE: f64 = 0.001;
  /// Largest `strength`.
  pub const MAX_STRENGTH: f32 = 2.0;

  /// Renderer bump for these settings, or [`ProceduralBump::NONE`] when disabled.
  pub fn to_material(&self, enabled: bool) -> ProceduralBump {
    if !enabled {
      return ProceduralBump::NONE;
    }
    let n = &self.noise;
    let size =
      NoiseParams::planet_feature_m(n.size.clamp(Self::MIN_SIZE, NoiseParams::MAX_PLANET_SIZE)) as f32;
    ProceduralBump {
      size,
      octaves: n.details.clamp(1, NoiseParams::MAX_DETAILS) as u32,
      persistence: n.persistence.clamp(0.0, 1.0) as f32,
      lacunarity: n.clamped_lacunarity() as f32,
      // Depth scales with feature size; the normal is always fully bumped.
      distance: self.strength.clamp(0.0, Self::MAX_STRENGTH) * size,
      strength: 1.0,
      seed: n.seed,
    }
  }
}

impl Default for BumpParams {
  fn default() -> Self {
    Self {
      noise: NoiseParams {
        seed: 100,
        size: 14.4,
        details: 13,
        persistence: 0.5,
        lacunarity: 2.0,
      },
      strength: 0.2,
    }
  }
}

/// Land configuration. Relief spans `±displacement_amp × RADIUS` metres;
/// mountain and rift amplitudes are relative within it and biome stops are
/// percentages of it. Presets saved in other formats are converted on load
/// (see [`TerrainParams::migrate`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(remote = "Self", default)]
pub struct TerrainParams {
  // --- Spherical Tectonics (boundaries → ridges) ---
  /// Two-tier terrain shape: Voronoi boundary mask and boundary ridges.
  pub tectonics: TectonicParams,

  // --- Displacement ---
  /// Terrain displacement strength (fraction of [`Planet::RADIUS`]): the
  /// highest peak and deepest trench the relief can reach.
  pub displacement_amp: f64,
  /// Uses faceted per-triangle normals when `true`, smooth analytic normals when `false`.
  pub flat_shading: bool,

  // --- Normal Map (per-pixel procedural bump) ---
  /// Applies the procedural land bump when `true`; shades with geometric normals only when `false`.
  pub normal_enabled: bool,
  /// Land bump noise and strength.
  pub bump: BumpParams,

  // --- Material: Albedo (6-band elevation palette + OpenSimplex FBM lighten/darken noise) ---
  /// Six elevation-band biome stops (ocean deep, underwater, shoreline, green, highland, snowcap)
  /// carrying per-biome color, roughness, and metallic.
  pub palette: [BiomeStop; 6],
  /// Applies the baked lighten/darken albedo texture over biome colors when `true`.
  pub albedo_enabled: bool,
  /// Albedo lighten/darken [`Fbm<OpenSimplex>`] noise (`Seed`, `Size`, `Details`, `Persistence`).
  pub albedo_noise: NoiseParams,
  /// Albedo lighten/darken noise strength (`0.0` flat .. `1.0` strong mottling).
  pub albedo_strength: f32,
  /// Land UV tiling density per unit sphere radian (`Planet::RADIUS / tile_size_m`).
  pub uv_scale: f32,

  // --- Material: Per-Biome Roughness & Metallic Transition Contrast ---
  /// Contrast shaping for per-biome roughness transitions (`0.0` smooth linear rolloff .. `1.0` sharp step).
  pub roughness_blend: f32,
  /// Contrast shaping for per-biome metallic transitions (`0.0` smooth linear rolloff .. `1.0` sharp step).
  pub metallic_blend: f32,
  /// Uses per-biome layered roughness when `true`, the single [`Self::roughness`] value when `false`.
  pub roughness_layered: bool,
  /// Uniform roughness (`0.04..=1.0`) applied everywhere when `roughness_layered` is `false`.
  pub roughness: f32,
  /// Uses per-biome layered metallic when `true`, the single [`Self::metallic`] value when `false`.
  pub metallic_layered: bool,
  /// Uniform metallic (`0.0..=1.0`) applied everywhere when `metallic_layered` is `false`.
  pub metallic: f32,
}

impl Serialize for TerrainParams {
  fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
    TerrainParams::serialize(self, serializer)
  }
}

impl<'de> Deserialize<'de> for TerrainParams {
  fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    let mut params = TerrainParams::deserialize(value.clone()).map_err(serde::de::Error::custom)?;
    params.migrate(&value);
    Ok(params)
  }
}

impl TerrainParams {
  /// Upgrades a preset decoded from `raw` (its saved JSON) saved in an older format:
  ///
  /// - **Metre heights** (no `displacement_amp`; mountain height and rift depth
  ///   were the highest peak and deepest trench in metres, biome stops metre
  ///   elevations): strength becomes the larger of the two, the relative
  ///   amplitudes reset to their defaults, and stops become percentages.
  /// - **Separate boundary warp** (`warp_strength`): becomes `edge_twist`.
  pub fn migrate(&mut self, raw: &serde_json::Value) {
    let tectonics = raw.get("tectonics");
    let number = |key: &str| tectonics.and_then(|t| t.get(key)).and_then(serde_json::Value::as_f64);
    if raw.get("displacement_amp").is_none() {
      if let (Some(mountain_m), Some(rift_m)) = (number("mountain_height"), number("rift_depth")) {
        if mountain_m > 2.0 || rift_m > 2.0 {
          let max_m = mountain_m.max(rift_m);
          self.displacement_amp = max_m / Planet::RADIUS as f64;
          let defaults = TectonicParams::default();
          self.tectonics.mountain_height = defaults.mountain_height;
          self.tectonics.rift_depth = defaults.rift_depth;
          for stop in &mut self.palette {
            stop.altitude = (stop.altitude as f64 / max_m * 100.0) as f32;
          }
        }
      }
    }
    if let (None, Some(warp)) = (tectonics.and_then(|t| t.get("edge_twist")), number("warp_strength")) {
      self.tectonics.edge_twist = (warp as f32 / TectonicParams::MAX_WARP).clamp(0.0, 1.0);
    }
  }

  /// Shader bump: [`Self::bump`] when the normal map is enabled, else none.
  pub fn effective_bump(&self) -> ProceduralBump {
    self.bump.to_material(self.normal_enabled)
  }
}

impl Default for TerrainParams {
  fn default() -> Self {
    Self {
      tectonics: TectonicParams::default(),

      displacement_amp: 0.074,
      flat_shading: true,

      normal_enabled: false,
      bump: BumpParams::default(),

      palette: DEFAULT_BIOME_PALETTE,
      albedo_enabled: true,
      albedo_noise: NoiseParams {
        seed: 300,
        size: 48.0,
        details: 4,
        persistence: 0.5,
        lacunarity: 2.0,
      },
      albedo_strength: 0.3,
      uv_scale: 10.0,

      roughness_blend: 0.35,
      metallic_blend: 0.35,
      roughness_layered: true,
      roughness: 0.6,
      metallic_layered: true,
      metallic: 0.0,
    }
  }
}

/// User-tunable water procedural wave, normal map, and PBR material parameters,
/// saved with the rest of the world's [`PlanetParams`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WaterParams {
  // --- Displacement (OpenSimplex FBM) ---
  /// Ocean wave [`Fbm<OpenSimplex>`] noise (`Seed`, `Size`, `Details`, `Persistence`).
  pub displacement: NoiseParams,
  /// Ocean wave displacement amplitude (fraction of [`Planet::RADIUS`]).
  pub displacement_amp: f64,
  /// Uses faceted per-triangle normals when `true`, smooth analytic normals when `false`.
  pub flat_shading: bool,

  // --- Normal Map (per-pixel procedural bump) ---
  /// Applies the procedural water bump when `true`; shades with geometric normals only when `false`.
  pub normal_enabled: bool,
  /// Water ripple bump noise and strength.
  pub bump: BumpParams,
  /// Water UV tiling density per unit sphere radian.
  pub uv_scale: f32,

  // --- Material ---
  /// Water PBR roughness (`0.04` mirror .. `1.0` diffuse).
  pub roughness: f32,
  /// Water transparency alpha (`0.1` clear .. `1.0` opaque).
  pub alpha: f32,
}

impl WaterParams {
  /// Shader bump: [`Self::bump`] when the normal map is enabled, else none.
  pub fn effective_bump(&self) -> ProceduralBump {
    self.bump.to_material(self.normal_enabled)
  }
}

impl Default for WaterParams {
  fn default() -> Self {
    Self {
      displacement: NoiseParams {
        seed: 10,
        size: 20.0,
        details: 3,
        persistence: 0.5,
        lacunarity: 2.0,
      },
      displacement_amp: 0.01,
      flat_shading: false,

      normal_enabled: true,
      bump: BumpParams {
        noise: NoiseParams {
          seed: 200,
          size: 1.07,
          details: 6,
          persistence: 0.5,
          lacunarity: 2.0,
        },
        strength: 0.19,
      },
      uv_scale: 85.0,

      roughness: 0.11,
      alpha: 0.9,
    }
  }
}

/// Combined planet configuration driving [`Planet`] in both the World Builder
/// UI and gameplay.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlanetParams {
  /// Terrain displacement, normal map, albedo, and combined roughness settings.
  pub terrain: TerrainParams,
  /// Ocean wave displacement, normal map, roughness, and transparency settings.
  pub water: WaterParams,
}

/// Deterministic elevation, linear-RGB vertex-color, and per-vertex PBR
/// (`[roughness, metallic]`) evaluator on the unit sphere.
trait SurfaceSampler {
  /// Returns `(world_radius, linear_rgb, [roughness, metallic])` for unit direction `dir`.
  fn sample(&self, dir: Vector3<f32>) -> (f32, [f32; 3], [f32; 2]);

  /// Returns only `world_radius` for unit direction `dir` (used by finite-difference
  /// normal estimation to avoid unnecessary color/PBR work).
  fn radius(&self, dir: Vector3<f32>) -> f32 {
    self.sample(dir).0
  }

  /// Evaluates the continuous smooth outward surface normal at unit direction
  /// `dir` via central finite differences on the tangent plane. Because this
  /// depends only on `dir` (not on a leaf's local triangles or skirts),
  /// adjacent quadtree leaves share bit-for-bit identical normals along seams.
  fn normal(&self, dir: Vector3<f32>, radius: f32) -> [f32; 3] {
    const EPS: f32 = 1e-3;
    let ref_axis = if dir.y.abs() < 0.9 {
      Vector3::y()
    } else {
      Vector3::x()
    };
    let t1 = ref_axis.cross(&dir).normalize();
    let t2 = dir.cross(&t1);

    let r1p = self.radius((dir + t1 * EPS).normalize());
    let r1m = self.radius((dir - t1 * EPS).normalize());
    let r2p = self.radius((dir + t2 * EPS).normalize());
    let r2m = self.radius((dir - t2 * EPS).normalize());

    let inv_2eps_r = 1. / (2. * EPS * radius);
    let slope1 = (r1p - r1m) * inv_2eps_r;
    let slope2 = (r2p - r2m) * inv_2eps_r;
    let n = (dir - t1 * slope1 - t2 * slope2).normalize();
    [n.x, n.y, n.z]
  }
}

/// Reference domain span mapping [`NoiseParams::size`] to 3D unit-sphere
/// frequency (`freq = SPHERE_NOISE_SPAN / size`).
const SPHERE_NOISE_SPAN: f64 = 96.0;

/// Maximum supported number of spherical Voronoi tectonic plates.
const MAX_PLATES: usize = 48;

/// Deterministic SplitMix64 PRNG for repeatable spherical plate generation across
/// native and `wasm32` targets without external RNG dependencies.
struct Rng64(u64);

impl Rng64 {
  fn new(seed: u32) -> Self {
    let mut r = Self((seed as u64).wrapping_add(0x9E37_79B9_7F4A_7C15));
    let _ = r.next_u64();
    r
  }

  fn next_u64(&mut self) -> u64 {
    self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = self.0;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
  }

  fn next_f32(&mut self) -> f32 {
    ((self.next_u64() >> 40) as f32) / ((1u32 << 24) as f32)
  }

  fn range(&mut self, lo: f32, hi: f32) -> f32 {
    lo + (hi - lo) * self.next_f32()
  }

  fn unit_sphere(&mut self) -> Vector3<f32> {
    let z = self.range(-1.0, 1.0);
    let phi = self.range(0.0, std::f32::consts::TAU);
    let r = (1.0 - z * z).max(0.0).sqrt();
    Vector3::new(r * phi.cos(), z, r * phi.sin())
  }
}

/// C2-smooth compactly supported bell curve `(1 - x^2)^3` on `|x| < 1`, `0` outside.
#[inline]
fn bell(x: f32) -> f32 {
  let a = x.abs();
  if a >= 1.0 {
    0.0
  } else {
    let t = 1.0 - a * a;
    t * t * t
  }
}

/// C1-smooth cubic falloff from `1` at `t <= 0` to `0` at `t >= 1` with zero
/// derivative at both endpoints (`t = 0` and `t = 1`).
#[inline]
fn smooth_fade(t: f32) -> f32 {
  if t <= 0.0 {
    1.0
  } else if t >= 1.0 {
    0.0
  } else {
    1.0 - t * t * (3.0 - 2.0 * t)
  }
}

/// Flat base elevation of continental plates (before boundary ridges and tilt).
/// With [`OCEAN_BASE`] it sets Earth's bimodal hypsometry: low continents
/// (mean ~0.8 km) over a deep ocean floor (~4–5 km) at a ~11 km relief scale.
const LAND_BASE: f32 = 0.12;

/// Flat base elevation of oceanic plates (abyssal floor, before boundary ridges).
const OCEAN_BASE: f32 = -0.46;

/// One spherical Voronoi tectonic plate carrying drift velocity, crust type, a
/// subtle elevation offset, and paired continental/oceanic debug tints.
#[derive(Clone, Debug)]
struct Plate {
  id: usize,
  center: Vector3<f32>,
  /// Continental (land) crust when `true`, oceanic crust when `false`.
  continental: bool,
  /// Subtle per-plate vertical offset (`-0.04..=0.04`) for tectonic variety.
  elev_offset: f32,
  /// 3D Euler angular velocity giving tangent drift `v_i(p) = spin_axis.cross(&p)`.
  spin_axis: Vector3<f32>,
  /// Muted linear-RGB debug tint used when this plate is continental.
  land_debug_color: [f32; 3],
  /// Muted linear-RGB debug tint used when this plate is oceanic.
  ocean_debug_color: [f32; 3],
}

impl Plate {
  /// Flat base elevation of this plate before boundary ridges.
  #[inline]
  fn base_elevation(&self) -> f32 {
    let base = if self.continental {
      LAND_BASE
    } else {
      OCEAN_BASE
    };
    base + self.elev_offset
  }
}

/// Muted green sRGB tints for continental (land) plates in the debug overlay
/// (greens only, so no plate can be mistaken for a seam highlight).
const LAND_DEBUG_PALETTE: [[u8; 3]; 10] = [
  [104, 134, 86], // muted sage
  [84, 122, 82],  // mossy green
  [124, 142, 84], // olive meadow
  [76, 114, 88],  // pine green
  [112, 128, 78], // lichen green
  [96, 140, 96],  // fern green
  [88, 130, 70],  // grass green
  [118, 136, 96], // grey sage
  [70, 108, 74],  // forest green
  [108, 146, 92], // spring green
];

/// Muted blue sRGB tints for oceanic plates in the debug overlay (blues only,
/// so teal rift highlights stand out against them).
const OCEAN_DEBUG_PALETTE: [[u8; 3]; 10] = [
  [52, 96, 128],  // slate blue
  [64, 106, 142], // steel blue
  [44, 86, 118],  // dusty navy
  [72, 98, 136],  // indigo slate
  [68, 108, 148], // muted cerulean
  [54, 92, 116],  // storm blue
  [60, 90, 140],  // cobalt slate
  [48, 80, 124],  // deep navy
  [76, 104, 150], // periwinkle slate
  [58, 100, 134], // harbor blue
];

/// Cascaded Ridged OpenSimplex FBM evaluator normalized into `[0.0, 1.0]`.
struct RidgedSimplex {
  octaves: Vec<OpenSimplex>,
  base_freq: f64,
  persistence: f64,
  lacunarity: f64,
}

impl RidgedSimplex {
  fn from_noise(params: &NoiseParams, domain_span: f64) -> Self {
    let count = params.details.clamp(1, NoiseParams::MAX_DETAILS);
    let octaves = (0..count)
      .map(|i| OpenSimplex::new(params.seed.wrapping_add((i as u32).wrapping_mul(1013))))
      .collect();
    Self {
      octaves,
      base_freq: domain_span / params.size.max(1.0),
      persistence: params.persistence.clamp(0.0, 1.0),
      lacunarity: params.clamped_lacunarity(),
    }
  }

  /// Evaluates cascaded ridged multifractal noise on the unit sphere, returning
  /// values in `[0.0, 1.0]` with sharp crests and smooth valleys.
  fn sample(&self, dir: Vector3<f32>) -> f32 {
    let px = dir.x as f64;
    let py = dir.y as f64;
    let pz = dir.z as f64;
    let mut freq = self.base_freq;
    let mut amp = 1.0_f64;
    let mut weight = 1.0_f64;
    let mut sum = 0.0_f64;
    let mut max_sum = 0.0_f64;

    for simplex in &self.octaves {
      let raw = simplex.get([px * freq, py * freq, pz * freq]);
      // Smooth |raw| (C∞ at raw = 0) so finite-difference normals remain crease-free.
      const EPS: f64 = 0.03;
      let smooth_abs = (raw * raw + EPS * EPS).sqrt() - EPS;
      let mut signal = 1.0 - (smooth_abs * 1.35).min(1.0);
      signal *= signal;
      signal *= weight;
      weight = (signal * 1.8).clamp(0.25, 1.0);
      sum += signal * amp;
      max_sum += amp;
      freq *= self.lacunarity;
      amp *= self.persistence;
    }

    if max_sum <= 1e-9 {
      0.5
    } else {
      (sum / max_sum).clamp(0.0, 1.0) as f32
    }
  }
}

/// Output of the tier-1 Voronoi boundary mask evaluation at a unit-sphere direction.
struct TectonicField {
  primary_plate: usize,
  /// Smooth continental crust blend factor (`0.0` pure ocean .. `1.0` pure continent).
  land_mask: f32,
  base_elev: f32,
  uplift: f32,
  rift_carve: f32,
  shoulder_uplift: f32,
  transform_weight: f32,
  conv_debug: f32,
  div_debug: f32,
  trans_debug: f32,
}

/// Pre-converted linear-RGB biome stop sorted by elevation percentage.
#[derive(Clone, Copy)]
struct BiomeStopLinear {
  altitude: f32,
  color: [f32; 3],
  roughness: f32,
  metallic: f32,
}

/// Two-octave OpenSimplex tangent-plane domain warp on the unit sphere, used to
/// twist the tier-1 plate boundaries.
struct WarpField {
  octaves: [OpenSimplex; 2],
  freq: f64,
  strength: f32,
}

impl WarpField {
  /// Octave-sum gain keeping warp vector components roughly within `[-1, 1]`.
  const GAIN: f64 = 0.917;

  /// Builds a warp with cell `size` (`4.0..=640.0`) and tangent amplitude `strength` (`0.0..=0.5`).
  fn new(seed: u32, size: f64, strength: f32) -> Self {
    Self {
      octaves: [OpenSimplex::new(seed), OpenSimplex::new(seed.wrapping_add(1))],
      freq: SPHERE_NOISE_SPAN / size.clamp(4.0, NoiseParams::MAX_PLANET_SIZE),
      strength: strength.clamp(0.0, 0.5),
    }
  }

  #[inline]
  fn sample(&self, p: [f64; 3]) -> f64 {
    let f = self.freq;
    let f2 = f * 2.0;
    let a = self.octaves[0].get([p[0] * f, p[1] * f, p[2] * f]);
    let b = self.octaves[1].get([p[0] * f2, p[1] * f2, p[2] * f2]);
    (a + 0.5 * b) * Self::GAIN
  }

  /// Displaces unit direction `dir` along the tangent plane and renormalizes.
  fn apply(&self, dir: Vector3<f32>) -> Vector3<f32> {
    if self.strength <= 1e-6 {
      return dir;
    }
    let px = dir.x as f64;
    let py = dir.y as f64;
    let pz = dir.z as f64;
    let raw = Vector3::new(
      self.sample([px + 13.7, py - 5.3, pz + 29.1]) as f32,
      self.sample([px - 41.2, py + 17.9, pz - 11.4]) as f32,
      self.sample([px + 7.1, py + 53.6, pz - 37.8]) as f32,
    );
    let tangent = raw - dir * raw.dot(&dir);
    (dir + tangent * self.strength).normalize()
  }
}

/// Deterministic two-tier spherical-tectonic terrain sampler on the unit sphere
/// (elevation, biome vertex-color, debug plate overlay, and per-biome PBR):
///
/// 1. **Plate boundaries** — warped spherical Voronoi plates form the boundary mask.
/// 2. **Boundary ridges** — ridged noise inside the mask renders bumps and holes.
struct TerrainSampler {
  plates: Vec<Plate>,

  // --- Tier 1: Plate Boundaries ---
  boundary_warp: WarpField,
  boundary_width: f32,
  /// Row-major `n × n` plate tilt: entry `i·n + j` is plate `i`'s height
  /// offset at its edge with plate `j` (already scaled by `tilt`).
  edge_offsets: Vec<f32>,
  /// Row-major `n × n` `1 / (2·|c_i − c_j|)`, turning `d_j² − d_i²` into the
  /// distance from plate `i`'s edge with `j`.
  edge_scale: Vec<f32>,

  // --- Tier 2: Boundary Ridges ---
  ridged: RidgedSimplex,
  mountain_height: f32,
  rift_depth: f32,

  amp: f64,
  stops: [BiomeStopLinear; 6],
  roughness_blend: f32,
  metallic_blend: f32,
}

impl TerrainSampler {
  /// Biome stops for terrain `t`, flattening roughness and/or metallic onto their
  /// single uniform value when the corresponding layered mode is off.
  fn build_surface_stops(t: &TerrainParams) -> [BiomeStopLinear; 6] {
    let mut stops = Self::build_stops(&t.palette);
    for stop in &mut stops {
      if !t.roughness_layered {
        stop.roughness = t.roughness.clamp(0.04, 1.0);
      }
      if !t.metallic_layered {
        stop.metallic = t.metallic.clamp(0.0, 1.0);
      }
    }
    stops
  }

  fn build_stops(palette: &[BiomeStop; 6]) -> [BiomeStopLinear; 6] {
    let mut stops = palette.map(|s| BiomeStopLinear {
      altitude: s.altitude,
      color: srgb_u8_to_linear(s.color),
      roughness: s.roughness.clamp(0.04, 1.0),
      metallic: s.metallic.clamp(0.0, 1.0),
    });
    stops.sort_by(|a, b| a.altitude.total_cmp(&b.altitude));
    stops
  }

  /// Generates `plate_count` deterministic spherical Voronoi plates via a
  /// randomly rotated Fibonacci lattice + tangent-plane jitter, 3D Euler spin
  /// axes, and a Fisher-Yates land/ocean shuffle driven by `land_ratio`.
  fn generate_plates(t: &TectonicParams) -> Vec<Plate> {
    let n = t.plate_count.clamp(4, MAX_PLATES);
    let mut rng = Rng64::new(t.seed);

    // Random global 3D orientation so the Fibonacci pole varies per seed.
    let rot_axis = rng.unit_sphere();
    let rot_angle = rng.range(0.0, std::f32::consts::TAU);
    let global_rot = UnitQuaternion::from_axis_angle(
      &nalgebra::Unit::new_normalize(rot_axis),
      rot_angle,
    );

    let golden_angle = std::f32::consts::PI * (3.0 - 5.0_f32.sqrt());
    let phi0 = rng.range(0.0, std::f32::consts::TAU);
    let jitter_max = 0.35 * (4.0 / n as f32).sqrt();

    let mut centers = Vec::with_capacity(n);
    for i in 0..n {
      let y = 1.0 - 2.0 * (i as f32 + 0.5) / n as f32;
      let r = (1.0 - y * y).max(0.0).sqrt();
      let theta = phi0 + golden_angle * i as f32;
      let base = Vector3::new(r * theta.cos(), y, r * theta.sin());

      let ref_axis = if base.y.abs() < 0.9 {
        Vector3::y()
      } else {
        Vector3::x()
      };
      let t1 = ref_axis.cross(&base).normalize();
      let t2 = base.cross(&t1);
      let ang = rng.range(0.0, std::f32::consts::TAU);
      let rad = jitter_max * rng.next_f32().sqrt();
      let jittered = (base + t1 * (rad * ang.cos()) + t2 * (rad * ang.sin())).normalize();
      centers.push((global_rot * jittered).normalize());
    }

    let mut plates = Vec::with_capacity(n);
    for (id, center) in centers.into_iter().enumerate() {
      let elev_offset = rng.range(-0.04, 0.04);

      // 3D Euler angular velocity vector giving tangent velocity `v_i(p) = spin_axis.cross(&p)`.
      let spin_dir = rng.unit_sphere();
      let spin_speed = rng.range(0.55, 1.0);
      let spin_axis = spin_dir * spin_speed;

      let land_srgb = LAND_DEBUG_PALETTE[id % LAND_DEBUG_PALETTE.len()].map(|ch| {
        let delta = rng.range(-10.0, 10.0);
        (ch as f32 + delta).clamp(24.0, 220.0).round() as u8
      });
      let ocean_srgb = OCEAN_DEBUG_PALETTE[id % OCEAN_DEBUG_PALETTE.len()].map(|ch| {
        let delta = rng.range(-10.0, 10.0);
        (ch as f32 + delta).clamp(24.0, 220.0).round() as u8
      });

      plates.push(Plate {
        id,
        center,
        continental: false,
        elev_offset,
        spin_axis,
        land_debug_color: srgb_u8_to_linear(land_srgb),
        ocean_debug_color: srgb_u8_to_linear(ocean_srgb),
      });
    }

    // Seed-fixed Fisher-Yates order: the first `round(n * land_ratio)` plates become
    // continental, so raising `land_ratio` only ever adds land plates (never reshuffles).
    let mut order: Vec<usize> = (0..n).collect();
    for i in (1..n).rev() {
      let j = (rng.next_u64() % (i as u64 + 1)) as usize;
      order.swap(i, j);
    }
    let land_count = (t.land_ratio.clamp(0.0, 1.0) * n as f32).round() as usize;
    for &idx in order.iter().take(land_count) {
      plates[idx].continental = true;
    }

    plates
  }

  fn from_params(p: &TerrainParams) -> Self {
    let plates = Self::generate_plates(&p.tectonics);
    Self::from_params_and_plates(p, plates)
  }

  fn from_params_and_plates(p: &TerrainParams, plates: Vec<Plate>) -> Self {
    let t = &p.tectonics;
    let (edge_offsets, edge_scale) = Self::plate_tilt(&plates, t.tilt.clamp(0.0, 1.0));
    Self {
      plates,
      edge_offsets,
      edge_scale,

      boundary_warp: {
        let (size, strength) = t.boundary_warp();
        WarpField::new(t.seed.wrapping_add(7_919), size, strength)
      },
      boundary_width: t.boundary_width.clamp(0.04, 0.45),

      ridged: RidgedSimplex::from_noise(&t.ridge, SPHERE_NOISE_SPAN),
      mountain_height: t.mountain_height.clamp(0.0, 1.0),
      rift_depth: t.rift_depth.clamp(0.0, 1.0),

      amp: p.displacement_amp,
      stops: Self::build_surface_stops(p),
      roughness_blend: p.roughness_blend,
      metallic_blend: p.metallic_blend,
    }
  }

  /// Height offset of plate `a`'s side of its edge with plate `b`, from the
  /// boundary type at the edge midpoint (`c` convergence `-1..1`):
  ///
  /// | `a` / `b` | converging | quiet (transform) | separating |
  /// |---|---|---|---|
  /// | land / land | rises `+0.45` | lowlands `-0.06` | rift sea `-0.32` |
  /// | land / ocean | rises `+0.40` | shelf `-0.30` | shelf `-0.32` |
  /// | ocean / land | sinks `-0.15` | rises to shelf `+0.25` | rises to shelf `+0.25` |
  /// | ocean / ocean | sinks `-0.10` | `0` | ridge rise `+0.20` |
  fn edge_offset(a: &Plate, b: &Plate) -> f32 {
    // Edge midpoint; antipodal plates share a whole great circle, so take any point on it.
    let sum = a.center + b.center;
    let m = if sum.norm_squared() > 1e-8 {
      sum.normalize()
    } else {
      let helper = if a.center.x.abs() < 0.9 { Vector3::x() } else { Vector3::y() };
      a.center.cross(&helper).normalize()
    };
    let raw = b.center - a.center;
    let tang = raw - m * raw.dot(&m);
    if tang.norm_squared() <= 1e-10 {
      return 0.0;
    }
    let c = (a.spin_axis - b.spin_axis).cross(&m).dot(&tang.normalize()).clamp(-1.0, 1.0);
    let (conv, quiet, div) = match (a.continental, b.continental) {
      (true, true) => (0.45, -0.06, -0.32),
      (true, false) => (0.40, -0.30, -0.32),
      (false, true) => (-0.15, 0.25, 0.25),
      (false, false) => (-0.10, 0.0, 0.20),
    };
    conv * c.max(0.0) + div * (-c).max(0.0) + quiet * (1.0 - c.abs())
  }

  /// Precomputes [`Self::edge_offsets`] and [`Self::edge_scale`] for `plates`.
  fn plate_tilt(plates: &[Plate], tilt: f32) -> (Vec<f32>, Vec<f32>) {
    let n = plates.len().min(MAX_PLATES);
    let mut offsets = vec![0.0; n * n];
    let mut scale = vec![0.0; n * n];
    for i in 0..n {
      for j in 0..n {
        if i == j {
          continue;
        }
        offsets[i * n + j] = tilt * Self::edge_offset(&plates[i], &plates[j]);
        scale[i * n + j] = 0.5 / (plates[i].center - plates[j].center).norm().max(1e-6);
      }
    }
    (offsets, scale)
  }

  /// Plate `i`'s tilt at a (warped) point with squared chord distances `d2` to
  /// every plate: its edge offsets blended by inverse-square distance to each
  /// edge, so it grades smoothly from one edge to the next.
  #[inline]
  fn plate_tilt_at(&self, i: usize, d2: &[f32; MAX_PLATES], n: usize) -> f32 {
    // Softening (chord units) so the nearest edge does not spike its offset.
    const EDGE_SOFTEN_SQ: f32 = 0.02 * 0.02;
    let row = i * n;
    let (mut sum, mut w_sum) = (0.0_f32, 0.0_f32);
    for j in 0..n {
      if j == i {
        continue;
      }
      let e = ((d2[j] - d2[i]) * self.edge_scale[row + j]).max(0.0);
      let w = 1.0 / (e * e + EDGE_SOFTEN_SQ);
      sum += w * self.edge_offsets[row + j];
      w_sum += w;
    }
    if w_sum > 0.0 { sum / w_sum } else { 0.0 }
  }

  /// Tier 1: evaluates the warped spherical Voronoi boundary mask at unit direction
  /// `dir` — smooth plate blend weights and base elevation, plus the 3-pair tectonic
  /// boundary matrix (Land–Land, Land–Ocean, Ocean–Ocean + Transform) deciding
  /// where bumps (ridges, arcs) and holes (rifts, trenches) form.
  fn eval_tectonic_field(&self, dir: Vector3<f32>) -> TectonicField {
    let p_w = self.boundary_warp.apply(dir);
    let n = self.plates.len().min(MAX_PLATES);

    // 1. Chord distances to all plates and primary plate A (`d_a` minimal).
    let mut dists = [0.0_f32; MAX_PLATES];
    let mut a_idx = 0usize;
    let mut d_a = f32::INFINITY;
    for (i, plate) in self.plates.iter().take(n).enumerate() {
      let d = (2.0 * (1.0 - p_w.dot(&plate.center)).max(0.0) + 1e-8).sqrt();
      dists[i] = d;
      if d < d_a {
        d_a = d;
        a_idx = i;
      }
    }

    // 2. Smooth C∞ softmax plate blend weights, base elevation, and land mask.
    let bw = self.boundary_width;
    let softmax_k = 3.5 / bw;
    let mut blend = [0.0_f32; MAX_PLATES];
    let mut w_sum = 0.0_f32;
    let mut active = [0usize; MAX_PLATES];
    let mut active_len = 0usize;
    let active_cutoff = 2.6 * bw;

    for i in 0..n {
      let dd = dists[i] - d_a;
      let w = (-softmax_k * dd).exp();
      blend[i] = w;
      w_sum += w;
      if dd < active_cutoff {
        active[active_len] = i;
        active_len += 1;
      }
    }
    // The primary plate always contributes `w = 1`, so `w_sum >= 1`.
    let inv_w = 1.0 / w_sum;
    let mut d2 = [0.0_f32; MAX_PLATES];
    for i in 0..n {
      d2[i] = dists[i] * dists[i];
    }
    let mut land_mask = 0.0_f32;
    let mut base_elev = 0.0_f32;
    for (i, plate) in self.plates.iter().take(n).enumerate() {
      blend[i] *= inv_w;
      if plate.continental {
        land_mask += blend[i];
      }
      if blend[i] > 1e-5 {
        base_elev += blend[i] * (plate.base_elevation() + self.plate_tilt_at(i, &d2, n));
      }
    }

    // 3. 3-pair tectonic boundary matrix over active unordered pairs `(i, j)`.
    let mut uplift = 0.0_f32;
    let mut rift_carve = 0.0_f32;
    let mut shoulder_uplift = 0.0_f32;
    let mut transform_weight = 0.0_f32;
    let mut conv_debug = 0.0_f32;
    let mut div_debug = 0.0_f32;
    let mut trans_debug = 0.0_f32;
    let off_seam_scale = 1.0 / (0.6 * bw);

    for ai in 0..active_len {
      let i = active[ai];
      let di = dists[i];
      let pi = &self.plates[i];
      for &j in &active[(ai + 1)..active_len] {
        let dj = dists[j];
        let signed_d = (dj - di) * 0.5;
        let u = signed_d / bw;
        if u.abs() >= 1.0 {
          continue;
        }
        let off_seam = di.min(dj) - d_a;
        let fade = smooth_fade(off_seam * off_seam_scale);
        if fade <= 1e-5 {
          continue;
        }

        let pj = &self.plates[j];
        let raw_n = pj.center - pi.center;
        let tang_n = raw_n - dir * raw_n.dot(&dir);
        let tang_n_sq = tang_n.norm_squared();
        if tang_n_sq <= 1e-10 {
          continue;
        }
        let n_ij = tang_n / tang_n_sq.sqrt();

        // Relative tangent velocity: positive convergence when `i` moves toward `j`.
        let dv = (pi.spin_axis - pj.spin_axis).cross(&dir);
        let conv_raw = dv.dot(&n_ij);
        let c = conv_raw.clamp(-1.0, 1.0);
        let shear_vec = dv - n_ij * conv_raw;
        let s = shear_vec.norm().min(1.0);

        // Debug seam highlight intensities (crisp band along the plate boundary).
        let seam_hl = bell(u * 2.8) * fade;
        if c > 0.0 {
          conv_debug = conv_debug.max((c * 1.4).min(1.0) * seam_hl);
        } else if c < 0.0 {
          div_debug = div_debug.max(((-c) * 1.4).min(1.0) * seam_hl);
        }
        let trans = s * (1.0 - c.abs()).max(0.0);
        trans_debug = trans_debug.max((trans * 1.4).min(1.0) * seam_hl);

        // Transform fault scarp / ridge texture (all plate pairs).
        if trans > 1e-4 {
          let fault_band = bell(u * 2.4) * fade;
          transform_weight += trans * fault_band;
        }

        // --- Land–Land ---
        if pi.continental && pj.continental {
          if c > 0.0 {
            // Symmetric wide folded mountain belt (Himalayan collision).
            let b = bell(u) * fade;
            uplift += self.mountain_height * c * b;
          } else if c < 0.0 {
            // Continental rift valley with subtle raised shoulders.
            let div = -c;
            let narrow = bell(u * 2.2) * fade;
            let shoulder = bell((u.abs() - 0.50) * 2.2) * fade;
            rift_carve += self.rift_depth * div * narrow;
            shoulder_uplift += 0.14 * self.rift_depth * div * shoulder;
          }
        }

        // --- Land–Ocean subduction: ocean trench + coastal volcanic arc on the land side ---
        if pi.continental != pj.continental && c > 0.0 {
          let s_land = if pi.continental { u } else { -u };
          let trench = bell((s_land + 0.32) / 0.48) * fade;
          let arc = bell((s_land - 0.42) / 0.58) * fade;
          uplift += self.mountain_height * 0.85 * c * arc;
          rift_carve += self.rift_depth * 0.90 * c * trench;
        }

        // --- Ocean–Ocean ---
        if !pi.continental && !pj.continental {
          if c > 0.0 {
            // Asymmetric subduction trench + volcanic island arc on overriding plate.
            let i_overrides = if (pi.elev_offset - pj.elev_offset).abs() > 1e-5 {
              pi.elev_offset > pj.elev_offset
            } else {
              pi.id < pj.id
            };
            let s_override = if i_overrides { u } else { -u };
            let trench = bell((s_override + 0.30) / 0.45) * fade;
            let arc = bell((s_override - 0.38) / 0.50) * fade;
            uplift += self.mountain_height * 0.72 * c * arc;
            rift_carve += self.rift_depth * 0.95 * c * trench;
          } else if c < 0.0 {
            // Broad mid-ocean ridge rise with narrow central axial rift.
            let div = -c;
            let ridge = bell(u) * fade;
            let axial = bell(u * 3.0) * fade;
            uplift += 0.32 * self.mountain_height * div * ridge;
            rift_carve += 0.40 * self.rift_depth * div * axial;
          }
        }
      }
    }

    TectonicField {
      primary_plate: a_idx,
      land_mask,
      base_elev,
      uplift,
      rift_carve,
      shoulder_uplift,
      transform_weight,
      conv_debug,
      div_debug,
      trans_debug,
    }
  }

  /// Tier 2: plate base elevation plus ridged noise inside the boundary mask —
  /// bumps on convergent belts, arcs, and mid-ocean ridges; holes in rifts and
  /// trenches; a scarp texture along transform faults.
  fn boundary_height(&self, dir: Vector3<f32>, ts: &TectonicField) -> f32 {
    let has_boundary =
      ts.uplift > 1e-5 || ts.rift_carve > 1e-5 || ts.transform_weight > 1e-5;
    if !has_boundary {
      return ts.base_elev;
    }
    let r = self.ridged.sample(dir);
    let bumps = ts.uplift * (0.25 + 0.75 * r) + ts.shoulder_uplift;
    let holes = ts.rift_carve * (0.35 + 0.65 * r);
    let fault = ts.transform_weight * 0.12 * self.mountain_height * (r - 0.45);
    ts.base_elev + bumps - holes + fault
  }

  /// Evaluates the normalized soft-clamped terrain elevation in `(-1.0, 1.0)` at `dir`
  /// by running both tiers in order: boundary mask → boundary ridges.
  fn evaluate_height(&self, dir: Vector3<f32>) -> f32 {
    self.height_from_field(dir, &self.eval_tectonic_field(dir))
  }

  /// [`Self::evaluate_height`] from an already evaluated tectonic field `ts` at `dir`.
  fn height_from_field(&self, dir: Vector3<f32>, ts: &TectonicField) -> f32 {
    (self.boundary_height(dir, ts) * 1.15).tanh()
  }

  /// Evaluates the linear-RGB debug overlay color at `dir`: per-plate muted
  /// tints by crust type (green land, blue ocean), plus White (convergent),
  /// Teal (divergent), and Red (transform) tectonic seam highlights.
  fn debug_color(&self, dir: Vector3<f32>) -> [f32; 3] {
    self.debug_color_from_field(&self.eval_tectonic_field(dir))
  }

  /// [`Self::debug_color`] from an already evaluated tectonic field.
  fn debug_color_from_field(&self, ts: &TectonicField) -> [f32; 3] {
    let plate = &self.plates[ts.primary_plate];
    let base = [
      plate.ocean_debug_color[0]
        + (plate.land_debug_color[0] - plate.ocean_debug_color[0]) * ts.land_mask,
      plate.ocean_debug_color[1]
        + (plate.land_debug_color[1] - plate.ocean_debug_color[1]) * ts.land_mask,
      plate.ocean_debug_color[2]
        + (plate.land_debug_color[2] - plate.ocean_debug_color[2]) * ts.land_mask,
    ];
    let total = ts.conv_debug + ts.div_debug + ts.trans_debug;
    if total > 1e-4 {
      let inv = 1.0 / total;
      // White = convergent mountains, Teal = divergent rifts, Red = transform shear faults.
      let seam_col = [
        (0.95 * ts.conv_debug + 0.01 * ts.div_debug + 0.90 * ts.trans_debug) * inv,
        (0.95 * ts.conv_debug + 0.60 * ts.div_debug + 0.05 * ts.trans_debug) * inv,
        (0.95 * ts.conv_debug + 0.50 * ts.div_debug + 0.04 * ts.trans_debug) * inv,
      ];
      let blend = total.clamp(0.0, 1.0);
      [
        (base[0] + (seam_col[0] - base[0]) * blend).clamp(0.0, 1.0),
        (base[1] + (seam_col[1] - base[1]) * blend).clamp(0.0, 1.0),
        (base[2] + (seam_col[2] - base[2]) * blend).clamp(0.0, 1.0),
      ]
    } else {
      base
    }
  }

  /// Converts a world-space vertex `radius` into elevation percentage
  /// (`-100..=100`% of `max_disp = Planet::RADIUS * displacement_amp`, `0` at sea level).
  fn elevation_percent(radius: f32, max_disp: f32) -> f32 {
    if max_disp <= 1e-6 {
      0.0
    } else {
      ((radius - Planet::RADIUS) / max_disp) * 100.0
    }
  }

  /// Symmetric S-curve contrast shaping for biome PBR transitions:
  /// `blend = 0.0` yields a smooth linear rolloff (`p = 1`), while `blend = 1.0`
  /// yields a sharp transition across the band midpoint (`p = 32`).
  fn shape_transition(t: f32, blend: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let p = 2.0_f32.powf(blend.clamp(0.0, 1.0) * 5.0);
    if t < 0.5 {
      0.5 * (2.0 * t).powf(p)
    } else {
      1.0 - 0.5 * (2.0 * (1.0 - t)).powf(p)
    }
  }

  /// Evaluates `(linear_rgb, [roughness, metallic])` across the sorted biome
  /// `stops` at elevation percentage `altitude`, applying `roughness_blend` and
  /// `metallic_blend` contrast shaping to the PBR channels.
  fn biome_surface(
    stops: &[BiomeStopLinear; 6],
    altitude: f32,
    roughness_blend: f32,
    metallic_blend: f32,
  ) -> ([f32; 3], [f32; 2]) {
    if altitude <= stops[0].altitude {
      return (stops[0].color, [stops[0].roughness, stops[0].metallic]);
    }
    for window in stops.windows(2) {
      let s0 = window[0];
      let s1 = window[1];
      if altitude <= s1.altitude {
        let span = (s1.altitude - s0.altitude).max(1e-5);
        let t = ((altitude - s0.altitude) / span).clamp(0., 1.);
        let color = [
          s0.color[0] + (s1.color[0] - s0.color[0]) * t,
          s0.color[1] + (s1.color[1] - s0.color[1]) * t,
          s0.color[2] + (s1.color[2] - s0.color[2]) * t,
        ];
        let tr = Self::shape_transition(t, roughness_blend);
        let tm = Self::shape_transition(t, metallic_blend);
        let roughness = s0.roughness + (s1.roughness - s0.roughness) * tr;
        let metallic = s0.metallic + (s1.metallic - s0.metallic) * tm;
        return (color, [roughness, metallic]);
      }
    }
    let last = stops[stops.len() - 1];
    (last.color, [last.roughness, last.metallic])
  }
}

impl SurfaceSampler for TerrainSampler {
  fn radius(&self, dir: Vector3<f32>) -> f32 {
    let max_disp = (Planet::RADIUS as f64 * self.amp) as f32;
    (Planet::RADIUS + self.evaluate_height(dir) * max_disp).max(1.0)
  }

  fn sample(&self, dir: Vector3<f32>) -> (f32, [f32; 3], [f32; 2]) {
    let max_disp = (Planet::RADIUS as f64 * self.amp) as f32;
    let radius = (Planet::RADIUS + self.evaluate_height(dir) * max_disp).max(1.0);
    let (color, pbr) = Self::biome_surface(
      &self.stops,
      Self::elevation_percent(radius, max_disp),
      self.roughness_blend,
      self.metallic_blend,
    );
    (radius, color, pbr)
  }
}

/// High-frequency, low-depth ocean wave sampler on the unit sphere driven by
/// [`Fbm<OpenSimplex>`] with a uniform solid blue albedo.
struct WaterSampler {
  noise: Fbm<OpenSimplex>,
  amp_norm: f64,
  amp: f64,
}

impl WaterSampler {
  /// Solid ocean blue albedo (linear RGB), tuned so subtle alpha blending over
  /// the green-brown lowland seabed yields an aqua-blue tint near coastlines
  /// and rich deep blue over deeper/shadowed seabed.
  const COLOR: [f32; 3] = [0.015, 0.16, 0.48];

  fn from_params(p: &WaterParams) -> Self {
    let (noise, amp_norm) = p.displacement.build_fbm(SPHERE_NOISE_SPAN);
    Self {
      noise,
      amp_norm,
      amp: p.displacement_amp,
    }
  }
}

impl SurfaceSampler for WaterSampler {
  fn sample(&self, dir: Vector3<f32>) -> (f32, [f32; 3], [f32; 2]) {
    let n = self.noise.get([dir.x as f64, dir.y as f64, dir.z as f64]) / self.amp_norm;
    let disp = (self.amp * n) as f32;
    let radius = (Planet::RADIUS * (1. + disp)).max(1.0);
    (radius, Self::COLOR, [1.0, 1.0])
  }
}

/// Generates a seamlessly tileable `size × size` sRGB RGBA8 neutral
/// lighten/darken albedo noise map from 4D-torus [`Fbm<OpenSimplex>`].
///
/// Multiplied with either height-based biome colors or a single plain color;
/// `strength = 0.0` yields uniform white (untouched base color), while higher
/// values introduce organic light/dark patches.
fn generate_albedo_map(size: u32, params: &NoiseParams, strength: f32) -> TextureSource {
  use std::f64::consts::TAU;
  let n = size as usize;
  let (fbm, amp_norm) = params.build_fbm(Planet::NORMAL_MAP_SIZE as f64);
  let mut pixels = vec![0u8; n * n * 4];
  let inv = 1. / size as f64;
  let r = 1. / TAU;
  let s = strength.clamp(0., 1.);

  for y in 0..n {
    let av = TAU * (y as f64 * inv);
    let (sv, cv) = av.sin_cos();
    for x in 0..n {
      let au = TAU * (x as f64 * inv);
      let (su, cu) = au.sin_cos();
      let v = (fbm.get([r * cu, r * su, r * cv, r * sv]) / amp_norm) as f32;
      // Neutral grayscale lighten/darken multiplier: 1.0 when strength == 0.
      let lum = (1.0 - 0.45 * s + 0.45 * s * v).clamp(0.15, 1.0);
      let c = (lum * 255.).round() as u8;

      let idx = (y * n + x) * 4;
      pixels[idx] = c;
      pixels[idx + 1] = c;
      pixels[idx + 2] = c;
      pixels[idx + 3] = 255;
    }
  }

  TextureSource::Rgba {
    width: size,
    height: size,
    pixels: Rc::from(pixels),
  }
}

/// Converts an indexed smooth-shaded mesh into an unshared flat-shaded mesh
/// with crisp per-triangle geometric normals.
#[allow(clippy::type_complexity)]
fn flatten_mesh(
  geo: &Geometry,
  colors: &[[f32; 3]],
  pbr: &[[f32; 2]],
  uvs: &[[f32; 2]],
) -> (Geometry, Vec<[f32; 3]>, Vec<[f32; 2]>, Vec<[f32; 2]>) {
  let count = geo.indices.len();
  let mut vertices = Vec::with_capacity(count);
  let mut normals = Vec::with_capacity(count);
  let mut tangents = Vec::with_capacity(count);
  let mut indices = Vec::with_capacity(count);
  let mut out_colors = Vec::with_capacity(count);
  let mut out_pbr = Vec::with_capacity(count);
  let mut out_uvs = Vec::with_capacity(count);

  for tri in geo.indices.chunks_exact(3) {
    let i0 = tri[0] as usize;
    let i1 = tri[1] as usize;
    let i2 = tri[2] as usize;
    let p0 = Vector3::from(geo.vertices[i0]);
    let p1 = Vector3::from(geo.vertices[i1]);
    let p2 = Vector3::from(geo.vertices[i2]);
    let raw = (p1 - p0).cross(&(p2 - p0));
    let n = if raw.norm_squared() > 1e-12 {
      let u = raw.normalize();
      [u.x, u.y, u.z]
    } else {
      geo.normals[i0]
    };
    let base = vertices.len() as u32;
    for idx in [i0, i1, i2] {
      vertices.push(geo.vertices[idx]);
      normals.push(n);
      tangents.push(geo.tangents[idx]);
      out_colors.push(colors[idx]);
      out_pbr.push(pbr[idx]);
      out_uvs.push(uvs[idx]);
    }
    indices.extend_from_slice(&[base, base + 1, base + 2]);
  }

  (
    Geometry {
      vertices,
      normals,
      tangents,
      indices,
    },
    out_colors,
    out_pbr,
    out_uvs,
  )
}

/// Precomputed unit-sphere icosphere topology (`20 × 4^S` triangles) with
/// seamless per-root-face tangent frames and base UVs, used for the water
/// (`S=4`) and land (`S=6`) spheres in [`PlanetPreview`].
struct PreviewSphereTemplate {
  dirs: Vec<Vector3<f32>>,
  tangents: Vec<[f32; 4]>,
  unit_uvs: Vec<[f32; 2]>,
  indices: Vec<u32>,
}

impl PreviewSphereTemplate {
  /// Builds an `S = subdivisions` icosphere template (`20 × 4^subdivisions` triangles).
  fn new(subdivisions: usize) -> Self {
    let ico = Geometry::from_genmesh(&IcoSphere::new());
    let n = 1usize << subdivisions;
    let verts_per_face = (n + 1) * (n + 2) / 2;
    let tris_per_face = n * n;
    let mut dirs = Vec::with_capacity(20 * verts_per_face);
    let mut tangents = Vec::with_capacity(20 * verts_per_face);
    let mut unit_uvs = Vec::with_capacity(20 * verts_per_face);
    let mut indices = Vec::with_capacity(20 * tris_per_face * 3);
    let inv_n = 1. / n as f32;

    for tri in ico.indices.chunks_exact(3) {
      let [a, b, c] =
        [tri[0], tri[1], tri[2]].map(|idx| Vector3::from(ico.vertices[idx as usize]).normalize());
      let [u_axis, v_axis] = QuadNode::root_uv_axes([a, b, c]);
      let tangent = [u_axis.x, u_axis.y, u_axis.z, 1.];
      let mut row_starts = Vec::with_capacity(n + 1);

      for i in 0..=n {
        row_starts.push(dirs.len() as u32);
        let wc = i as f32 * inv_n;
        for j in 0..=(n - i) {
          let wb = j as f32 * inv_n;
          let wa = (n - i - j) as f32 * inv_n;
          let dir = (a * wa + b * wb + c * wc).normalize();
          dirs.push(dir);
          tangents.push(tangent);
          unit_uvs.push([dir.dot(&u_axis), dir.dot(&v_axis)]);
        }
      }

      for i in 0..n {
        let r0 = row_starts[i];
        let r1 = row_starts[i + 1];
        let count = n - i;
        for j in 0..count {
          let ju = j as u32;
          let v00 = r0 + ju;
          let v01 = v00 + 1;
          let v10 = r1 + ju;
          indices.extend_from_slice(&[v00, v01, v10]);
          if j + 1 < count {
            let v11 = r1 + ju + 1;
            indices.extend_from_slice(&[v01, v11, v10]);
          }
        }
      }
    }

    Self {
      dirs,
      tangents,
      unit_uvs,
      indices,
    }
  }

  /// Displaces this template using `sampler`, producing smooth analytic normals,
  /// per-vertex linear RGB colors, and per-vertex `[roughness, metallic]`.
  #[allow(clippy::type_complexity)]
  fn sample<S: SurfaceSampler>(&self, sampler: &S) -> (Geometry, Vec<[f32; 3]>, Vec<[f32; 2]>) {
    let count = self.dirs.len();
    let mut vertices = Vec::with_capacity(count);
    let mut normals = Vec::with_capacity(count);
    let mut colors = Vec::with_capacity(count);
    let mut pbr = Vec::with_capacity(count);
    for &dir in &self.dirs {
      let (r, color, surf) = sampler.sample(dir);
      let p = dir * r;
      vertices.push([p.x, p.y, p.z]);
      normals.push(sampler.normal(dir, r));
      colors.push(color);
      pbr.push(surf);
    }
    let geometry = Geometry {
      vertices,
      normals,
      tangents: self.tangents.clone(),
      indices: self.indices.clone(),
    };
    (geometry, colors, pbr)
  }

  /// Like [`Self::sample`] but samples each vertex once and derives smooth
  /// normals from the displaced mesh (much cheaper at high subdivision).
  #[allow(clippy::type_complexity)]
  fn sample_with_mesh_normals<S: SurfaceSampler>(
    &self,
    sampler: &S,
  ) -> (Geometry, Vec<[f32; 3]>, Vec<[f32; 2]>) {
    let count = self.dirs.len();
    let mut vertices = Vec::with_capacity(count);
    let mut colors = Vec::with_capacity(count);
    let mut pbr = Vec::with_capacity(count);
    for &dir in &self.dirs {
      let (r, color, surf) = sampler.sample(dir);
      let p = dir * r;
      vertices.push([p.x, p.y, p.z]);
      colors.push(color);
      pbr.push(surf);
    }
    let normals = mesh_normals(&vertices, &self.indices);
    let geometry = Geometry {
      vertices,
      normals,
      tangents: self.tangents.clone(),
      indices: self.indices.clone(),
    };
    (geometry, colors, pbr)
  }

  /// Samples tectonic debug vertex colors (`plates + Red/Blue/Yellow seams`)
  /// across the sphere directions without modifying geometry or normals.
  fn sample_debug_colors(&self, sampler: &TerrainSampler) -> Vec<[f32; 3]> {
    self
      .dirs
      .iter()
      .map(|&dir| sampler.debug_color(dir))
      .collect()
  }

  /// Scales unit UVs by `uv_scale`.
  fn scaled_uvs(&self, uv_scale: f32) -> Vec<[f32; 2]> {
    self
      .unit_uvs
      .iter()
      .map(|&[u, v]| [u * uv_scale, v * uv_scale])
      .collect()
  }
}

/// Area-weighted smooth vertex normals of an indexed triangle mesh.
fn mesh_normals(vertices: &[[f32; 3]], indices: &[u32]) -> Vec<[f32; 3]> {
  let mut acc = vec![Vector3::<f32>::zeros(); vertices.len()];
  for tri in indices.chunks_exact(3) {
    let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| Vector3::from(vertices[i as usize]));
    // Unnormalized cross product: weights each face by its area.
    let n = (b - a).cross(&(c - a));
    for &i in tri {
      acc[i as usize] += n;
    }
  }
  acc
    .into_iter()
    .zip(vertices)
    .map(|(n, v)| {
      let n = if n.norm_squared() > 1e-20 { n.normalize() } else { Vector3::from(*v).normalize() };
      [n.x, n.y, n.z]
    })
    .collect()
}

/// World Builder preview rendered as two fixed icospheres instead of the
/// gameplay quadtree: water at `S=4` (`5,120` triangles) and land at `S=6`
/// (`81,920` triangles).
///
/// Supports staged visibility (`Water` shows only water; `Terrain` adds
/// terrain alongside water) and caches displaced geometry + textures so
/// material tweaks and the tectonic plate debug overlay update instantaneously
/// without re-sampling displacement. Land is sampled once per vertex with
/// mesh-derived normals, and flat shading is derived per pixel in the shader,
/// so neither sphere duplicates vertices per face.
pub struct PlanetPreview {
  /// `S=4` water sphere.
  template: PreviewSphereTemplate,
  /// `S=6` land sphere, built on first use.
  land_template: Option<PreviewSphereTemplate>,
  params: PlanetParams,
  show_plates_debug: bool,
  water_geo: Option<(Geometry, Vec<[f32; 3]>, Vec<[f32; 2]>)>,
  water_visible: bool,
  stashed_water: Option<Group>,
  land_albedo: Option<TextureSource>,
  land_geo: Option<(Geometry, Vec<[f32; 3]>, Vec<[f32; 2]>)>,
  land_debug_colors: Option<Vec<[f32; 3]>>,
  land_visible: bool,
  stashed_land: Option<Group>,
}

impl PlanetPreview {
  /// Scene node id of the preview land icosphere.
  pub const LAND_NODE: &'static str = "preview_land";
  /// Scene node id of the preview water icosphere.
  pub const WATER_NODE: &'static str = "preview_water";
  /// Subdivision level of the water icosphere (`20 × 4⁴ = 5,120` triangles).
  pub const SUBDIVISIONS: usize = 4;
  /// Subdivision level of the land icosphere (`20 × 4⁶ = 81,920` triangles).
  pub const LAND_SUBDIVISIONS: usize = 6;

  /// Creates the preview starting in `Water` mode (only water mounted in
  /// `scene`; terrain is built lazily when entering `Terrain` mode).
  pub fn new(scene: &mut Scene, renderer: &Renderer, params: &PlanetParams) -> Self {
    let template = PreviewSphereTemplate::new(Self::SUBDIVISIONS);
    let mut preview = Self {
      template,
      land_template: None,
      params: params.clone(),
      show_plates_debug: false,
      water_geo: None,
      water_visible: true,
      stashed_water: None,
      land_albedo: None,
      land_geo: None,
      land_debug_colors: None,
      land_visible: false,
      stashed_land: None,
    };
    preview.rebuild_water(scene, renderer, true);
    preview
  }

  /// Shows or hides the `S=4` water icosphere, stashing its detached [`Group`]
  /// when hidden so toggling modes is instant.
  pub fn set_water_visible(&mut self, scene: &mut Scene, renderer: &Renderer, visible: bool) {
    if visible == self.water_visible {
      return;
    }
    self.water_visible = visible;
    if visible {
      if let Some(group) = self.stashed_water.take() {
        let _ = scene.add_group(group);
      } else {
        let needs_geo = self.water_geo.is_none();
        self.rebuild_water(scene, renderer, needs_geo);
      }
    } else {
      self.stashed_water = scene.take_group(Self::WATER_NODE);
    }
  }

  /// Shows or hides the `S=6` terrain icosphere, building its textures and
  /// geometry lazily on first entry into `Terrain` mode and stashing its
  /// detached [`Group`] when returning to `Water` mode.
  pub fn set_terrain_visible(&mut self, scene: &mut Scene, renderer: &Renderer, visible: bool) {
    if visible == self.land_visible {
      return;
    }
    self.land_visible = visible;
    if visible {
      if let Some(group) = self.stashed_land.take() {
        let _ = scene.add_group(group);
      } else {
        self.ensure_land_textures();
        let needs_geo = self.land_geo.is_none();
        self.rebuild_land(scene, renderer, needs_geo);
      }
    } else {
      self.stashed_land = scene.take_group(Self::LAND_NODE);
    }
  }

  /// Incrementally applies updated [`PlanetParams`] and `show_plates_debug`
  /// toggle, rebuilding only dirty textures or displaced icospheres.
  pub fn sync(
    &mut self,
    scene: &mut Scene,
    renderer: &Renderer,
    next: &PlanetParams,
    show_plates_debug: bool,
  ) {
    if next == &self.params && show_plates_debug == self.show_plates_debug {
      return;
    }

    let water_changed = next.water != self.params.water;
    let water_disp_dirty = next.water.displacement != self.params.water.displacement
      || next.water.displacement_amp != self.params.water.displacement_amp;

    let debug_changed = show_plates_debug != self.show_plates_debug;
    let land_changed = next.terrain != self.params.terrain || debug_changed;
    let tectonics_dirty = next.terrain.tectonics != self.params.terrain.tectonics;
    let land_disp_dirty =
      tectonics_dirty || next.terrain.displacement_amp != self.params.terrain.displacement_amp;
    let land_surface_dirty = next.terrain.palette != self.params.terrain.palette
      || next.terrain.roughness_blend != self.params.terrain.roughness_blend
      || next.terrain.metallic_blend != self.params.terrain.metallic_blend
      || next.terrain.roughness_layered != self.params.terrain.roughness_layered
      || next.terrain.roughness != self.params.terrain.roughness
      || next.terrain.metallic_layered != self.params.terrain.metallic_layered
      || next.terrain.metallic != self.params.terrain.metallic;
    let albedo_dirty = next.terrain.albedo_noise != self.params.terrain.albedo_noise
      || next.terrain.albedo_strength != self.params.terrain.albedo_strength;

    self.params = next.clone();
    self.show_plates_debug = show_plates_debug;

    if water_changed {
      self.stashed_water = None;
      if water_disp_dirty {
        self.water_geo = None;
      }
      if self.water_visible {
        self.rebuild_water(scene, renderer, water_disp_dirty || self.water_geo.is_none());
      }
    }

    if land_changed {
      if albedo_dirty && self.land_albedo.is_some() {
        let t = &self.params.terrain;
        self.land_albedo = Some(generate_albedo_map(
          Planet::NORMAL_MAP_SIZE,
          &t.albedo_noise,
          t.albedo_strength,
        ));
      }
      self.stashed_land = None;
      if tectonics_dirty {
        self.land_debug_colors = None;
      }
      if land_disp_dirty {
        self.land_geo = None;
      } else if land_surface_dirty {
        // Fast path: re-evaluate biome colors & per-biome PBR on cached vertices
        // without re-running displacement noise.
        if let Some((geo, colors, pbr)) = self.land_geo.as_mut() {
          let t = &self.params.terrain;
          let stops = TerrainSampler::build_surface_stops(t);
          let max_disp = (Planet::RADIUS as f64 * t.displacement_amp) as f32;
          for ((v, c), surf) in geo
            .vertices
            .iter()
            .zip(colors.iter_mut())
            .zip(pbr.iter_mut())
          {
            let r = Vector3::from(*v).norm();
            let elev = TerrainSampler::elevation_percent(r, max_disp);
            let (col, pbr_val) =
              TerrainSampler::biome_surface(&stops, elev, t.roughness_blend, t.metallic_blend);
            *c = col;
            *surf = pbr_val;
          }
        }
      }
      if self.land_visible {
        self.ensure_land_textures();
        self.rebuild_land(scene, renderer, land_disp_dirty || self.land_geo.is_none());
      }
    }
  }

  /// Removes both preview spheres from `scene` and converts this preview
  /// into a gameplay quadtree [`Planet`], reusing the already-generated albedo texture.
  pub fn into_planet(mut self, scene: &mut Scene) -> Planet {
    let _ = scene.take_group(Self::LAND_NODE);
    let _ = scene.take_group(Self::WATER_NODE);
    self.ensure_land_textures();
    Planet::from_params_with_textures(
      &self.params,
      self.land_albedo.unwrap(),
    )
  }

  fn ensure_land_textures(&mut self) {
    let t = &self.params.terrain;
    if self.land_albedo.is_none() {
      self.land_albedo = Some(generate_albedo_map(
        Planet::NORMAL_MAP_SIZE,
        &t.albedo_noise,
        t.albedo_strength,
      ));
    }
  }

  fn rebuild_land(&mut self, scene: &mut Scene, renderer: &Renderer, resample_geo: bool) {
    let _ = scene.take_group(Self::LAND_NODE);
    let t = &self.params.terrain;
    let template = self
      .land_template
      .get_or_insert_with(|| PreviewSphereTemplate::new(Self::LAND_SUBDIVISIONS));
    let mut cached_sampler: Option<TerrainSampler> = None;
    if resample_geo || self.land_geo.is_none() {
      let sampler = TerrainSampler::from_params(t);
      self.land_geo = Some(template.sample_with_mesh_normals(&sampler));
      self.land_debug_colors = None;
      cached_sampler = Some(sampler);
    }
    if self.show_plates_debug && self.land_debug_colors.is_none() {
      let sampler = cached_sampler.unwrap_or_else(|| TerrainSampler::from_params(t));
      self.land_debug_colors = Some(template.sample_debug_colors(&sampler));
    }
    let (geo, biome_colors, pbr) = self.land_geo.as_ref().unwrap();
    let colors = if self.show_plates_debug {
      self.land_debug_colors.as_ref().unwrap()
    } else {
      biome_colors
    };
    // Keep the debug plate view matte and free of micro-normal glare so
    // glossy snowcap roughness does not wash plate colors out to white.
    let (final_pbr, final_bump) = if self.show_plates_debug {
      (vec![[0.92, 0.0]; pbr.len()], ProceduralBump::NONE)
    } else {
      (pbr.clone(), t.effective_bump())
    };
    let mut material = Material::vertex_color(colors.clone())
      .with_vertex_pbr(final_pbr)
      .with_uvs(template.scaled_uvs(t.uv_scale))
      .with_bump(final_bump)
      .with_flat_normals(t.flat_shading)
      .with_metallic(1.0)
      .with_roughness(1.0)
      .with_triplanar(t.uv_scale / Planet::RADIUS);
    if !self.show_plates_debug && t.albedo_enabled {
      material = material.with_base_color_texture(self.land_albedo.as_ref().unwrap().clone());
    }
    let mesh = Mesh::new_solid(renderer, geo, &material);
    let group = Group::new(Self::LAND_NODE)
      .with_mesh(mesh)
      .with_transform(Similarity3::from_parts(
        Translation3::from(Planet::CENTER),
        UnitQuaternion::identity(),
        1.,
      ));
    let _ = scene.add_group(group);
  }

  fn rebuild_water(&mut self, scene: &mut Scene, renderer: &Renderer, resample_geo: bool) {
    let _ = scene.take_group(Self::WATER_NODE);
    let w = &self.params.water;
    if resample_geo || self.water_geo.is_none() {
      let sampler = WaterSampler::from_params(w);
      self.water_geo = Some(self.template.sample(&sampler));
    }
    let (geo, colors, _) = self.water_geo.as_ref().unwrap();
    let material = Material::vertex_color(colors.clone())
      .with_uvs(self.template.scaled_uvs(w.uv_scale))
      .with_bump(w.effective_bump())
      .with_flat_normals(w.flat_shading)
      .with_metallic(0.)
      .with_roughness(w.roughness)
      .with_alpha(w.alpha)
      .with_double_sided(true)
      .with_triplanar(w.uv_scale / Planet::RADIUS);
    let mesh = Mesh::new_solid(renderer, geo, &material);
    let group = Group::new(Self::WATER_NODE)
      .with_mesh(mesh)
      .with_transform(Similarity3::from_parts(
        Translation3::from(Planet::CENTER),
        UnitQuaternion::identity(),
        1.,
      ));
    let _ = scene.add_group(group);
  }
}

/// Rendering, LOD, and physics parameters for one quadtree surface layer.
struct LayerConfig {
  /// Prefix for scene node IDs (`"{prefix}_{key:x}"`).
  prefix: &'static str,
  /// Maximum quadtree split depth for this layer.
  max_depth: u8,
  /// Fixed subdivision inside each leaf (`4^leaf_subdivisions` triangles).
  leaf_subdivisions: usize,
  /// Split a leaf when `distance < edge_length * split_factor`.
  split_factor: f32,
  /// Merge 4 sibling leaves when all are beyond `parent_edge * merge_factor`.
  merge_factor: f32,
  /// Maximum new splits built per frame for this layer.
  max_splits_per_frame: usize,
  /// PBR metallic factor (`0` dielectric, `1` metal).
  metallic: f32,
  /// PBR roughness factor (`0.04` glossy .. `1.0` diffuse).
  roughness: f32,
  /// Base alpha (`< 1.0` enables alpha-blended transparent rendering).
  alpha: f32,
  /// Disables back-face culling when `true`.
  double_sided: bool,
  /// Optional shared tileable sRGB albedo texture multiplied into vertex colors.
  albedo_map: Option<TextureSource>,
  /// Per-pixel procedural bump ([`ProceduralBump::NONE`] when the normal map is off).
  bump: ProceduralBump,
  /// UV tiling density per unit sphere radian (`Planet::RADIUS / tile_size_m`).
  uv_tile_scale: f32,
  /// Attaches a fixed Rapier `trimesh` collider to each leaf when `true`.
  with_collider: bool,
  /// Adds downward visual seam skirts along leaf edges when `true`.
  with_skirts: bool,
  /// Uses faceted per-triangle normals when `true`, smooth analytic normals when `false`.
  flat_shading: bool,
}

impl LayerConfig {
  /// Whether a leaf at `depth` and distance `dist` should split into 4 children.
  fn should_split(&self, depth: u8, dist: f32) -> bool {
    if depth >= self.max_depth {
      return false;
    }
    let edge = Planet::ROOT_EDGE / (1u32 << depth) as f32;
    dist < edge * self.split_factor
  }

  /// Whether a parent at `parent_depth` should merge its 4 leaf children back.
  fn should_merge(&self, parent_depth: u8, parent_dist: f32) -> bool {
    let edge = Planet::ROOT_EDGE / (1u32 << parent_depth) as f32;
    parent_dist > edge * self.merge_factor
  }
}

/// One node in a geodesic triangle quadtree.
struct QuadNode {
  /// Unique bit-packed key: `[root_face: 5b | depth: 4b | child_path: 2b * depth]`.
  key: u64,
  /// Root icosahedron face index (`0..20`).
  root_face: u8,
  /// Quadtree depth (`0..=Planet::MAX_DEPTH`).
  depth: u8,
  /// Bit-packed 2-bit child indices along the path from the root face.
  path: u64,
  /// Three unit-sphere corner directions in CCW outward winding order.
  corners: [Vector3<f32>; 3],
  /// Orthonormal `(u_axis, v_axis)` tangent frame inherited from the root
  /// icosahedron face so UVs and tangents are continuous across all LOD splits.
  uv_axes: [Vector3<f32>; 2],
  /// Approximate world-space centre used for LOD distance checks.
  center: Vector3<f32>,
  /// Four child triangles when split, `None` when this node is a leaf.
  children: Option<Box<[QuadNode; 4]>>,
  /// Whether this node's `Group` is currently inserted in `Scene`.
  in_scene: bool,
}

impl QuadNode {
  /// Packs `(root_face, depth, path)` into a unique `u64` key.
  fn pack_key(root_face: u8, depth: u8, path: u64) -> u64 {
    (root_face as u64) | ((depth as u64) << 5) | (path << 9)
  }

  /// Computes a right-handed orthonormal `(u_axis, v_axis)` tangent frame for
  /// a root icosahedron triangle `[a, b, c]` in CCW outward winding order.
  fn root_uv_axes([a, b, c]: [Vector3<f32>; 3]) -> [Vector3<f32>; 2] {
    let n_face = (a + b + c).normalize();
    let u_axis = (b - a).normalize();
    let v_axis = n_face.cross(&u_axis).normalize();
    [u_axis, v_axis]
  }

  /// Creates a leaf node for spherical triangle `corners`.
  fn new<S: SurfaceSampler>(
    root_face: u8,
    depth: u8,
    path: u64,
    corners: [Vector3<f32>; 3],
    uv_axes: [Vector3<f32>; 2],
    sampler: &S,
  ) -> Self {
    let planet_center = Vector3::from(Planet::CENTER);
    let avg_dir = (corners[0] + corners[1] + corners[2]).normalize();
    let (r, _, _) = sampler.sample(avg_dir);
    Self {
      key: Self::pack_key(root_face, depth, path),
      root_face,
      depth,
      path,
      corners,
      uv_axes,
      center: planet_center + avg_dir * r,
      children: None,
      in_scene: false,
    }
  }

  /// Scene node id for this quadtree patch.
  fn node_name(&self, prefix: &str) -> String {
    format!("{prefix}_{:x}", self.key)
  }

  /// Approximate chord edge length of this triangle in world units.
  fn edge_length(&self) -> f32 {
    Planet::ROOT_EDGE / (1u32 << self.depth) as f32
  }

  /// Splits `[a, b, c]` at edge midpoints into 4 CCW outward child triangles.
  fn split_corners([a, b, c]: [Vector3<f32>; 3]) -> [[Vector3<f32>; 3]; 4] {
    let ab = (a + b).normalize();
    let bc = (b + c).normalize();
    let ca = (c + a).normalize();
    [
      [a, ab, ca],
      [ab, b, bc],
      [ca, bc, c],
      [ab, bc, ca],
    ]
  }

  /// Constructs the 4 child `QuadNode`s of this node.
  fn make_children<S: SurfaceSampler>(&self, sampler: &S) -> Box<[QuadNode; 4]> {
    let child_corners = Self::split_corners(self.corners);
    let next_depth = self.depth + 1;
    let shift = 2 * self.depth as u64;
    Box::new([
      Self::new(self.root_face, next_depth, self.path, child_corners[0], self.uv_axes, sampler),
      Self::new(
        self.root_face,
        next_depth,
        self.path | (1 << shift),
        child_corners[1],
        self.uv_axes,
        sampler,
      ),
      Self::new(
        self.root_face,
        next_depth,
        self.path | (2 << shift),
        child_corners[2],
        self.uv_axes,
        sampler,
      ),
      Self::new(
        self.root_face,
        next_depth,
        self.path | (3 << shift),
        child_corners[3],
        self.uv_axes,
        sampler,
      ),
    ])
  }
}

/// CPU geometry produced for one fixed-size leaf patch before GPU upload.
struct LeafData {
  /// Renderable geometry (surface triangles, plus optional downward seam skirts).
  geometry: Geometry,
  /// Per-vertex linear RGB colors matching `geometry.vertices`.
  colors: Vec<[f32; 3]>,
  /// Per-vertex `[roughness, metallic]` surface multipliers matching `geometry.vertices`.
  pbr: Vec<[f32; 2]>,
  /// Per-vertex UVs matching `geometry.vertices` for tileable normal/albedo mapping.
  uvs: Vec<[f32; 2]>,
  /// Surface-only vertices for the Rapier `trimesh` collider.
  collider_vertices: Vec<Point3<f32>>,
  /// Surface-only triangle indices for the Rapier `trimesh` collider.
  collider_indices: Vec<[u32; 3]>,
}

/// LRU cache of detached quadtree leaf [`Group`]s keyed by bit-packed `u64` node key.
struct LeafCache {
  entries: VecDeque<(u64, Group)>,
  capacity: usize,
}

impl LeafCache {
  fn new(capacity: usize) -> Self {
    Self {
      entries: VecDeque::with_capacity(capacity),
      capacity,
    }
  }

  fn push(&mut self, key: u64, group: Group) {
    if let Some(pos) = self.entries.iter().position(|(k, _)| *k == key) {
      self.entries.remove(pos);
    }
    if self.entries.len() >= self.capacity {
      self.entries.pop_front();
    }
    self.entries.push_back((key, group));
  }

  fn take(&mut self, key: u64) -> Option<Group> {
    let pos = self.entries.iter().position(|(k, _)| *k == key)?;
    self.entries.remove(pos).map(|(_, g)| g)
  }
}

/// One 20-root geodesic triangle quadtree layer (terrain or water).
struct QuadtreeLayer<S: SurfaceSampler> {
  sampler: S,
  config: LayerConfig,
  roots: Vec<QuadNode>,
  cache: LeafCache,
}

impl<S: SurfaceSampler> QuadtreeLayer<S> {
  fn new(ico: &Geometry, sampler: S, config: LayerConfig, cache_capacity: usize) -> Self {
    let roots = Self::build_roots(ico, &sampler);
    Self {
      sampler,
      config,
      roots,
      cache: LeafCache::new(cache_capacity),
    }
  }

  /// Creates the 20 root `QuadNode`s from an unsubdivided icosahedron.
  fn build_roots(ico: &Geometry, sampler: &S) -> Vec<QuadNode> {
    ico
      .indices
      .chunks_exact(3)
      .enumerate()
      .map(|(i, tri)| {
        let corners =
          [tri[0], tri[1], tri[2]].map(|idx| Vector3::from(ico.vertices[idx as usize]).normalize());
        let uv_axes = QuadNode::root_uv_axes(corners);
        QuadNode::new(i as u8, 0, 0, corners, uv_axes, sampler)
      })
      .collect()
  }

  /// Removes every patch group this layer currently has in `scene`.
  fn remove_from_scene(&mut self, scene: &mut Scene) {
    fn visit(node: &mut QuadNode, prefix: &str, scene: &mut Scene) {
      if node.in_scene {
        let _ = scene.take_group(&node.node_name(prefix));
        node.in_scene = false;
      }
      if let Some(children) = node.children.as_mut() {
        for child in children.iter_mut() {
          visit(child, prefix, scene);
        }
      }
    }
    for root in &mut self.roots {
      visit(root, self.config.prefix, scene);
    }
  }

  /// Synchronously populates the 20 root faces and splits all quadtree nodes
  /// around `focus_points` down to their target depth.
  fn preload(&mut self, scene: &mut Scene, renderer: &Renderer, focus_points: &[Vector3<f32>]) {
    for root in &mut self.roots {
      if !root.in_scene && root.children.is_none() {
        let group = Self::build_leaf_group(root, &self.sampler, &self.config, renderer);
        if scene.add_group(group).is_ok() {
          root.in_scene = true;
        }
      }
    }
    self.update_with_budget(scene, renderer, focus_points, usize::MAX);
  }

  /// Traverses all 20 root quadtrees, merging distant sibling groups and
  /// splitting nearby leaves up to `max_splits` per call.
  fn update_with_budget(
    &mut self,
    scene: &mut Scene,
    renderer: &Renderer,
    focus_points: &[Vector3<f32>],
    max_splits: usize,
  ) {
    if focus_points.is_empty() {
      return;
    }
    let mut splits_left = max_splits;
    for root in &mut self.roots {
      Self::update_node(
        root,
        &self.sampler,
        &self.config,
        &mut self.cache,
        scene,
        renderer,
        focus_points,
        &mut splits_left,
      );
    }
  }

  /// Recursively updates one quadtree node: merges distant leaf siblings first,
  /// then splits nearby leaves while `splits_left > 0`.
  #[allow(clippy::too_many_arguments)]
  fn update_node(
    node: &mut QuadNode,
    sampler: &S,
    config: &LayerConfig,
    cache: &mut LeafCache,
    scene: &mut Scene,
    renderer: &Renderer,
    focus_points: &[Vector3<f32>],
    splits_left: &mut usize,
  ) {
    if node.children.is_some() {
      if let Some(children) = node.children.as_mut() {
        for child in children.iter_mut() {
          Self::update_node(
            child,
            sampler,
            config,
            cache,
            scene,
            renderer,
            focus_points,
            splits_left,
          );
        }
      }

      let can_merge = node.children.as_ref().is_some_and(|children| {
        let all_leaves = children.iter().all(|c| c.children.is_none());
        if !all_leaves {
          return false;
        }
        let parent_dist = Planet::min_dist(node.center, focus_points);
        config.should_merge(node.depth, parent_dist)
          && children
            .iter()
            .all(|c| config.should_merge(node.depth, Planet::min_dist(c.center, focus_points)))
      });

      if can_merge {
        let parent_group = cache
          .take(node.key)
          .unwrap_or_else(|| Self::build_leaf_group(node, sampler, config, renderer));
        if let Some(children) = node.children.take() {
          for child in children.into_iter() {
            if child.in_scene {
              if let Some(g) = scene.take_group(&child.node_name(config.prefix)) {
                cache.push(child.key, g);
              }
            }
          }
        }
        if scene.add_group(parent_group).is_ok() {
          node.in_scene = true;
        }
      }
      return;
    }

    let dist = Planet::min_dist(node.center, focus_points);
    if config.should_split(node.depth, dist) && *splits_left > 0 {
      let mut children = node.make_children(sampler);
      let mut child_groups = Vec::with_capacity(4);
      let mut built_any = false;
      for child in children.iter() {
        if let Some(cached) = cache.take(child.key) {
          child_groups.push(cached);
        } else {
          built_any = true;
          child_groups.push(Self::build_leaf_group(child, sampler, config, renderer));
        }
      }
      if built_any {
        *splits_left = splits_left.saturating_sub(1);
      }

      if node.in_scene {
        if let Some(parent_group) = scene.take_group(&node.node_name(config.prefix)) {
          cache.push(node.key, parent_group);
        }
        node.in_scene = false;
      }
      for (child, group) in children.iter_mut().zip(child_groups) {
        if scene.add_group(group).is_ok() {
          child.in_scene = true;
        }
      }
      node.children = Some(children);

      if *splits_left > 0 {
        if let Some(children) = node.children.as_mut() {
          for child in children.iter_mut() {
            Self::update_node(
              child,
              sampler,
              config,
              cache,
              scene,
              renderer,
              focus_points,
              splits_left,
            );
          }
        }
      }
    }
  }

  /// Builds a fixed-size leaf render [`Group`] for `node`, optionally with a
  /// coupled Rapier `trimesh` collider.
  fn build_leaf_group(
    node: &QuadNode,
    sampler: &S,
    config: &LayerConfig,
    renderer: &Renderer,
  ) -> Group {
    let skirt_drop = if config.with_skirts {
      (node.edge_length() * 0.04).clamp(1.0, 200.0)
    } else {
      0.
    };
    let data = Planet::subdivide_leaf(
      node.corners,
      node.uv_axes,
      config.uv_tile_scale,
      sampler,
      config.leaf_subdivisions,
      skirt_drop,
    );
    let (render_geo, render_colors, render_pbr, render_uvs) = if config.flat_shading {
      flatten_mesh(&data.geometry, &data.colors, &data.pbr, &data.uvs)
    } else {
      (data.geometry, data.colors, data.pbr, data.uvs)
    };
    let mut material = Material::vertex_color(render_colors)
      .with_vertex_pbr(render_pbr)
      .with_uvs(render_uvs)
      .with_bump(config.bump)
      .with_metallic(config.metallic)
      .with_roughness(config.roughness)
      .with_alpha(config.alpha)
      .with_double_sided(config.double_sided)
      .with_triplanar(config.uv_tile_scale / Planet::RADIUS);
    if let Some(albedo_map) = &config.albedo_map {
      material = material.with_base_color_texture(albedo_map.clone());
    }
    let mesh = Mesh::new_solid(renderer, &render_geo, &material);
    let group = Group::new(node.node_name(config.prefix)).with_mesh(mesh);
    if config.with_collider {
      let collider = ColliderBuilder::trimesh(data.collider_vertices, data.collider_indices).build();
      let body = RigidBodyBuilder::fixed()
        .translation(Planet::CENTER.into())
        .build();
      group.with_body(body).with_collider(collider)
    } else {
      group.with_transform(Similarity3::from_parts(
        Translation3::from(Planet::CENTER),
        UnitQuaternion::identity(),
        1.,
      ))
    }
  }
}

/// Manages the planet during gameplay via two 20-root **Icosphere Triangle Quadtrees**:
/// - **Terrain**: opaque, coupled with Rapier `trimesh` colliders and downward
///   seam skirts, refining down to ~5 m triangles near the camera/player/shuttle.
/// - **Water**: render-only (no collision), smooth-shaded, double-sided,
///   subtly transparent PBR dielectric with high-frequency wave displacement.
pub struct Planet {
  /// Solid displaced terrain quadtree (with Rapier colliders).
  terrain: QuadtreeLayer<TerrainSampler>,
  /// Translucent PBR ocean quadtree (render-only).
  water: QuadtreeLayer<WaterSampler>,
}

impl Planet {
  /// Planet radius in world units (metres). Also caps gameplay camera zoom-out.
  pub const RADIUS: f32 = 10_000.;
  /// Planet centre in world space.
  pub const CENTER: [f32; 3] = [0., -Self::RADIUS - 10., 0.];
  /// Chord edge length of an icosahedron face on a sphere of [`Self::RADIUS`].
  const ROOT_EDGE: f32 = 1.051_462_2 * Self::RADIUS;
  /// Maximum quadtree split depth (`depth = 8` with `LEAF_SUBDIVISIONS = 3` → ~5.1 m tris).
  pub const MAX_DEPTH: u8 = 8;
  /// Fixed subdivision inside every quadtree leaf (`4³ = 64` triangles, 45 vertices).
  pub const LEAF_SUBDIVISIONS: usize = 3;
  /// Split a leaf when `distance < edge_length * SPLIT_FACTOR`.
  const SPLIT_FACTOR: f32 = 1.4;
  /// Merge 4 leaf siblings back to parent when all are beyond `parent_edge * MERGE_FACTOR`.
  const MERGE_FACTOR: f32 = 1.8;
  /// Maximum quadtree splits (each builds up to 4 × 64 = 256 tris) per frame for terrain.
  const MAX_SPLITS_PER_FRAME: usize = 4;
  /// Water quadtree max depth (coarser than terrain since water is render-only).
  pub const WATER_MAX_DEPTH: u8 = 6;
  /// Water leaf subdivision (`4² = 16` triangles, 15 vertices per leaf).
  pub const WATER_LEAF_SUBDIVISIONS: usize = 2;
  /// Water split/merge hysteresis factors (tighter range than terrain).
  const WATER_SPLIT_FACTOR: f32 = 1.1;
  const WATER_MERGE_FACTOR: f32 = 1.5;
  /// Maximum water quadtree splits per frame.
  const WATER_MAX_SPLITS_PER_FRAME: usize = 2;
  /// Maximum detached leaf `Group`s retained in each layer's LRU cache.
  const CACHE_CAPACITY: usize = 256;
  /// Depth below the terrain surface required before popping a fallen body back out,
  /// avoiding false triggers from small precision or slope-contact errors.
  const UNDERGROUND_BUFFER: f32 = 4.;
  /// Resolution of the tileable procedural albedo map.
  pub const NORMAL_MAP_SIZE: u32 = 128;

  /// Builds the static environment [`Group`] (`"skybox"`, `"sun"`, `"ambient"`).
  ///
  /// # Errors
  /// If a skybox image load fails.
  pub async fn new_environment(renderer: &Renderer) -> Result<Group, JsValue> {
    let sun = Group::new("sun").with_light(Sun::new(
      vector![-0.4, -1., -0.6],
      Color::rgb(1., 0.95, 0.85),
      4.5,
    ));
    let ambient = Group::new("ambient").with_light(Ambient::new(Color::rgb(0.6, 0.7, 1.), 0.025));
    Ok(
      Group::new("planet")
        .with_child(Backdrop::new(renderer).await?)
        .with_child(sun)
        .with_child(ambient),
    )
  }

  /// Switches the scene's `"ambient"` fill light between World Builder lighting
  /// (gentle cool fill so the shadow side stays visibly shadowed yet readable)
  /// and gameplay lighting (subtle space fill).
  pub fn set_builder_ambient(scene: &mut Scene, builder_mode: bool) {
    let _ = scene.take_group("ambient");
    let light = if builder_mode {
      Ambient::new(Color::rgb(0.65, 0.75, 0.95), 0.3)
    } else {
      Ambient::new(Color::rgb(0.6, 0.7, 1.0), 0.025)
    };
    let _ = scene.add_group(Group::new("ambient").with_light(light));
  }

  /// Builds the full-resolution dual-layer [`Planet`] quadtree controller from
  /// `params` and the pre-baked land albedo texture (reused from
  /// [`PlanetPreview`] on launch).
  fn from_params_with_textures(params: &PlanetParams, land_albedo_map: TextureSource) -> Self {
    let (t, w) = (&params.terrain, &params.water);
    let ico = Geometry::from_genmesh(&IcoSphere::new());

    let terrain = QuadtreeLayer::new(
      &ico,
      TerrainSampler::from_params(t),
      LayerConfig {
        prefix: "planet_q",
        max_depth: Self::MAX_DEPTH,
        leaf_subdivisions: Self::LEAF_SUBDIVISIONS,
        split_factor: Self::SPLIT_FACTOR,
        merge_factor: Self::MERGE_FACTOR,
        max_splits_per_frame: Self::MAX_SPLITS_PER_FRAME,
        metallic: 1.0,
        roughness: 1.0,
        alpha: 1.,
        double_sided: false,
        albedo_map: t.albedo_enabled.then_some(land_albedo_map),
        bump: t.effective_bump(),
        uv_tile_scale: t.uv_scale,
        with_collider: true,
        with_skirts: true,
        flat_shading: t.flat_shading,
      },
      Self::CACHE_CAPACITY,
    );
    let water = QuadtreeLayer::new(
      &ico,
      WaterSampler::from_params(w),
      LayerConfig {
        prefix: "water_q",
        max_depth: Self::WATER_MAX_DEPTH,
        leaf_subdivisions: Self::WATER_LEAF_SUBDIVISIONS,
        split_factor: Self::WATER_SPLIT_FACTOR,
        merge_factor: Self::WATER_MERGE_FACTOR,
        max_splits_per_frame: Self::WATER_MAX_SPLITS_PER_FRAME,
        metallic: 0.,
        roughness: w.roughness,
        alpha: w.alpha,
        double_sided: true,
        albedo_map: None,
        bump: w.effective_bump(),
        uv_tile_scale: w.uv_scale,
        with_collider: false,
        with_skirts: false,
        flat_shading: w.flat_shading,
      },
      Self::CACHE_CAPACITY,
    );

    Self { terrain, water }
  }

  /// Synchronously populates the 20 root terrain faces and splits nearby
  /// terrain quadtree nodes around `focus_points` before frame 0.
  pub fn preload_terrain(
    &mut self,
    scene: &mut Scene,
    renderer: &Renderer,
    focus_points: &[Vector3<f32>],
  ) {
    self.terrain.preload(scene, renderer, focus_points);
  }

  /// Removes all terrain and water quadtree patches from `scene`, consuming the
  /// planet (used when returning from gameplay to the World Builder).
  pub fn remove_from_scene(mut self, scene: &mut Scene) {
    self.terrain.remove_from_scene(scene);
    self.water.remove_from_scene(scene);
  }

  /// Synchronously populates the 20 root water faces and splits nearby water
  /// quadtree nodes around `focus_points` before frame 0.
  pub fn preload_water(
    &mut self,
    scene: &mut Scene,
    renderer: &Renderer,
    focus_points: &[Vector3<f32>],
  ) {
    self.water.preload(scene, renderer, focus_points);
  }

  /// Splits nearby quadtree leaves and merges distant sibling leaves around
  /// `focus_points` for both terrain and water layers. Call once per frame
  /// before [`Scene::physics`].
  pub fn update(&mut self, scene: &mut Scene, renderer: &Renderer, focus_points: &[Vector3<f32>]) {
    let terrain_budget = self.terrain.config.max_splits_per_frame;
    self
      .terrain
      .update_with_budget(scene, renderer, focus_points, terrain_budget);
    let water_budget = self.water.config.max_splits_per_frame;
    self
      .water
      .update_with_budget(scene, renderer, focus_points, water_budget);
  }

  /// Evaluates the exact terrain surface radius from [`Planet::CENTER`] along
  /// unit direction `dir`.
  pub fn surface_radius(&self, dir: Vector3<f32>) -> f32 {
    self.terrain.sampler.sample(dir).0
  }

  /// If node `node`'s rigid body has fallen more than
  /// [`Self::UNDERGROUND_BUFFER`] units beneath the terrain surface, pops it
  /// back out to `surface_radius + clearance` and cancels inward radial velocity.
  pub fn rescue_underground(&self, scene: &mut Scene, node: &str, clearance: f32) {
    let Some(body) = scene.get_body_mut(node) else {
      return;
    };
    let center = Vector3::from(Self::CENTER);
    let offset = *body.translation() - center;
    let dist = offset.norm();
    let up = if dist > 1e-6 {
      offset / dist
    } else {
      Vector3::y()
    };
    let surface_r = self.surface_radius(up);
    if dist < surface_r - Self::UNDERGROUND_BUFFER {
      body.set_translation(center + up * (surface_r + clearance), true);
      let vel = *body.linvel();
      let v_up = vel.dot(&up);
      if v_up < 0. {
        body.set_linvel(vel - up * v_up, true);
      }
    }
  }

  /// Minimum Euclidean distance from `point` to any of `focus_points`.
  fn min_dist(point: Vector3<f32>, focus_points: &[Vector3<f32>]) -> f32 {
    focus_points
      .iter()
      .map(|p| (point - p).norm_squared())
      .fold(f32::INFINITY, f32::min)
      .sqrt()
  }

  /// Whether a terrain leaf at `depth` and distance `dist` should split into 4 children.
  #[cfg(test)]
  fn should_split(depth: u8, dist: f32) -> bool {
    if depth >= Self::MAX_DEPTH {
      return false;
    }
    let edge = Self::ROOT_EDGE / (1u32 << depth) as f32;
    dist < edge * Self::SPLIT_FACTOR
  }

  /// Whether a terrain parent at `parent_depth` should merge its 4 leaf children back.
  #[cfg(test)]
  fn should_merge(parent_depth: u8, parent_dist: f32) -> bool {
    let edge = Self::ROOT_EDGE / (1u32 << parent_depth) as f32;
    parent_dist > edge * Self::MERGE_FACTOR
  }

  /// Subdivides one spherical triangle `corners` (`[a, b, c]` in CCW order)
  /// `subdivisions` times into `4^subdivisions` displaced surface triangles,
  /// plus downward visual skirts along its 3 edges when `skirt_drop > 0.0`.
  fn subdivide_leaf<S: SurfaceSampler>(
    [a, b, c]: [Vector3<f32>; 3],
    [u_axis, v_axis]: [Vector3<f32>; 2],
    uv_tile_scale: f32,
    sampler: &S,
    subdivisions: usize,
    skirt_drop: f32,
  ) -> LeafData {
    let n = 1usize << subdivisions;
    let surface_verts = (n + 1) * (n + 2) / 2;
    let surface_tris = n * n;
    let extra_verts = if skirt_drop > 0. { 6 * (n + 1) } else { 0 };
    let extra_indices = if skirt_drop > 0. { 3 * n * 6 } else { 0 };

    let mut vertices = Vec::with_capacity(surface_verts + extra_verts);
    let mut normals = Vec::with_capacity(surface_verts + extra_verts);
    let mut tangents = Vec::with_capacity(surface_verts + extra_verts);
    let mut uvs = Vec::with_capacity(surface_verts + extra_verts);
    let mut dirs = Vec::with_capacity(surface_verts);
    let mut colors = Vec::with_capacity(surface_verts + extra_verts);
    let mut pbr = Vec::with_capacity(surface_verts + extra_verts);
    let mut collider_vertices = Vec::with_capacity(surface_verts);
    let mut row_starts = Vec::with_capacity(n + 1);
    let tangent = [u_axis.x, u_axis.y, u_axis.z, 1.];

    let inv_n = 1. / n as f32;
    for i in 0..=n {
      row_starts.push(vertices.len() as u32);
      let wc = i as f32 * inv_n;
      for j in 0..=(n - i) {
        let wb = j as f32 * inv_n;
        let wa = (n - i - j) as f32 * inv_n;
        let dir = (a * wa + b * wb + c * wc).normalize();
        let (r, color, surf) = sampler.sample(dir);
        let p = dir * r;
        vertices.push([p.x, p.y, p.z]);
        normals.push(sampler.normal(dir, r));
        tangents.push(tangent);
        uvs.push([dir.dot(&u_axis) * uv_tile_scale, dir.dot(&v_axis) * uv_tile_scale]);
        dirs.push(dir);
        colors.push(color);
        pbr.push(surf);
        collider_vertices.push(Point3::new(p.x, p.y, p.z));
      }
    }

    let mut indices = Vec::with_capacity(surface_tris * 3 + extra_indices);
    let mut collider_indices = Vec::with_capacity(surface_tris);
    for i in 0..n {
      let r0 = row_starts[i];
      let r1 = row_starts[i + 1];
      let count = n - i;
      for j in 0..count {
        let ju = j as u32;
        let v00 = r0 + ju;
        let v01 = v00 + 1;
        let v10 = r1 + ju;
        indices.extend_from_slice(&[v00, v01, v10]);
        collider_indices.push([v00, v01, v10]);
        if j + 1 < count {
          let v11 = r1 + ju + 1;
          indices.extend_from_slice(&[v01, v11, v10]);
          collider_indices.push([v01, v11, v10]);
        }
      }
    }

    if skirt_drop > 0. {
      let edge_ab: Vec<u32> = (0..=n).map(|j| row_starts[0] + j as u32).collect();
      let edge_bc: Vec<u32> = (0..=n).map(|i| row_starts[i] + (n - i) as u32).collect();
      let edge_ca: Vec<u32> = (0..=n).rev().map(|i| row_starts[i]).collect();

      for edge in [edge_ab, edge_bc, edge_ca] {
        let skirt_start = vertices.len() as u32;
        for &top_idx in &edge {
          let top = Vector3::from(vertices[top_idx as usize]);
          let bot = top - dirs[top_idx as usize] * skirt_drop;
          vertices.push([bot.x, bot.y, bot.z]);
          normals.push(normals[top_idx as usize]);
          tangents.push(tangent);
          uvs.push(uvs[top_idx as usize]);
          colors.push(colors[top_idx as usize]);
          pbr.push(pbr[top_idx as usize]);
        }
        for s in 0..n as u32 {
          let t0 = edge[s as usize];
          let t1 = edge[s as usize + 1];
          let b0 = skirt_start + s;
          let b1 = b0 + 1;
          indices.extend_from_slice(&[t0, b0, t1, t1, b0, b1]);
        }
      }
    }

    let geometry = Geometry {
      vertices,
      normals,
      tangents,
      indices,
    };

    LeafData {
      geometry,
      colors,
      pbr,
      uvs,
      collider_vertices,
      collider_indices,
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::collections::HashSet;

  #[test]
  fn quadtree_has_20_roots_unique_keys_and_outward_leaves() {
    let params = PlanetParams::default();
    let sampler = TerrainSampler::from_params(&params.terrain);
    let ico = Geometry::from_genmesh(&IcoSphere::new());
    let roots = QuadtreeLayer::build_roots(&ico, &sampler);
    assert_eq!(roots.len(), 20);

    let children = roots[0].make_children(&sampler);
    let mut keys = HashSet::new();
    keys.insert(roots[0].key);
    for child in children.iter() {
      assert!(keys.insert(child.key), "duplicate quadtree key");
      let data = Planet::subdivide_leaf(
        child.corners,
        child.uv_axes,
        params.terrain.uv_scale,
        &sampler,
        Planet::LEAF_SUBDIVISIONS,
        2.0,
      );
      assert_eq!(data.collider_indices.len(), 64);
      assert_eq!(data.collider_vertices.len(), 45);
      for [a, b, c] in data.collider_indices {
        let [pa, pb, pc] = [a, b, c].map(|i| data.collider_vertices[i as usize].coords);
        let face = (pb - pa).cross(&(pc - pa));
        let outward = pa + pb + pc;
        assert!(face.dot(&outward) > 0., "leaf triangle [{a}, {b}, {c}] wound inward");
      }
    }
  }

  #[test]
  fn water_quadtree_has_low_depth_high_frequency_waves_and_no_skirts() {
    let params = PlanetParams::default();
    let sampler = WaterSampler::from_params(&params.water);
    let ico = Geometry::from_genmesh(&IcoSphere::new());
    let roots = QuadtreeLayer::build_roots(&ico, &sampler);
    assert_eq!(roots.len(), 20);

    let data = Planet::subdivide_leaf(
      roots[0].corners,
      roots[0].uv_axes,
      params.water.uv_scale,
      &sampler,
      Planet::WATER_LEAF_SUBDIVISIONS,
      0.0,
    );
    assert_eq!(data.geometry.vertices.len(), 15);
    assert_eq!(data.geometry.indices.len(), 16 * 3);
    assert_eq!(data.geometry.tangents.len(), 15);
    assert_eq!(data.uvs.len(), 15);

    let max_expected = (Planet::RADIUS as f64 * params.water.displacement_amp * 1.6) as f32;
    let mut min_r = f32::INFINITY;
    let mut max_r = f32::NEG_INFINITY;
    for v in &data.geometry.vertices {
      let r = Vector3::from(*v).norm();
      min_r = min_r.min(r);
      max_r = max_r.max(r);
      assert!(
        (r - Planet::RADIUS).abs() < max_expected,
        "water displacement should stay within {max_expected}, got r={r}"
      );
    }
    assert!(max_r - min_r > 0.01, "water surface should have non-zero wave variation");
  }

  #[test]
  fn mesh_normal_land_matches_sampled_heights_and_points_outward() {
    let params = PlanetParams::default();
    let template = PreviewSphereTemplate::new(4);
    let sampler = TerrainSampler::from_params(&params.terrain);
    let (geo, colors, pbr) = template.sample_with_mesh_normals(&sampler);
    assert_eq!(colors.len(), geo.vertices.len());
    assert_eq!(pbr.len(), geo.vertices.len());
    for ((v, n), d) in geo.vertices.iter().zip(&geo.normals).zip(&template.dirs) {
      assert!((Vector3::from(*v).norm() - sampler.radius(*d)).abs() < 1e-2);
      let n = Vector3::from(*n);
      assert!((n.norm() - 1.0).abs() < 1e-4);
      assert!(n.dot(d) > 0.2, "mesh normal should face outward: {n:?} at {d:?}");
    }
  }

  #[test]
  fn preview_spheres_are_s4_water_and_s6_land() {
    let water = PreviewSphereTemplate::new(PlanetPreview::SUBDIVISIONS);
    assert_eq!(water.indices.len(), 20 * 256 * 3);
    assert_eq!(water.dirs.len(), 20 * 153);

    let params = PlanetParams::default();
    let template = PreviewSphereTemplate::new(PlanetPreview::LAND_SUBDIVISIONS);
    let land = TerrainSampler::from_params(&params.terrain);
    let (geo, colors, pbr) = template.sample_with_mesh_normals(&land);
    assert_eq!(pbr.len(), geo.vertices.len());
    let uvs = template.scaled_uvs(params.terrain.uv_scale);
    assert_eq!(geo.indices.len(), 20 * 4096 * 3);
    assert_eq!(geo.vertices.len(), 20 * 2145);
    assert_eq!(colors.len(), geo.vertices.len());
    assert_eq!(uvs.len(), geo.vertices.len());
  }

  #[test]
  fn bump_settings_map_to_renderer_and_legacy_normal_fields_are_ignored() {
    let mut t = TerrainParams::default();
    assert_eq!(t.effective_bump(), ProceduralBump::NONE, "normal map defaults off");
    t.normal_enabled = true;
    t.bump = BumpParams {
      noise: NoiseParams {
        seed: 7,
        size: 0.024,
        details: 16,
        persistence: 0.604,
        lacunarity: 11.6,
      },
      strength: 0.3,
    };
    let bump = t.effective_bump();
    assert!(bump.is_active());
    let u = bump.uniforms();
    assert!((u[0] - 0.4).abs() < 1e-4, "size 0.024 is a 2.5 m cell: {}", u[0]);
    assert_eq!(&u[1..4], &[16.0, 0.604, 11.6]);
    assert_eq!(u[4], 1.0, "fully bumped normal");
    assert!((u[5] - 0.75).abs() < 1e-4, "depth = strength x feature size: {}", u[5]);
    assert_eq!(u[6], 7.0);

    // Out-of-range values clamp; zero strength disables the bump.
    t.bump.noise.details = 40;
    t.bump.noise.lacunarity = 0.2;
    let clamped = t.effective_bump();
    assert_eq!((clamped.octaves, clamped.lacunarity), (16, 1.0));
    t.bump.strength = 0.0;
    assert!(!t.effective_bump().is_active());

    // Presets saved with the old baked normal-map fields still load.
    let legacy = r#"{"normal_enabled": true, "normal": {"seed": 1, "size": 16.0},
      "normal_strength": 2.8, "normal_softness": 0.25, "normal_scale": 0.25}"#;
    let w: WaterParams = serde_json::from_str(legacy).unwrap();
    assert!(w.normal_enabled);
    assert_eq!(w.bump, WaterParams::default().bump);
    assert!(!WaterParams::default().flat_shading, "water defaults to smooth shading");
    assert!(WaterParams::default().normal_enabled, "water normal map defaults on");
    assert_eq!(WaterParams::default().alpha, 0.9);
  }

  #[test]
  fn lacunarity_changes_noise_and_defaults_to_two_for_legacy_saves() {
    let base = NoiseParams {
      seed: 7,
      size: 16.0,
      details: 5,
      persistence: 0.6,
      lacunarity: 2.0,
    };
    let wide = NoiseParams {
      lacunarity: 3.0,
      ..base.clone()
    };
    let (fbm_a, norm_a) = base.build_fbm(SPHERE_NOISE_SPAN);
    let (fbm_b, norm_b) = wide.build_fbm(SPHERE_NOISE_SPAN);
    let ridged_a = RidgedSimplex::from_noise(&base, SPHERE_NOISE_SPAN);
    let ridged_b = RidgedSimplex::from_noise(&wide, SPHERE_NOISE_SPAN);
    let mut fbm_diff = 0.0_f64;
    let mut ridged_diff = 0.0_f32;
    for k in 0..64 {
      let t = k as f32 * 0.1;
      let dir = Vector3::new(t.cos(), 0.3, t.sin()).normalize();
      let p = [dir.x as f64, dir.y as f64, dir.z as f64];
      fbm_diff += (fbm_a.get(p) / norm_a - fbm_b.get(p) / norm_b).abs();
      ridged_diff += (ridged_a.sample(dir) - ridged_b.sample(dir)).abs();
    }
    assert!(fbm_diff > 0.1 && ridged_diff > 0.1, "lacunarity must affect noise: {fbm_diff}, {ridged_diff}");

    let legacy: NoiseParams =
      serde_json::from_str(r#"{"seed": 3, "size": 8.0, "details": 4, "persistence": 0.5}"#).unwrap();
    assert_eq!(legacy.lacunarity, 2.0);
  }

  #[test]
  fn generated_albedo_map_has_opaque_noisy_variation() {
    let TextureSource::Rgba {
      width,
      height,
      pixels,
    } = generate_albedo_map(
      32,
      &NoiseParams {
        seed: 300,
        size: 32.0,
        details: 4,
        persistence: 0.5,
        lacunarity: 2.0,
      },
      0.8,
    )
    else {
      panic!("expected Rgba albedo map");
    };
    assert_eq!(width, 32);
    assert_eq!(height, 32);
    assert_eq!(pixels.len(), 32 * 32 * 4);
    let (mut min_g, mut max_g) = (255u8, 0u8);
    for px in pixels.chunks_exact(4) {
      assert_eq!(px[3], 255);
      min_g = min_g.min(px[1]);
      max_g = max_g.max(px[1]);
    }
    assert!(max_g - min_g > 15, "albedo map should have visible noise variation");
  }

  #[test]
  fn biome_pbr_blend_shapes_smooth_vs_sharp_transitions() {
    let stops = TerrainSampler::build_stops(&DEFAULT_BIOME_PALETTE);
    // Mid-band point 25% of the way from Highland (20%, rough 0.65, metal 0.36)
    // toward Snowcap (40%, rough 0.04, metal 0.12): altitude = 20 + 0.25 * 20 = 25%.
    let alt = 25.0;
    let (_, [r_smooth, m_smooth]) = TerrainSampler::biome_surface(&stops, alt, 0.0, 0.0);
    let (_, [r_sharp, m_sharp]) = TerrainSampler::biome_surface(&stops, alt, 1.0, 1.0);

    // Smooth (blend = 0) interpolates linearly (25% toward Snowcap).
    assert!((r_smooth - 0.4975).abs() < 1e-4, "expected linear roughness 0.4975, got {r_smooth}");
    assert!((m_smooth - 0.30).abs() < 1e-4, "expected linear metallic 0.30, got {m_smooth}");

    // Sharp (blend = 1) stays close to Highland (0.65, 0.36) until crossing the midpoint.
    assert!(
      r_sharp > 0.64 && m_sharp > 0.355,
      "expected sharp blend to hug lower stop below midpoint: rough={r_sharp}, metal={m_sharp}"
    );
  }

  #[test]
  fn single_roughness_and_metallic_override_layered_biome_values() {
    let mut t = TerrainParams::default();
    t.roughness_layered = false;
    t.roughness = 0.8;
    let stops = TerrainSampler::build_surface_stops(&t);
    for alt in [-60.0, -20.0, 5.0, 20.0, 40.0, 60.0] {
      let (_, [r, m]) = TerrainSampler::biome_surface(&stops, alt, t.roughness_blend, t.metallic_blend);
      assert!((r - 0.8).abs() < 1e-6, "single roughness should be uniform, got {r} at {alt}%");
      // Metallic stays layered: it still follows the biome palette.
      let (_, [_, m_layered]) = TerrainSampler::biome_surface(
        &TerrainSampler::build_stops(&t.palette),
        alt,
        t.roughness_blend,
        t.metallic_blend,
      );
      assert!((m - m_layered).abs() < 1e-6);
    }

    t.metallic_layered = false;
    t.metallic = 0.25;
    let stops = TerrainSampler::build_surface_stops(&t);
    for alt in [-60.0, 5.0, 60.0] {
      let (_, [r, m]) = TerrainSampler::biome_surface(&stops, alt, 1.0, 1.0);
      assert!((r - 0.8).abs() < 1e-6 && (m - 0.25).abs() < 1e-6);
    }
  }

  #[test]
  fn terrain_and_water_params_json_maps_roundtrip() {
    use std::collections::BTreeMap;
    let mut terrain_map = BTreeMap::new();
    let mut t = TerrainParams::default();
    t.tectonics.ridge = NoiseParams {
      seed: 42,
      size: 32.0,
      details: 6,
      persistence: 0.75,
      lacunarity: 2.0,
    };
    t.tectonics.edge_twist = 0.35;
    t.bump.noise.size = 16.0;
    t.palette[1] = BiomeStop {
      altitude: -10.0,
      color: [210, 120, 80],
      roughness: 0.48,
      metallic: 0.15,
    };
    t.albedo_strength = 0.5;
    t.roughness_blend = 0.75;
    t.metallic_blend = 0.2;
    terrain_map.insert("terrain-a1b2c3d4".to_owned(), t);

    let mut water_map = BTreeMap::new();
    let mut w = WaterParams::default();
    w.displacement.details = 4;
    w.alpha = 0.72;
    w.bump.strength = 0.45;
    water_map.insert("water-deadbeef".to_owned(), w);

    let t_json = serde_json::to_string(&terrain_map).unwrap();
    let w_json = serde_json::to_string(&water_map).unwrap();
    let t_dec: BTreeMap<String, TerrainParams> = serde_json::from_str(&t_json).unwrap();
    let w_dec: BTreeMap<String, WaterParams> = serde_json::from_str(&w_json).unwrap();
    assert_eq!(t_dec, terrain_map);
    assert_eq!(w_dec, water_map);
  }

  #[test]
  fn split_and_merge_thresholds_have_hysteresis() {
    for depth in 0..Planet::MAX_DEPTH {
      let edge = Planet::ROOT_EDGE / (1u32 << depth) as f32;
      assert!(Planet::should_split(depth, edge * 1.2));
      assert!(!Planet::should_split(depth, edge * 1.6));
      assert!(!Planet::should_merge(depth, edge * 1.6));
      assert!(Planet::should_merge(depth, edge * 2.0));
    }
    assert!(!Planet::should_split(Planet::MAX_DEPTH, 0.));
  }

  #[test]
  fn rescue_underground_ignores_small_error_and_pops_out_when_deep() {
    let params = PlanetParams::default();
    let ico = Geometry::from_genmesh(&IcoSphere::new());
    let planet = Planet {
      terrain: QuadtreeLayer::new(
        &ico,
        TerrainSampler::from_params(&params.terrain),
        LayerConfig {
          prefix: "planet_q",
          max_depth: Planet::MAX_DEPTH,
          leaf_subdivisions: Planet::LEAF_SUBDIVISIONS,
          split_factor: Planet::SPLIT_FACTOR,
          merge_factor: Planet::MERGE_FACTOR,
          max_splits_per_frame: Planet::MAX_SPLITS_PER_FRAME,
          metallic: 1.0,
          roughness: 1.0,
          alpha: 1.,
          double_sided: false,
          albedo_map: None,
          bump: params.terrain.effective_bump(),
          uv_tile_scale: params.terrain.uv_scale,
          with_collider: true,
          with_skirts: true,
          flat_shading: false,
        },
        16,
      ),
      water: QuadtreeLayer::new(
        &ico,
        WaterSampler::from_params(&params.water),
        LayerConfig {
          prefix: "water_q",
          max_depth: Planet::WATER_MAX_DEPTH,
          leaf_subdivisions: Planet::WATER_LEAF_SUBDIVISIONS,
          split_factor: Planet::WATER_SPLIT_FACTOR,
          merge_factor: Planet::WATER_MERGE_FACTOR,
          max_splits_per_frame: Planet::WATER_MAX_SPLITS_PER_FRAME,
          metallic: 0.,
          roughness: params.water.roughness,
          alpha: params.water.alpha,
          double_sided: true,
          albedo_map: None,
          bump: params.water.effective_bump(),
          uv_tile_scale: params.water.uv_scale,
          with_collider: false,
          with_skirts: false,
          flat_shading: false,
        },
        16,
      ),
    };
    let center = Vector3::from(Planet::CENTER);
    let up = Vector3::y();
    let surface_r = planet.surface_radius(up);

    let mut scene = Scene::new();
    let shallow_pos = center + up * (surface_r - 1.0);
    scene
      .add_group(
        Group::new("test").with_body(
          RigidBodyBuilder::dynamic()
            .translation(shallow_pos)
            .linvel(vector![0., -5., 0.])
            .build(),
        ),
      )
      .unwrap();
    planet.rescue_underground(&mut scene, "test", 1.0);
    let after_shallow = *scene.get_body("test").unwrap().translation();
    assert!((after_shallow - shallow_pos).norm() < 1e-5, "small error should not trigger pop-out");

    let deep_pos = center + up * (surface_r - 10.0);
    scene.get_body_mut("test").unwrap().set_translation(deep_pos, true);
    planet.rescue_underground(&mut scene, "test", 1.0);
    let body = scene.get_body("test").unwrap();
    let dist_after = (*body.translation() - center).norm();
    assert!(
      (dist_after - (surface_r + 1.0)).abs() < 1e-3,
      "expected pop-out to surface + 1.0, got {dist_after} vs {}",
      surface_r + 1.0
    );
    assert!(body.linvel().y >= 0., "downward velocity should be cancelled");
  }

  #[test]
  fn plate_generation_is_deterministic_with_unit_centers_and_spin_axes() {
    let mut t = TectonicParams::default();
    t.seed = 123;
    t.plate_count = 20;
    let plates = TerrainSampler::generate_plates(&t);
    let plates_again = TerrainSampler::generate_plates(&t);
    assert_eq!(plates.len(), 20);
    for (p, q) in plates.iter().zip(plates_again.iter()) {
      assert_eq!(p.id, q.id);
      assert!((p.center - q.center).norm() < 1e-6, "plate generation must be deterministic");
      assert!((p.center.norm() - 1.0).abs() < 1e-5, "plate center must be unit length");
      assert!(p.spin_axis.norm() > 0.1, "plate spin axis must be non-zero");
      assert!(
        (-0.04..=0.04).contains(&p.elev_offset),
        "plate elevation offset out of range: {}",
        p.elev_offset
      );
      for ch in p.land_debug_color.into_iter().chain(p.ocean_debug_color) {
        assert!(ch.is_finite() && (0.0..=1.0).contains(&ch));
      }
    }
  }

  #[test]
  fn land_ratio_controls_continental_plate_count_monotonically() {
    let mut t = TectonicParams::default();
    t.plate_count = 20;
    let land_count = |ratio: f32| -> Vec<bool> {
      let mut t = t.clone();
      t.land_ratio = ratio;
      TerrainSampler::generate_plates(&t).iter().map(|p| p.continental).collect()
    };
    assert!(land_count(0.0).iter().all(|&c| !c), "land_ratio 0 should yield no continents");
    assert!(land_count(1.0).iter().all(|&c| c), "land_ratio 1 should yield only continents");

    let low = land_count(0.25);
    let high = land_count(0.6);
    assert_eq!(low.iter().filter(|&&c| c).count(), 5);
    assert_eq!(high.iter().filter(|&&c| c).count(), 12);
    // Raising `land_ratio` only adds land plates: every low-ratio continent stays continental.
    for (i, (&l, &h)) in low.iter().zip(high.iter()).enumerate() {
      assert!(!l || h, "plate {i} lost continental crust when land_ratio increased");
    }

    // Plate layout (centers) is independent of `land_ratio`.
    let mut t_low = t.clone();
    t_low.land_ratio = 0.1;
    let mut t_high = t;
    t_high.land_ratio = 0.9;
    for (a, b) in TerrainSampler::generate_plates(&t_low)
      .iter()
      .zip(TerrainSampler::generate_plates(&t_high).iter())
    {
      assert!((a.center - b.center).norm() < 1e-6);
    }
  }

  fn two_plate_params() -> TerrainParams {
    let mut params = TerrainParams::default();
    params.tectonics.edge_twist = 0.0;
    // Boundary-feature fixture: flat plates (tilt is covered by its own test).
    params.tectonics.tilt = 0.0;
    params.tectonics.boundary_width = 0.25;
    params.tectonics.mountain_height = 0.75;
    params.tectonics.rift_depth = 0.45;
    params.tectonics.ridge.size = 37.0;
    params
  }

  fn two_plates(
    p0_land: bool,
    p0_offset: f32,
    p0_spin: Vector3<f32>,
    p1_land: bool,
    p1_offset: f32,
    p1_spin: Vector3<f32>,
  ) -> Vec<Plate> {
    vec![
      Plate {
        id: 0,
        center: Vector3::x(),
        continental: p0_land,
        elev_offset: p0_offset,
        spin_axis: p0_spin,
        land_debug_color: [0.3, 0.5, 0.2],
        ocean_debug_color: [0.1, 0.3, 0.5],
      },
      Plate {
        id: 1,
        center: -Vector3::x(),
        continental: p1_land,
        elev_offset: p1_offset,
        spin_axis: p1_spin,
        land_debug_color: [0.4, 0.5, 0.25],
        ocean_debug_color: [0.12, 0.35, 0.55],
      },
    ]
  }

  /// Two antipodal plates (seam on the `x = 0` great circle) with tiers 1–2 only.
  fn two_plate_sampler(
    p0_land: bool,
    p0_offset: f32,
    p0_spin: Vector3<f32>,
    p1_land: bool,
    p1_offset: f32,
    p1_spin: Vector3<f32>,
  ) -> TerrainSampler {
    TerrainSampler::from_params_and_plates(
      &two_plate_params(),
      two_plates(p0_land, p0_offset, p0_spin, p1_land, p1_offset, p1_spin),
    )
  }

  #[test]
  fn tectonic_boundary_matrix_produces_expected_mountains_rifts_and_smooth_subduction() {
    let seam = Vector3::z();
    let land_interior = Vector3::x();
    let ocean_interior = -Vector3::x();

    // 1. Land–Land Convergent: mountain uplift > interior.
    let conv_ll = two_plate_sampler(
      true,
      0.0,
      Vector3::new(0.0, -0.5, 0.0),
      true,
      0.0,
      Vector3::new(0.0, 0.5, 0.0),
    );
    let h_seam = conv_ll.evaluate_height(seam);
    let h_int = conv_ll.evaluate_height(land_interior);
    assert!(
      h_seam > h_int + 0.15,
      "convergent land-land seam ({h_seam}) should rise above interior ({h_int})"
    );

    // 2. Land–Land Divergent: continental rift valley < interior.
    let div_ll = two_plate_sampler(
      true,
      0.0,
      Vector3::new(0.0, 0.5, 0.0),
      true,
      0.0,
      Vector3::new(0.0, -0.5, 0.0),
    );
    let h_rift = div_ll.evaluate_height(seam);
    let h_rift_int = div_ll.evaluate_height(land_interior);
    assert!(
      h_rift < h_rift_int - 0.10,
      "divergent land-land rift ({h_rift}) should drop below interior ({h_rift_int})"
    );

    // 3. Land–Ocean Convergent (Subduction): ocean trench + coastal volcanic arc,
    //    strictly finite and continuous across the seam (no step discontinuity).
    let sub_lo = two_plate_sampler(
      true,
      0.0,
      Vector3::new(0.0, -0.5, 0.0),
      false,
      0.0,
      Vector3::new(0.0, 0.5, 0.0),
    );
    let h_ocean_int = sub_lo.evaluate_height(ocean_interior);
    let h_land_int = sub_lo.evaluate_height(land_interior);
    let mut min_ocean_side = f32::INFINITY;
    let mut max_land_side = f32::NEG_INFINITY;
    let mut prev_h: Option<f32> = None;
    let mut max_step = 0.0_f32;
    for k in -60..=60 {
      let theta = (k as f32) * 0.008;
      let dir = Vector3::new(theta.sin(), 0.0, theta.cos()).normalize();
      let h = sub_lo.evaluate_height(dir);
      assert!(h.is_finite(), "subduction height must be finite");
      let n = sub_lo.normal(dir, sub_lo.radius(dir));
      assert!(
        n.iter().all(|c| c.is_finite()),
        "subduction normal must be finite"
      );
      if theta < 0.0 {
        min_ocean_side = min_ocean_side.min(h);
      } else {
        max_land_side = max_land_side.max(h);
      }
      if let Some(p) = prev_h {
        max_step = max_step.max((h - p).abs());
      }
      prev_h = Some(h);
    }
    assert!(
      min_ocean_side < h_ocean_int - 0.08,
      "land-ocean subduction should carve an ocean trench ({min_ocean_side}) below ocean interior ({h_ocean_int})"
    );
    assert!(
      max_land_side > h_land_int + 0.12,
      "land-ocean subduction should raise a coastal volcanic arc ({max_land_side}) above land interior ({h_land_int})"
    );
    assert!(
      max_step < 0.08,
      "subduction profile must cross the seam smoothly without step discontinuity, max_step={max_step}"
    );

    // 4. Ocean–Ocean Divergent: broad mid-ocean ridge rise with narrow central axial rift.
    let div_oo = two_plate_sampler(
      false,
      0.0,
      Vector3::new(0.0, 0.5, 0.0),
      false,
      0.0,
      Vector3::new(0.0, -0.5, 0.0),
    );
    let h_oo_int = div_oo.evaluate_height(ocean_interior);
    let h_ridge_flank = div_oo.evaluate_height(Vector3::new(0.14_f32.sin(), 0.0, 0.14_f32.cos()));
    let h_axial = div_oo.evaluate_height(seam);
    assert!(
      h_ridge_flank > h_oo_int + 0.03,
      "mid-ocean ridge flank ({h_ridge_flank}) should rise above abyssal plain ({h_oo_int})"
    );
    assert!(
      h_axial < h_ridge_flank,
      "mid-ocean axial rift ({h_axial}) should dip relative to ridge flank ({h_ridge_flank})"
    );
  }

  #[test]
  fn debug_color_returns_finite_rgb_and_highlights_seam_types() {
    let sampler = TerrainSampler::from_params(&TerrainParams::default());
    let template = PreviewSphereTemplate::new(2);
    for &dir in &template.dirs {
      let c = sampler.debug_color(dir);
      for ch in c {
        assert!(
          ch.is_finite() && (0.0..=1.0).contains(&ch),
          "debug color channel out of range: {c:?}"
        );
      }
    }

    // Convergent seam highlights red; divergent highlights cyan; transform highlights yellow.
    let seam = Vector3::z();
    let conv = two_plate_sampler(
      true,
      0.0,
      Vector3::new(0.0, -0.5, 0.0),
      true,
      0.0,
      Vector3::new(0.0, 0.5, 0.0),
    );
    let c_conv = conv.debug_color(seam);
    assert!(c_conv.iter().all(|&ch| ch > 0.8), "convergent seam should be white: {c_conv:?}");

    let div = two_plate_sampler(
      true,
      0.0,
      Vector3::new(0.0, 0.5, 0.0),
      true,
      0.0,
      Vector3::new(0.0, -0.5, 0.0),
    );
    let c_div = div.debug_color(seam);
    assert!(
      c_div[0] < 0.1 && c_div[1] > 0.5 && c_div[2] > 0.4 && c_div[1] > c_div[2],
      "divergent seam should be teal: {c_div:?}"
    );

    let trans = two_plate_sampler(
      true,
      0.0,
      Vector3::new(0.5, 0.0, 0.0),
      true,
      0.0,
      Vector3::new(-0.5, 0.0, 0.0),
    );
    let c_trans = trans.debug_color(seam);
    assert!(
      c_trans[0] > 0.8 && c_trans[1] < 0.15 && c_trans[2] < 0.15,
      "transform seam should be red: {c_trans:?}"
    );
  }

  #[test]
  fn metre_height_and_warp_presets_migrate_to_relative_heights_and_edge_twist() {
    // Saved while heights were metres: no `displacement_amp`, 740 m peaks and
    // trenches, biome stops at metre elevations, and the separate boundary warp.
    let mut json = serde_json::to_value(TerrainParams::default()).unwrap();
    let obj = json.as_object_mut().unwrap();
    obj.remove("displacement_amp");
    let tectonics = obj["tectonics"].as_object_mut().unwrap();
    tectonics.remove("edge_twist");
    tectonics.insert("mountain_height".into(), serde_json::json!(740.0));
    tectonics.insert("rift_depth".into(), serde_json::json!(600.0));
    tectonics.insert("warp_strength".into(), serde_json::json!(0.27));
    tectonics.insert("warp_size".into(), serde_json::json!(18.0));
    tectonics.insert("slope".into(), serde_json::json!(0.6));
    for (stop, m) in obj["palette"].as_array_mut().unwrap().iter_mut().zip([-370.0, -74.0, 0.0, 74.0, 259.0, 370.0]) {
      stop["altitude"] = serde_json::json!(m);
    }
    let migrated: TerrainParams = serde_json::from_value(json).unwrap();
    assert!((migrated.displacement_amp - 0.074).abs() < 1e-6, "strength = deeper of the two");
    assert_eq!(migrated.tectonics.mountain_height, TectonicParams::default().mountain_height);
    assert_eq!(migrated.tectonics.rift_depth, TectonicParams::default().rift_depth);
    assert!((migrated.tectonics.edge_twist - 0.54).abs() < 1e-6);
    // 740 m metre stops become percentages of the 740 m strength.
    for (m, pct) in migrated.palette.iter().zip([-50.0, -10.0, 0.0, 10.0, 35.0, 50.0]) {
      assert!((m.altitude - pct).abs() < 1e-3, "{} vs {pct}", m.altitude);
    }

    // Current presets round-trip untouched.
    let mut t = TerrainParams::default();
    t.tectonics.mountain_height = 0.4;
    t.tectonics.edge_twist = 0.9;
    let back: TerrainParams = serde_json::from_value(serde_json::to_value(&t).unwrap()).unwrap();
    assert_eq!(back, t);
  }

  #[test]
  fn plate_tilt_puts_coastlines_inside_land_plates() {
    // Land-plate points far from every boundary that sit below sea level: a
    // coastline inside the plate. Flat plates (tilt 0) never have any.
    fn interior_wet_fraction(tilt: f32) -> f32 {
      let mut p = TerrainParams::default();
      p.tectonics.tilt = tilt;
      let s = TerrainSampler::from_params(&p);
      let count = 8_000;
      let golden = std::f32::consts::PI * (3.0 - 5.0_f32.sqrt());
      let (mut interior, mut wet) = (0, 0);
      for k in 0..count {
        let y = 1.0 - 2.0 * (k as f32 + 0.5) / count as f32;
        let r = (1.0 - y * y).sqrt();
        let th = golden * k as f32;
        let dir = Vector3::new(r * th.cos(), y, r * th.sin());
        let ts = s.eval_tectonic_field(dir);
        if !s.plates[ts.primary_plate].continental {
          continue;
        }
        let pw = s.boundary_warp.apply(dir);
        let mut d: Vec<f32> = s.plates.iter().map(|pl| (pw - pl.center).norm()).collect();
        d.sort_by(|a, b| a.partial_cmp(b).unwrap());
        if (d[1] - d[0]) * 0.5 < 1.5 * s.boundary_width {
          continue;
        }
        interior += 1;
        if s.height_from_field(dir, &ts) <= 0.0 {
          wet += 1;
        }
      }
      wet as f32 / interior.max(1) as f32
    }
    assert_eq!(interior_wet_fraction(0.0), 0.0);
    let tilted = interior_wet_fraction(1.0);
    assert!(tilted > 0.03 && tilted < 0.6, "tilted interiors should be partly wet: {tilted}");
  }

  #[test]
  fn edge_twist_default_matches_previous_warp_and_bends_scale_with_plate_count() {
    let t = TectonicParams::default();
    let (size, strength) = t.boundary_warp();
    assert!((size - 18.0).abs() < 0.2, "16 plates keep the old 18-unit bends: {size}");
    assert!((strength - 0.27).abs() < 1e-6);
    let many = TectonicParams { plate_count: 40, ..t.clone() };
    assert!(many.boundary_warp().0 < size, "more plates -> tighter bends");
    let straight = TectonicParams { edge_twist: 0.0, ..t };
    assert_eq!(straight.boundary_warp().1, 0.0);
  }

  #[test]
  fn legacy_terrain_json_without_tectonics_deserializes_with_defaults() {
    let legacy_json = r#"{"displacement_amp": 0.15, "flat_shading": true}"#;
    let decoded: TerrainParams = serde_json::from_str(legacy_json).unwrap();
    assert_eq!(decoded.displacement_amp, 0.15);
    assert_eq!(decoded.palette, DEFAULT_BIOME_PALETTE);
    assert!(decoded.flat_shading);
    assert_eq!(decoded.tectonics, TectonicParams::default());
    assert!(!decoded.normal_enabled, "normal map defaults off");
    assert!(decoded.albedo_enabled, "albedo texture defaults on");
  }
}


#[cfg(test)]
mod earth_fit {
  use super::*;

  /// Earth hypsometry: % of total surface per 1 km elevation band (approx., ETOPO).
  const EDGES_KM: [f32; 13] = [-7., -6., -5., -4., -3., -2., -1., 0., 1., 2., 3., 4., 5.];
  const EARTH_PCT: [f32; 14] =
    [0.1, 1.0, 15.0, 24.7, 14.0, 4.5, 3.0, 8.5, 20.9, 4.5, 2.2, 1.1, 0.4, 0.1];

  /// Normalized heights of `p` over several seeds on a Fibonacci sphere.
  fn heights(p: &TerrainParams, seeds: &[u32], count: usize) -> Vec<f32> {
    let golden = std::f32::consts::PI * (3.0 - 5.0_f32.sqrt());
    let mut out = Vec::with_capacity(seeds.len() * count);
    for &seed in seeds {
      let mut q = p.clone();
      q.tectonics.seed = seed;
      let s = TerrainSampler::from_params(&q);
      for k in 0..count {
        let y = 1.0 - 2.0 * (k as f32 + 0.5) / count as f32;
        let r = (1.0 - y * y).sqrt();
        let th = golden * k as f32;
        out.push(s.evaluate_height(Vector3::new(r * th.cos(), y, r * th.sin())));
      }
    }
    out
  }

  /// Smallest total band error (percentage points) against Earth over the
  /// vertical scale `S` (km per unit of normalized height).
  fn earth_error(h: &[f32]) -> f32 {
    let mut best = f32::INFINITY;
    let mut s_km = 5.0;
    while s_km <= 25.0 {
      let mut bins = [0usize; 14];
      for &v in h {
        bins[EDGES_KM.iter().position(|&e| v * s_km < e).unwrap_or(13)] += 1;
      }
      let err: f32 = bins
        .iter()
        .zip(EARTH_PCT)
        .map(|(&b, e)| (100.0 * b as f32 / h.len() as f32 - e).abs())
        .sum();
      best = best.min(err);
      s_km += 0.25;
    }
    best
  }

  #[test]
  fn default_terrain_matches_earth_hypsometry() {
    let h = heights(&TerrainParams::default(), &[1, 7, 42, 99, 1234, 2024], 6_000);
    let land = h.iter().filter(|&&v| v > 0.0).count() as f32 / h.len() as f32;
    assert!((0.25..0.33).contains(&land), "Earth is ~29% land, got {land}");
    let err = earth_error(&h);
    assert!(err < 30.0, "elevation bands should track Earth's hypsometry, error {err}");
  }
}
