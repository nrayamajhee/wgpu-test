//! The environment: skybox, global lighting, an `S=5 × 2` icosphere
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
use crate::renderer::{Color, Geometry, Material, Mesh, Renderer, TextureSource};
use crate::scene::{Group, Scene};

/// Reusable [`Fbm<OpenSimplex>`] noise configuration (`Seed`, `Size`, `Details`,
/// `Persistence`) shared across terrain and water displacement and normal maps.
///
/// - `size` (cell size): larger values widen the gradient spacing (coarser
///   features); smaller values yield finer detail. Powers of 2 align cleanly
///   with power-of-2 texture resolutions.
/// - `details` (`octaves`): number of FBM octaves (`1..=8`), each additional
///   octave doubling frequency (2× lacunarity) to add finer-scale layers.
/// - `persistence`: amplitude multiplier per octave (`0.0..=1.0`, passed
///   directly to [`Fbm::set_persistence`]). Higher values keep finer octaves
///   stronger for a rougher look.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NoiseParams {
  /// Random seed for [`OpenSimplex`].
  pub seed: u32,
  /// Cell spacing controlling coarseness (powers of 2 recommended).
  pub size: f64,
  /// Number of FBM octaves (`1..=6`).
  pub details: usize,
  /// FBM octave persistence (`0.0..=1.0`); higher values boost finer octaves.
  pub persistence: f64,
}

impl Default for NoiseParams {
  fn default() -> Self {
    Self {
      seed: 1,
      size: 16.0,
      details: 5,
      persistence: 0.5,
    }
  }
}

impl NoiseParams {
  /// Builds a configured [`Fbm<OpenSimplex>`] and its amplitude normalization
  /// divisor for a domain of `domain_span` units (e.g., `128.0` for normal map
  /// texels or `96.0` for 3D unit-sphere displacement).
  fn build_fbm(&self, domain_span: f64) -> (Fbm<OpenSimplex>, f64) {
    let octaves = self.details.clamp(1, 6);
    let freq = domain_span / self.size.max(1.0);
    let persistence = self.persistence.clamp(0.0, 1.0);
    let fbm = Fbm::<OpenSimplex>::new(self.seed)
      .set_octaves(octaves)
      .set_frequency(freq)
      .set_lacunarity(2.0)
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
    altitude: -50.0,
    color: [14, 72, 78],
    roughness: 0.6,
    metallic: 0.0,
  },
  BiomeStop {
    altitude: -10.0,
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
    altitude: 10.0,
    color: [42, 92, 46],
    roughness: 0.5,
    metallic: 0.0,
  },
  BiomeStop {
    altitude: 35.0,
    color: [118, 108, 98],
    roughness: 0.65,
    metallic: 0.36,
  },
  BiomeStop {
    altitude: 50.0,
    color: [235, 240, 245],
    roughness: 0.04,
    metallic: 0.12,
  },
];

/// Spherical tectonic plate layout, boundary domain warp, 3-pair boundary
/// relief, and plate-interior flatness parameters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TectonicParams {
  /// Deterministic seed controlling plate centers, land/ocean shuffle, and Euler spin axes.
  pub seed: u32,
  /// Number of spherical Voronoi tectonic plates (`4..=48`).
  pub plate_count: usize,
  /// Target fraction of continental crust (`0.0..=1.0`).
  pub land_ratio: f32,
  /// Tangent-plane boundary domain warp amplitude (`0.0..=0.5`).
  pub warp_strength: f32,
  /// Coarse domain warp cell size (`4.0..=64.0`); larger values yield broader continent bends.
  pub warp_size: f64,
  /// Angular/chord half-width of tectonic boundary belts (`0.04..=0.45`).
  pub boundary_width: f32,
  /// Convergent mountain belt and volcanic arc uplift amplitude (`0.0..=1.2`).
  pub mountain_height: f32,
  /// Divergent rift valley and subduction trench carve depth (`0.0..=1.0`).
  pub rift_depth: f32,
  /// Plate-interior flatness exponent (`0.0` rolling hills .. `1.0` flat plains & abyssal beds).
  pub flatness: f32,
  /// Background interior OpenSimplex relief amplitude away from plate seams (`0.0..=1.0`).
  pub interior_amp: f32,
}

impl Default for TectonicParams {
  fn default() -> Self {
    Self {
      seed: 34,
      plate_count: 16,
      land_ratio: 0.54,
      warp_strength: 0.27,
      warp_size: 18.0,
      boundary_width: 0.08,
      mountain_height: 0.85,
      rift_depth: 0.7,
      flatness: 0.74,
      interior_amp: 0.8,
    }
  }
}

/// User-tunable terrain procedural noise and PBR material parameters,
/// persisted as `world.terrain` in `localStorage`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerrainParams {
  // --- Spherical Tectonics ---
  /// Spherical Voronoi plate layout, coastline warp, boundary relief, and flatness settings.
  pub tectonics: TectonicParams,

  // --- Displacement (Ridged & Interior OpenSimplex FBM) ---
  /// Terrain ridged detail [`Fbm<OpenSimplex>`] noise (`Seed`, `Size`, `Details`, `Persistence`).
  pub displacement: NoiseParams,
  /// Terrain displacement amplitude (fraction of [`Planet::RADIUS`]).
  pub displacement_amp: f64,
  /// Uses faceted per-triangle normals when `true`, smooth analytic normals when `false`.
  pub flat_shading: bool,

  // --- Normal Map (OpenSimplex FBM) ---
  /// Terrain normal map [`Fbm<OpenSimplex>`] noise (`Seed`, `Size`, `Details`, `Persistence`).
  pub normal: NoiseParams,
  /// Height-to-slope conversion strength when baking the land normal map.
  pub normal_strength: f32,
  /// Shader tangent-space normal perturbation strength for land.
  pub normal_scale: f32,

  // --- Material: Albedo (6-band elevation palette + OpenSimplex FBM lighten/darken noise) ---
  /// Six elevation-band biome stops (ocean deep, underwater, shoreline, green, highland, snowcap)
  /// carrying per-biome color, roughness, and metallic.
  pub palette: [BiomeStop; 6],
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
}

impl Default for TerrainParams {
  fn default() -> Self {
    Self {
      tectonics: TectonicParams::default(),

      displacement: NoiseParams {
        seed: 1,
        size: 23.0,
        details: 4,
        persistence: 0.55,
      },
      displacement_amp: 0.074,
      flat_shading: false,

      normal: NoiseParams {
        seed: 100,
        size: 16.0,
        details: 5,
        persistence: 0.6,
      },
      normal_strength: 2.8,
      normal_scale: 0.25,

      palette: DEFAULT_BIOME_PALETTE,
      albedo_noise: NoiseParams {
        seed: 300,
        size: 48.0,
        details: 4,
        persistence: 0.5,
      },
      albedo_strength: 0.3,
      uv_scale: 10.0,

      roughness_blend: 0.35,
      metallic_blend: 0.35,
    }
  }
}

/// User-tunable water procedural wave, normal map, and PBR material parameters,
/// persisted as `world.water` in `localStorage`.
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

  // --- Normal Map (OpenSimplex FBM) ---
  /// Water normal map [`Fbm<OpenSimplex>`] noise (`Seed`, `Size`, `Details`, `Persistence`).
  pub normal: NoiseParams,
  /// Height-to-slope conversion strength when baking the water normal map.
  pub normal_strength: f32,
  /// Shader tangent-space normal perturbation strength for water.
  pub normal_scale: f32,
  /// Water UV tiling density per unit sphere radian.
  pub uv_scale: f32,

  // --- Material ---
  /// Water PBR roughness (`0.04` mirror .. `1.0` diffuse).
  pub roughness: f32,
  /// Water transparency alpha (`0.1` clear .. `1.0` opaque).
  pub alpha: f32,
}

impl Default for WaterParams {
  fn default() -> Self {
    Self {
      displacement: NoiseParams {
        seed: 10,
        size: 20.0,
        details: 3,
        persistence: 0.5,
      },
      displacement_amp: 0.01,
      flat_shading: false,

      normal: NoiseParams {
        seed: 200,
        size: 30.0,
        details: 3,
        persistence: 0.55,
      },
      normal_strength: 1.6,
      normal_scale: 0.75,
      uv_scale: 85.0,

      roughness: 0.11,
      alpha: 0.95,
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

/// C1-smooth Hermite ramp from `0` at `x <= edge0` to `1` at `x >= edge1`.
#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
  let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
  t * t * (3.0 - 2.0 * t)
}

/// One spherical Voronoi tectonic plate carrying drift velocity, a subtle
/// elevation offset, and paired continental/oceanic debug tints.
///
/// Continental vs. oceanic crust is decoupled from plate boundaries and sampled
/// from a continuous crustal thickness field (unless overridden in unit tests).
#[derive(Clone, Debug)]
struct Plate {
  id: usize,
  center: Vector3<f32>,
  /// Subtle per-plate vertical offset (`-0.04..=0.04`) for tectonic variety.
  elev_offset: f32,
  /// 3D Euler angular velocity giving tangent drift `v_i(p) = spin_axis.cross(&p)`.
  spin_axis: Vector3<f32>,
  /// Muted linear-RGB debug tint over continental crust inside this plate.
  land_debug_color: [f32; 3],
  /// Muted linear-RGB debug tint over oceanic crust inside this plate.
  ocean_debug_color: [f32; 3],
  /// Optional constant crustal thickness override used by deterministic unit tests.
  crust_override: Option<f32>,
}

/// Curated muted sRGB tints for continental (land) plates in the debug overlay.
const LAND_DEBUG_PALETTE: [[u8; 3]; 10] = [
  [104, 134, 86],  // muted sage
  [148, 132, 92],  // warm khaki
  [84, 122, 82],   // mossy green
  [162, 124, 86],  // sandstone tan
  [124, 142, 84],  // olive meadow
  [136, 118, 86],  // muted ochre
  [76, 114, 88],   // pine green
  [154, 142, 102], // dry steppe
  [112, 128, 78],  // lichen green
  [144, 114, 88],  // clay tan
];

/// Curated muted sRGB tints for oceanic plates in the debug overlay.
const OCEAN_DEBUG_PALETTE: [[u8; 3]; 10] = [
  [52, 96, 128],  // slate blue
  [46, 114, 122], // deep teal
  [64, 106, 142], // steel blue
  [44, 86, 118],  // dusty navy
  [58, 122, 126], // seafoam slate
  [72, 98, 136],  // indigo slate
  [48, 104, 112], // abyssal teal
  [68, 118, 144], // muted cerulean
  [54, 92, 116],  // storm blue
  [60, 112, 132], // fjord teal
];

/// Cascaded Ridged OpenSimplex FBM evaluator normalized into `[0.0, 1.0]`.
struct RidgedSimplex {
  octaves: Vec<OpenSimplex>,
  base_freq: f64,
  persistence: f64,
}

impl RidgedSimplex {
  fn from_noise(params: &NoiseParams, domain_span: f64) -> Self {
    let count = params.details.clamp(1, 6);
    let octaves = (0..count)
      .map(|i| OpenSimplex::new(params.seed.wrapping_add((i as u32).wrapping_mul(1013))))
      .collect();
    Self {
      octaves,
      base_freq: domain_span / params.size.max(1.0),
      persistence: params.persistence.clamp(0.0, 1.0),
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
      freq *= 2.0;
      amp *= self.persistence;
    }

    if max_sum <= 1e-9 {
      0.5
    } else {
      (sum / max_sum).clamp(0.0, 1.0) as f32
    }
  }
}

/// Output of the tectonic and crustal thickness field evaluation at a unit-sphere direction.
struct TectonicField {
  primary_plate: usize,
  /// Smooth continental crust blend factor (`0.0` pure ocean .. `1.0` pure continent).
  land_mask: f32,
  base_elev: f32,
  uplift: f32,
  rift_carve: f32,
  shoulder_uplift: f32,
  transform_weight: f32,
  boundary_mask: f32,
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

/// Deterministic spherical-tectonic terrain elevation, biome vertex-color, debug
/// plate overlay, and per-biome PBR (`roughness`, `metallic`) sampler on the unit sphere.
struct TerrainSampler {
  plates: Vec<Plate>,
  /// Coarse low-frequency crustal thickness field decoupled from Voronoi seams
  /// (`> 0` continental crust, `< 0` oceanic crust).
  crust_noise: Fbm<OpenSimplex>,
  crust_norm: f64,
  crust_bias: f32,
  warp_noise: Fbm<OpenSimplex>,
  warp_norm: f64,
  warp_strength: f32,
  boundary_width: f32,
  mountain_height: f32,
  rift_depth: f32,
  flatness: f32,
  interior_amp: f32,
  ridged: RidgedSimplex,
  interior_noise: Fbm<OpenSimplex>,
  interior_norm: f64,
  amp: f64,
  stops: [BiomeStopLinear; 6],
  roughness_blend: f32,
  metallic_blend: f32,
}

impl TerrainSampler {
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
  /// randomly rotated Fibonacci lattice + tangent-plane jitter, Fisher-Yates
  /// land/ocean shuffle, base elevation assignment, and 3D Euler spin axes.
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
        elev_offset,
        spin_axis,
        land_debug_color: srgb_u8_to_linear(land_srgb),
        ocean_debug_color: srgb_u8_to_linear(ocean_srgb),
        crust_override: None,
      });
    }

    plates
  }

  fn from_params(p: &TerrainParams) -> Self {
    let plates = Self::generate_plates(&p.tectonics);
    Self::from_params_and_plates(p, plates)
  }

  fn from_params_and_plates(p: &TerrainParams, plates: Vec<Plate>) -> Self {
    let t = &p.tectonics;
    // Coarse low-frequency crustal thickness field decoupled from Voronoi seams
    // so continents form independent passive margins while tectonic boundaries
    // consult local crust on each side.
    let crust_params = NoiseParams {
      seed: t.seed.wrapping_add(13_337),
      size: (t.warp_size * 1.85).clamp(24.0, 96.0),
      details: 3,
      persistence: 0.48,
    };
    let (crust_noise, crust_norm) = crust_params.build_fbm(SPHERE_NOISE_SPAN);
    let lr = 2.0 * t.land_ratio.clamp(0.0, 1.0) - 1.0;
    let crust_bias = lr * (0.72 + 0.68 * lr * lr);

    let warp_params = NoiseParams {
      seed: t.seed.wrapping_add(7_919),
      size: t.warp_size.clamp(4.0, 64.0),
      details: 2,
      persistence: 0.5,
    };
    let (warp_noise, warp_norm) = warp_params.build_fbm(SPHERE_NOISE_SPAN);

    let ridged = RidgedSimplex::from_noise(&p.displacement, SPHERE_NOISE_SPAN);

    let interior_params = NoiseParams {
      seed: p.displacement.seed.wrapping_add(50_021),
      size: (p.displacement.size * 1.35).clamp(4.0, 128.0),
      details: p.displacement.details.clamp(1, 3),
      persistence: p.displacement.persistence.clamp(0.0, 1.0),
    };
    let (interior_noise, interior_norm) = interior_params.build_fbm(SPHERE_NOISE_SPAN);

    Self {
      plates,
      crust_noise,
      crust_norm,
      crust_bias,
      warp_noise,
      warp_norm,
      warp_strength: t.warp_strength.clamp(0.0, 0.5),
      boundary_width: t.boundary_width.clamp(0.04, 0.45),
      mountain_height: t.mountain_height.clamp(0.0, 1.2),
      rift_depth: t.rift_depth.clamp(0.0, 1.0),
      flatness: t.flatness.clamp(0.0, 1.0),
      interior_amp: t.interior_amp.clamp(0.0, 1.0),
      ridged,
      interior_noise,
      interior_norm,
      amp: p.displacement_amp,
      stops: Self::build_stops(&p.palette),
      roughness_blend: p.roughness_blend,
      metallic_blend: p.metallic_blend,
    }
  }

  /// Evaluates the decoupled spherical crustal thickness field at unit direction `p`:
  /// positive values represent continental crust (land), negative values oceanic crust.
  #[inline]
  fn crust_at(&self, p: Vector3<f32>) -> f32 {
    (self.crust_noise.get([p.x as f64, p.y as f64, p.z as f64]) / self.crust_norm) as f32
      + self.crust_bias
  }

  /// Maps a signed crustal thickness value to a passive-margin base elevation.
  ///
  /// Higher `flatness` locks continental interiors onto a flat plain (`+0.18`)
  /// and ocean basins onto a flat abyssal floor (`-0.46`) with a crisper shelf;
  /// lower `flatness` produces broad domed continents and gradual slopes.
  #[inline]
  fn crust_base_elevation(crust: f32, flatness: f32) -> (f32, f32) {
    let shelf_half = 0.36 - 0.24 * flatness;
    let land_mask = smoothstep(-shelf_half, shelf_half, crust);
    let dome_slope = 0.24 * (1.0 - flatness);
    let base = -0.46 + 0.64 * land_mask + dome_slope * crust.clamp(-1.0, 1.0);
    (land_mask, base)
  }

  /// Applies coarse 2-octave tangent-plane domain warp to unit direction `dir`.
  fn warp_dir(&self, dir: Vector3<f32>) -> Vector3<f32> {
    if self.warp_strength <= 1e-6 {
      return dir;
    }
    let px = dir.x as f64;
    let py = dir.y as f64;
    let pz = dir.z as f64;
    let wx = self.warp_noise.get([px + 13.7, py - 5.3, pz + 29.1]) / self.warp_norm;
    let wy = self.warp_noise.get([px - 41.2, py + 17.9, pz - 11.4]) / self.warp_norm;
    let wz = self.warp_noise.get([px + 7.1, py + 53.6, pz - 37.8]) / self.warp_norm;
    let raw = Vector3::new(wx as f32, wy as f32, wz as f32);
    let tangent = raw - dir * raw.dot(&dir);
    (dir + tangent * self.warp_strength).normalize()
  }

  /// Evaluates the smooth Voronoi plate base elevation, 3-pair tectonic boundary
  /// matrix (Land–Land, Land–Ocean, Ocean–Ocean + Transform), and debug boundary
  /// intensities at unit direction `dir`.
  fn eval_tectonic_field(&self, dir: Vector3<f32>) -> TectonicField {
    let p_w = self.warp_dir(dir);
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

    // 2. Smooth C∞ per-plate offset and decoupled passive-margin crustal elevation.
    let bw = self.boundary_width;
    let softmax_k = 3.5 / bw;
    let mut w_sum = 0.0_f32;
    let mut offset_sum = 0.0_f32;
    let mut override_land_sum = 0.0_f32;
    let mut override_base_sum = 0.0_f32;
    let mut has_override = false;
    let mut active = [0usize; MAX_PLATES];
    let mut active_len = 0usize;
    let active_cutoff = 2.6 * bw;

    for (i, plate) in self.plates.iter().take(n).enumerate() {
      let dd = dists[i] - d_a;
      let w = (-softmax_k * dd).exp();
      w_sum += w;
      offset_sum += w * plate.elev_offset;
      if let Some(c_ov) = plate.crust_override {
        has_override = true;
        let (lm, cb) = Self::crust_base_elevation(c_ov, self.flatness);
        override_land_sum += w * lm;
        override_base_sum += w * cb;
      }
      if dd < active_cutoff {
        active[active_len] = i;
        active_len += 1;
      }
    }
    let inv_w = if w_sum > 1e-8 { 1.0 / w_sum } else { 1.0 };
    let plate_offset = if w_sum > 1e-8 {
      offset_sum * inv_w
    } else {
      self.plates[a_idx].elev_offset
    };
    let (land_mask, crust_base) = if has_override {
      (override_land_sum * inv_w, override_base_sum * inv_w)
    } else {
      Self::crust_base_elevation(self.crust_at(dir), self.flatness)
    };
    let base_elev = crust_base + plate_offset * (1.0 - 0.9 * self.flatness);

    // 3. Continuous local-crust 3-pair tectonic boundary matrix over active unordered pairs `(i, j)`.
    // Each seam samples local crustal thickness on side `i` vs side `j` and blends the
    // Land–Land, Land–Ocean, and Ocean–Ocean responses bilinearly so coastlines crossing
    // plate boundaries stay C1-smooth everywhere.
    let mut uplift = 0.0_f32;
    let mut rift_carve = 0.0_f32;
    let mut shoulder_uplift = 0.0_f32;
    let mut transform_weight = 0.0_f32;
    let mut mountain_mask = 0.0_f32;
    let mut rift_mask = 0.0_f32;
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
          mountain_mask += 0.2 * trans * fault_band;
        }

        // Local crustal type on side `i` vs side `j` of this boundary seam.
        let sample_step = 0.35 * bw;
        let crust_i = pi
          .crust_override
          .unwrap_or_else(|| self.crust_at((dir - n_ij * sample_step).normalize()));
        let crust_j = pj
          .crust_override
          .unwrap_or_else(|| self.crust_at((dir + n_ij * sample_step).normalize()));
        let li = smoothstep(-0.14, 0.14, crust_i);
        let lj = smoothstep(-0.14, 0.14, crust_j);
        let w_ll = li * lj;
        let w_lo_i = li * (1.0 - lj);
        let w_lo_j = (1.0 - li) * lj;
        let w_oo = (1.0 - li) * (1.0 - lj);

        // --- Land–Land ---
        if w_ll > 1e-4 {
          if c > 0.0 {
            // Symmetric wide folded mountain belt (Himalayan collision).
            let b = bell(u) * fade * w_ll;
            uplift += self.mountain_height * c * b;
            mountain_mask += c * b;
          } else if c < 0.0 {
            // Continental rift valley with subtle raised shoulders.
            let div = -c;
            let narrow = bell(u * 2.2) * fade * w_ll;
            let shoulder = bell((u.abs() - 0.50) * 2.2) * fade * w_ll;
            rift_carve += self.rift_depth * div * narrow;
            shoulder_uplift += 0.14 * self.rift_depth * div * shoulder;
            rift_mask += div * narrow;
          }
        }

        // --- Land–Ocean (side `i` continental, side `j` oceanic) ---
        if w_lo_i > 1e-4 && c > 0.0 {
          let s_land = u;
          let trench = bell((s_land + 0.32) / 0.48) * fade * w_lo_i;
          let arc = bell((s_land - 0.42) / 0.58) * fade * w_lo_i;
          uplift += self.mountain_height * 0.85 * c * arc;
          rift_carve += self.rift_depth * 0.90 * c * trench;
          mountain_mask += c * arc;
          rift_mask += c * trench;
        }

        // --- Land–Ocean (side `j` continental, side `i` oceanic) ---
        if w_lo_j > 1e-4 && c > 0.0 {
          let s_land = -u;
          let trench = bell((s_land + 0.32) / 0.48) * fade * w_lo_j;
          let arc = bell((s_land - 0.42) / 0.58) * fade * w_lo_j;
          uplift += self.mountain_height * 0.85 * c * arc;
          rift_carve += self.rift_depth * 0.90 * c * trench;
          mountain_mask += c * arc;
          rift_mask += c * trench;
        }

        // --- Ocean–Ocean ---
        if w_oo > 1e-4 {
          if c > 0.0 {
            // Asymmetric subduction trench + volcanic island arc on overriding plate.
            let i_overrides = if (pi.elev_offset - pj.elev_offset).abs() > 1e-5 {
              pi.elev_offset > pj.elev_offset
            } else {
              pi.id < pj.id
            };
            let s_override = if i_overrides { u } else { -u };
            let trench = bell((s_override + 0.30) / 0.45) * fade * w_oo;
            let arc = bell((s_override - 0.38) / 0.50) * fade * w_oo;
            uplift += self.mountain_height * 0.72 * c * arc;
            rift_carve += self.rift_depth * 0.95 * c * trench;
            mountain_mask += 0.75 * c * arc;
            rift_mask += c * trench;
          } else if c < 0.0 {
            // Broad mid-ocean ridge rise with narrow central axial rift.
            let div = -c;
            let ridge = bell(u) * fade * w_oo;
            let axial = bell(u * 3.0) * fade * w_oo;
            uplift += 0.32 * self.mountain_height * div * ridge;
            rift_carve += 0.40 * self.rift_depth * div * axial;
            mountain_mask += 0.25 * div * ridge;
            rift_mask += 0.40 * div * axial;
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
      boundary_mask: (mountain_mask + rift_mask).clamp(0.0, 1.0),
      conv_debug,
      div_debug,
      trans_debug,
    }
  }

  /// Evaluates the normalized soft-clamped terrain elevation in `(-1.0, 1.0)` at `dir`.
  fn evaluate_height(&self, dir: Vector3<f32>) -> f32 {
    let ts = self.eval_tectonic_field(dir);
    let has_boundary =
      ts.uplift > 1e-5 || ts.rift_carve > 1e-5 || ts.transform_weight > 1e-5;
    let ridged = if has_boundary {
      self.ridged.sample(dir)
    } else {
      0.5
    };

    let tectonic_delta = ts.uplift * (0.4 + 0.6 * ridged) + ts.shoulder_uplift
      - ts.rift_carve * (0.55 + 0.45 * ridged)
      + ts.transform_weight * 0.12 * self.mountain_height * (ridged - 0.45);

    let interior_mask = (1.0 - 0.65 * ts.boundary_mask) * self.interior_amp;
    let interior_delta = if interior_mask > 1e-5 {
      let raw = (self
        .interior_noise
        .get([dir.x as f64, dir.y as f64, dir.z as f64])
        / self.interior_norm) as f32;
      // Boost typical OpenSimplex range (~0.35) into [-1, 1] so interior relief
      // stays clearly visible even at high flatness, while low areas flatten out.
      let delta = (raw * 1.65).clamp(-1.0, 1.0);
      let flat_exp = 1.0 + 2.2 * self.flatness;
      let delta_flat = delta.signum() * delta.abs().powf(flat_exp);
      delta_flat * interior_mask * 0.65
    } else {
      0.0
    };

    let h = ts.base_elev + tectonic_delta + interior_delta;
    (h * 1.15).tanh()
  }

  /// Evaluates the linear-RGB debug overlay color at `dir`: per-plate muted
  /// continental (green/tan) vs. oceanic (slate-blue/teal) tints blended by
  /// local crustal thickness, plus Red (convergent), Cyan (divergent), and
  /// Yellow (transform) tectonic seam highlights.
  fn debug_color(&self, dir: Vector3<f32>) -> [f32; 3] {
    let ts = self.eval_tectonic_field(dir);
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
      // Red = convergent, Cyan = divergent (contrasts clearly against oceanic blue), Yellow = transform.
      let seam_col = [
        (0.95 * ts.conv_debug + 0.02 * ts.div_debug + 0.98 * ts.trans_debug) * inv,
        (0.08 * ts.conv_debug + 0.72 * ts.div_debug + 0.82 * ts.trans_debug) * inv,
        (0.06 * ts.conv_debug + 0.96 * ts.div_debug + 0.04 * ts.trans_debug) * inv,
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
    let h = self.evaluate_height(dir);
    let max_disp = (Planet::RADIUS as f64 * self.amp) as f32;
    (Planet::RADIUS + h * max_disp).max(1.0)
  }

  fn sample(&self, dir: Vector3<f32>) -> (f32, [f32; 3], [f32; 2]) {
    let h = self.evaluate_height(dir);
    let max_disp = (Planet::RADIUS as f64 * self.amp) as f32;
    let radius = (Planet::RADIUS + h * max_disp).max(1.0);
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

/// Generates a seamlessly tileable `size × size` tangent-space RGBA8 normal map
/// from a 4D-torus [`Fbm<OpenSimplex>`] heightfield converted via wrap-around
/// central finite differences `(dh/du, dh/dv)`.
fn generate_normal_map(size: u32, params: &NoiseParams, strength: f32) -> TextureSource {
  use std::f64::consts::TAU;
  let n = size as usize;
  let (fbm, amp_norm) = params.build_fbm(Planet::NORMAL_MAP_SIZE as f64);
  let mut heights = vec![0f32; n * n];
  let inv = 1. / size as f64;
  let r = 1. / TAU;

  for y in 0..n {
    let av = TAU * (y as f64 * inv);
    let (sv, cv) = av.sin_cos();
    for x in 0..n {
      let au = TAU * (x as f64 * inv);
      let (su, cu) = au.sin_cos();
      let h = fbm.get([r * cu, r * su, r * cv, r * sv]) / amp_norm;
      heights[y * n + x] = h as f32;
    }
  }

  let mut pixels = vec![0u8; n * n * 4];
  for y in 0..n {
    let ym = (y + n - 1) % n;
    let yp = (y + 1) % n;
    for x in 0..n {
      let xm = (x + n - 1) % n;
      let xp = (x + 1) % n;
      let dh_du = (heights[y * n + xp] - heights[y * n + xm]) * strength;
      let dh_dv = (heights[yp * n + x] - heights[ym * n + x]) * strength;
      let normal = Vector3::new(-dh_du, -dh_dv, 1.0).normalize();
      let idx = (y * n + x) * 4;
      pixels[idx] = ((normal.x * 0.5 + 0.5).clamp(0., 1.) * 255.).round() as u8;
      pixels[idx + 1] = ((normal.y * 0.5 + 0.5).clamp(0., 1.) * 255.).round() as u8;
      pixels[idx + 2] = ((normal.z * 0.5 + 0.5).clamp(0., 1.) * 255.).round() as u8;
      pixels[idx + 3] = 255;
    }
  }

  TextureSource::Rgba {
    width: size,
    height: size,
    pixels: Rc::from(pixels),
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

/// Builds the land normal map for `p` at `size × size`.
fn build_land_normal(size: u32, p: &TerrainParams) -> TextureSource {
  generate_normal_map(size, &p.normal, p.normal_strength)
}

/// Builds the water normal map for `p` at `size × size`.
fn build_water_normal(size: u32, p: &WaterParams) -> TextureSource {
  generate_normal_map(size, &p.normal, p.normal_strength)
}

/// Precomputed unit-sphere `S=5` icosphere topology (`20 × 4⁵ = 20,480`
/// triangles, `11,220` vertices) with seamless per-root-face tangent frames and
/// base UVs, shared by both water and terrain layers in [`PlanetPreview`].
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

/// World Builder preview rendered as two `S=5` icospheres (`20,480` triangles
/// each: one for water, one for terrain) instead of the gameplay quadtree.
///
/// Supports staged visibility (`Water` shows only water; `Terrain` adds
/// terrain alongside water) and caches displaced geometry + textures so
/// material tweaks and the tectonic plate debug overlay update instantaneously
/// without re-sampling displacement.
pub struct PlanetPreview {
  template: PreviewSphereTemplate,
  params: PlanetParams,
  show_plates_debug: bool,
  water_normal: TextureSource,
  water_geo: Option<(Geometry, Vec<[f32; 3]>, Vec<[f32; 2]>)>,
  water_visible: bool,
  stashed_water: Option<Group>,
  land_albedo: Option<TextureSource>,
  land_normal: Option<TextureSource>,
  land_geo: Option<(Geometry, Vec<[f32; 3]>, Vec<[f32; 2]>)>,
  land_debug_colors: Option<Vec<[f32; 3]>>,
  land_visible: bool,
  stashed_land: Option<Group>,
}

impl PlanetPreview {
  /// Scene node id of the `S=5` preview land icosphere.
  pub const LAND_NODE: &'static str = "preview_land";
  /// Scene node id of the `S=5` preview water icosphere.
  pub const WATER_NODE: &'static str = "preview_water";
  /// Subdivision level of both preview icospheres (`20 × 4⁵ = 20,480` triangles each).
  pub const SUBDIVISIONS: usize = 5;

  /// Creates the `S=5` preview starting in `Water` mode (only water mounted in
  /// `scene`; terrain is built lazily when entering `Terrain` mode).
  pub fn new(scene: &mut Scene, renderer: &Renderer, params: &PlanetParams) -> Self {
    let template = PreviewSphereTemplate::new(Self::SUBDIVISIONS);
    let water_normal = build_water_normal(Planet::NORMAL_MAP_SIZE, &params.water);
    let mut preview = Self {
      template,
      params: params.clone(),
      show_plates_debug: false,
      water_normal,
      water_geo: None,
      water_visible: true,
      stashed_water: None,
      land_albedo: None,
      land_normal: None,
      land_geo: None,
      land_debug_colors: None,
      land_visible: false,
      stashed_land: None,
    };
    preview.rebuild_water(scene, renderer, true);
    preview
  }

  /// Shows or hides the `S=5` water icosphere, stashing its detached [`Group`]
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

  /// Shows or hides the `S=5` terrain icosphere, building its textures and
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
    let water_norm_dirty = next.water.normal != self.params.water.normal
      || next.water.normal_strength != self.params.water.normal_strength;

    let debug_changed = show_plates_debug != self.show_plates_debug;
    let land_changed = next.terrain != self.params.terrain || debug_changed;
    let tectonics_dirty = next.terrain.tectonics != self.params.terrain.tectonics;
    let land_disp_dirty = tectonics_dirty
      || next.terrain.displacement != self.params.terrain.displacement
      || next.terrain.displacement_amp != self.params.terrain.displacement_amp;
    let land_surface_dirty = next.terrain.palette != self.params.terrain.palette
      || next.terrain.roughness_blend != self.params.terrain.roughness_blend
      || next.terrain.metallic_blend != self.params.terrain.metallic_blend;
    let albedo_dirty = next.terrain.albedo_noise != self.params.terrain.albedo_noise
      || next.terrain.albedo_strength != self.params.terrain.albedo_strength;
    let land_norm_dirty = next.terrain.normal != self.params.terrain.normal
      || next.terrain.normal_strength != self.params.terrain.normal_strength;

    self.params = next.clone();
    self.show_plates_debug = show_plates_debug;

    if water_changed {
      if water_norm_dirty {
        self.water_normal = build_water_normal(Planet::NORMAL_MAP_SIZE, &self.params.water);
      }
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
      if land_norm_dirty && self.land_normal.is_some() {
        self.land_normal = Some(build_land_normal(Planet::NORMAL_MAP_SIZE, &self.params.terrain));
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
          let stops = TerrainSampler::build_stops(&t.palette);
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

  /// Removes both `S=5` preview spheres from `scene` and converts this preview
  /// into a gameplay quadtree [`Planet`], reusing all already-baked textures.
  pub fn into_planet(mut self, scene: &mut Scene) -> Planet {
    let _ = scene.take_group(Self::LAND_NODE);
    let _ = scene.take_group(Self::WATER_NODE);
    self.ensure_land_textures();
    Planet::from_params_with_textures(
      &self.params,
      self.land_albedo.unwrap(),
      self.land_normal.unwrap(),
      self.water_normal,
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
    if self.land_normal.is_none() {
      self.land_normal = Some(build_land_normal(Planet::NORMAL_MAP_SIZE, t));
    }
  }

  fn rebuild_land(&mut self, scene: &mut Scene, renderer: &Renderer, resample_geo: bool) {
    let _ = scene.take_group(Self::LAND_NODE);
    let t = &self.params.terrain;
    let mut cached_sampler: Option<TerrainSampler> = None;
    if resample_geo || self.land_geo.is_none() {
      let sampler = TerrainSampler::from_params(t);
      self.land_geo = Some(self.template.sample(&sampler));
      if self.show_plates_debug {
        self.land_debug_colors = Some(self.template.sample_debug_colors(&sampler));
      }
      cached_sampler = Some(sampler);
    }
    if self.show_plates_debug && self.land_debug_colors.is_none() {
      let sampler = cached_sampler.unwrap_or_else(|| TerrainSampler::from_params(t));
      self.land_debug_colors = Some(self.template.sample_debug_colors(&sampler));
    }
    let (geo, biome_colors, pbr) = self.land_geo.as_ref().unwrap();
    let active_colors = if self.show_plates_debug {
      self.land_debug_colors.as_ref().unwrap()
    } else {
      biome_colors
    };
    let uvs = self.template.scaled_uvs(t.uv_scale);
    let flat = t
      .flat_shading
      .then(|| flatten_mesh(geo, active_colors, pbr, &uvs));
    let (mesh_geo, mesh_colors, mesh_pbr, mesh_uvs) = match &flat {
      Some((g, c, p, u)) => (g, c.clone(), p.clone(), u.clone()),
      None => (geo, active_colors.clone(), pbr.clone(), uvs),
    };
    // Keep the debug plate view matte and free of micro-normal glare so
    // glossy snowcap roughness does not wash plate colors out to white.
    let (final_pbr, final_normal_scale) = if self.show_plates_debug {
      (vec![[0.92, 0.0]; mesh_pbr.len()], 0.0)
    } else {
      (mesh_pbr, t.normal_scale)
    };
    let mut material = Material::vertex_color(mesh_colors)
      .with_vertex_pbr(final_pbr)
      .with_uvs(mesh_uvs)
      .with_normal_texture(self.land_normal.as_ref().unwrap().clone(), final_normal_scale)
      .with_metallic(1.0)
      .with_roughness(1.0)
      .with_triplanar(t.uv_scale / Planet::RADIUS);
    if !self.show_plates_debug {
      material = material.with_base_color_texture(self.land_albedo.as_ref().unwrap().clone());
    }
    let mesh = Mesh::new_solid(renderer, mesh_geo, &material);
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
    let (geo, colors, pbr) = self.water_geo.as_ref().unwrap();
    let uvs = self.template.scaled_uvs(w.uv_scale);
    let flat = w.flat_shading.then(|| flatten_mesh(geo, colors, pbr, &uvs));
    let (mesh_geo, mesh_colors, mesh_uvs) = match &flat {
      Some((g, c, _, u)) => (g, c.clone(), u.clone()),
      None => (geo, colors.clone(), uvs),
    };
    let material = Material::vertex_color(mesh_colors)
      .with_uvs(mesh_uvs)
      .with_normal_texture(self.water_normal.clone(), w.normal_scale)
      .with_metallic(0.)
      .with_roughness(w.roughness)
      .with_alpha(w.alpha)
      .with_double_sided(true)
      .with_triplanar(w.uv_scale / Planet::RADIUS);
    let mesh = Mesh::new_solid(renderer, mesh_geo, &material);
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
  /// Shared tileable tangent-space normal map derived from micro-displacement noise.
  normal_map: TextureSource,
  /// Tangent-space normal map XY perturbation strength.
  normal_scale: f32,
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
      .with_normal_texture(config.normal_map.clone(), config.normal_scale)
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
///   seam skirts, refining down to ~4.1 m triangles near the camera/player/shuttle.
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
  /// Resolution of the tileable procedural normal, albedo, and roughness maps.
  const NORMAL_MAP_SIZE: u32 = 128;

  /// Builds the static environment [`Group`] (`"skybox"`, `"sun"`, `"ambient"`).
  ///
  /// # Errors
  /// If a skybox image load fails.
  pub async fn new_environment(renderer: &Renderer) -> Result<Group, JsValue> {
    let sun = Group::new("sun").with_light(Sun::new(
      vector![-0.4, -1., -0.6],
      Color::rgb(1., 0.95, 0.85),
      3.,
    ));
    let ambient = Group::new("ambient").with_light(Ambient::new(Color::rgb(0.6, 0.7, 1.), 0.05));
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
      Ambient::new(Color::rgb(0.65, 0.75, 0.95), 0.22)
    } else {
      Ambient::new(Color::rgb(0.6, 0.7, 1.0), 0.05)
    };
    let _ = scene.add_group(Group::new("ambient").with_light(light));
  }

  /// Builds the full-resolution dual-layer [`Planet`] quadtree controller from
  /// `params` and pre-baked procedural textures (reused from [`PlanetPreview`]
  /// on launch).
  fn from_params_with_textures(
    params: &PlanetParams,
    land_albedo_map: TextureSource,
    land_normal_map: TextureSource,
    water_normal_map: TextureSource,
  ) -> Self {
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
        albedo_map: Some(land_albedo_map),
        normal_map: land_normal_map,
        normal_scale: t.normal_scale,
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
        normal_map: water_normal_map,
        normal_scale: w.normal_scale,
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
  fn preview_sphere_has_five_subdivision_icosphere_triangle_count() {
    let params = PlanetParams::default();
    let template = PreviewSphereTemplate::new(PlanetPreview::SUBDIVISIONS);
    let land = TerrainSampler::from_params(&params.terrain);
    let (geo, colors, pbr) = template.sample(&land);
    assert_eq!(pbr.len(), geo.vertices.len());
    let uvs = template.scaled_uvs(params.terrain.uv_scale);
    assert_eq!(geo.indices.len(), 20 * 1024 * 3);
    assert_eq!(geo.vertices.len(), 20 * 561);
    assert_eq!(colors.len(), geo.vertices.len());
    assert_eq!(uvs.len(), geo.vertices.len());
  }

  #[test]
  fn generated_normal_map_has_unit_outward_normals_and_variation() {
    let TextureSource::Rgba {
      width,
      height,
      pixels,
    } = generate_normal_map(
      32,
      &NoiseParams {
        seed: 200,
        size: 32.0,
        details: 4,
        persistence: 0.7,
      },
      3.0,
    )
    else {
      panic!("expected Rgba normal map");
    };
    assert_eq!(width, 32);
    assert_eq!(height, 32);
    assert_eq!(pixels.len(), 32 * 32 * 4);
    let mut max_xy = 0f32;
    for px in pixels.chunks_exact(4) {
      let nx = px[0] as f32 / 255. * 2. - 1.;
      let ny = px[1] as f32 / 255. * 2. - 1.;
      let nz = px[2] as f32 / 255. * 2. - 1.;
      let len = (nx * nx + ny * ny + nz * nz).sqrt();
      assert!((len - 1.0).abs() < 0.03, "normal not unit length: {len}");
      assert!(nz > 0.2, "tangent-space normal should point outward (+Z), got {nz}");
      assert_eq!(px[3], 255);
      max_xy = max_xy.max(nx.abs()).max(ny.abs());
    }
    assert!(max_xy > 0.05, "normal map should contain non-flat slope variation");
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
    // Mid-band point 25% of the way from Highland (35%, rough 0.65, metal 0.36)
    // toward Snowcap (50%, rough 0.04, metal 0.12): altitude = 35 + 0.25 * 15 = 38.75%.
    let alt = 38.75;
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
  fn terrain_and_water_params_json_maps_roundtrip() {
    use std::collections::BTreeMap;
    let mut terrain_map = BTreeMap::new();
    let mut t = TerrainParams::default();
    t.displacement = NoiseParams {
      seed: 42,
      size: 32.0,
      details: 6,
      persistence: 0.75,
    };
    t.normal.size = 16.0;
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
    w.normal_scale = 0.45;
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
    let dummy_normal = TextureSource::Rgba {
      width: 1,
      height: 1,
      pixels: Rc::from([128, 128, 255, 255]),
    };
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
          normal_map: dummy_normal.clone(),
          normal_scale: params.terrain.normal_scale,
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
          normal_map: dummy_normal,
          normal_scale: params.water.normal_scale,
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
  fn continental_crust_is_decoupled_from_voronoi_plate_boundaries() {
    let mut params = TerrainParams::default();
    params.tectonics.plate_count = 6;
    params.tectonics.land_ratio = 0.45;
    let sampler = TerrainSampler::from_params(&params);
    let template = PreviewSphereTemplate::new(3);

    // Track min/max crustal thickness per plate: at least one plate should span
    // both continental (> 0) and oceanic (< 0) crust (passive margin inside a plate).
    let mut min_crust = vec![f32::INFINITY; params.tectonics.plate_count];
    let mut max_crust = vec![f32::NEG_INFINITY; params.tectonics.plate_count];
    for &dir in &template.dirs {
      let tf = sampler.eval_tectonic_field(dir);
      let c = sampler.crust_at(dir);
      min_crust[tf.primary_plate] = min_crust[tf.primary_plate].min(c);
      max_crust[tf.primary_plate] = max_crust[tf.primary_plate].max(c);
    }
    let mixed_plates = (0..params.tectonics.plate_count)
      .filter(|&i| min_crust[i] < -0.05 && max_crust[i] > 0.05)
      .count();
    assert!(
      mixed_plates >= 1,
      "expected at least one plate to host both continental and oceanic crust (passive margin), min={min_crust:?}, max={max_crust:?}"
    );

    // Higher `land_ratio` must increase the fraction of continental crust on the sphere.
    let mut low = params.clone();
    low.tectonics.land_ratio = 0.15;
    let mut high = params;
    high.tectonics.land_ratio = 0.85;
    let s_low = TerrainSampler::from_params(&low);
    let s_high = TerrainSampler::from_params(&high);
    let land_low = template.dirs.iter().filter(|&&d| s_low.crust_at(d) > 0.0).count();
    let land_high = template.dirs.iter().filter(|&&d| s_high.crust_at(d) > 0.0).count();
    assert!(
      land_high > land_low,
      "higher land_ratio should produce more continental crust ({land_high} vs {land_low})"
    );
  }

  fn two_plate_sampler(
    p0_land: bool,
    p0_offset: f32,
    p0_spin: Vector3<f32>,
    p1_land: bool,
    p1_offset: f32,
    p1_spin: Vector3<f32>,
  ) -> TerrainSampler {
    let mut params = TerrainParams::default();
    params.tectonics.warp_strength = 0.0;
    params.tectonics.interior_amp = 0.0;
    params.tectonics.boundary_width = 0.25;
    params.tectonics.mountain_height = 0.75;
    params.tectonics.rift_depth = 0.45;
    params.tectonics.flatness = 0.55;
    params.displacement.size = 37.0;
    let plates = vec![
      Plate {
        id: 0,
        center: Vector3::x(),
        elev_offset: p0_offset,
        spin_axis: p0_spin,
        land_debug_color: [0.3, 0.5, 0.2],
        ocean_debug_color: [0.1, 0.3, 0.5],
        crust_override: Some(if p0_land { 0.5 } else { -0.5 }),
      },
      Plate {
        id: 1,
        center: -Vector3::x(),
        elev_offset: p1_offset,
        spin_axis: p1_spin,
        land_debug_color: [0.4, 0.5, 0.25],
        ocean_debug_color: [0.12, 0.35, 0.55],
        crust_override: Some(if p1_land { 0.5 } else { -0.5 }),
      },
    ];
    TerrainSampler::from_params_and_plates(&params, plates)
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
  fn plate_based_flattening_reduces_interior_height_variance() {
    let mut p_rough = TerrainParams::default();
    p_rough.tectonics.warp_strength = 0.0;
    p_rough.tectonics.interior_amp = 0.30;
    p_rough.tectonics.flatness = 0.0;
    p_rough.tectonics.boundary_width = 0.10;

    let mut p_flat = p_rough.clone();
    p_flat.tectonics.flatness = 0.9;

    // Two antipodal plates so the hemisphere cap around +X is pure plate interior.
    let plates = vec![
      Plate {
        id: 0,
        center: Vector3::x(),
        elev_offset: 0.0,
        spin_axis: Vector3::y() * 0.5,
        land_debug_color: [0.3, 0.5, 0.2],
        ocean_debug_color: [0.1, 0.3, 0.5],
        crust_override: Some(0.5),
      },
      Plate {
        id: 1,
        center: -Vector3::x(),
        elev_offset: 0.0,
        spin_axis: -Vector3::y() * 0.5,
        land_debug_color: [0.4, 0.5, 0.25],
        ocean_debug_color: [0.12, 0.35, 0.55],
        crust_override: Some(-0.5),
      },
    ];
    let s_rough = TerrainSampler::from_params_and_plates(&p_rough, plates.clone());
    let s_flat = TerrainSampler::from_params_and_plates(&p_flat, plates);

    let variance = |sampler: &TerrainSampler| -> f32 {
      let mut vals = Vec::new();
      for iy in -6..=6 {
        for iz in -6..=6 {
          let dir = Vector3::new(1.0, iy as f32 * 0.06, iz as f32 * 0.06).normalize();
          vals.push(sampler.evaluate_height(dir));
        }
      }
      let mean = vals.iter().sum::<f32>() / vals.len() as f32;
      vals.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / vals.len() as f32
    };

    let var_rough = variance(&s_rough);
    let var_flat = variance(&s_flat);
    assert!(
      var_rough > 1e-4 && var_flat < var_rough * 0.35,
      "flatness=0.9 variance ({var_flat}) should be much smaller than flatness=0.0 ({var_rough})"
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
    assert!(c_conv[0] > 0.8 && c_conv[0] > c_conv[2] + 0.5, "convergent seam should be red: {c_conv:?}");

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
      c_div[2] > 0.8 && c_div[1] > 0.55 && c_div[0] < 0.2,
      "divergent seam should be cyan: {c_div:?}"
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
      c_trans[0] > 0.8 && c_trans[1] > 0.65 && c_trans[2] < 0.2,
      "transform seam should be yellow: {c_trans:?}"
    );
  }

  #[test]
  fn legacy_terrain_json_without_tectonics_deserializes_with_defaults() {
    let legacy_json = r#"{"displacement_amp": 0.15, "flat_shading": true}"#;
    let decoded: TerrainParams = serde_json::from_str(legacy_json).unwrap();
    assert_eq!(decoded.displacement_amp, 0.15);
    assert!(decoded.flat_shading);
    assert_eq!(decoded.tectonics, TectonicParams::default());
  }
}
