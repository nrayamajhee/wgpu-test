//! Planet generation, environment lighting, and geodesic quadtree rendering.
//!
//! Provides the static environment builder ([`Planet::new_environment`]),
//! procedural terrain and water configuration ([`PlanetParams`]), the World
//! Builder [`PlanetPreview`], and gameplay [`Planet`] — two 20-root geodesic
//! triangle quadtree layers (solid terrain with colliders and translucent PBR
//! water) plus grass and ground-color maps.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

use genmesh::generators::IcoSphere;
use nalgebra::{Matrix3, Point3, Similarity3, Translation3, UnitQuaternion, Vector3};
use noise::{Fbm, MultiFractal, NoiseFn, OpenSimplex, SuperSimplex};
use rapier3d::geometry::{Collider, ColliderBuilder, Group as CollisionGroup, InteractionGroups};
use serde::{Deserialize, Serialize};
use wasm_bindgen::JsValue;

use super::climate::{Climate, ClimateParams, Conditions};
use super::Backdrop;
use crate::lights::Sun;
use crate::renderer::{
  GRASS_REACH, bounding_sphere, interleave_pbr, Color, Floats, Geometry, Indices, Material, Mesh, ProceduralBump, Renderer,
  TextureSource, Underwater,
};
use crate::scene::{Group, Scene};

mod color_map;
mod earth;
mod earth_tiles;
mod earth_waters;
mod grading;
mod grass;
mod jobs;
mod lod;
mod open_sea;
mod surroundings;
mod underfoot;
pub use earth::{EarthParams, TerrainSource};
pub use jobs::{run_leaf_worker, worker_memory};
pub use lod::LodParams;
pub use underfoot::Underfoot;
use color_map::{ColorMap, Painted};
use earth::{Earth, TileId};
use earth_tiles::Broker;
pub use grading::{Grading, Plot};
pub use grass::{Clearing, Vegetation};
use grass::GrassField;
use jobs::LeafWorkers;
use lod::LodRule;
use open_sea::OpenSea;
use surroundings::{Land, Surroundings};

/// Reusable fBm noise configuration (`seed`, `size`, `details`, `persistence`,
/// `lacunarity`) shared across terrain ridges, biome borders, water waves,
/// albedo maps, and procedural bump.
///
/// - `size` (cell size): larger values widen the gradient spacing (coarser
///   features); smaller values yield finer detail. Powers of 2 align cleanly
///   with power-of-2 texture resolutions.
/// - `details` (`octaves`): number of fBm octaves (`1..=16`), each additional
///   octave multiplying frequency by `lacunarity` to add finer-scale layers.
/// - `persistence`: amplitude multiplier per octave (`0.0..=1.0`, passed
///   directly to [`MultiFractal::set_persistence`]). Higher values keep finer
///   octaves stronger for a rougher look.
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

  /// Largest cell `size` for noise evaluated on the planet sphere: features
  /// about as large as the planet's circumference (~425 km).
  pub const MAX_PLANET_SIZE: f64 = 640.0;

  /// Approximate surface feature size in metres of planet-sphere noise with cell `size`.
  pub fn planet_feature_m(size: f64) -> f64 {
    size / SPHERE_NOISE_SPAN * Planet::RADIUS as f64
  }

  /// Builds a configured [`Fbm<OpenSimplex>`] and its amplitude normalization
  /// divisor for a domain of `domain_span` units (e.g., `128.0` for albedo map
  /// texels or `96.0` for 3D unit-sphere wave displacement).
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

/// What a kind of ground looks like.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Finish {
  /// sRGB color (`[r, g, b]`, `0..=255`).
  pub color: [u8; 3],
  /// PBR roughness (`0.04` glossy .. `1.0` diffuse). Ground is no metal:
  /// metallic is 0 everywhere (an older save's `metallic` is ignored).
  pub roughness: f32,
}

impl Default for Finish {
  fn default() -> Self {
    Self { color: [128, 128, 128], roughness: 0.6 }
  }
}

impl Finish {
  /// Its color, linear.
  pub fn linear(&self) -> [f32; 3] {
    srgb_u8_to_linear(self.color)
  }
}

/// A kind of ground found where the land has a certain shape. See [`Biomes`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Biome {
  /// Elevation (`-100..=100`% of displacement strength, `0` = sea level) it
  /// begins at or, for [`Biomes::cliff_face`], steepness (degrees).
  #[serde(alias = "altitude")]
  pub start: f32,
  /// Surface color and roughness.
  #[serde(flatten)]
  pub finish: Finish,
}

/// A kind of ground found where the [`Climate`] suits it: its place on a map of
/// temperature and rain, on which every spot of land takes the nearest one.
/// See [`Biomes`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClimateBiome {
  /// Yearly mean temperature (°C) it's most at home in.
  pub temperature: f32,
  /// Rain and snow (mm per year) it's most at home in.
  pub precipitation: f32,
  /// Surface color and roughness.
  #[serde(flatten)]
  pub finish: Finish,
}

/// Approximate sRGB `0..=255` to linear `0.0..=1.0` conversion (gamma 2.2).
fn srgb_u8_to_linear(rgb: [u8; 3]) -> [f32; 3] {
  rgb.map(|c| (c as f32 / 255.0).powf(2.2))
}

/// The land's biomes.
///
/// - **By the shape of the land:** the seabed and the beach by elevation, the
///   cliff face wherever the ground above the sea is too steep for the others,
///   and bare rock ([`Self::highland`]) instead of tundra up in the mountains.
/// - **By climate:** all the rest of the land. Each has its place on a map of
///   temperature and rain, and the ground takes the nearest one (see
///   [`ClimateBiome`]).
///
/// Colors are those of the ground seen from some way off, where leaves, shadows
/// and soil blend into one: darker than any of them up close. They are divided by
/// the default albedo map's mean (`0.733` linear, see
/// [`TerrainParams::albedo_strength`]), so the rendered surface lands on the real
/// value. The seabed is pre-darkened by the water column above it: the shallow
/// shelf is sand, slightly darkened under the water (kept sandy rather than
/// turquoise so coasts don't glow), the deep seabed fully absorbed (= the water's
/// own color). All are dielectric (metallic 0, as all ground is) and rough, as natural ground is;
/// damp shore sand and snow a little less so. See the *Realistic defaults*
/// section of the book's *Terrain Generation* chapter.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Biomes {
  /// Deep abyssal seabed.
  pub ocean_deep: Biome,
  /// Shallow submerged shelf.
  pub underwater: Biome,
  /// Beach and intertidal shore.
  pub shoreline: Biome,
  /// Elevation (% of displacement strength) where the beach ends and the
  /// climate's biomes begin.
  pub inland: f32,
  /// Bare rock: what's left of the tundra above this elevation.
  pub highland: Biome,
  /// Exposed rock wherever land above sea level exceeds `cliff_face.start` degrees.
  pub cliff_face: Biome,

  /// Hot, wet tropical forest.
  pub rainforest: ClimateBiome,
  /// Warm, seasonally dry grassland and woodland.
  pub savanna: ClimateBiome,
  /// Arid sand and rock.
  pub desert: ClimateBiome,
  /// Temperate plains and steppe.
  pub grassland: ClimateBiome,
  /// Temperate woodland.
  pub forest: ClimateBiome,
  /// Cold boreal conifer forest.
  pub taiga: ClimateBiome,
  /// Sub-polar moss and scrub.
  pub tundra: ClimateBiome,
  /// Snow that never melts.
  pub snowcap: ClimateBiome,
}

impl Biomes {
  /// Names, in the order of [`Self::by_shape`].
  pub const SHAPE_NAMES: [&'static str; 5] = ["Ocean Deep", "Underwater", "Shoreline", "Highland", "Cliff Face"];
  /// How many of those are the seabed and the beach: the first ones.
  const BY_DEPTH: usize = 3;
  /// Names, in the order of [`Self::by_climate`].
  pub const CLIMATE_NAMES: [&'static str; 8] =
    ["Rainforest", "Savanna", "Desert", "Grassland", "Forest", "Taiga", "Tundra", "Snow"];
  /// How thick grass grows in each by default ([`Vegetation::thickness`]), in the order of [`Self::by_climate`]:
  /// carpets of it on grassland and savanna, tufts under the trees of the
  /// forests (the trees will have the rest), little in the desert, short and
  /// sparse on the tundra, none in the snow. Bare rock, cliffs, beaches and
  /// the seabed have none.
  pub const GRASS: [f32; 8] = [0.45, 0.9, 0.04, 1.0, 0.5, 0.35, 0.4, 0.0];
  /// Index of [`Self::tundra`] in [`Self::by_climate`].
  const TUNDRA: usize = 6;
  /// Index of [`Self::snowcap`] in [`Self::by_climate`].
  const SNOW: usize = 7;

  /// Shape-driven biomes in [`Self::SHAPE_NAMES`] order.
  pub fn by_shape(&self) -> [&Biome; 5] {
    [&self.ocean_deep, &self.underwater, &self.shoreline, &self.highland, &self.cliff_face]
  }

  /// Mutable shape-driven biomes in [`Self::SHAPE_NAMES`] order.
  pub fn by_shape_mut(&mut self) -> [&mut Biome; 5] {
    [&mut self.ocean_deep, &mut self.underwater, &mut self.shoreline, &mut self.highland, &mut self.cliff_face]
  }

  /// Climate-driven biomes in [`Self::CLIMATE_NAMES`] order.
  pub fn by_climate(&self) -> [&ClimateBiome; 8] {
    [
      &self.rainforest,
      &self.savanna,
      &self.desert,
      &self.grassland,
      &self.forest,
      &self.taiga,
      &self.tundra,
      &self.snowcap,
    ]
  }

  /// Mutable climate-driven biomes in [`Self::CLIMATE_NAMES`] order.
  pub fn by_climate_mut(&mut self) -> [&mut ClimateBiome; 8] {
    [
      &mut self.rainforest,
      &mut self.savanna,
      &mut self.desert,
      &mut self.grassland,
      &mut self.forest,
      &mut self.taiga,
      &mut self.tundra,
      &mut self.snowcap,
    ]
  }

  /// Name and finish of every biome.
  pub fn finishes(&self) -> impl Iterator<Item = (&'static str, &Finish)> {
    let shape = Self::SHAPE_NAMES.into_iter().zip(self.by_shape().map(|b| &b.finish));
    shape.chain(Self::CLIMATE_NAMES.into_iter().zip(self.by_climate().map(|b| &b.finish)))
  }

  /// The finishes, in the order of [`Self::finishes`].
  pub fn finishes_mut(&mut self) -> impl Iterator<Item = &mut Finish> {
    let Self {
      ocean_deep, underwater, shoreline, inland: _, highland, cliff_face,
      rainforest, savanna, desert, grassland, forest, taiga, tundra, snowcap,
    } = self;
    let shape = [ocean_deep, underwater, shoreline, highland, cliff_face].map(|b| &mut b.finish);
    let climate = [rainforest, savanna, desert, grassland, forest, taiga, tundra, snowcap].map(|b| &mut b.finish);
    shape.into_iter().chain(climate)
  }

  /// Takes over what can be kept of the biomes in `raw`, saved before the climate
  /// decided where they are: there was one green, rock above it and snow above
  /// that, all by elevation. Colors and starts that had been changed stay. The
  /// snow now lies where it's cold, whatever elevation it began at.
  fn migrate(&mut self, raw: &serde_json::Value) {
    // Former defaults.
    const GREENS: [[u8; 3]; 2] = [[62, 106, 48], [42, 92, 46]];
    const ROCKS: [([u8; 3], &[f32]); 2] = [([148, 141, 135], &[66.]), ([118, 108, 98], &[20., 35.])];
    const CLIFF: [u8; 3] = [126, 117, 107];
    const BEACH: f32 = 8.;
    let defaults = Self::default();
    let before: [Biome; 7] = if let Some(list) = raw.get("palette").and_then(serde_json::Value::as_array) {
      let stop = |i: usize| list.get(i).and_then(|stop| Biome::deserialize(stop).ok()).unwrap_or_default();
      let mut before = [0, 1, 2, 3, 4, 5, 0].map(stop);
      before[6] = defaults.cliff_face;
      before
    } else if let Some(old) = raw.get("biomes").filter(|old| old.get("green").is_some()) {
      ["ocean_deep", "underwater", "shoreline", "green", "highland", "snowcap", "cliff_face"]
        .map(|name| old.get(name).and_then(|biome| Biome::deserialize(biome).ok()).unwrap_or_default())
    } else {
      return;
    };
    let [ocean_deep, underwater, shoreline, green, highland, snow, cliff] = before;
    *self = Self { ocean_deep, underwater, shoreline, ..defaults };
    if green.start != BEACH {
      self.inland = green.start;
    }
    if !GREENS.contains(&green.finish.color) {
      // Someone chose this: it's what grows here, wherever anything does.
      for biome in [&mut self.rainforest, &mut self.savanna, &mut self.grassland, &mut self.forest, &mut self.taiga] {
        biome.finish = green.finish;
      }
    }
    if !ROCKS.iter().any(|(color, _)| *color == highland.finish.color) {
      self.highland.finish = highland.finish;
    }
    if !ROCKS.iter().any(|(_, starts)| starts.contains(&highland.start)) {
      self.highland.start = highland.start;
    }
    self.snowcap.finish = snow.finish;
    self.cliff_face.start = cliff.start;
    if cliff.finish.color != CLIFF {
      self.cliff_face.finish = cliff.finish;
    }
  }
}

impl Default for Biomes {
  fn default() -> Self {
    let finish = |color, roughness| Finish { color, roughness };
    let shape = |start, color, roughness| Biome { start, finish: finish(color, roughness) };
    let climate = |temperature, precipitation, color, roughness| ClimateBiome {
      temperature,
      precipitation,
      finish: finish(color, roughness),
    };
    Self {
      ocean_deep: shape(-25., [29, 61, 84], 0.95),
      underwater: shape(-3., [128, 120, 92], 0.9),
      shoreline: shape(0., [194, 182, 159], 0.75),
      inland: 4.,
      highland: shape(20., [104, 98, 90], 0.85),
      // Loose soil slides off anything steeper than about 35°.
      cliff_face: shape(38., [88, 81, 75], 0.85),

      // Where each kind of land is found on Earth.
      rainforest: climate(26., 2_400., [26, 58, 20], 0.9),
      savanna: climate(24., 1_100., [114, 104, 50], 0.9),
      desert: climate(20., 50., [170, 130, 82], 0.9),
      grassland: climate(10., 450., [94, 104, 48], 0.9),
      forest: climate(11., 1_100., [44, 76, 30], 0.9),
      taiga: climate(0., 600., [38, 60, 36], 0.9),
      tundra: climate(-7., 300., [106, 100, 76], 0.9),
      snowcap: climate(-19., 150., [255, 255, 255], 0.5),
    }
  }
}

/// Spherical tectonic terrain parameters, in two tiers (the second builds on
/// the first):
///
/// 1. **Plate boundaries** — spherical Voronoi plate layout and its domain-warped
///    boundary mask (`seed`, `plate_count`, `land_ratio`, `edge_twist`,
///    `boundary_width`). The mask decides *where* ridges, rifts, trenches, and
///    mid-ocean ridges form. Each plate also tilts from edge to edge by
///    boundary type (`tilt`, see [`TerrainSampler::edge_offset`]).
/// 2. **Boundary noise** — OpenSimplex noise applied only inside that mask,
///    relative to the planet's displacement strength (`ridge`,
///    `mountain_height`, `rift_depth`): ridged multifractal noise for the
///    mountains (convergent belts and arcs; see [`Ridges`]).
///    Rifts and trenches get their depth from the distance to the boundary
///    instead, and noise only bends and roughens them (see [`Rifts`]). One
///    domain warp bends both. Mid-ocean ridges are smooth swells with a crack along
///    them, and small hills cover the ocean floor (see [`SeaFloor`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TectonicParams {
  // --- Tier 1: Plate Boundaries (Voronoi mask) ---
  /// Deterministic seed controlling plate centers, land/ocean shuffle, and Euler spin axes.
  pub seed: u32,
  /// Number of spherical Voronoi tectonic plates (`4..=64`).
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

  // --- Tier 2: Boundary noise (OpenSimplex inside the boundary mask) ---
  /// Mountain noise (`Seed`, `Size` = the spacing of the largest
  /// ridges, `Details`, `Persistence`, `Lacunarity`).
  pub ridge: NoiseParams,
  /// How strongly the boundary noise shapes the belts (`0.0..=`[`Self::MAX_CONTRAST`]):
  /// `0.0` keeps a quarter of the uplift where the noise is lowest, while higher
  /// values push valleys down toward the belt's foot and stretch peaks higher.
  /// Saves from before this setting load as `0.0`, so their terrain is unchanged.
  #[serde(default)]
  pub ridge_contrast: f32,
  /// Height of mountain belts, volcanic arcs, and mid-ocean ridges (`0.0..=1.0`).
  pub mountain_height: f32,
  /// Depth of rifts and trenches along their middle (`0.0..=1.0`), where the
  /// plates part or collide at full speed.
  pub rift_depth: f32,
  /// How sharp mountain crests are (`0.0` rounded .. `1.0` knife-edged).
  pub sharpness: f32,
  /// Plain noise over the mountains and the walls of rifts, breaking up their
  /// smooth slopes and clean crests (`0.0` none .. `1.0` rugged).
  pub roughness: f32,
  /// How far ridges are bent, so they curve and fork, and rifts and trenches,
  /// so they wind (`0.0` straight .. `1.0` about a ridge spacing).
  pub warp: f32,
  /// Steps the walls of rifts on land come down in, as ledges along the valley
  /// (`0` smooth .. [`Self::MAX_TERRACES`]). The valley is as deep with any number.
  pub terraces: u32,

  // --- Ocean floor ---
  /// Spacing of the hills on the ocean floor across their length, in the units of
  /// [`NoiseParams::size`].
  pub hill_size: f64,
  /// How high these hills are (`0.0` none .. [`Self::MAX_HILL_HEIGHT`]), as a share
  /// of the displacement strength.
  pub hill_height: f32,
}

impl TectonicParams {
  /// Most that [`Self::ridge_contrast`] can be.
  pub const MAX_CONTRAST: f32 = 5.0;
  /// Most that [`Self::terraces`] can be.
  pub const MAX_TERRACES: u32 = 8;
  /// Most that [`Self::hill_size`] can be.
  pub const MAX_HILL_SIZE: f64 = 12.0;
  /// Most that [`Self::hill_height`] can be.
  pub const MAX_HILL_HEIGHT: f32 = 0.4;
  /// Default mountain noise: ~860 m cells (ridges roughly 300–600 m
  /// apart), branching down to ~7 m over 8 octaves.
  const RIDGES: NoiseParams = NoiseParams { seed: 1, size: 1.3, details: 8, persistence: 0.5, lacunarity: 2.0 };
  /// Default [`Self::ridge_contrast`].
  const CONTRAST: f32 = 1.7;
  /// Former default mountain noise before the erosion filter gave way to ridged
  /// noise: smooth hills for it to carve.
  const ERODED_RIDGES: NoiseParams = NoiseParams { seed: 1, size: 4.5, details: 3, persistence: 0.2, lacunarity: 2.0 };
  /// Former default [`Self::ridge_contrast`] paired with [`Self::ERODED_RIDGES`].
  const ERODED_CONTRAST: f32 = 4.0;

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
  /// 32 plates, half continental, with moderately twisted edges, wide boundary
  /// belts, half tilt, and sharp, rough ridges whose trenches go deeper than
  /// peaks rise (keeping peaks clear of the soft height limit). The Earth-fitted
  /// alternative is checked by the `earth_fitted_terrain_matches_earth_hypsometry`
  /// test.
  fn default() -> Self {
    Self {
      seed: 34,
      plate_count: 32,
      land_ratio: 0.5,
      edge_twist: 0.4,
      tilt: 0.5,
      boundary_width: 0.16,

      ridge: Self::RIDGES,
      ridge_contrast: Self::CONTRAST,
      // Low enough that peaks stay clear of the height limit, which flattens
      // them, and high ground stays rare.
      mountain_height: 0.25,
      // Earth's trenches go deeper than its peaks go high. Not 1: this also
      // carves the rifts on land, which on Earth are shallow.
      rift_depth: 0.6,
      sharpness: 0.8,
      roughness: 0.8,
      warp: 0.5,
      terraces: 4,

      // Hills about 1.7 km apart and 30 m high, gentle enough to drive over.
      hill_size: 2.5,
      hill_height: 0.2,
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
  /// Smallest noise `size` (about 7 cm features).
  pub const MIN_SIZE: f64 = 0.0001;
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
      // Sub-mesh ground detail: ~10 m cells down to ~8 cm over 8 octaves,
      // ~7° RMS slope (`0.24 × 0.494`).
      noise: NoiseParams {
        seed: 100,
        size: 0.015,
        details: 8,
        persistence: 0.5,
        lacunarity: 2.0,
      },
      strength: 0.24,
    }
  }
}

/// Land configuration. Relief spans `±displacement_amp × `[`Planet::RADIUS`]
/// metres; mountain and rift amplitudes are relative within it and biome stops
/// are percentages of it. Presets saved in older formats are converted on load
/// (see [`TerrainParams::migrate`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(remote = "Self", default)]
pub struct TerrainParams {
  /// How grass grows on it.
  #[serde(default)]
  pub vegetation: Vegetation,

  // --- Spherical Tectonics (boundaries → ridges) ---
  /// Two-tier terrain shape: Voronoi boundary mask and boundary ridges.
  pub tectonics: TectonicParams,

  // --- The real Earth, instead of the two above and below ---
  /// Where the shape comes from. The settings of the other source stay as they were.
  pub source: TerrainSource,
  /// Its shape if it's the real Earth.
  pub earth: EarthParams,

  // --- Displacement ---
  /// Terrain displacement strength (fraction of [`Planet::RADIUS`]): the
  /// highest peak and deepest trench the relief can reach.
  pub displacement_amp: f64,
  /// Uses faceted per-triangle normals when `true`, smooth grid normals when `false`.
  pub flat_shading: bool,

  // --- Normal Map (per-pixel procedural bump) ---
  /// Applies the procedural land bump when `true`; shades with geometric normals only when `false`.
  pub normal_enabled: bool,
  /// Land bump noise and strength.
  pub bump: BumpParams,

  // --- Material: Biomes (color, roughness and metallic of the ground) and the OpenSimplex lighten/darken noise ---
  /// What the ground is made of, by its shape and its climate.
  pub biomes: Biomes,
  /// Noise that the borders between biomes follow, instead of level lines.
  pub border_noise: NoiseParams,
  /// How far the borders wander (`0.0` not at all .. `1.0` about half their own
  /// elevation up or down, and as far as 6 °C or 400 mm of rain go).
  pub border_strength: f32,
  /// How much sand and gravel lies on canyon floors (`0.0` none .. `1.0` covers their floors).
  pub drainage: f32,
  /// Width (% of Strength) of the blend between two kinds of land up a slope, at
  /// the [`Climate`]'s default cooling. The beach ends within this far below
  /// [`Biomes::inland`]. The seabed always fades linearly with depth. Saves from
  /// before this setting load as [`TerrainParams::LINEAR_BANDS`], the softest
  /// there is.
  #[serde(default = "TerrainParams::linear_bands")]
  pub band_transition: f32,
  /// Applies the baked lighten/darken albedo texture over biome colors when `true`.
  pub albedo_enabled: bool,
  /// Albedo lighten/darken [`Fbm<OpenSimplex>`] noise.
  pub albedo_noise: NoiseParams,
  /// Albedo lighten/darken noise strength (`0.0` flat .. `1.0` strong mottling).
  pub albedo_strength: f32,
  /// Land UV tiling density per unit sphere radian (`Planet::RADIUS / tile_size_m`).
  pub uv_scale: f32,

  // --- Material: Per-Biome Roughness Transition Contrast ---
  // (No metallic: natural ground is dielectric. Older saves' `metallic`,
  // `metallic_layered` and `metallic_blend` are ignored.)
  /// Contrast shaping for per-biome roughness transitions (`0.0` smooth linear rolloff .. `1.0` sharp step).
  pub roughness_blend: f32,
  /// Uses per-biome layered roughness when `true`, the single [`Self::roughness`] value when `false`.
  pub roughness_layered: bool,
  /// Uniform roughness (`0.04..=1.0`) applied everywhere when `roughness_layered` is `false`.
  pub roughness: f32,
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
  /// - **Biomes by elevation alone** (with a `green`, or a `palette` of six
  ///   elevation stops): see [`Biomes::migrate`].
  /// - **Eroded mountains** (with `erosion` settings): the mountain noise and
  ///   contrast, if they were the defaults then, become the defaults now.
  /// - **Grass thinned, not bare** (with a `bare` for its vegetation): see
  ///   [`Vegetation::migrate`].
  ///
  /// Strength is then kept within [`Self::STRENGTH`].
  pub fn migrate(&mut self, raw: &serde_json::Value) {
    self.biomes.migrate(raw);
    self.vegetation.migrate(raw);
    let tectonics = raw.get("tectonics");
    let number = |key: &str| tectonics.and_then(|t| t.get(key)).and_then(serde_json::Value::as_f64);
    if tectonics.is_some_and(|t| t.get("erosion").is_some()) {
      // Its smooth hills, made for the erosion filter to carve, would make few,
      // broad ridges.
      let t = &mut self.tectonics;
      if t.ridge == TectonicParams::ERODED_RIDGES {
        t.ridge = TectonicParams::RIDGES;
      }
      if t.ridge_contrast == TectonicParams::ERODED_CONTRAST {
        t.ridge_contrast = TectonicParams::CONTRAST;
      }
    }
    if raw.get("displacement_amp").is_none() {
      if let (Some(mountain_m), Some(rift_m)) = (number("mountain_height"), number("rift_depth")) {
        if mountain_m > 2.0 || rift_m > 2.0 {
          let max_m = mountain_m.max(rift_m);
          self.displacement_amp = max_m / Planet::RADIUS as f64;
          let defaults = TectonicParams::default();
          self.tectonics.mountain_height = defaults.mountain_height;
          self.tectonics.rift_depth = defaults.rift_depth;
          // What isn't a default was in metres too.
          let (b, defaults) = (&mut self.biomes, Biomes::default());
          for (start, default) in [
            (&mut b.ocean_deep.start, None),
            (&mut b.underwater.start, None),
            (&mut b.shoreline.start, None),
            (&mut b.inland, Some(defaults.inland)),
            (&mut b.highland.start, Some(defaults.highland.start)),
          ] {
            if Some(*start) != default {
              *start = (*start as f64 / max_m * 100.0) as f32;
            }
          }
        }
      }
    }
    if let (None, Some(warp)) = (tectonics.and_then(|t| t.get("edge_twist")), number("warp_strength")) {
      self.tectonics.edge_twist = (warp as f32 / TectonicParams::MAX_WARP).clamp(0.0, 1.0);
    }
    self.earth = self.earth.clamped();
    let (lo, hi) = Self::STRENGTH;
    if self.displacement_amp.is_finite() {
      self.displacement_amp = self.displacement_amp.clamp(lo / Planet::RADIUS as f64, hi / Planet::RADIUS as f64);
    } else {
      self.displacement_amp = Self::default().displacement_amp;
    }
  }

  /// Range of the Strength (metres): from 100 m to 2 km, above the cloud tops
  /// (1 km) but well under the top of the air (16 km by default, 3 km at least), which
  /// taller peaks would push the orbit up past.
  pub const STRENGTH: (f64, f64) = (100.0, 2_000.0);

  /// [`Self::band_transition`] wide enough that every band blends across its
  /// whole gap: plain linear interpolation between stops.
  pub const LINEAR_BANDS: f32 = 200.0;

  fn linear_bands() -> f32 {
    Self::LINEAR_BANDS
  }

  /// Height (m) of the highest peak the relief can reach.
  pub fn highest(&self) -> f32 {
    match self.source {
      TerrainSource::Procedural => (self.displacement_amp * Planet::RADIUS as f64) as f32,
      TerrainSource::RealEarth => EarthParams::EVEREST_M * self.earth.clamped().exaggeration,
    }
  }

  /// How far (m) the relief can go from sea level, up or down: the Earth's seas are
  /// deeper than its mountains are high.
  pub fn max_relief(&self) -> f32 {
    match self.source {
      TerrainSource::Procedural => self.highest(),
      TerrainSource::RealEarth => EarthParams::MARIANA_M * self.earth.clamped().exaggeration,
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
      vegetation: Vegetation::default(),
      tectonics: TectonicParams::default(),
      source: TerrainSource::default(),
      earth: EarthParams::default(),

      // Peaks up to about 300 m: 3.4 times Everest's share of Earth's radius,
      // dramatic without towering over a planet this size.
      displacement_amp: 0.005,
      flat_shading: false,

      normal_enabled: true,
      bump: BumpParams::default(),

      biomes: Biomes::default(),
      // Patches from ~2 km down to ~62 m.
      border_noise: NoiseParams {
        seed: 400,
        size: 3.0,
        details: 6,
        persistence: 0.6,
        lacunarity: 2.0,
      },
      border_strength: 0.25,
      drainage: 0.6,
      band_transition: 4.0,
      albedo_enabled: true,
      albedo_noise: NoiseParams {
        seed: 300,
        size: 48.0,
        details: 4,
        persistence: 0.5,
        lacunarity: 2.0,
      },
      albedo_strength: 0.3,
      // A 637 m tile.
      uv_scale: 100.0,

      roughness_blend: 0.35,
      roughness_layered: true,
      roughness: 0.85,
    }
  }
}

/// User-tunable water procedural wave, normal map, and PBR material parameters,
/// saved with the rest of the world's [`PlanetParams`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WaterParams {
  // --- Displacement (OpenSimplex FBM) ---
  /// Ocean wave [`Fbm<OpenSimplex>`] noise.
  pub displacement: NoiseParams,
  /// Ocean wave displacement amplitude (fraction of [`Planet::RADIUS`]).
  pub displacement_amp: f64,
  /// Distance (m) from the coast over which waves fade in: wider is smoother
  /// along the coast, but leaves more of the water by it calm.
  pub shore_fade: f32,
  /// Uses faceted per-triangle normals when `true`, smooth grid normals when `false`.
  pub flat_shading: bool,

  // --- Normal Map (per-pixel procedural bump) ---
  /// Applies the procedural water bump when `true`; shades with geometric normals only when `false`.
  pub normal_enabled: bool,
  /// Water ripple bump noise and strength.
  pub bump: BumpParams,
  /// Water UV tiling density per unit sphere radian.
  pub uv_scale: f32,

  // --- Material ---
  /// Water sRGB albedo `[r, g, b]`, tinting the seabed seen through it.
  pub color: [u8; 3],
  /// Water PBR roughness (`0.04` mirror .. `1.0` diffuse).
  pub roughness: f32,
  /// Water transparency alpha (`0.1` clear .. `1.0` opaque).
  pub alpha: f32,
}

impl WaterParams {
  /// Widest [`Self::shore_fade`] the World Builder offers (m).
  pub const MAX_SHORE_FADE: f32 = 200.0;

  /// Default ocean color (sRGB): a dark open-water blue (linear
  /// `[0.006, 0.030, 0.062]`), a little brighter than measured open-ocean
  /// reflectance because this scene's sky (the Milky Way) is dark and gives
  /// the sea little reflected light to show.
  pub const DEFAULT_COLOR: [u8; 3] = [24, 52, 72];

  /// [`Self::color`] as linear RGB.
  fn linear_color(&self) -> [f32; 3] {
    srgb_u8_to_linear(self.color)
  }

  /// Shader bump: [`Self::bump`] when the normal map is enabled, else none.
  pub fn effective_bump(&self) -> ProceduralBump {
    self.bump.to_material(self.normal_enabled)
  }
}

impl Default for WaterParams {
  fn default() -> Self {
    Self {
      // A long 7.3 km swell over 4 octaves, 13 m tall, faded out toward the
      // coast by the shore mask (see
      // [`WaterSampler`]) so it never rises through the land.
      displacement: NoiseParams {
        seed: 10,
        size: 11.0,
        details: 4,
        persistence: 0.5,
        lacunarity: 2.75,
      },
      // A short decimal, so it comes back the same from JSON.
      displacement_amp: 0.0002,
      // Most of the sea is far deeper (median 128 m, 10th percentile 29 m).
      shore_fade: 100.0,
      flat_shading: false,

      normal_enabled: true,
      // Wind sea at 5 m/s over a 10 km fetch: ~12.5 m cells (peak waves) down
      // to ~10 cm over 8 octaves, equal slope per octave (Phillips k^-3), RMS
      // slope 0.149 = the resolved 8 of ~10 octaves of Cox-Munk's 0.0286.
      bump: BumpParams {
        noise: NoiseParams {
          seed: 200,
          size: 0.0188,
          details: 8,
          persistence: 0.5,
          lacunarity: 2.0,
        },
        strength: 0.3,
      },
      // A 75 m tile.
      uv_scale: 850.0,

      color: WaterParams::DEFAULT_COLOR,
      // Sharper than the physical ~0.3 for the unresolved slopes (GGX alpha =
      // roughness²) so the sun glint stays bright against the dark sky: the
      // highlight peak scales with 1/roughness⁴.
      roughness: 0.06,
      alpha: 0.9,
    }
  }
}

/// Combined planet configuration driving [`Planet`] in both the World Builder
/// UI and gameplay.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlanetParams {
  /// Terrain displacement, normal map, albedo, and combined roughness settings.
  pub terrain: TerrainParams,
  /// Ocean wave displacement, normal map, roughness, and transparency settings.
  pub water: WaterParams,
  /// How warm and how wet it is: where the biomes lie and the sea freezes.
  pub climate: ClimateParams,
  /// Radius (m) of the planet these were made for: see [`Self::for_this_planet`].
  #[serde(default = "legacy_radius")]
  pub radius: f32,
}

impl Default for PlanetParams {
  fn default() -> Self {
    Self {
      terrain: TerrainParams::default(),
      water: WaterParams::default(),
      climate: ClimateParams::default(),
      radius: Planet::RADIUS,
    }
  }
}

/// [`Planet::LEGACY_RADIUS`]: what saved settings without a radius were made for.
pub(crate) fn legacy_radius() -> f32 {
  Planet::LEGACY_RADIUS
}

impl PlanetParams {
  /// The same world on a planet of [`Planet::RADIUS`], from settings saved for
  /// another size. The land grows with the planet: its relief and noise are
  /// set relative to the radius already. What people see at their own size
  /// keeps its size in metres: the height of the waves, the bumps and the
  /// tiles of the textures.
  pub fn for_this_planet(mut self) -> Self {
    if self.radius.is_finite() && self.radius > 0. && self.radius != Planet::RADIUS {
      let grow = Planet::RADIUS / self.radius;
      self.water.displacement_amp /= grow as f64;
      self.terrain.uv_scale *= grow;
      self.water.uv_scale *= grow;
      self.terrain.bump.noise.size /= grow as f64;
      self.water.bump.noise.size /= grow as f64;
    }
    self.radius = Planet::RADIUS;
    self
  }
}

/// Deterministic elevation, linear-RGB vertex-color, and per-vertex PBR
/// (`[roughness, metallic]`) evaluator on the unit sphere.
trait SurfaceSampler {
  /// Returns `(world_radius, linear_rgb, [roughness, metallic])` for unit
  /// direction `dir`, with the color level ground has there.
  #[cfg(test)]
  fn sample(&self, dir: Vector3<f32>) -> (f32, [f32; 3], [f32; 2]) {
    let shape = self.shape_for(dir, 0.0);
    let (color, pbr) = self.paint(dir, shape, 0.0, 0.0);
    (shape.0, color, pbr)
  }

  /// `world_radius` for unit direction `dir`.
  fn radius(&self, dir: Vector3<f32>) -> f32 {
    self.radius_for(dir, 0.0)
  }

  /// [`Self::radius`] for a mesh with `spacing` (radians) between its
  /// vertices: shapes too fine for it are left out.
  fn radius_for(&self, dir: Vector3<f32>, spacing: f32) -> f32 {
    self.shape_for(dir, spacing).0
  }

  /// [`Self::radius_for`], and something [`Self::paint`] wants to know about
  /// the place.
  fn shape_for(&self, dir: Vector3<f32>, spacing: f32) -> (f32, f32) {
    let (elevation, extra) = self.elevation_for(dir, spacing);
    (Planet::RADIUS + elevation, extra)
  }

  /// [`Self::shape_for`], with the height (m) above [`Planet::RADIUS`] in
  /// place of the radius. That's what to build positions from: added to the
  /// radius in 32 bits, it would round to about 4 mm.
  fn elevation_for(&self, dir: Vector3<f32>, spacing: f32) -> (f32, f32);

  /// Linear color and `[roughness, metallic]` at `dir`, given its shape and how
  /// steep the mesh is there (degrees).
  fn paint(&self, dir: Vector3<f32>, shape: (f32, f32), steepness: f32, spacing: f32) -> ([f32; 3], [f32; 2]);

  /// The real Earth, if it's the land's (or the land's under the water).
  fn earth(&self) -> Option<&Earth> {
    None
  }

  /// How grass grows on it.
  fn vegetation(&self) -> Vegetation {
    Vegetation::default()
  }

  /// [`Self::paint`], and how thick grass grows there (`0..=1`).
  fn paint_with_grass(&self, dir: Vector3<f32>, shape: (f32, f32), steepness: f32, spacing: f32) -> ([f32; 3], [f32; 2], f32) {
    let (color, pbr) = self.paint(dir, shape, steepness, spacing);
    (color, pbr, 0.)
  }

  /// [`Self::radius`], or near it when the exact one isn't worth the wait: good
  /// enough to place a patch by.
  fn rough_radius(&self, dir: Vector3<f32>) -> f32 {
    self.radius(dir)
  }

  /// What the place at `dir` gets its light from besides the sky, as the shader
  /// takes it: the color of the land around it and the share of the sky that
  /// hides. The share is −1 where the shader should use the land below instead.
  fn surroundings(&self, _dir: Vector3<f32>, _spacing: f32, _ridge: f32) -> [f32; 4] {
    [0., 0., 0., -1.]
  }

  /// Whether a patch `reach` m around `dir` lies wholly inside something solid,
  /// where nobody can see it.
  fn buried(&self, _dir: Vector3<f32>, _reach: f32) -> bool {
    false
  }

  /// Evaluates the continuous smooth outward surface normal at unit direction
  /// `dir` via central finite differences on the tangent plane (4 samples).
  /// Patches use the cheaper [`Planet::grid_normals`]; tests use this as the
  /// reference.
  #[cfg(test)]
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
pub(super) const SPHERE_NOISE_SPAN: f64 = 96.0;

/// Maximum supported number of spherical Voronoi tectonic plates.
const MAX_PLATES: usize = 64;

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
  /// Plate index (`0..plate_count`).
  id: usize,
  /// Unit-sphere seed position of this plate.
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

/// 3D OpenSimplex noise (Kurt Spencer's lattice, kernel and gradients) that is
/// continuous everywhere, in about `[-1, 1]`.
///
/// The `noise` crate's [`OpenSimplex`] sums only the corners of the lattice
/// cell containing the point, but the `(2 − d²)⁴` kernel also reaches lattice
/// points in neighboring cells, so its output jumps at cell boundaries. This
/// sums every lattice point within the kernel's reach.
struct ContinuousOpenSimplex {
  seed: u32,
}

impl ContinuousOpenSimplex {
  /// 3D OpenSimplex lattice skew factor.
  const STRETCH: f64 = -1.0 / 6.0;
  /// 3D OpenSimplex lattice unskew factor.
  const SQUISH: f64 = 1.0 / 3.0;
  /// Normalization divisor mapping kernel sums into roughly `[-1, 1]`.
  const NORM: f64 = 103.0;
  /// The 26 lattice offsets from the point's cell that the kernel can reach
  /// (checked against a wider neighborhood in tests).
  const REACH: [[i32; 3]; 26] = [
    [-1, 0, 1], [-1, 1, 0], [-1, 1, 1], [0, -1, 1], [0, 0, 0], [0, 0, 1], [0, 0, 2],
    [0, 1, -1], [0, 1, 0], [0, 1, 1], [0, 1, 2], [0, 2, 0], [0, 2, 1], [1, -1, 0],
    [1, -1, 1], [1, 0, -1], [1, 0, 0], [1, 0, 1], [1, 0, 2], [1, 1, -1], [1, 1, 0],
    [1, 1, 1], [1, 2, 0], [2, 0, 0], [2, 0, 1], [2, 1, 0],
  ];

  fn new(seed: u32) -> Self {
    Self { seed }
  }

  /// Spencer's 24 gradients: `±11` on one axis, `±4` on the others.
  #[inline]
  fn gradient(hash: u32) -> [f64; 3] {
    let h = hash % 24;
    let axis = (h % 3) as usize;
    let sign = |bit: u32| if h / 3 & bit == 0 { 1.0 } else { -1.0 };
    let mut g = [4.0 * sign(1), 4.0 * sign(2), 4.0 * sign(4)];
    g[axis] *= 11.0 / 4.0;
    g
  }

  /// Evaluates continuous 3D OpenSimplex noise at `[x, y, z]`, in roughly `[-1, 1]`.
  fn get(&self, [x, y, z]: [f64; 3]) -> f64 {
    let stretch = (x + y + z) * Self::STRETCH;
    let cell = [x + stretch, y + stretch, z + stretch].map(|v| v.floor() as i32);
    let mut value = 0.0;
    for [i, j, k] in Self::REACH {
      let v = [cell[0] + i, cell[1] + j, cell[2] + k];
      let squish = (v[0] + v[1] + v[2]) as f64 * Self::SQUISH;
      let d = [x - v[0] as f64 - squish, y - v[1] as f64 - squish, z - v[2] as f64 - squish];
      let t = 2.0 - (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]);
      if t > 0.0 {
        let g = Self::gradient(hash_cell(v[0], v[1], v[2], self.seed));
        let t2 = t * t;
        value += t2 * t2 * (d[0] * g[0] + d[1] * g[1] + d[2] * g[2]);
      }
    }
    value / Self::NORM
  }
}

/// Plain OpenSimplex fBm (octaves summed, no ridging) normalized into
/// `[0.0, 1.0]`.
///
/// Uses [`ContinuousOpenSimplex`]: the `noise` crate's OpenSimplex jumps,
/// which shows as steps in the ground.
pub(super) struct SimplexFbm {
  octaves: Vec<ContinuousOpenSimplex>,
  base_freq: f64,
  persistence: f64,
  lacunarity: f64,
}

impl SimplexFbm {
  /// Builds an fBm from `params` scaled to `domain_span` units.
  pub(super) fn from_noise(params: &NoiseParams, domain_span: f64) -> Self {
    let count = params.details.clamp(1, NoiseParams::MAX_DETAILS);
    let octaves = (0..count)
      .map(|i| ContinuousOpenSimplex::new(params.seed.wrapping_add((i as u32).wrapping_mul(1013))))
      .collect();
    Self {
      octaves,
      base_freq: domain_span / params.size.max(1.0),
      persistence: params.persistence.clamp(0.0, 1.0),
      lacunarity: params.clamped_lacunarity(),
    }
  }

  /// Evaluates the fBm on the unit sphere, in `[0.0, 1.0]` around `0.5`.
  pub(super) fn sample(&self, dir: Vector3<f32>) -> f32 {
    let p = [dir.x as f64, dir.y as f64, dir.z as f64];
    let mut freq = self.base_freq;
    let mut amp = 1.0_f64;
    let mut sum = 0.0_f64;
    let mut max_sum = 0.0_f64;
    for simplex in &self.octaves {
      sum += amp * simplex.get([p[0] * freq, p[1] * freq, p[2] * freq]);
      max_sum += amp;
      freq *= self.lacunarity;
      amp *= self.persistence;
    }
    if max_sum <= 1e-9 {
      0.5
    } else {
      // Each octave stays within [-1, 1], so this needs no clamp (which would
      // flatten the extremes).
      (0.5 + 0.5 * sum / max_sum) as f32
    }
  }
}

/// 0 to 1 as `x` goes from 0 to 1, level at both ends.
pub(super) fn smooth_step(x: f32) -> f32 {
  let x = x.clamp(0., 1.);
  x * x * (3. - 2. * x)
}

/// Orthonormal tangent axes `(t1, t2)` at unit direction `dir`.
fn tangent_frame(dir: Vector3<f32>) -> (Vector3<f32>, Vector3<f32>) {
  let ref_axis = if dir.y.abs() < 0.9 {
    Vector3::y()
  } else {
    Vector3::x()
  };
  let t1 = ref_axis.cross(&dir).normalize();
  (t1, dir.cross(&t1))
}

/// Integer lattice hash (`x`, `y`, `z`, `seed`), for the noise's gradients.
#[inline]
fn hash_cell(x: i32, y: i32, z: i32, seed: u32) -> u32 {
  let mut h = seed.wrapping_mul(0x9E37_79B9)
    ^ (x as u32).wrapping_mul(0x85EB_CA6B)
    ^ (y as u32).wrapping_mul(0xC2B2_AE35)
    ^ (z as u32).wrapping_mul(0x27D4_EB2F);
  h ^= h >> 15;
  h = h.wrapping_mul(0x2C1B_3C6D);
  h ^= h >> 12;
  h = h.wrapping_mul(0x297A_2D39);
  h ^= h >> 15;
  h
}

/// Mountains inside the plate boundaries: OpenSimplex noise bent by a domain
/// warp, so ridges curve and fork.
///
/// - **Mountains: ridged multifractal** (Musgrave). Each octave is
///   `(1 − |n|)²`, so the noise's zero lines become crests, and is weighted
///   by the octave above it: crests and peaks get fine detail, valleys stay
///   smooth, much as erosion leaves them. `|n|` is a soft `|·|` (`√(n² + k²) − k`),
///   which rounds the crests by [`TectonicParams::sharpness`].
/// - **Roughness.** Plain fBm over the mountains, from a third of the ridges'
///   size down, so their slopes and crests aren't all smooth and clean
///   ([`TectonicParams::roughness`]).
///
/// The warp and the roughness also shape the [`Rifts`].
///
/// Octaves finer than the mesh sampling them give way to their average, so a
/// coarse patch has the height the finer ones average to.
struct Ridges {
  /// Ridged multifractal octaves for convergent belts and arcs.
  mountains: Vec<ContinuousOpenSimplex>,
  /// Plain fBm octaves roughening mountain slopes and crests.
  rough: Vec<ContinuousOpenSimplex>,
  /// Roughness weight (`0.0..=1.0`, from [`TectonicParams::roughness`]).
  roughness: f64,
  /// Cells per radian of the first octave.
  freq: f64,
  persistence: f64,
  lacunarity: f64,
  /// Rounding radius `k` of the soft `|·|` (`√(n² + k²) − k`).
  soft: f64,
  /// Soft `|1|` normalization factor (`√(1 + k²) − k`).
  soft_one: f64,
  warp: WarpField,
  /// What an octave too fine for the mesh adds on average, before weighting.
  mean: f64,
  /// Usual extremes (5th and 95th percentile) of the sum, mapped to `0..1`.
  span: (f64, f64),
}

/// What [`TerrainSampler::landform`] finds at a point.
struct Landform {
  /// Height in `[-1, 1]` (before the soft clamp).
  height: f32,
  /// The ridge map: `1` on mountain crests, `-1` on canyon floors, `0`
  /// elsewhere.
  ridge: f32,
}

impl Ridges {
  /// Each mountain octave's weight on the next, as the signal grows.
  const GAIN: f64 = 2.0;
  /// Points over the sphere that [`Self::mean`] and [`Self::span`] are
  /// measured on.
  const SAMPLES: usize = 1500;
  /// Vertices across an octave's cell below which it fades out, and at which
  /// it's whole.
  const FADE: (f64, f64) = (1.5, 4.0);
  /// Number of octaves in [`Self::rough`].
  const ROUGH_OCTAVES: usize = 6;
  /// Base frequency multiple of [`Self::rough`] relative to [`Self::freq`].
  const ROUGH_SCALE: f64 = 3.0;
  /// Most the roughness moves the mountains (in their `0..1` range).
  const ROUGH_HEIGHT: f64 = 0.3;

  /// Builds and calibrates the noise from `t`.
  fn new(t: &TectonicParams) -> Self {
    let p = &t.ridge;
    let count = p.details.clamp(1, NoiseParams::MAX_DETAILS);
    let seeds = |base: u32| (0..count).map(|i| ContinuousOpenSimplex::new(base.wrapping_add(i as u32 * 1013))).collect();
    let size = p.size.max(1.0);
    let soft = 0.25 * (1.0 - t.sharpness.clamp(0.0, 1.0) as f64).powi(2);
    Self {
      mountains: seeds(p.seed),
      rough: (0..Self::ROUGH_OCTAVES).map(|i| ContinuousOpenSimplex::new(p.seed.wrapping_add(90_001 + i as u32 * 1013))).collect(),
      roughness: t.roughness.clamp(0.0, 1.0) as f64,
      freq: SPHERE_NOISE_SPAN / size,
      persistence: p.persistence.clamp(0.0, 1.0),
      lacunarity: p.clamped_lacunarity(),
      soft,
      soft_one: (1.0 + soft * soft).sqrt() - soft,
      // Bends a few ridge spacings long, up to about one spacing deep.
      warp: WarpField::new(p.seed.wrapping_add(7), 4.0 * size, (t.warp.clamp(0.0, 1.0) as f64 * size / SPHERE_NOISE_SPAN) as f32),
      mean: 0.5,
      span: (0.0, 1.0),
    }
    .measured()
  }

  /// With [`Self::mean`] and [`Self::span`] measured: they change with the
  /// sharpness and the octaves, so the mountains stay `0..1` whatever those are.
  fn measured(mut self) -> Self {
    let points: Vec<[f64; 3]> = (0..Self::SAMPLES)
      .map(|k| {
        // A Fibonacci sphere.
        let y = 1.0 - 2.0 * (k as f64 + 0.5) / Self::SAMPLES as f64;
        let (r, turn) = ((1.0 - y * y).sqrt(), k as f64 * 2.399_963);
        [r * turn.cos(), y, r * turn.sin()]
      })
      .collect();
    let signals = points.iter().map(|p| self.ridged(self.mountains[0].get(p.map(|c| c * self.freq))));
    self.mean = signals.sum::<f64>() / points.len() as f64;
    let mut sums: Vec<f64> = points.iter().map(|p| self.mountain_sum(*p, 0.0).0).collect();
    sums.sort_by(f64::total_cmp);
    let (low, high) = (sums[sums.len() / 20], sums[sums.len() * 19 / 20]);
    self.span = (low, high.max(low + 1e-6));
    self
  }

  /// Soft `|n|`, `0` at `0` and `1` at `±1`.
  fn soft_abs(&self, n: f64) -> f64 {
    ((n * n + self.soft * self.soft).sqrt() - self.soft) / self.soft_one
  }

  /// A ridged octave's signal: `1` on crests, along the zero lines of the noise `n`.
  fn ridged(&self, n: f64) -> f64 {
    (1.0 - self.soft_abs(n)).powi(2)
  }

  /// Share (`0` faded out .. `1` whole) of a feature `cell` radians across, for
  /// a mesh with `spacing` (radians) between vertices.
  fn fade(cell: f64, spacing: f32) -> f64 {
    if spacing <= 0.0 {
      return 1.0;
    }
    smooth_step(((cell / spacing as f64 - Self::FADE.0) / (Self::FADE.1 - Self::FADE.0)) as f32) as f64
  }

  /// Sums the mountains' octaves at `p`: each octave's signal, faded towards
  /// its mean past the mesh's detail, then weighted by the octave before.
  /// Returns the sum in `0..1` and the first octave's signal.
  fn mountain_sum(&self, p: [f64; 3], spacing: f32) -> (f64, f64) {
    let (mut freq, mut amp, mut sum, mut norm, mut carry, mut first) = (self.freq, 1.0, 0.0, 0.0, 1.0, 0.0);
    for (i, noise) in self.mountains.iter().enumerate() {
      let share = Self::fade(1.0 / (self.freq * self.lacunarity.powi(i as i32)), spacing);
      let s = if share > 0.0 { self.ridged(noise.get(p.map(|c| c * freq))) } else { self.mean };
      let s = (self.mean + (s - self.mean) * share) * carry;
      if i == 0 {
        first = s;
      }
      sum += s * amp;
      norm += amp;
      carry = (s * Self::GAIN).clamp(0.0, 1.0);
      freq *= self.lacunarity;
      amp *= self.persistence;
    }
    (sum / norm, first)
  }

  /// The roughness at `p`, about `-1..1` (mean 0): plain fBm from a third of
  /// the ridges' size down, its octaves too fine for the mesh left out.
  fn roughness(&self, p: [f64; 3], spacing: f32) -> f64 {
    let (mut freq, mut amp, mut sum, mut norm) = (self.freq * Self::ROUGH_SCALE, 1.0, 0.0, 0.0);
    for noise in &self.rough {
      let share = Self::fade(1.0 / freq, spacing);
      if share > 0.0 {
        sum += noise.get(p.map(|c| c * freq)) * amp * share;
      }
      norm += amp;
      freq *= 2.0;
      amp *= 0.5;
    }
    // OpenSimplex mostly stays within ±0.6.
    (sum / norm / 0.6).clamp(-1.5, 1.5)
  }

  /// The mountains at `p` (a warped direction): `0..1` across their usual
  /// range, and how much of a crest this is (`0..1`).
  fn mountains(&self, p: [f64; 3], spacing: f32) -> (f32, f32) {
    let (m, first) = self.mountain_sum(p, spacing);
    let (low, high) = self.span;
    let mut m = (m - low) / (high - low);
    if self.roughness > 0.0 {
      m += self.roughness * Self::ROUGH_HEIGHT * self.roughness(p, spacing);
    }
    (m as f32, smooth_step(((first - 0.8) / 0.15) as f32))
  }

}

/// The cross-sections of rifts and trenches. How deep they are goes by the
/// distance to the plate boundary alone, so they're valleys along it that reach
/// their full depth all along the middle. Noise adds only detail.
///
/// - **Rifts on land** have a gorge along a wide valley, whose walls step down in
///   [`TectonicParams::terraces`]. The steps are a function of the valley's
///   depth, so ledges run along it, as fault blocks do.
/// - **Trenches** are smooth and V-shaped.
/// - **Noise** bends the middle ([`Ridges::warp`]), makes the valley deeper here
///   and shallower there along its length, and makes the walls and the gorge of
///   rifts on land ragged ([`Ridges::roughness`]).
///
/// What's too narrow for the mesh gives way: the gorge gets wider and shallower,
/// and ledges turn into the slope that they follow.
struct Rifts {
  /// [`TectonicParams::rift_depth`].
  depth: f32,
  terraces: f32,
  /// How the depth changes along the length.
  lengthwise: ContinuousOpenSimplex,
  /// Cells per radian of [`Self::lengthwise`].
  freq: f64,
}

impl Rifts {
  /// Half-width of a rift on land, as a share of [`TectonicParams::boundary_width`].
  const VALLEY: f32 = 1.0 / 2.2;
  /// Half-width of the gorge as a share of the valley's (~160 m by default).
  const GORGE: f32 = 0.035;
  /// Share of the full depth that the gorge adds.
  const GORGE_DEPTH: f32 = 0.3;
  /// Depth of a trench where ocean floor goes under, as a share of a rift's: as on
  /// Earth, the sea's deepest is deeper than the highest peak is high.
  const TRENCH: f32 = 1.35;
  /// Most the depth changes along the length.
  const VARIATION: f32 = 0.2;
  /// Ridge sizes from one change of depth to the next, about.
  const LENGTH: f64 = 3.0;
  /// Share of a terrace taken by its wall: up to about 40° steep by default.
  const WALL: f32 = 0.08;
  /// How gently treads slope, as a share of the slope that they follow.
  const TREAD: f32 = 0.15;
  /// How far the roughness moves the walls and the gorge aside (half-widths).
  const RAGGED: f32 = 0.035;
  /// How much it lifts and lowers the ground, as a share of the full depth.
  const BUMPS: f32 = 0.02;
  /// Most the middle is bent off the boundary, as a share of
  /// [`TectonicParams::boundary_width`].
  const BEND: f32 = 0.25;
  /// Rounding of the bottom of a trench, as a share of its half-width.
  const ROUNDING: f32 = 0.06;
  /// Steepest slope of a [`bell`].
  const STEEPEST: f32 = 1.72;

  fn new(t: &TectonicParams) -> Self {
    Self {
      depth: t.rift_depth.clamp(0.0, 1.0),
      terraces: t.terraces.min(TectonicParams::MAX_TERRACES) as f32,
      lengthwise: ContinuousOpenSimplex::new(t.ridge.seed.wrapping_add(50_021)),
      freq: SPHERE_NOISE_SPAN / (t.ridge.size.max(1.0) as f64 * Self::LENGTH),
    }
  }

  /// `u` (distance from the boundary over its width) once the boundary is bent by
  /// `shift`. Soft-limited, and none at the belt's edge, so that nothing leaves it.
  fn bend(u: f32, shift: f32) -> f32 {
    u + shift / (1.0 + (shift / Self::BEND).powi(2)).sqrt() * smooth_fade(u.abs())
  }

  /// How much deeper or shallower it is at `p` (a warped direction) than on average.
  fn variation(&self, p: [f64; 3], spacing: f32) -> f32 {
    let share = Ridges::fade(1.0 / self.freq, spacing);
    1.0 + Self::VARIATION * (self.lengthwise.get(p.map(|c| c * self.freq)) * share) as f32
  }

  /// `[depth, floor]` (`0..1`) of a rift on land `x` (`-1..1`) half-widths from
  /// its middle: how deep it is and how much of its canyon floor this is. `open`
  /// closes the valley (`0`) where the boundary ends, `rough` is the roughness
  /// (about `-1..1`), and the mesh has `spacing` half-widths between vertices.
  fn valley(&self, x: f32, open: f32, rough: f32, spacing: f32) -> [f32; 2] {
    let x = x + Self::RAGGED * rough * (1.0 - x.powi(4));
    let smooth = bell(x) * open;
    let wide = self.terrace(smooth, spacing) + Self::BUMPS * rough * smooth;
    // At least three vertices across, and as much shallower as it's wider.
    let width = Self::GORGE.hypot(1.5 * spacing);
    let (gorge, kept) = (bell(x / width.min(1.0)) * open, Self::GORGE / width);
    [((1.0 - Self::GORGE_DEPTH) * wide + Self::GORGE_DEPTH * kept * gorge).max(0.0), kept * gorge]
  }

  /// `[depth, floor]` (`0..1`) of a trench `x` half-widths from its middle, for a
  /// mesh with `spacing` half-widths between vertices.
  fn trench(x: f32, spacing: f32) -> [f32; 2] {
    let k = Self::ROUNDING;
    let off = (x.hypot(k.hypot(spacing)) - k) / (1.0f32.hypot(k) - k);
    [(1.0 - off).max(0.0).powi(3), bell(off / 0.1)]
  }

  /// `depth` (`0..1`) in terraces: gentle treads and steep walls. Treads are centred
  /// on the smooth slope, half of one at the rim and half of one on the floor, so
  /// the valley is as wide and as deep as without them.
  fn terrace(&self, depth: f32, spacing: f32) -> f32 {
    if self.terraces == 0.0 {
      return depth;
    }
    // Where the slope is steepest, and so the terraces narrowest.
    let vertices = 1.0 / (self.terraces * Self::STEEPEST * spacing.max(1e-6));
    let share = Ridges::fade(vertices as f64, 1.0) as f32;
    if share <= 0.0 {
      return depth;
    }
    let wall = Self::WALL.hypot(1.5 / vertices).min(1.0);
    let x = depth * self.terraces;
    let step = x.floor();
    let stepped = (step + smooth_step((x - step - 0.5) / wall + 0.5)) / self.terraces;
    depth + (stepped - depth) * share * (1.0 - Self::TREAD)
  }
}

/// The floor of the oceans, away from trenches and coasts:
///
/// - **Mid-ocean ridges** are wide, smooth swells. New ocean floor is hot and
///   high, and sinks as it cools and moves off, by the square root of its age: so
///   the swell falls off by the square root of the distance to where it's made.
///   A narrow crack with raised lips runs along the crest.
/// - **Hills** are billow noise (`|n|`: round mounds, narrow creases), drawn out
///   along the nearest ridge, as the floor cracks along it when it's made. They're
///   highest by the ridges.
///
/// Both go by the plates' edges with only [`Self::TWIST`] of the twist: a wide
/// shape that follows every fold of an edge is all loops. The hills themselves
/// have none of it, or they'd swirl.
struct SeaFloor {
  hills: [ContinuousOpenSimplex; 3],
  /// Cells per radian of the first of [`Self::hills`], across their length.
  freq: f64,
  /// Height of the hills from their creases to their tops.
  height: f32,
  /// Height of a swell at its ridge.
  rise: f32,
  /// How far off a ridge its swell ends (chord units).
  reach: f32,
  /// Half-width of the crack (chord units), and how deep it is.
  crack: (f32, f32),
  /// Row-major `n × n`: how much of a ridge the middle of each edge between ocean
  /// plates is (`0..=1`).
  ridges: Vec<f32>,
}

impl SeaFloor {
  /// Share of the edges' twist kept.
  const TWIST: f32 = 0.25;
  /// Height of a swell at a high [`TectonicParams::mountain_height`]. It levels off,
  /// or ridges would rise out of the sea.
  const RISE: f32 = 0.4;
  /// How fast plates must part for a whole swell. Faster ones have no higher ridge,
  /// as on Earth.
  const SLOW: f32 = 0.35;
  /// Half-width of the crack, as a share of [`TectonicParams::boundary_width`]
  /// (~450 m by default).
  const CRACK: f32 = 0.045;
  /// Its depth, as a share of [`TectonicParams::rift_depth`].
  const CRACK_DEPTH: f32 = 0.22;
  /// Height of its lips, as a share of its depth.
  const LIPS: f32 = 0.25;
  /// Rounding of the crest, as a share of [`Self::reach`].
  const CREST: f32 = 0.03;
  /// How much longer hills are than wide.
  const STRETCH: f32 = 3.5;
  /// Height of hills far off any ridge, as a share of those beside one.
  const FAR: f32 = 0.35;
  /// Distance (chord units) over which hills turn from one ridge's direction to
  /// another's.
  const TURN: f32 = 0.06;
  /// How much farther (chord units) an edge that's no ridge counts as, for the
  /// direction of the hills.
  const NO_RIDGE: f32 = 0.2;
  /// `|n|` of [`ContinuousOpenSimplex`]: its mean, and what it mostly stays below.
  const BILLOW: (f64, f64) = (0.26, 0.6);

  fn new(t: &TectonicParams, plates: &[Plate]) -> Self {
    let n = plates.len().min(MAX_PLATES);
    let mountains = t.mountain_height.clamp(0.0, 1.0);
    let ridge = |i: usize, j: usize| match (&plates[i], &plates[j]) {
      (a, b) if i != j && !a.continental && !b.continental => {
        (-TerrainSampler::convergence(a, b, TerrainSampler::edge_middle(a, b))).max(0.0)
      }
      _ => 0.0,
    };
    Self {
      hills: [0, 1, 2].map(|i| ContinuousOpenSimplex::new(t.ridge.seed.wrapping_add(70_003 + i * 1013))),
      freq: SPHERE_NOISE_SPAN / t.hill_size.clamp(1.0, TectonicParams::MAX_HILL_SIZE),
      height: t.hill_height.clamp(0.0, TectonicParams::MAX_HILL_HEIGHT),
      rise: Self::RISE * mountains / (mountains + 0.25),
      // Most of the usual distance between plates.
      reach: 0.75 * (4.0 * std::f32::consts::PI / n as f32).sqrt(),
      crack: (
        Self::CRACK * t.boundary_width.clamp(0.04, 0.45),
        Self::CRACK_DEPTH * t.rift_depth.clamp(0.0, 1.0),
      ),
      ridges: (0..n * n).map(|k| ridge(k / n, k % n)).collect(),
    }
  }

  /// How much of a ridge an edge is whose plates' convergence is `c`.
  fn parting(c: f32) -> f32 {
    smooth_step(-c / Self::SLOW)
  }

  /// Depth of the crack `d` (chord units) from its middle, less the height of its
  /// lips, for a mesh with `spacing` (radians) between vertices.
  fn crack(&self, d: f32, spacing: f32) -> f32 {
    let (half, depth) = self.crack;
    // At least three vertices across, and as much shallower as it's wider.
    let width = half.hypot(1.5 * spacing);
    let x = d / width;
    depth * half / width * (bell(x) - Self::LIPS * bell((x.abs() - 1.4) / 1.2))
  }

  /// Share of a swell's height `d` (chord units) from its ridge.
  fn swell(&self, d: f32) -> f32 {
    let x = d / self.reach;
    if x.abs() >= 1.0 {
      return 0.0;
    }
    let root = |x: f32| x.hypot(Self::CREST).sqrt();
    let sunk = (root(x) - root(0.0)) / (root(1.0) - root(0.0));
    (1.0 - sunk) * (1.0 - sunk)
  }

  /// Hills at `p` drawn out along an edge whose plates' centres lie along
  /// `across`: about `-0.4..0.6`, `0` on average, for a mesh with `spacing`
  /// (radians) between vertices.
  fn hills(&self, p: Vector3<f32>, across: Vector3<f32>, spacing: f32) -> f32 {
    // Shrinking space along the edge's plane draws the noise out along it.
    let q = p / Self::STRETCH + across * (p.dot(&across) * (1.0 - 1.0 / Self::STRETCH));
    let (mut freq, mut amp, mut sum, mut norm) = (self.freq, 1.0, 0.0, 0.0);
    for noise in &self.hills {
      let share = Ridges::fade(1.0 / freq, spacing);
      if share > 0.0 {
        sum += (noise.get([q.x as f64 * freq, q.y as f64 * freq, q.z as f64 * freq]).abs() - Self::BILLOW.0) * amp * share;
      }
      norm += amp;
      freq *= 2.0;
      amp *= 0.5;
    }
    (sum / norm / Self::BILLOW.1) as f32
  }
}

/// What [`TerrainSampler::sea_floor_at`] finds at a point.
#[derive(Default)]
struct OceanBed {
  /// Height above the plates' own.
  height: f32,
  /// The nearest plate with the edges twisted as the ridges are.
  plate: usize,
  /// [`TectonicField::div_debug`] and [`TectonicField::trans_debug`] of the ridges.
  div_debug: f32,
  trans_debug: f32,
}

/// Output of the tier-1 Voronoi boundary mask evaluation at a unit-sphere direction.
struct TectonicField {
  /// Nearest plate index (in the warped Voronoi diagram).
  primary_plate: usize,
  /// Smooth continental crust blend factor (`0.0` pure ocean .. `1.0` pure continent).
  land_mask: f32,
  /// Softmax-blended plate base elevation plus plate tilt.
  base_elev: f32,
  /// Convergent mountain belt and volcanic arc uplift weight.
  uplift: f32,
  /// Depth cut by rifts and trenches (see [`Rifts`]).
  rift_carve: f32,
  /// The part of [`Self::rift_carve`] that's canyon floor.
  canyon_floor: f32,
  /// The direction bent by [`Ridges::warp`], if it was needed.
  warped: Option<Vector3<f32>>,
  /// Height added by the [`SeaFloor`] (`0` on land).
  sea_floor: f32,
  /// Raised shoulder weight flanking continental rifts.
  shoulder_uplift: f32,
  /// Transform fault scarp weight along shearing boundaries.
  transform_weight: f32,
  /// Convergent seam highlight intensity (`0..=1`) for [`GroundView::Plates`].
  conv_debug: f32,
  /// Divergent seam highlight intensity (`0..=1`) for [`GroundView::Plates`].
  div_debug: f32,
  /// Transform seam highlight intensity (`0..=1`) for [`GroundView::Plates`].
  trans_debug: f32,
}

/// A [`Finish`] as the shader takes it: linear RGB and `[roughness, metallic]`
/// (metallic always 0: ground is no metal),
/// and how thick the grass grows on it (`0..=1`, see [`Biomes::GRASS`]).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Surface {
  color: [f32; 3],
  pbr: [f32; 2],
  grass: f32,
}

impl Surface {
  /// The look of `finish` on terrain `t`, with roughness flattened onto its
  /// single uniform value when layered roughness is off.
  fn new(finish: &Finish, t: &TerrainParams) -> Self {
    Self {
      color: finish.linear(),
      pbr: [if t.roughness_layered { finish.roughness } else { t.roughness }.clamp(0.04, 1.0), 0.0],
      grass: 0.0,
    }
  }

  /// This with grass `grass` thick.
  fn with_grass(self, grass: f32) -> Self {
    Self { grass, ..self }
  }

  /// This with a `share` of `other` over it.
  fn under(self, other: Surface, share: f32) -> Surface {
    let mix = |a: f32, b: f32| a + (b - a) * share;
    Surface {
      color: [0, 1, 2].map(|i| mix(self.color[i], other.color[i])),
      pbr: [0, 1].map(|i| mix(self.pbr[i], other.pbr[i])),
      grass: mix(self.grass, other.grass),
    }
  }
}

/// The map of temperature and rain that the [`ClimateBiome`]s have their places
/// on. The ground takes the nearest one, or a blend where two are about as near.
struct BiomeMap {
  biomes: [(Conditions, Surface); Biomes::CLIMATE_NAMES.len()],
  /// How much further (°C) than the nearest another biome may be to still show.
  blend: f32,
  /// [`TerrainParams::roughness_blend`], as a power.
  sharpness: f32,
}

impl BiomeMap {
  /// Rain (mm per year) that makes as much of a difference to what grows as 1 °C.
  const RAIN_PER_DEGREE: f32 = 60.0;
  /// Usable rain cap `(base, per_degree)` (mm/yr): plants use at most `base`
  /// at or below [`Self::DORMANT`], plus `per_degree` for each °C warmer. Any
  /// excess changes nothing, or rainforests would climb into snow.
  const USABLE_RAIN: (f32, f32) = (300.0, 100.0);
  /// Temperature (°C) below which extra precipitation stops helping plants.
  const DORMANT: f32 = -7.0;
  /// Temperature span (°C) that 1 % of [`TerrainParams::band_transition`] represents.
  const BLEND: f32 = 0.55;
  /// Widest climate-biome blend (°C): wider blends wash biomes into brown.
  const WIDEST: f32 = 8.0;

  fn new(t: &TerrainParams) -> Self {
    Self {
      biomes: std::array::from_fn(|i| {
        let b = t.biomes.by_climate()[i];
        let place = Conditions { temperature: b.temperature, precipitation: b.precipitation };
        (place, Surface::new(&b.finish, t).with_grass(t.vegetation.thickness[i]))
      }),
      // The way to the nearest grows while that to the next one shrinks.
      blend: (2.0 * Self::BLEND * t.band_transition).clamp(0.01, Self::WIDEST),
      sharpness: 2.0_f32.powf(t.roughness_blend.clamp(0.0, 1.0) * 5.0),
    }
  }

  /// Share of each biome in a climate `c`. They add up to 1.
  fn shares(&self, c: Conditions) -> [f32; Biomes::CLIMATE_NAMES.len()] {
    let usable = Self::USABLE_RAIN.0 + Self::USABLE_RAIN.1 * (c.temperature - Self::DORMANT).max(0.0);
    let rain = c.precipitation.min(usable);
    let away = self.biomes.map(|(place, _)| {
      (place.temperature - c.temperature).hypot((place.precipitation - rain) / Self::RAIN_PER_DEGREE)
    });
    let nearest = away.into_iter().fold(f32::INFINITY, f32::min);
    let shares = away.map(|away| smooth_step(1.0 - (away - nearest) / self.blend));
    let sum: f32 = shares.iter().sum();
    shares.map(|share| share / sum)
  }

  /// The ground made of these `shares`, with `rock` in the place of that much of
  /// the tundra.
  fn surface(&self, shares: &[f32; Biomes::CLIMATE_NAMES.len()], rock: (Surface, f32)) -> Surface {
    let mut mixed = Surface { color: [0.0; 3], pbr: [0.0; 2], grass: 0.0 };
    let mut sharp_sum = [0.0; 2];
    for (i, (share, (_, surface))) in shares.iter().zip(&self.biomes).enumerate() {
      if *share <= 0.0 {
        continue;
      }
      let surface = if i == Biomes::TUNDRA { surface.under(rock.0, rock.1) } else { *surface };
      for (sum, c) in mixed.color.iter_mut().zip(surface.color) {
        *sum += share * c;
      }
      mixed.grass += share * surface.grass;
      for k in 0..2 {
        let sharp = if *share < 1.0 { share.powf(self.sharpness) } else { 1.0 };
        mixed.pbr[k] += sharp * surface.pbr[k];
        sharp_sum[k] += sharp;
      }
    }
    mixed.pbr = [0, 1].map(|k| mixed.pbr[k] / sharp_sum[k]);
    mixed
  }
}

/// Two-octave `SuperSimplex` tangent-plane domain warp on the unit sphere, used
/// to twist tier-1 plate boundaries and bend tier-2 [`Ridges`].
struct WarpField {
  octaves: [SuperSimplex; 2],
  freq: f64,
  strength: f32,
}

impl WarpField {
  /// Octave-sum gain keeping warp vector components roughly within `[-1, 1]`.
  const GAIN: f64 = 0.917;

  /// Builds a warp with cell `size` (`4.0..=640.0`) and tangent amplitude `strength` (`0.0..=0.5`).
  fn new(seed: u32, size: f64, strength: f32) -> Self {
    Self {
      octaves: [SuperSimplex::new(seed), SuperSimplex::new(seed.wrapping_add(1))],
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
/// (elevation, biome or [`GroundView`] vertex color, per-biome PBR, grass
/// thickness, and [`Surroundings`] sky occlusion):
///
/// 1. **Plate boundaries** — warped spherical Voronoi plates form the boundary mask.
/// 2. **Boundary noise** — mountains inside the mask ([`Ridges`]), and valleys
///    along it ([`Rifts`]).
struct TerrainSampler {
  /// The real Earth, which then has the heights instead of the two tiers.
  earth: Option<Earth>,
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

  // --- Tier 2: Boundary Ridges and Rifts ---
  ridges: Ridges,
  rifts: Rifts,
  sea_floor: SeaFloor,
  /// Share of the uplift kept where the boundary noise is lowest (`r = 0`).
  ridge_floor: f32,
  /// Uplift added per unit of boundary noise `r`.
  ridge_gain: f32,
  mountain_height: f32,

  /// [`TerrainParams::highest`], as a share of the planet's radius.
  amp: f64,
  /// Levelled for what's built on it.
  grading: Option<Grading>,
  climate: Climate,
  vegetation: Vegetation,
  biomes: BiomeMap,
  /// The seabed and the beach, and where they begin, lowest first.
  seabed: [(f32, Surface); Biomes::BY_DEPTH],
  shore: Surface,
  /// [`Biomes::inland`].
  inland: f32,
  /// Bare rock and cliffs, and where they begin.
  highland: (f32, Surface),
  cliff: (f32, Surface),
  /// [`TerrainParams::drainage`].
  drainage: f32,
  border_noise: SimplexFbm,
  border_strength: f32,
  /// [`TerrainParams::band_transition`].
  band_transition: f32,
  /// What the surface is colored by: biomes, or a map for the builder.
  view: GroundView,
  /// Mean linear multiplier of the albedo texture, applied by [`Land::color`]
  /// where the texture isn't sampled per texel.
  albedo: f32,
  surroundings: Surroundings,
}

impl TerrainSampler {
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

  /// The land of `p`, in the default climate. See [`Self::in_climate`].
  fn from_params(p: &TerrainParams) -> Self {
    let plates = Self::generate_plates(&p.tectonics);
    Self::from_params_and_plates(p, plates)
  }

  /// This land in the climate of `c`.
  fn in_climate(mut self, c: &ClimateParams) -> Self {
    self.climate = Climate::new(c, self.highest());
    if self.earth.is_some() {
      self.climate = self.climate.on_earth(Earth::turned());
    }
    self
  }

  /// [`TerrainParams::highest`].
  fn highest(&self) -> f32 {
    (Planet::RADIUS as f64 * self.amp) as f32
  }

  /// Builds a terrain sampler from `p` and pre-generated `plates` (in the default climate).
  fn from_params_and_plates(p: &TerrainParams, plates: Vec<Plate>) -> Self {
    // More contrast spreads the heights out around the middle (r = 0.5), which
    // rises only up to a contrast of 1: higher belts would just be plateaus.
    let contrast = p.tectonics.ridge_contrast.clamp(0.0, TectonicParams::MAX_CONTRAST);
    let ridge_gain = 0.75 + 0.65 * contrast;
    let ridge_floor = 0.625 + 0.125 * contrast.min(1.0) - 0.5 * ridge_gain;
    let t = &p.tectonics;
    let sea_floor = SeaFloor::new(t, &plates);
    let (edge_offsets, edge_scale) = Self::plate_tilt(&plates, t.tilt.clamp(0.0, 1.0));
    let by_shape = |biome: &Biome| (biome.start, Surface::new(&biome.finish, p));
    let mut seabed = [&p.biomes.ocean_deep, &p.biomes.underwater, &p.biomes.shoreline].map(by_shape);
    seabed.sort_by(|a, b| a.0.total_cmp(&b.0));
    let earth = (p.source == TerrainSource::RealEarth).then(|| Earth::new(&p.earth));
    // The land rises so gently from most coasts that beaches as high as made-up ones, up to
    // 350 m on the real Earth, would cover Florida and half the Amazon: 14 m is enough.
    const EARTH_BEACHES: f32 = 0.04;
    let beaches = if earth.is_some() { EARTH_BEACHES } else { 1. };
    Self {
      amp: if earth.is_some() { p.highest() as f64 / Planet::RADIUS as f64 } else { p.displacement_amp },
      earth,
      plates,
      edge_offsets,
      edge_scale,

      boundary_warp: {
        let (size, strength) = t.boundary_warp();
        WarpField::new(t.seed.wrapping_add(7_919), size, strength)
      },
      boundary_width: t.boundary_width.clamp(0.04, 0.45),

      ridges: Ridges::new(t),
      rifts: Rifts::new(t),
      sea_floor,
      ridge_floor,
      ridge_gain,
      mountain_height: t.mountain_height.clamp(0.0, 1.0),

      grading: None,
      climate: Climate::new(&ClimateParams::default(), p.highest()),
      vegetation: p.vegetation.clone(),
      biomes: BiomeMap::new(p),
      seabed,
      shore: Surface::new(&p.biomes.shoreline.finish, p),
      inland: p.biomes.inland * beaches,
      highland: by_shape(&p.biomes.highland),
      cliff: by_shape(&p.biomes.cliff_face),
      drainage: p.drainage.clamp(0.0, 1.0),
      border_noise: SimplexFbm::from_noise(&p.border_noise, SPHERE_NOISE_SPAN),
      border_strength: p.border_strength.clamp(0.0, 1.0),
      band_transition: p.band_transition.max(0.0),
      view: GroundView::Biomes,
      // The noise averages to 0 (see `AlbedoJob::advance`).
      albedo: (1. - 0.45 * p.albedo_strength.clamp(0., 1.)).powf(2.2),
      surroundings: Surroundings::default(),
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
    let c = Self::convergence(a, b, Self::edge_middle(a, b));
    let (conv, quiet, div) = match (a.continental, b.continental) {
      (true, true) => (0.45, -0.06, -0.32),
      (true, false) => (0.40, -0.30, -0.32),
      (false, true) => (-0.15, 0.25, 0.25),
      (false, false) => (-0.10, 0.0, 0.20),
    };
    conv * c.max(0.0) + div * (-c).max(0.0) + quiet * (1.0 - c.abs())
  }

  /// The middle of the edge between plates `a` and `b`.
  fn edge_middle(a: &Plate, b: &Plate) -> Vector3<f32> {
    let sum = a.center + b.center;
    if sum.norm_squared() > 1e-8 {
      return sum.normalize();
    }
    // Antipodal plates share a whole great circle, so take any point on it.
    let helper = if a.center.x.abs() < 0.9 { Vector3::x() } else { Vector3::y() };
    a.center.cross(&helper).normalize()
  }

  /// How fast plates `a` and `b` collide (`0..=1`) or part (`-1..=0`) at `dir`.
  fn convergence(a: &Plate, b: &Plate, dir: Vector3<f32>) -> f32 {
    let raw = b.center - a.center;
    let across = raw - dir * raw.dot(&dir);
    if across.norm_squared() <= 1e-10 {
      return 0.0;
    }
    (a.spin_axis - b.spin_axis).cross(&dir).dot(&across.normalize()).clamp(-1.0, 1.0)
  }

  /// How fast plates `i` and `j` slide past each other at `dir` (`0..=1`).
  fn shear(&self, i: usize, j: usize, dir: Vector3<f32>) -> f32 {
    let (a, b) = (&self.plates[i], &self.plates[j]);
    let raw = b.center - a.center;
    let across = (raw - dir * raw.dot(&dir)).normalize();
    let moved = (a.spin_axis - b.spin_axis).cross(&dir);
    (moved - across * moved.dot(&across)).norm().min(1.0)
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
  /// where bumps (ridges, arcs) form, and the depth of the [`Rifts`], for a mesh
  /// with `spacing` (radians) between vertices.
  fn eval_tectonic_field(&self, dir: Vector3<f32>, spacing: f32) -> TectonicField {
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
    // Of `[depth, floor]`: where rifts and trenches meet, the sum of the fourth
    // powers makes a smooth maximum. Their plain sum would dig a pit.
    let mut cuts = [0.0_f32; 2];
    let mut cut = |full: f32, shape: [f32; 2]| {
      for (sum, share) in cuts.iter_mut().zip(shape) {
        *sum += (full * share).powi(4);
      }
    };
    let mut warped = None;
    let mut roughness = None;
    let mut colliding = 0.0_f32;
    let mut variation = None;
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
        // How much farther the pair is than the nearest plate, with both minima
        // softened: switching from one plate to the next would leave creases.
        let off_seam = -(blend[i] + blend[j]).max(1e-12).ln() / softmax_k;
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
        // Ridges in the ocean are drawn where the sea floor has them.
        let seam_hl = if pi.continental || pj.continental { seam_hl } else { seam_hl * (1.0 - SeaFloor::parting(c)) };
        if c > 0.0 {
          conv_debug = conv_debug.max((c * 1.4).min(1.0) * seam_hl);
        } else if c < 0.0 {
          div_debug = div_debug.max(((-c) * 1.4).min(1.0) * seam_hl);
        }
        let trans = s * (1.0 - c.abs()).max(0.0);
        trans_debug = trans_debug.max((trans * 1.4).min(1.0) * seam_hl);

        // Transform fault scarp / ridge texture (all plate pairs with land).
        // (The noise would draw every fold of an edge on the smooth ocean floor.)
        if trans > 1e-4 && (pi.continental || pj.continental) {
          let fault_band = bell(u * 2.4) * fade;
          transform_weight += trans * fault_band;
        }

        // `u` for the rifts, which wind: how far the warp moves the point across
        // the boundary, which `raw_n` points across.
        let bent = |warped: &mut Option<Vector3<f32>>| {
          let moved = *warped.get_or_insert_with(|| self.ridges.warp.apply(dir)) - dir;
          Rifts::bend(u, -moved.dot(&raw_n) * 2.0 * self.edge_scale[i * n + j] / bw)
        };
        let warped_at = |warped: Option<Vector3<f32>>| warped.map_or([0.0; 3], |w| [w.x as f64, w.y as f64, w.z as f64]);

        // --- Land–Land ---
        if pi.continental && pj.continental {
          if c > 0.0 {
            // Symmetric wide folded mountain belt (Himalayan collision).
            let b = bell(u) * fade;
            uplift += self.mountain_height * c * b;
          } else if c < 0.0 {
            // Continental rift valley with subtle raised shoulders.
            let full = self.rifts.depth * -c;
            let u = bent(&mut warped);
            shoulder_uplift += 0.14 * full * bell((u.abs() - 0.50) * 2.2) * fade;
            let x = u / Rifts::VALLEY;
            if x.abs() < 1.0 {
              let p = warped_at(warped);
              let rough = *roughness.get_or_insert_with(|| (self.ridges.roughness * self.ridges.roughness(p, spacing)) as f32);
              let deeper = *variation.get_or_insert_with(|| self.rifts.variation(p, spacing));
              cut(full * deeper, self.rifts.valley(x, fade, rough, spacing / (bw * Rifts::VALLEY)));
            }
          }
        }

        // How far on the overriding side of its middle the boundary is, and its
        // half-width.
        let mut trench = None;

        // --- Land–Ocean subduction: ocean trench + coastal volcanic arc on the land side ---
        if pi.continental != pj.continental && c > 0.0 {
          let s_land = if pi.continental { u } else { -u };
          let arc = bell((s_land - 0.42) / 0.58) * fade;
          uplift += self.mountain_height * 0.85 * c * arc;
          trench = Some((if pi.continental { 0.32 } else { -0.32 }, 0.48));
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
            let arc = bell((s_override - 0.38) / 0.50) * fade;
            uplift += self.mountain_height * 0.72 * c * arc;
            trench = Some((if i_overrides { 0.30 } else { -0.30 }, 0.45));
          }
        }

        if let Some((offset, width)) = trench {
          colliding += c * bell(u) * fade;
          let x = (bent(&mut warped) + offset).abs() / width;
          if x < 1.0 {
            let deeper = *variation.get_or_insert_with(|| self.rifts.variation(warped_at(warped), spacing));
            cut(Rifts::TRENCH * self.rifts.depth * c * deeper * fade, Rifts::trench(x, spacing / (bw * width)));
          }
        }
      }
    }

    let [rift_carve, canyon_floor] = cuts.map(|sum| sum.sqrt().sqrt());
    // Neither coasts nor what rises and sinks where plates collide.
    let open_sea = smooth_fade(land_mask / 0.3) * smooth_fade(1.5 * colliding);
    let mut sea_floor = 0.0;
    if open_sea > 0.0 {
      let floor = self.sea_floor_at(dir, p_w, base_elev, spacing);
      sea_floor = open_sea * floor.height;
      div_debug = div_debug.max(open_sea * floor.div_debug);
      trans_debug = trans_debug.max(open_sea * floor.trans_debug);
      // Ocean plates meet where the sea floor has their ridge.
      let [a, b] = [a_idx, floor.plate].map(|k| &self.plates[k]);
      if !a.continental && !b.continental && Self::convergence(a, b, dir) < 0.0 {
        a_idx = floor.plate;
      }
    }
    TectonicField {
      primary_plate: a_idx,
      land_mask,
      base_elev,
      uplift,
      rift_carve,
      canyon_floor,
      warped,
      sea_floor,
      shoulder_uplift,
      transform_weight,
      conv_debug,
      div_debug,
      trans_debug,
    }
  }

  /// The [`SeaFloor`] at `dir` (`twisted` by the plates' edges), where the plates
  /// are `base` high.
  fn sea_floor_at(&self, dir: Vector3<f32>, twisted: Vector3<f32>, base: f32, spacing: f32) -> OceanBed {
    let floor = &self.sea_floor;
    let n = self.plates.len().min(MAX_PLATES);
    let p = (dir + (twisted - dir) * SeaFloor::TWIST).normalize();
    let mut d2 = [0.0_f32; MAX_PLATES];
    let mut bed = OceanBed::default();
    for (i, plate) in self.plates.iter().take(n).enumerate() {
      d2[i] = (2.0 * (1.0 - p.dot(&plate.center))).max(0.0);
      if d2[i] < d2[bed.plate] {
        bed.plate = i;
      }
    }
    let nearest = d2[bed.plate].sqrt();

    let (mut swell, mut crack, mut share_sum) = (0.0_f32, 0.0_f32, 0.0_f32);
    // `(i, j, weight)` of the edges that hills run along.
    let mut edges = [(0usize, 0usize, 0.0_f32); 24];
    let mut len = 0;
    for i in 0..n {
      // Each plate has the ridges on its edges. Where plates meet, they blend.
      let di = d2[i].sqrt();
      let share = smooth_fade((di - nearest) / self.boundary_width);
      if share <= 0.0 {
        continue;
      }
      share_sum += share;
      if self.plates[i].continental {
        continue;
      }
      let mut highest = 0.0_f32;
      // How far each edge counts as, for the direction of the hills.
      let mut away = [f32::INFINITY; MAX_PLATES];
      let mut closest = f32::INFINITY;
      for j in 0..n {
        let k = i * n + j;
        if j == i {
          continue;
        }
        let d = ((d2[j] - d2[i]) * self.edge_scale[k]).abs();
        if d < floor.reach && !self.plates[j].continental {
          let c = Self::convergence(&self.plates[i], &self.plates[j], dir);
          let parting = SeaFloor::parting(c);
          highest += (parting * floor.swell(d)).powi(4);
          // The crack ends where a third plate gets nearer than both.
          let off = 0.5 * (di + d2[j].sqrt()) - nearest;
          if i < j && parting > 0.0 && off < self.boundary_width {
            crack += (parting * smooth_fade(off / (0.3 * self.boundary_width))).powi(2) * floor.crack(d, spacing);
            let tint = parting * bell(d / self.boundary_width * 2.8) * smooth_fade(off / (0.6 * self.boundary_width));
            bed.div_debug = bed.div_debug.max((-c * 1.4).clamp(0.0, 1.0) * tint);
            bed.trans_debug = bed.trans_debug.max(1.4 * (1.0 - c.abs()) * self.shear(i, j, dir) * tint);
          }
        }
        away[j] = d + (1.0 - floor.ridges[k]) * SeaFloor::NO_RIDGE;
        closest = closest.min(away[j]);
      }
      let weights = away.map(|away| (1.0 - (away - closest) / SeaFloor::TURN).max(0.0).powi(2));
      let sum: f32 = weights[..n].iter().sum();
      for (j, weight) in weights[..n].iter().enumerate().filter(|(_, w)| **w > 0.0) {
        let weight = share * weight / sum;
        // From the other plate it's the same edge, with the same hills.
        if let Some(edge) = edges[..len].iter_mut().find(|e| (e.0, e.1) == (j, i)) {
          edge.2 += weight;
        } else if len < edges.len() {
          edges[len] = (i, j, weight);
          len += 1;
        }
      }
      swell += share * highest.sqrt().sqrt();
    }
    swell /= share_sum;
    bed.height = floor.rise * swell;

    // Hills stay below the sea.
    let deep = smooth_step((-(base + bed.height) - 0.08) / (0.12 + 0.6 * floor.height));
    bed.height -= crack;
    let height = floor.height * deep * (SeaFloor::FAR + (1.0 - SeaFloor::FAR) * (2.0 * swell).min(1.0));
    if height > 1e-5 {
      // Two directions' hills blend by height: turning one into the other would swirl.
      for &(i, j, weight) in &edges[..len] {
        let across = (self.plates[i].center - self.plates[j].center) * 2.0 * self.edge_scale[i * n + j];
        bed.height += height * weight / share_sum * floor.hills(dir, across, spacing);
      }
    }
    bed
  }

  /// Tier 2: plate base elevation plus the [`Ridges`] inside the boundary mask,
  /// less the [`Rifts`] (from field `ts` at `dir`), for a mesh with `spacing`
  /// (radians) between vertices: ridged mountains on convergent belts and arcs, a
  /// scarp along transform faults.
  fn landform(&self, dir: Vector3<f32>, ts: &TectonicField, spacing: f32) -> Landform {
    let relief = ts.uplift + ts.shoulder_uplift + ts.rift_carve;
    let base = ts.base_elev + ts.sea_floor;
    if relief < 1e-5 && ts.transform_weight < 1e-5 {
      return Landform { height: base, ridge: 0.0 };
    }
    let (mut height, mut crests) = (base + ts.shoulder_uplift, 0.0);
    let mut mountains = 0.5;
    if ts.uplift > 1e-5 || ts.transform_weight > 1e-5 {
      let warped = ts.warped.unwrap_or_else(|| self.ridges.warp.apply(dir));
      let crest;
      (mountains, crest) = self.ridges.mountains([warped.x as f64, warped.y as f64, warped.z as f64], spacing);
      height += ts.uplift * self.mountain(mountains);
      crests = ts.uplift * crest;
    }
    height -= ts.rift_carve;
    height += ts.transform_weight * 0.12 * self.mountain_height * (mountains - 0.45);
    let ridge = if relief > 1e-5 { (crests - ts.canyon_floor) / relief * smooth_step(relief / 0.15) } else { 0.0 };
    Landform { height, ridge }
  }

  /// Share of a belt's height that mountains reach where the noise is `r`. It
  /// levels off above 0, or high contrast would dig pits between mountains.
  fn mountain(&self, r: f32) -> f32 {
    const LEVEL_OFF: f32 = 0.2;
    let share = self.ridge_floor + self.ridge_gain * r;
    0.5 * (share + share.hypot(LEVEL_OFF))
  }

  /// Roughly the height at `dir`, without detail under [`Self::COARSE`]: good
  /// enough to tell land from sea by.
  fn coarse_height(&self, dir: Vector3<f32>) -> f32 {
    self.landform(dir, &self.eval_tectonic_field(dir, Self::COARSE), Self::COARSE).height
  }

  /// Detail (radians, about 600 m) that a coast hardly moves for.
  const COARSE: f32 = 0.01;

  /// Evaluates the normalized soft-clamped terrain elevation in `(-1.0, 1.0)` at `dir`
  /// by running both tiers in order: boundary mask → mountains and rifts.
  #[cfg(test)]
  fn evaluate_height(&self, dir: Vector3<f32>) -> f32 {
    self.height_from_field(dir, &self.eval_tectonic_field(dir, 0.0), 0.0)
  }

  /// [`Self::evaluate_height`] from an already evaluated tectonic field `ts` at
  /// `dir`, for a mesh with `spacing` (radians) between vertices.
  #[cfg(test)]
  fn height_from_field(&self, dir: Vector3<f32>, ts: &TectonicField, spacing: f32) -> f32 {
    self.shape(dir, ts, spacing).height
  }

  /// Soft-clamped [`Landform`] (`height` in `(-1.0, 1.0)` and `ridge` map) from
  /// an already evaluated tectonic field `ts` at `dir`, for a mesh with
  /// `spacing` (radians) between vertices.
  fn shape(&self, dir: Vector3<f32>, ts: &TectonicField, spacing: f32) -> Landform {
    let ground = self.landform(dir, ts, spacing);
    Landform { height: Self::soft_clamp(ground.height), ..ground }
  }

  /// Keeps heights within `(-1.0, 1.0)`.
  fn soft_clamp(h: f32) -> f32 {
    (h * 1.15).tanh()
  }

  /// The ground at `dir`, `altitude` % up, `steepness` degrees steep and at
  /// `ridge` in the ridge map, seen at a detail of `spacing` (radians between the
  /// vertices of a mesh, or the pixels of a map). It goes by these alone, so it
  /// can be asked about any point.
  fn ground(&self, dir: Vector3<f32>, altitude: f32, steepness: f32, ridge: f32, spacing: f32) -> Surface {
    /// Degrees over which a cliff takes over.
    const CLIFF_EDGE: f32 = 8.0;
    /// Share of its steepness that ground loses each time the triangles double.
    const COARSER: f32 = 0.07;
    /// Triangles (radians, about 6 m) up to which the ground's shape is whole.
    const FINE: f32 = 1e-4;
    /// How much higher (% of Strength) a ridge counts as than it is, and a canyon floor as
    /// lower.
    const RIDGE_LIFT: f32 = 14.0;
    /// Most the noise moves the steepness cliffs begin at (degrees).
    const CLIFF_WANDER: f32 = 10.0;
    /// Most the noise changes the climate that the ground goes by (°C, mm per year).
    const CLIMATE_WANDER: Conditions = Conditions { temperature: 12.0, precipitation: 800.0 };
    // On the real Earth some lakes lie high up, and some land under the sea.
    let shore = self.earth.as_ref().map_or(0., |earth| 100. * earth.water_level(dir) / self.highest());
    if altitude <= shore {
      return self.seabed(altitude - shore);
    }
    let wander = self.border_wander(dir);
    // Wind packs snow along the ridges and it slides off into the canyons.
    let crest = ridge * RIDGE_LIFT * smooth_step((altitude - 25.0) / 25.0);
    let climate = self.climate.at(dir, (altitude + crest) * 0.01 * self.highest());
    let shares = self.biomes.shares(Conditions {
      temperature: climate.temperature + wander * CLIMATE_WANDER.temperature,
      precipitation: climate.precipitation + wander * CLIMATE_WANDER.precipitation,
    });
    let snow = shares[Biomes::SNOW];
    // Moving a border by a share of its elevation leaves the waterline alone.
    let wandered = altitude * (1.0 + wander);
    let above = |start: f32, width: f32| smooth_step((wandered - start) / width.max(1e-3) + 1.0);
    let inland = self.biomes.surface(&shares, (self.highland.1, above(self.highland.0, 2.0 * self.band_transition)));
    // Snow lies on the beach too.
    let beach_edge = self.band_transition.min(0.5 * self.inland);
    let from_shore = wandered - shore;
    let grown = if self.earth.is_some() {
      // Without a slope the beach ends at any height above the water: it's flat enough.
      smooth_step((from_shore - self.inland) / beach_edge.max(1e-3) + 1.0)
    } else {
      above(self.inland, beach_edge)
    };
    let ground = self.seabed(from_shore).under(inland, grown.max(snow));
    // A coarse mesh cuts the corners off steep ground. What's left of a cliff
    // is as steep as this, so that it has its color from afar too.
    let coarse = (spacing.max(FINE) / FINE).log2();
    let start = self.cliff.0 * (1.0 - COARSER * coarse).max(0.4) + wander * CLIFF_WANDER;
    // Beaches and the seabed have no cliffs.
    let cliff = smooth_step((steepness - start) / CLIFF_EDGE + 0.5) * smooth_step((altitude - shore) / 3.0);
    // Sand and gravel washed into the canyons, below the snow. On coarse
    // triangles the lines are widened so vertices don't miss parts of them and
    // leave rows of dots.
    let fine = 1.0 - smooth_step(spacing / FINE - 0.5);
    let washed = self.drainage * smooth_step((-ridge - 0.1 - 0.4 * fine) / 0.4) * (1.0 - snow);
    ground.under(self.cliff.1, cliff).under(self.shore, washed)
  }

  /// How far the borders of biomes are off at `dir`: up to about half of what
  /// they are at, and none at a [`TerrainParams::border_strength`] of 0.
  fn border_wander(&self, dir: Vector3<f32>) -> f32 {
    /// Brings the noise, about ±0.16 as a rule, to about ±0.5.
    const GAIN: f32 = 3.0;
    if self.border_strength > 0.0 {
      (self.border_noise.sample(dir) * 2.0 - 1.0) * GAIN * self.border_strength
    } else {
      0.0
    }
  }

  /// Share of the sea at `dir` that's ice. Its edge wanders like a biome's.
  fn sea_ice(&self, dir: Vector3<f32>) -> f32 {
    // Temperature span (°C) over which ice transitions, and max noise wander.
    const EDGE: f32 = 1.5;
    const WANDER: f32 = 6.0;
    let frost = self.climate.sea_frost(dir);
    // Far from the edge the noise makes no difference.
    if frost.abs() > Climate::NEAR_FREEZING.min(EDGE + WANDER) {
      return if frost > 0.0 { 1.0 } else { 0.0 };
    }
    smooth_step((frost + self.border_wander(dir).clamp(-1.0, 1.0) * WANDER) / EDGE + 0.5)
  }

  /// Evaluates the linear-RGB debug overlay color at `dir`: per-plate muted
  /// tints by crust type (green land, blue ocean), plus White (convergent),
  /// Teal (divergent), and Red (transform) tectonic seam highlights.
  #[cfg(test)]
  fn debug_color(&self, dir: Vector3<f32>) -> [f32; 3] {
    self.debug_color_from_field(&self.eval_tectonic_field(dir, 0.0), 0.0)
  }

  /// Linear-RGB [`GroundView::Plates`] color from an already evaluated tectonic
  /// field: per-plate muted tints (green land, blue ocean, darker the deeper it is
  /// at elevation percentage `altitude`) with white (convergent), teal
  /// (divergent), and red (transform) seam highlights.
  fn debug_color_from_field(&self, ts: &TectonicField, altitude: f32) -> [f32; 3] {
    /// Elevations (%) of the darkest and the lightest ocean floor.
    const DEPTHS: [f32; 2] = [-65.0, -22.0];
    let plate = &self.plates[ts.primary_plate];
    let shallow = ((altitude - DEPTHS[0]) / (DEPTHS[1] - DEPTHS[0])).clamp(0.0, 1.0);
    let shade = 0.15 + 2.6 * shallow * shallow;
    let ocean = plate.ocean_debug_color.map(|c| c * shade);
    let base = [
      ocean[0] + (plate.land_debug_color[0] - ocean[0]) * ts.land_mask,
      ocean[1] + (plate.land_debug_color[1] - ocean[1]) * ts.land_mask,
      ocean[2] + (plate.land_debug_color[2] - ocean[2]) * ts.land_mask,
    ];
    let total = ts.conv_debug + ts.div_debug + ts.trans_debug;
    if total > 1e-4 {
      let inv = 1.0 / total;
      // White = convergent mountains, Teal = divergent rifts, Red = transform shear faults.
      let seam_col = [
        (0.95 * ts.conv_debug + 0.01 * ts.div_debug + 0.90 * ts.trans_debug) * inv,
        (0.95 * ts.conv_debug + 0.60 * ts.div_debug + 0.05 * ts.trans_debug) * inv,
        (0.95 * ts.conv_debug + 0.50 * ts.div_debug + 0.04 * ts.trans_debug) * inv,
      ]
      // The ocean floor's shape shows through.
      .map(|c| c * (1.0 + (shade.min(1.0) - 1.0) * 0.6 * (1.0 - ts.land_mask)));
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

  /// The seabed and the beach at elevation percentage `altitude`, fading from one
  /// to the next.
  fn seabed(&self, altitude: f32) -> Surface {
    let [(first, mut surface), ..] = self.seabed;
    let mut below = first;
    for (start, next) in &self.seabed[1..] {
      surface = surface.under(*next, ((altitude - below) / (start - below).max(1e-5)).clamp(0.0, 1.0));
      below = *start;
    }
    surface
  }
}

impl SurfaceSampler for TerrainSampler {
  fn earth(&self) -> Option<&Earth> {
    self.earth.as_ref()
  }

  fn vegetation(&self) -> Vegetation {
    self.vegetation.clone()
  }

  /// Elevation (m above [`Planet::RADIUS`]) and ridge map value (`-1..=1`).
  fn elevation_for(&self, dir: Vector3<f32>, spacing: f32) -> (f32, f32) {
    let graded = |height: f32| self.grading.as_ref().map_or(height, |g| g.apply(dir, height, spacing));
    if let Some(earth) = &self.earth {
      return (graded(earth.height(dir, spacing)), 0.);
    }
    let max_disp = (Planet::RADIUS as f64 * self.amp) as f32;
    let ground = self.shape(dir, &self.eval_tectonic_field(dir, spacing), spacing);
    let height = (ground.height * max_disp).max(1.0 - Planet::RADIUS);
    (graded(height), ground.ridge)
  }

  /// On the real Earth from the tiles that are here: it's asked of patches that may never
  /// be built.
  fn rough_radius(&self, dir: Vector3<f32>) -> f32 {
    match &self.earth {
      Some(earth) => Planet::RADIUS + earth.rough_height(dir),
      None => self.radius(dir),
    }
  }

  fn paint(&self, dir: Vector3<f32>, shape: (f32, f32), steepness: f32, spacing: f32) -> ([f32; 3], [f32; 2]) {
    let (color, pbr, _) = self.paint_with_grass(dir, shape, steepness, spacing);
    (color, pbr)
  }

  /// The maps of what makes the biomes have no grass.
  fn paint_with_grass(
    &self,
    dir: Vector3<f32>,
    (radius, ridge): (f32, f32),
    steepness: f32,
    spacing: f32,
  ) -> ([f32; 3], [f32; 2], f32) {
    let max_disp = (Planet::RADIUS as f64 * self.amp) as f32;
    // Maps are matte, so glossy biome roughness does not wash their colors out.
    const MATTE: [f32; 2] = [0.92, 0.0];
    match self.view {
      GroundView::Biomes => {}
      // It isn't made of plates.
      GroundView::Plates if self.earth.is_some() => {}
      GroundView::Plates => {
        let altitude = Self::elevation_percent(radius, max_disp);
        return (self.debug_color_from_field(&self.eval_tectonic_field(dir, spacing), altitude), MATTE, 0.);
      }
      GroundView::Temperature => {
        let altitude = Self::elevation_percent(radius, max_disp) / 100. * max_disp;
        return (GroundView::temperature_color(self.climate.at(dir, altitude).temperature), MATTE, 0.);
      }
      GroundView::Rain => return (GroundView::rain_color(self.climate.at_sea_level(dir).precipitation), MATTE, 0.),
      GroundView::Clouds => return (GroundView::cloud_color(self.climate.clouds(dir).cover), MATTE, 0.),
    }
    let ground = self.ground(dir, Self::elevation_percent(radius, max_disp), steepness, ridge, spacing);
    (ground.color, ground.pbr, ground.grass)
  }

  fn surroundings(&self, dir: Vector3<f32>, spacing: f32, ridge: f32) -> [f32; 4] {
    /// Share of the sky that the walls of a canyon hide from its floor: more than
    /// the grid can tell, whose points are too far apart.
    const CANYON: f32 = 0.35;
    let view = self.surroundings.at(self, dir, spacing);
    let [r, g, b] = view.color;
    [r, g, b, 1. - (1. - view.hidden) * (1. - CANYON * smooth_step(-ridge))]
  }
}

impl Land for TerrainSampler {
  fn lie(&self, dir: Vector3<f32>, spacing: f32) -> (f32, f32) {
    self.shape_for(dir, spacing)
  }

  fn water(&self, dir: Vector3<f32>) -> f32 {
    self.earth.as_ref().map_or(Planet::RADIUS, |earth| Planet::RADIUS + earth.water_level(dir))
  }

  fn missing(&self) -> usize {
    self.earth.as_ref().map_or(0, |earth| earth.tiles().misses())
  }

  fn arrivals(&self) -> usize {
    self.earth.as_ref().map_or(0, |earth| earth.tiles().arrivals())
  }

  fn color(&self, dir: Vector3<f32>, (radius, ridge): (f32, f32), steepness: f32, spacing: f32) -> [f32; 3] {
    let altitude = Self::elevation_percent(radius, self.highest());
    let mut ground = self.ground(dir, altitude, steepness, ridge, spacing);
    if radius <= self.water(dir) {
      ground.color = WaterSampler::ICE.map(|ice| ice * self.sea_ice(dir));
    }
    ground.color.map(|c| c * self.albedo)
  }
}

/// Ocean wave sampler on the unit sphere driven by [`Fbm<OpenSimplex>`], tinted
/// by [`WaterParams::color`] on open water and lakes and [`Self::ICE`] where frozen.
///
/// **Shore mask:** waves fade in from the coast, from none at the coastline
/// to full strength [`WaterParams::shore_fade`] out, so the water never rises
/// through the land and the coastline stays where the land meets sea level.
/// How far out a point is comes from the depth and the seabed's slope there.
/// Fading by distance rather than depth keeps the fade as narrow on gentle
/// shores as on steep ones: shallow seas keep their swell, and steep coasts
/// get no wall of water. Crests and troughs bend over softly before a share
/// of the depth ([`Self::CREST_SHARE`], [`Self::TROUGH_SHARE`]): troughs never
/// bare the seabed as fake islands, and by a cliff the distance misses the
/// water slopes no more than that share of the cliff.
///
/// **Ice** covers the sea where it's cold enough, and lies flat.
///
/// **Lakes** lie flat, and keep only a hint of the fine ripples: waves need the
/// open sea to build up (see [`OpenSea`]).
struct WaterSampler {
  noise: Fbm<OpenSimplex>,
  amp_norm: f64,
  amp: f64,
  /// See [`WaterParams::shore_fade`].
  shore_fade: f32,
  color: [f32; 3],
  /// Roughness of ice, relative to that of the water.
  ice_roughness: f32,
  /// Land heights, for the shore mask and to tell which water is under land, and
  /// the climate.
  land: TerrainSampler,
  /// Tectonic shape used to cache [`Self::open_sea`] across water-only edits.
  tectonics: TectonicParams,
  /// Lazy map distinguishing open sea from inland lakes.
  open_sea: OnceCell<Rc<OpenSea>>,
}

thread_local! {
  /// The last map made, and its land: most changes to the water keep it.
  static LAST_SEA: RefCell<Option<(TectonicParams, Rc<OpenSea>)>> = const { RefCell::new(None) };
}

impl WaterSampler {
  /// Steepest average slope down to the sea that [`Self::buried`] allows for.
  const STEEPEST_SHORE: f32 = 0.5;
  /// Share of the depth a crest may rise, near the coast: right by it, where
  /// [`Self::coast_distance`] can miss a cliff, water then slopes no more
  /// than this share of the seabed.
  const CREST_SHARE: f32 = 0.6;
  /// Share of the depth a trough may sink, keeping the seabed covered.
  const TROUGH_SHARE: f32 = 0.45;
  /// How far (m) anything is seen under water: only a hundredth of its bluest light is left
  /// there (`exp(-4.6)`), where the water's clearest (`DEEP_MURK` in `water.wgsl`, per m).
  const SEEN: f32 = 4.6 / 0.012;
  /// Distance (m) over which [`Self::coast_distance`] measures the seabed's
  /// slope.
  const COAST_STEP: f32 = 50.0;
  /// Depth, in wave strengths, past which the swell is full whatever the
  /// seabed's slope: a steep slope far under the waves isn't a coast.
  const DEEP_WAVES: f32 = 5.0;
  /// Gentlest seabed slope [`Self::coast_distance`] reckons with.
  const FLATTEST_SEABED: f32 = 1e-4;
  /// Share of the fine ripples (the normal map) that lakes keep.
  const LAKE_RIPPLES: f32 = 0.1;
  /// Linear RGB albedo of snow-covered sea ice.
  const ICE: [f32; 3] = [0.62, 0.69, 0.74];
  /// PBR roughness of sea ice.
  const ICE_ROUGHNESS: f32 = 0.6;

  /// Waves from `p`, masked by the land of `land`.
  fn from_params(p: &WaterParams, land: &TerrainParams) -> Self {
    let (noise, amp_norm) = p.displacement.build_fbm(SPHERE_NOISE_SPAN);
    Self {
      noise,
      amp_norm,
      amp: p.displacement_amp,
      shore_fade: p.shore_fade,
      color: p.linear_color(),
      ice_roughness: Self::ICE_ROUGHNESS / p.roughness.max(0.04),
      land: TerrainSampler::from_params(land),
      tectonics: land.tectonics.clone(),
      open_sea: OnceCell::new(),
    }
  }

  /// This water in the climate of `c` (see [`TerrainSampler::in_climate`]).
  fn in_climate(mut self, c: &ClimateParams) -> Self {
    self.land = self.land.in_climate(c);
    self
  }

  /// Which water is open sea. Made on first use: that takes a tenth of a second.
  fn open_sea(&self) -> &OpenSea {
    debug_assert!(self.land.earth.is_none(), "the real Earth has its own");
    self.open_sea.get_or_init(|| {
      LAST_SEA.with_borrow_mut(|last| match last {
        Some((land, sea)) if *land == self.tectonics => sea.clone(),
        _ => {
          // Fine detail hardly moves a coast, and costs a lot to work out.
          let sea = Rc::new(OpenSea::new(|dir| self.land.coarse_height(dir) < 0.));
          *last = Some((self.tectonics.clone(), sea.clone()));
          sea
        }
      })
    })
  }

  /// The water at `dir`, or the ice on it, where the sea is `open` (see
  /// [`OpenSea::at`]): for water what [`TerrainSampler::ground`] is for land.
  fn water(&self, dir: Vector3<f32>, open: f32) -> Surface {
    // Water is no metal: the shader takes the second value as ripple strength.
    let water = Surface { color: self.color, pbr: [1., Self::LAKE_RIPPLES + (1. - Self::LAKE_RIPPLES) * open], grass: 0. };
    let ice = Surface { color: Self::ICE, pbr: [self.ice_roughness, water.pbr[1]], grass: 0. };
    water.under(ice, self.land.sea_ice(dir))
  }

  /// How open the sea is at `dir`, less its ice.
  fn openness(&self, dir: Vector3<f32>) -> f32 {
    let open = self.land.earth.as_ref().map_or_else(|| self.open_sea().at(dir), |earth| earth.open_sea(dir));
    open * (1. - self.land.sea_ice(dir))
  }

  /// Height (m) of the water at `dir` above [`Planet::RADIUS`] when it's still: lakes of
  /// the real Earth have their own.
  fn level(&self, dir: Vector3<f32>) -> f32 {
    self.land.earth.as_ref().map_or(0., |earth| earth.water_level(dir))
  }

  /// Height (m) of the surface above its [`Self::level`] at `dir`, where the
  /// sea is `open` (see [`OpenSea::at`]), on a mesh `spacing` radians apart.
  /// The depth is the land's on a mesh as fine: a coarse water patch fades its
  /// waves by the seabed its vertices would see, not by bumps between them.
  /// With it comes the land's height (m) there, or 0 if there was no need to look.
  fn rise(&self, dir: Vector3<f32>, open: f32, spacing: f32) -> (f32, f32) {
    let wave = (self.amp * Planet::RADIUS as f64) as f32 * open;
    // Without waves there's nothing to mask (the land is costly to sample).
    if wave <= 0. {
      return (0., 0.);
    }
    let land = self.land.elevation_for(dir, spacing).0;
    let depth = -land;
    if depth <= 0. {
      return (0., land);
    }
    let deep = Self::DEEP_WAVES * wave;
    let distance = if depth < deep { self.coast_distance(dir) } else { f32::INFINITY };
    let n = self.noise.get([dir.x as f64, dir.y as f64, dir.z as f64]) / self.amp_norm;
    (Self::shore_mask(wave * n as f32, depth, distance, self.shore_fade, deep), land)
  }

  /// Roughly how far (m) the coast is from `dir`: the depth over the
  /// seabed's slope, both of the land without its detail under
  /// [`TerrainSampler::COARSE`]. Bumps of the seabed would make a slope from
  /// the detailed land jump about, and the fade with it, into walls of water.
  fn coast_distance(&self, dir: Vector3<f32>) -> f32 {
    let (t1, t2) = tangent_frame(dir);
    let depth_at = |d: Vector3<f32>| match &self.land.earth {
      // The open sea is at 0.
      Some(earth) => -earth.height(d.normalize(), TerrainSampler::COARSE),
      None => -TerrainSampler::soft_clamp(self.land.coarse_height(d.normalize())) * self.land.highest(),
    };
    let depth = depth_at(dir);
    let reach = Self::COAST_STEP / Planet::RADIUS;
    let slope = (depth_at(dir + t1 * reach) - depth).hypot(depth_at(dir + t2 * reach) - depth) / Self::COAST_STEP;
    depth.max(0.) / slope.max(Self::FLATTEST_SEABED)
  }

  /// Wave displacement `disp` (m) masked at ocean `depth` (m, negative on
  /// land), `distance` (m) from the coast: faded in over the first `fade`
  /// metres from the coast (or by `deep` metres of depth, if sooner), and
  /// kept under a share of the depth, troughs above the seabed.
  fn shore_mask(disp: f32, depth: f32, distance: f32, fade: f32, deep: f32) -> f32 {
    if depth <= 0. {
      return 0.;
    }
    let x = (distance / fade.max(0.1)).max(depth / deep.max(0.1)).min(1.);
    let faded = disp * x * x * (3. - 2. * x);
    // Troughs stay over the seabed, and crests under a share of the depth too
    // (more, as they bare nothing). Softly: well under the cap a wave is left
    // as it is, and nearer it bends over smoothly, with no kinks.
    let cap = if faded >= 0. { Self::CREST_SHARE } else { Self::TROUGH_SHARE } * depth;
    faded / (1. + (faded / cap).powi(4)).powf(0.25)
  }
}

impl SurfaceSampler for WaterSampler {
  fn earth(&self) -> Option<&Earth> {
    self.land.earth.as_ref()
  }

  /// Wave elevation (m above [`Planet::RADIUS`]), and the land's below if it was looked up
  /// (see [`Self::rise`]).
  fn elevation_for(&self, dir: Vector3<f32>, spacing: f32) -> (f32, f32) {
    let (rise, land) = self.rise(dir, self.openness(dir), spacing);
    (self.level(dir) + rise, land)
  }

  fn paint(&self, dir: Vector3<f32>, _shape: (f32, f32), _steepness: f32, _spacing: f32) -> ([f32; 3], [f32; 2]) {
    let water = self.water(dir, self.openness(dir));
    (water.color, water.pbr)
  }

  /// Takes all water for open sea until something needs to know better, rather
  /// than hold up a frame: the workers do, for the patches.
  fn rough_radius(&self, dir: Vector3<f32>) -> f32 {
    if self.land.earth.is_some() {
      // Coarse: this is asked of patches that may never be built, and their tiles with them.
      return Planet::RADIUS + self.level(dir) + self.rise(dir, self.openness(dir), TerrainSampler::COARSE).0;
    }
    Planet::RADIUS + self.rise(dir, self.open_sea.get().map_or(1., |sea| sea.at(dir)) * (1. - self.land.sea_ice(dir)), 0.).0
  }

  /// The floor under the water, for the mirror its surface is from below: its color, and
  /// its height (m) less one, which stays under 0 as the shader asks of all but land.
  /// `land` is its height if that's known (see [`Self::rise`]).
  ///
  /// Patches come about as near as half their edge before they split (`LodEye::RING`).
  /// Where that's out of sight, the floor's left out, and as deep as can be.
  fn surroundings(&self, dir: Vector3<f32>, spacing: f32, land: f32) -> [f32; 4] {
    let edge = spacing * Planet::RADIUS * (1 << Planet::LEAF_SUBDIVISIONS) as f32;
    if 0.5 * edge > Self::SEEN {
      return [0., 0., 0., -Planet::RADIUS];
    }
    let land = if land == 0. { self.land.elevation_for(dir, spacing).0 } else { land };
    let height = (land - self.level(dir)).min(0.5);
    let altitude = TerrainSampler::elevation_percent(Planet::RADIUS + height, self.land.highest());
    let [r, g, b] = self.land.seabed(altitude).color.map(|c| c * self.land.albedo);
    [r, g, b, height - 1.]
  }

  /// Under land: waves stop at the coast, so water lies at sea level there and
  /// only ground dropping to it somewhere in the patch could show it.
  fn buried(&self, dir: Vector3<f32>, reach: f32) -> bool {
    let highest = match &self.land.earth {
      Some(earth) => earth.highest_water(dir, reach / Planet::RADIUS),
      None => 0.,
    };
    self.land.rough_radius(dir) - Planet::RADIUS - highest > 1. + reach * Self::STEEPEST_SHORE
  }
}

/// Generates a seamlessly tileable `size × size` sRGB RGBA8 neutral
/// lighten/darken albedo noise map from 4D-torus [`Fbm<OpenSimplex>`].
///
/// Multiplied with biome vertex colors when [`TerrainParams::albedo_enabled`]
/// is `true`; `strength = 0.0` yields uniform white (untouched base color),
/// while higher values introduce organic light/dark patches.
fn generate_albedo_map(size: u32, params: &NoiseParams, strength: f32) -> TextureSource {
  let mut job = AlbedoJob::new(size, params, strength);
  job.advance(f64::INFINITY);
  job.finish()
}

/// An albedo map being made: by a worker, or here a few rows per frame.
enum AlbedoBuild {
  /// Generated incrementally on the main thread, a few rows per frame.
  Frames(AlbedoJob),
  /// Asked of a worker as request `id`; the inputs are kept in case it has
  /// to be made here after all.
  Worker { id: u32, noise: NoiseParams, strength: f32 },
}

/// The RGBA pixels of [`generate_albedo_map`], for a worker to post back.
// Used by the worker binary only.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn albedo_pixels(size: u32, params: &NoiseParams, strength: f32) -> Vec<u8> {
  let mut job = AlbedoJob::new(size, params, strength);
  job.advance(f64::INFINITY);
  job.pixels
}

/// Albedo map generation that can be spread across frames, a row at a time
/// (see [`generate_albedo_map`]).
struct AlbedoJob {
  fbm: Fbm<OpenSimplex>,
  amp_norm: f64,
  strength: f32,
  size: usize,
  pixels: Vec<u8>,
  next_row: usize,
}

impl AlbedoJob {
  fn new(size: u32, params: &NoiseParams, strength: f32) -> Self {
    let n = size as usize;
    let (fbm, amp_norm) = params.build_fbm(Planet::NORMAL_MAP_SIZE as f64);
    Self {
      fbm,
      amp_norm,
      strength: strength.clamp(0., 1.),
      size: n,
      pixels: vec![0u8; n * n * 4],
      next_row: 0,
    }
  }

  /// Generates rows until `deadline` (ms, see [`now_ms`]); returns `true` once complete.
  fn advance(&mut self, deadline: f64) -> bool {
    use std::f64::consts::TAU;
    let n = self.size;
    let inv = 1. / n as f64;
    let r = 1. / TAU;
    let s = self.strength;
    while self.next_row < n {
      let y = self.next_row;
      let av = TAU * (y as f64 * inv);
      let (sv, cv) = av.sin_cos();
      for x in 0..n {
        let au = TAU * (x as f64 * inv);
        let (su, cu) = au.sin_cos();
        let v = (self.fbm.get([r * cu, r * su, r * cv, r * sv]) / self.amp_norm) as f32;
        // Neutral grayscale lighten/darken multiplier: 1.0 when strength == 0.
        let lum = (1.0 - 0.45 * s + 0.45 * s * v).clamp(0.15, 1.0);
        let c = (lum * 255.).round() as u8;
        let idx = (y * n + x) * 4;
        self.pixels[idx..idx + 4].copy_from_slice(&[c, c, c, 255]);
      }
      self.next_row += 1;
      if now_ms() >= deadline {
        break;
      }
    }
    self.next_row >= n
  }

  /// Finishes any remaining rows synchronously and returns the completed texture.
  fn finish(mut self) -> TextureSource {
    if self.next_row < self.size {
      self.advance(f64::INFINITY);
    }
    TextureSource::Rgba {
      width: self.size as u32,
      height: self.size as u32,
      pixels: Rc::from(self.pixels),
    }
  }
}

/// World Builder view of the planet: the same land and water quadtrees as
/// gameplay ([`Planet`] in builder mode), built at startup and refined
/// around the orbit camera.
///
/// Showing or hiding a layer stashes its patches, so toggling it (Hide Water) is
/// instant. A settings change resamples the affected layer in place within the
/// frame budget (the old surface stays until replaced); albedo noise changes
/// regenerate the albedo texture first, on a worker (or, without workers, a
/// few rows per frame). Smooth frames
/// take priority over how fast a change appears.
pub struct PlanetPreview {
  params: PlanetParams,
  view: GroundView,
  planet: Planet,
  land_albedo: TextureSource,
  /// Albedo texture being generated across frames.
  albedo_job: Option<AlbedoBuild>,
  /// Id of the latest albedo map asked of a worker.
  albedo_request_id: u32,
  /// Land settings changed and not yet resampled (waiting for the albedo
  /// texture, or for the last resample's patches to land).
  terrain_pending: bool,
  /// Water settings changed and not yet resampled.
  water_pending: bool,
  /// When (ms) each layer was last resampled: land, water.
  last_resample_ms: [f64; 2],
}

impl PlanetPreview {
  /// The planet being previewed.
  pub fn planet(&self) -> &Planet {
    &self.planet
  }

  /// Time (ms) per frame spent generating a new albedo texture.
  const ALBEDO_BUDGET_MS: f64 = 2.0;
  /// Least time (ms) between resamples of a layer. A slider fires every
  /// frame while dragged, and each resample discards the patches still being
  /// built for the last one: without a pause nothing would ever land (slow
  /// settings froze the surface until the drag ended).
  const RESAMPLE_INTERVAL_MS: f64 = 250.0;

  /// Builds the builder planet for `params`. Nothing is in the scene yet:
  /// call [`Self::preload_water`] and [`Self::preload_land`] before the first
  /// [`Self::update`].
  pub fn new(params: &PlanetParams, lod: LodParams) -> Self {
    let t = &params.terrain;
    let land_albedo = generate_albedo_map(Planet::NORMAL_MAP_SIZE, &t.albedo_noise, t.albedo_strength);
    let planet = Planet::build(params, land_albedo.clone(), lod, GroundView::Biomes);
    Self {
      params: params.clone(),
      view: GroundView::Biomes,
      planet,
      land_albedo,
      albedo_job: None,
      albedo_request_id: 0,
      terrain_pending: false,
      water_pending: false,
      last_resample_ms: [f64::NEG_INFINITY; 2],
    }
  }

  /// Builds the water, refined around `focus_points` (the camera).
  pub fn preload_water(
    &mut self,
    scene: &mut Scene,
    renderer: &Renderer,
    focus_points: &[Vector3<f64>],
  ) {
    let local: Vec<_> = focus_points.iter().map(|&p| self.planet.to_planet_frame(p)).collect();
    self.planet.water.preload(scene, renderer, &local);
  }

  /// Builds the land, refined around `focus_points` (the camera).
  pub fn preload_land(
    &mut self,
    scene: &mut Scene,
    renderer: &Renderer,
    focus_points: &[Vector3<f64>],
  ) {
    let local: Vec<_> = focus_points.iter().map(|&p| self.planet.to_planet_frame(p)).collect();
    self.planet.terrain.preload(scene, renderer, &local);
  }

  /// Shows or hides the water.
  pub fn set_water_visible(&mut self, scene: &mut Scene, visible: bool) {
    self.planet.water.set_visible(scene, visible);
  }

  /// Shows or hides the land.
  pub fn set_terrain_visible(&mut self, scene: &mut Scene, visible: bool) {
    self.planet.terrain.set_visible(scene, visible);
  }

  /// See [`Planet::set_lod`].
  pub fn set_lod(&mut self, lod: LodParams) {
    self.planet.set_lod(lod);
  }

  /// See [`Planet::set_grass_reach`].
  pub fn set_grass_reach(&mut self, reach: Option<f64>) {
    self.planet.set_grass_reach(reach);
  }

  /// Applies updated [`PlanetParams`] and what colors the land. Nothing is
  /// rebuilt here: changed layers are marked for in-place resampling by
  /// [`Self::update`].
  pub fn sync(&mut self, next: &PlanetParams, view: GroundView) {
    if next == &self.params && view == self.view {
      return;
    }
    // Grass alone changes nothing but itself, yet it's sown with the land: that waits
    // until its slider rests, as each time holds the frames up (the World Builder's plots
    // of it show the change meanwhile).
    let mut but_grass = next.clone();
    but_grass.terrain.vegetation = self.params.terrain.vegetation.clone();
    if but_grass == self.params && view == self.view {
      self.params = next.clone();
      self.terrain_pending = true;
      self.last_resample_ms[0] = now_ms();
      return;
    }
    // The land masks the waves and holds the lakes (see `WaterSampler`), and the
    // color map shows both, so a land change is a change of the water too.
    let climate_changed = next.climate != self.params.climate;
    let water_changed = next.water != self.params.water
      || climate_changed
      || next.terrain != self.params.terrain;
    let land_changed = climate_changed
      || next.terrain != self.params.terrain
      || view != self.view;
    let albedo_dirty = next.terrain.albedo_noise != self.params.terrain.albedo_noise
      || next.terrain.albedo_strength != self.params.terrain.albedo_strength;
    self.params = next.clone();
    self.view = view;

    if water_changed {
      self.water_pending = true;
    }
    if albedo_dirty {
      let t = &self.params.terrain;
      let (noise, strength) = (t.albedo_noise.clone(), t.albedo_strength);
      self.albedo_job = Some(match self.workers() {
        // A worker makes the map; the frames stay smooth.
        Some(workers) => {
          self.albedo_request_id += 1;
          workers.send_albedo(self.albedo_request_id, Planet::NORMAL_MAP_SIZE, &noise, strength);
          AlbedoBuild::Worker {
            id: self.albedo_request_id,
            noise,
            strength,
          }
        }
        None => AlbedoBuild::Frames(AlbedoJob::new(Planet::NORMAL_MAP_SIZE, &noise, strength)),
      });
    }
    if land_changed {
      self.terrain_pending = true;
    }
  }

  /// Advances any albedo regeneration, starts a land resample once its inputs
  /// are ready, and refines both layers around `focus_points` within the frame budget.
  pub fn update(
    &mut self,
    scene: &mut Scene,
    renderer: &Renderer,
    focus_points: &[Vector3<f64>],
  ) {
    let workers = self.workers();
    match self.albedo_job.take() {
      Some(AlbedoBuild::Frames(mut job)) => {
        if job.advance(now_ms() + Self::ALBEDO_BUDGET_MS) {
          self.land_albedo = job.finish();
        } else {
          self.albedo_job = Some(AlbedoBuild::Frames(job));
        }
      }
      Some(AlbedoBuild::Worker { id, noise, strength }) => match &workers {
        Some(workers) => match workers.take_albedo(id) {
          Some(pixels) => {
            let size = Planet::NORMAL_MAP_SIZE;
            self.land_albedo = TextureSource::Rgba {
              width: size,
              height: size,
              pixels: Rc::from(pixels),
            };
          }
          None => self.albedo_job = Some(AlbedoBuild::Worker { id, noise, strength }),
        },
        // The workers died: make it here instead.
        None => {
          self.albedo_job = Some(AlbedoBuild::Frames(AlbedoJob::new(Planet::NORMAL_MAP_SIZE, &noise, strength)));
        }
      },
      None => {}
    }
    let now = now_ms();
    // The planet as it was stays until there's something of the real Earth to show.
    let earth_known = Planet::fetch_earth(&self.params.terrain).is_none();
    let due = |last: f64| earth_known && now - last >= Self::RESAMPLE_INTERVAL_MS;
    if self.water_pending && due(self.last_resample_ms[1]) {
      self.water_pending = false;
      self.last_resample_ms[1] = now;
      let (w, t) = (&self.params.water, &self.params.terrain);
      self.planet.water.resample(
        Planet::water_sampler(&self.params),
        Planet::water_spec(&self.params),
        Planet::water_config(w, t, self.planet.lod),
      );
    }
    if self.terrain_pending && self.albedo_job.is_none() && due(self.last_resample_ms[0]) {
      self.terrain_pending = false;
      self.last_resample_ms[0] = now;
      let t = &self.params.terrain;
      let debug = self.view;
      self.planet.terrain.resample(
        Planet::terrain_sampler(t, &self.params.climate, debug),
        Planet::terrain_spec(&self.params, debug),
        Planet::terrain_config(t, self.land_albedo.clone(), self.planet.lod, false, debug),
      );
    }
    self.planet.update(scene, renderer, focus_points);
  }

  /// The worker pool, if it's running.
  fn workers(&self) -> Option<Rc<LeafWorkers>> {
    self.planet.terrain.builds.workers.clone().filter(|w| w.alive())
  }

  /// See [`Planet::occluder`].
  pub fn occluder(&self) -> (Point3<f64>, f64) {
    self.planet.occluder()
  }

  /// See [`Planet::build_queue`].
  pub fn build_queue(&self) -> (u32, u32, u32) {
    self.planet.build_queue()
  }

  /// Hands the planet over to gameplay: both layers become visible and keep
  /// their patches, and land near focus points gains colliders. Water with
  /// pending changes, and land with pending changes, a new albedo map, or a
  /// non-biome [`GroundView`] map, are resampled in place.
  pub fn into_planet(mut self, scene: &mut Scene) -> Planet {
    let albedo_changed = self.albedo_job.is_some();
    match self.albedo_job.take() {
      Some(AlbedoBuild::Frames(job)) => self.land_albedo = job.finish(),
      Some(AlbedoBuild::Worker { noise, strength, .. }) => {
        self.land_albedo = generate_albedo_map(Planet::NORMAL_MAP_SIZE, &noise, strength);
      }
      None => {}
    }
    let t = &self.params.terrain;
    let mut planet = self.planet;
    planet.terrain.set_visible(scene, true);
    planet.water.set_visible(scene, true);
    if self.water_pending {
      let w = &self.params.water;
      planet.water.resample(
        Planet::water_sampler(&self.params),
        Planet::water_spec(&self.params),
        Planet::water_config(w, t, planet.lod),
      );
    }
    if self.view != GroundView::Biomes || self.terrain_pending || albedo_changed {
      planet.terrain.resample(
        Planet::terrain_sampler(t, &self.params.climate, GroundView::Biomes),
        Planet::terrain_spec(&self.params, GroundView::Biomes),
        Planet::terrain_config(t, self.land_albedo, planet.lod, true, GroundView::Biomes),
      );
    }
    planet.land = Planet::terrain_spec(&self.params, GroundView::Biomes);
    planet.terrain.retune(|c| c.with_collider = true);
    planet
  }

}

/// Rendering, LOD, and physics parameters for one quadtree surface layer.
struct LayerConfig {
  /// Prefix for scene node IDs (`"{prefix}_{key:x}"`).
  prefix: &'static str,
  /// Fixed subdivision inside each leaf (`4^leaf_subdivisions` triangles).
  leaf_subdivisions: usize,
  /// How detail spreads around the focus points.
  lod: LodParams,
  /// Time (ms) each frame may spend building new leaves; at least one split
  /// always runs so refinement never stalls.
  frame_budget_ms: f64,
  /// Highest peak / deepest trench (metres) the surface can reach.
  max_relief: f32,
  /// PBR metallic factor (`0` dielectric, `1` metal). The land's is 1, a
  /// multiplier of its per-vertex value, which is 0: at 0 the shader would
  /// take that value for the bump's strength instead.
  metallic: f32,
  /// Share of light reflected head-on (F0, see [`Material::reflectance`]).
  reflectance: f32,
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
  /// Uses faceted per-triangle normals when `true`, smooth grid normals when `false`.
  flat_shading: bool,
}

thread_local! {
  /// Patches uploaded since [`take_upload_stats`] last ran, and their time (ms).
  static UPLOADS: Cell<(u32, f64)> = const { Cell::new((0, 0.)) };
}

/// Patches uploaded (GPU mesh and collider built) since the last call, and
/// the main-thread time they took (ms): for the performance overlay.
pub fn take_upload_stats() -> (u32, f64) {
  UPLOADS.with(|u| u.replace((0, 0.)))
}

/// Monotonic clock in milliseconds for per-frame LOD build budgets.
fn now_ms() -> f64 {
  #[cfg(target_arch = "wasm32")]
  {
    fluid::now()
  }
  #[cfg(not(target_arch = "wasm32"))]
  {
    use std::sync::OnceLock;
    use std::time::Instant;
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1e3
  }
}

/// Per-frame leaf build budget: a deadline, but always at least one build.
struct BuildBudget {
  deadline: f64,
  spent: bool,
}

impl BuildBudget {
  fn new(ms: f64) -> Self {
    Self {
      deadline: now_ms() + ms,
      spent: false,
    }
  }

  fn unlimited() -> Self {
    Self {
      deadline: f64::INFINITY,
      spent: false,
    }
  }

  fn allows(&self) -> bool {
    !self.spent || now_ms() < self.deadline
  }
}

/// One node in a geodesic triangle quadtree.
struct QuadNode {
  /// Unique bit-packed key: `[root_face: 5b | depth: 4b | child_path: 2b * depth]`.
  key: u64,
  /// Root icosahedron face index (`0..20`).
  root_face: u8,
  /// Quadtree depth (up to [`LodParams::finest`]).
  depth: u8,
  /// Bit-packed 2-bit child indices along the path from the root face.
  path: u64,
  /// Three unit-sphere corner directions in CCW outward winding order.
  corners: [Vector3<f32>; 3],
  /// Orthonormal `(u_axis, v_axis)` tangent frame inherited from the root
  /// face so UVs and tangents are continuous across all LOD splits.
  uv_axes: [Vector3<f32>; 2],
  /// Approximate world-space centre used for LOD distance checks.
  center: Vector3<f32>,
  /// Nothing of it can be seen ([`SurfaceSampler::buried`]), so it never splits.
  buried: bool,
  /// Four child triangles when split, `None` when this node is a leaf.
  children: Option<Box<[QuadNode; 4]>>,
  /// Whether this node's `Group` is currently inserted in `Scene`.
  in_scene: bool,
  /// Layer generation this node's group was built for (see [`QuadtreeLayer::resample`]).
  generation: u32,
  /// This node's group while its layer is hidden (see [`QuadtreeLayer::set_visible`]).
  stash: Option<Group>,
  /// Whether this node's group was built with a collider.
  has_collider: bool,
  /// Children made while waiting for their patches to be built, reused until
  /// the split completes (saves re-sampling their centres every frame).
  pending_children: Option<Box<[QuadNode; 4]>>,
  /// Tiles of the real Earth its patch was built without, from coarser ones: it's built
  /// again when they come.
  short_of: Vec<TileId>,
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
    let mut node = Self {
      key: Self::pack_key(root_face, depth, path),
      root_face,
      depth,
      path,
      corners,
      uv_axes,
      center: Vector3::zeros(),
      buried: false,
      children: None,
      in_scene: false,
      generation: 0,
      stash: None,
      has_collider: false,
      pending_children: None,
      short_of: Vec::new(),
    };
    node.place(sampler);
    node
  }

  /// Works out where the node lies on `sampler`'s surface.
  fn place<S: SurfaceSampler>(&mut self, sampler: &S) {
    let dir = (self.corners[0] + self.corners[1] + self.corners[2]).normalize();
    self.center = Vector3::from(Planet::CENTER) + dir * sampler.rough_radius(dir);
    self.buried = sampler.buried(dir, self.edge_length() * 0.577);
  }

  /// Whether `rule` wants this leaf split into 4 children.
  fn should_split(&self, rule: &LodRule) -> bool {
    !self.buried && rule.should_split(self.center, self.depth)
  }

  /// How much each corner counts towards `dir`: all positive inside the triangle.
  fn weights(&self, dir: Vector3<f64>) -> Option<Vector3<f64>> {
    Some(Matrix3::from_columns(&self.corners.map(|c| c.cast())).try_inverse()? * dir)
  }

  /// Which of `nodes` is in direction `dir`: on the line between two, either.
  fn nearest(nodes: &[QuadNode], dir: Vector3<f64>) -> Option<&QuadNode> {
    let inside = |node: &QuadNode| node.weights(dir).map_or(f64::NEG_INFINITY, |w| w.min());
    nodes.iter().max_by(|a, b| inside(a).total_cmp(&inside(b)))
  }

  /// The triangle in direction `dir` of the leaf that's there, cut `subdivisions`
  /// times as by [`Planet::subdivide_leaf`].
  fn facet<S: SurfaceSampler>(&self, dir: Vector3<f64>, sampler: &S, subdivisions: usize) -> Option<[Vector3<f64>; 3]> {
    let mut leaf = self;
    while let Some(children) = &leaf.children {
      leaf = Self::nearest(&children[..], dir)?;
    }
    let n = 1usize << subdivisions;
    let weights = leaf.weights(dir)?;
    // Rows go towards the last corner, and along them towards the second.
    let [row, along] = [weights.z, weights.y].map(|w| (w / weights.sum() * n as f64).max(0.));
    let i = (row as usize).min(n - 1);
    let j = (along as usize).min(n - 1 - i);
    let upper = row - i as f64 + along - j as f64 > 1. && i + j + 1 < n;
    let corners = if upper { [(i, j + 1), (i + 1, j + 1), (i + 1, j)] } else { [(i, j), (i, j + 1), (i + 1, j)] };
    let spacing = (leaf.corners[1] - leaf.corners[0]).norm() / n as f32;
    Some(corners.map(|(i, j)| {
      let dir = Planet::lattice_dir(leaf.corners, n, i as isize, j as isize);
      dir * (Planet::RADIUS as f64 + sampler.elevation_for(dir.cast(), spacing).0 as f64)
    }))
  }

  /// Scene node id for this quadtree patch.
  fn node_name(&self, prefix: &str) -> String {
    format!("{prefix}_{:x}", self.key)
  }

  /// Approximate chord edge length of this triangle in world units.
  fn edge_length(&self) -> f32 {
    Planet::edge_at(self.depth)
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

/// Inputs for building one leaf patch's geometry: everything but the sampler,
/// so it can be sent to a [`jobs`] worker.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct LeafJob {
  corners: [[f32; 3]; 3],
  uv_axes: [[f32; 3]; 2],
  uv_tile_scale: f32,
  subdivisions: u32,
  skirt_drop: f32,
  /// Adds skirts rising from the edges too (see [`LeafData::raise_skirts`]).
  seen_from_below: bool,
  smooth: bool,
  /// [`QuadNode::short_of`], to have them this time.
  #[serde(skip)]
  short_of: Vec<TileId>,
}

impl LeafJob {
  /// The job for `node` under `config`.
  fn new(node: &QuadNode, config: &LayerConfig) -> Self {
    // Skirts hang down far enough to cover the crack to a coarser neighbour:
    // its flat triangles, up to 8× ours (three levels coarser), sag below the
    // sphere by (8·tri)²/(8R) = 8·tri²/R, plus the relief a coarser patch can
    // miss, capped by the layer's relief. Below the surface they're hidden (by
    // depth, or for water by its depth pre-pass), so length costs nothing.
    let skirt_drop = if config.with_skirts {
      let tri = node.edge_length() / (1usize << config.leaf_subdivisions) as f32;
      let sag = 8.0 * tri * tri / Planet::RADIUS;
      (1.0 + sag + (node.edge_length() * 0.04).min(config.max_relief)).min(200.0)
    } else {
      0.
    };
    Self {
      corners: node.corners.map(|c| c.into()),
      uv_axes: node.uv_axes.map(|a| a.into()),
      uv_tile_scale: config.uv_tile_scale,
      subdivisions: config.leaf_subdivisions as u32,
      skirt_drop,
      seen_from_below: config.with_skirts && config.double_sided,
      smooth: !config.flat_shading,
      short_of: node.short_of.clone(),
    }
  }

  /// The tiles of `earth` it takes.
  fn needs(&self, earth: &Earth) -> Vec<TileId> {
    let mut needs = earth.needs(self.corners.map(Vector3::from), 1 << self.subdivisions);
    needs.extend(self.short_of.iter().filter(|id| id.level > 0));
    needs
  }

  /// Builds the patch for upload, and notes what it was built without.
  fn build<S: SurfaceSampler>(&self, sampler: &S) -> PackedLeaf {
    let tiles = sampler.earth().map(Earth::tiles);
    // What others missed isn't this one's.
    tiles.map(|tiles| tiles.take_missed());
    let mut leaf = self.run(sampler).pack();
    leaf.short_of = tiles.map_or_else(Vec::new, |tiles| tiles.take_missed());
    leaf
  }

  /// Builds the patch geometry with `sampler`.
  fn run<S: SurfaceSampler>(&self, sampler: &S) -> LeafData {
    let mut data = Planet::subdivide_leaf(
      self.corners.map(Vector3::from),
      self.uv_axes.map(Vector3::from),
      self.uv_tile_scale,
      sampler,
      self.subdivisions as usize,
      self.skirt_drop,
      self.smooth,
    );
    if self.seen_from_below {
      data.raise_skirts(self.skirt_drop);
    }
    data
  }
}

/// What colors the land in the World Builder: its biomes, or a map of what
/// makes them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GroundView {
  /// Natural biomes by shape and climate.
  #[default]
  Biomes,
  /// The tectonic plates and their boundaries.
  Plates,
  /// Air temperature, at the ground's own height.
  Temperature,
  /// Rain and snow in a year.
  Rain,
  /// How often it's usually cloudy.
  Clouds,
}

impl GroundView {
  /// Temperature (°C) at each color of [`Self::temperature_color`].
  pub const TEMPERATURE_STOPS: [(f32, u32); 7] = [
    (-30., 0x313695),
    (-15., 0x4575b4),
    (0., 0xabd9e9),
    (10., 0xffffbf),
    (20., 0xfdae61),
    (30., 0xd73027),
    (40., 0xa50026),
  ];
  /// Rain (mm a year) at each color of [`Self::rain_color`].
  pub const RAIN_STOPS: [(f32, u32); 6] = [
    (0., 0x8c510a),
    (250., 0xd8b365),
    (500., 0xf6e8c3),
    (1000., 0x5ab4ac),
    (2000., 0x01665e),
    (3000., 0x003c30),
  ];
  /// Share of the time it's cloudy at each color of [`Self::cloud_color`].
  pub const CLOUD_STOPS: [(f32, u32); 3] = [(0., 0x2a2f3a), (0.4, 0x8a93a3), (0.8, 0xffffff)];

  /// Linear color for `temperature` (°C).
  pub fn temperature_color(temperature: f32) -> [f32; 3] {
    Self::ramp(&Self::TEMPERATURE_STOPS, temperature)
  }

  /// Linear color for `rain` (mm a year).
  pub fn rain_color(rain: f32) -> [f32; 3] {
    Self::ramp(&Self::RAIN_STOPS, rain)
  }

  /// Linear color for a share `cover` of the time cloudy.
  pub fn cloud_color(cover: f32) -> [f32; 3] {
    Self::ramp(&Self::CLOUD_STOPS, cover)
  }

  /// Linear color at `x` along `stops` of sRGB colors, blended in sRGB as the
  /// key in the builder is.
  fn ramp(stops: &[(f32, u32)], x: f32) -> [f32; 3] {
    let srgb = |c: u32| [(c >> 16) & 255, (c >> 8) & 255, c & 255].map(|v| v as f32 / 255.);
    let i = stops.iter().position(|s| s.0 > x).unwrap_or(stops.len());
    let color = if i == 0 {
      srgb(stops[0].1)
    } else if i == stops.len() {
      srgb(stops[i - 1].1)
    } else {
      let ((x0, a), (x1, b)) = (stops[i - 1], stops[i]);
      let t = (x - x0) / (x1 - x0);
      let (a, b) = (srgb(a), srgb(b));
      [0, 1, 2].map(|k| a[k] + (b[k] - a[k]) * t)
    };
    color.map(|c| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) })
  }
}

/// What a layer's surface is sampled from, sent to the [`jobs`] workers so
/// they can build the same sampler.
#[derive(Clone, Debug, Serialize, Deserialize)]
enum SamplerSpec {
  Terrain { params: TerrainParams, climate: ClimateParams, view: GroundView, grading: Option<Grading> },
  Water { params: WaterParams, land: TerrainParams, climate: ClimateParams },
}

/// Leaf geometry requested from the workers (or built inline without them),
/// waiting to be turned into scene groups by [`QuadtreeLayer::update_node`].
///
/// Each frame's traversal says what it wants ([`Self::request`]); then
/// [`Self::dispatch`] sends the nearest wanted builds to the workers, as many
/// as their queues have room for, and cancels builds nothing has wanted for a
/// while (the camera moved on). On the real Earth, builds whose tiles aren't here are
/// passed over, which fetches them ([`Broker::ready`]).
struct LeafBuilds {
  /// Shared worker pool; `None` builds inline within the frame budget.
  workers: Option<Rc<LeafWorkers>>,
  /// Keys sent to the workers and not yet returned.
  pending: HashSet<u64>,
  /// Built patches for the layer's current tag, by node key.
  ready: HashMap<u64, PackedLeaf>,
  /// Builds wanted this frame and not yet sent: `(priority, job)`, nearest first.
  wanted: HashMap<u64, (f32, LeafJob)>,
  /// Frame each pending build was last wanted.
  last_wanted: HashMap<u64, u32>,
  /// Frames dispatched.
  frame: u32,
  /// Tiles of the real Earth that wanted builds take.
  needs: HashMap<u64, Vec<TileId>>,
}

impl LeafBuilds {
  /// Maximum built patches retained before [`Self::ready`] is cleared to bound memory.
  const MAX_READY: usize = 2048;
  /// Frames a sent build may go unwanted before it's cancelled. Not one:
  /// a frame whose budget runs out skips part of the tree.
  const CANCEL_AFTER: u32 = 30;
  /// Most builds a frame looks at the tiles of: enough to fetch ahead of the workers.
  const LOOKED_AT: usize = 64;

  fn new(workers: Option<Rc<LeafWorkers>>) -> Self {
    Self {
      workers,
      pending: HashSet::new(),
      ready: HashMap::new(),
      wanted: HashMap::new(),
      last_wanted: HashMap::new(),
      frame: 0,
      needs: HashMap::new(),
    }
  }

  /// Asks for `node`'s geometry unless it's ready. With workers it's queued
  /// for [`Self::dispatch`]; without, it's built now if the budget allows.
  fn request<S: SurfaceSampler>(&mut self, node: &QuadNode, ctx: &UpdateCtx<'_, S>, budget: &mut BuildBudget) {
    if self.ready.contains_key(&node.key) {
      return;
    }
    match &self.workers {
      Some(workers) if ctx.use_workers && workers.alive() => {
        if self.pending.contains(&node.key) {
          self.last_wanted.insert(node.key, self.frame);
        } else {
          let priority = Planet::min_dist(node.center, ctx.focus_points);
          self.wanted.entry(node.key).or_insert_with(|| (priority, LeafJob::new(node, ctx.config)));
        }
      }
      _ => {
        if budget.allows() {
          let job = LeafJob::new(node, ctx.config);
          let priority = Planet::min_dist(node.center, ctx.focus_points);
          // Synchronous preloads can't wait: they make do with what's here.
          if ctx.use_workers && !self.has_tiles(node.key, &job, priority, ctx.sampler) {
            return;
          }
          budget.spent = true;
          self.ready.insert(node.key, job.build(ctx.sampler));
        }
      }
    }
  }

  /// Whether the tiles of the real Earth that build `key` takes are here, if `sampler` is
  /// of it. Fetches them if not.
  fn has_tiles<S: SurfaceSampler>(&mut self, key: u64, job: &LeafJob, priority: f32, sampler: &S) -> bool {
    let Some(earth) = sampler.earth() else { return true };
    let needs = self.needs.entry(key).or_insert_with(|| job.needs(earth));
    Broker::shared().ready(needs, priority)
  }

  /// Sends this frame's wanted builds, nearest first, while the workers have
  /// room; cancels pending builds unwanted for [`Self::CANCEL_AFTER`] frames.
  fn dispatch<S: SurfaceSampler>(&mut self, slot: u8, tag: u32, sampler: &S) {
    let Some(workers) = self.workers.clone() else {
      self.wanted.clear();
      return;
    };
    let mut wanted: Vec<(u64, (f32, LeafJob))> = self.wanted.drain().collect();
    wanted.sort_by(|a, b| a.1 .0.total_cmp(&b.1 .0));
    let mut room = workers.free_capacity();
    for (key, (priority, job)) in wanted.into_iter().take(room.max(Self::LOOKED_AT)) {
      if self.has_tiles(key, &job, priority, sampler) && room > 0 {
        room -= 1;
        let needs = self.needs.remove(&key).unwrap_or_default();
        workers.send_job(slot, tag, key, priority, &job, &needs);
        self.pending.insert(key);
        self.last_wanted.insert(key, self.frame);
      }
    }
    if self.needs.len() > Self::MAX_READY {
      self.needs.clear();
    }
    let frame = self.frame;
    let abandoned: Vec<u64> = self
      .last_wanted
      .iter()
      .filter(|(_, wanted)| frame - **wanted > Self::CANCEL_AFTER)
      .map(|(key, _)| *key)
      .collect();
    for key in abandoned {
      workers.cancel(slot, tag, key);
      self.pending.remove(&key);
      self.last_wanted.remove(&key);
    }
    self.frame += 1;
  }

  fn has(&self, key: u64) -> bool {
    self.ready.contains_key(&key)
  }

  fn take(&mut self, key: u64) -> Option<PackedLeaf> {
    self.ready.remove(&key)
  }

  /// A worker's result for `key` (`None` when it dropped the job).
  fn accept(&mut self, key: u64, data: Option<PackedLeaf>) {
    self.pending.remove(&key);
    self.last_wanted.remove(&key);
    self.needs.remove(&key);
    if let Some(data) = data {
      if self.ready.len() >= Self::MAX_READY {
        self.ready.clear();
      }
      self.ready.insert(key, data);
    }
  }

  /// Forgets everything requested or built (after a resample).
  fn reset(&mut self) {
    self.pending.clear();
    self.ready.clear();
    self.wanted.clear();
    self.last_wanted.clear();
    self.needs.clear();
  }
}

/// A built patch as the main thread uploads it: vertices already in the GPU
/// layout ([`interleave_pbr`]), indices, bounds, and collider data. From a
/// worker the arrays stay JS arrays: one copy into the GPU buffer, none
/// through wasm memory.
pub(super) struct PackedLeaf {
  vertices: Floats,
  indices: Indices,
  /// Local bounding sphere `(centre, radius)`.
  bounds: ([f32; 3], f32),
  collider: LeafCollider,
  /// Where the vertices are measured from, from the planet's centre.
  origin: [f64; 3],
  /// See [`QuadNode::short_of`].
  short_of: Vec<TileId>,
}

/// A patch's collider mesh, converted to Rust only if the layer wants colliders.
pub(super) enum LeafCollider {
  Rust(Vec<Point3<f32>>, Vec<[u32; 3]>),
  #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
  Js(js_sys::Float32Array, js_sys::Uint32Array),
}

impl LeafCollider {
  /// The static collider, at its patch's node: its vertices are measured from
  /// the patch's origin rather than the planet's centre, where 64 km out 32
  /// bits round them to about 4 mm and contacts with small triangles turn to
  /// noise.
  fn build(self) -> Collider {
    let (vertices, indices) = self.into_parts();
    ColliderBuilder::trimesh(vertices.iter().map(|v| v.cast()).collect(), indices)
      .collision_groups(InteractionGroups::new(Planet::COLLISION_GROUP, CollisionGroup::ALL))
      .build()
  }

  fn into_parts(self) -> (Vec<Point3<f32>>, Vec<[u32; 3]>) {
    match self {
      Self::Rust(v, i) => (v, i),
      Self::Js(v, i) => (
        v.to_vec().chunks_exact(3).map(|c| Point3::new(c[0], c[1], c[2])).collect(),
        i.to_vec().chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
      ),
    }
  }
}

impl LeafData {
  /// Vertex `v` (relative to the patch's origin) from the planet's centre.
  #[cfg(test)]
  fn centred(&self, v: impl Into<Vector3<f32>>) -> Vector3<f64> {
    v.into().cast::<f64>() + self.origin
  }

  /// Adds a second set of skirts, rising `height` above the edges, for a
  /// surface that's also seen from below: hanging ones would stand in front of
  /// it there, while these are hidden behind it. Each side draws only its own
  /// set ([`Mesh::with_skirts_both_ways`]), so the indices go hanging skirts,
  /// surface, rising skirts.
  fn raise_skirts(&mut self, height: f32) {
    let (surface_vertices, surface_indices) = (self.collider_vertices.len(), self.collider_indices.len() * 3);
    let g = &mut self.geometry;
    let skirt_vertices = surface_vertices..g.vertices.len();
    for i in skirt_vertices.clone() {
      // A hanging vertex is `height` below its edge; its mirror is as far above.
      let hanging = Vector3::from(g.vertices[i]);
      let up = (hanging.cast::<f64>() + self.origin).normalize().cast::<f32>();
      g.vertices.push((hanging + up * 2. * height).into());
    }
    g.normals.extend_from_within(skirt_vertices.clone());
    g.tangents.extend_from_within(skirt_vertices.clone());
    self.uvs.extend_from_within(skirt_vertices.clone());
    self.colors.extend_from_within(skirt_vertices.clone());
    self.pbr.extend_from_within(skirt_vertices.clone());
    let mirror = |i: u32| if (i as usize) < surface_vertices { i } else { i + skirt_vertices.len() as u32 };
    let rising: Vec<u32> = g.indices[surface_indices..].iter().map(|&i| mirror(i)).collect();
    g.indices.rotate_left(surface_indices);
    g.indices.extend(rising);
  }

  /// Packs the patch for upload (on a worker, before posting it).
  fn pack(self) -> PackedLeaf {
    let g = &self.geometry;
    PackedLeaf {
      vertices: Floats::Rust(interleave_pbr(&g.vertices, &g.normals, &g.tangents, &self.uvs, &self.colors, &self.pbr)),
      bounds: bounding_sphere(&g.vertices),
      indices: Indices::Rust(self.geometry.indices),
      collider: LeafCollider::Rust(self.collider_vertices, self.collider_indices),
      origin: self.origin.into(),
      short_of: Vec::new(),
    }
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
  /// How thick grass grows at each surface vertex (not the skirts'): see
  /// [`grass::scatter`].
  grass: Vec<f32>,
  /// Per-vertex UVs matching `geometry.vertices` for tileable normal/albedo mapping.
  uvs: Vec<[f32; 2]>,
  /// Surface-only vertices for the Rapier `trimesh` collider.
  collider_vertices: Vec<Point3<f32>>,
  /// Where all the vertices are measured from, from the planet's centre (see
  /// [`Planet::patch_origin`]).
  origin: Vector3<f64>,
  /// Surface-only triangle indices for the Rapier `trimesh` collider.
  collider_indices: Vec<[u32; 3]>,
}

/// LRU cache of detached quadtree leaf [`Group`]s keyed by bit-packed `u64` node key.
struct LeafCache {
  entries: VecDeque<(u64, Group)>,
  /// Cached keys, and whether each patch has a collider.
  keys: HashMap<u64, bool>,
  capacity: usize,
}

impl LeafCache {
  fn new(capacity: usize) -> Self {
    Self {
      entries: VecDeque::with_capacity(capacity),
      keys: HashMap::with_capacity(capacity),
      capacity,
    }
  }

  fn push(&mut self, key: u64, group: Group) {
    self.take(key);
    if self.entries.len() >= self.capacity {
      if let Some((oldest, _)) = self.entries.pop_front() {
        self.keys.remove(&oldest);
      }
    }
    self.keys.insert(key, group.collider.is_some());
    self.entries.push_back((key, group));
  }

  fn take(&mut self, key: u64) -> Option<Group> {
    self.keys.remove(&key)?;
    let pos = self.entries.iter().position(|(k, _)| *k == key)?;
    self.entries.remove(pos).map(|(_, g)| g)
  }

  /// Whether `key` is cached, with a collider if one is needed.
  fn has(&self, key: u64, needs_collider: bool) -> bool {
    self.keys.get(&key).is_some_and(|&has| has || !needs_collider)
  }

  fn clear(&mut self) {
    self.entries.clear();
    self.keys.clear();
  }
}

/// One 20-root geodesic triangle quadtree layer (terrain or water).
struct QuadtreeLayer<S: SurfaceSampler> {
  sampler: S,
  config: LayerConfig,
  roots: Vec<QuadNode>,
  cache: LeafCache,
  /// Bumped by [`Self::resample`]; leaves built for an older generation are
  /// rebuilt in place (within the frame budget) while staying on screen.
  generation: u32,
  /// Hidden layers keep their patches stashed and skip updates.
  visible: bool,
  /// Worker slot this layer's sampler occupies (0 land, 1 water).
  slot: u8,
  /// Unique id of the layer's current sampler, tagging worker jobs so results
  /// for an older sampler (or another planet) are ignored.
  tag: u32,
  /// Geometry requested from the workers and not yet used.
  builds: LeafBuilds,
}

/// Next unique [`QuadtreeLayer::tag`].
fn next_layer_tag() -> u32 {
  use std::sync::atomic::{AtomicU32, Ordering};
  static NEXT: AtomicU32 = AtomicU32::new(1);
  NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Read-only inputs shared by one [`QuadtreeLayer::update_with_budget`] pass.
struct UpdateCtx<'a, S: SurfaceSampler> {
  sampler: &'a S,
  config: &'a LayerConfig,
  generation: u32,
  renderer: &'a Renderer,
  focus_points: &'a [Vector3<f32>],
  /// This frame's split rule.
  rule: LodRule,
  /// Whether the layer has room for more patches ([`Planet::MAX_PATCHES`]).
  has_room: bool,
  /// Whether jobs go to the workers (off for synchronous preloads).
  use_workers: bool,
}

impl<S: SurfaceSampler> UpdateCtx<'_, S> {
  /// Whether `node`'s patch needs a collider: only near the focus points,
  /// where the bodies are (building one costs more than the mesh upload).
  fn needs_collider(&self, node: &QuadNode) -> bool {
    self.config.with_collider
      && Planet::min_dist(node.center, self.focus_points) - node.edge_length() * 0.577 < Planet::COLLIDER_REACH
  }
}

impl<S: SurfaceSampler> QuadtreeLayer<S> {
  /// About how often (m) the land's and water's textures and bumps repeat
  /// ([`Self::texture_period`]): far more than any of their features, and
  /// small enough to keep a tenth of a millimetre in 32 bits.
  const TEXTURE_PERIOD: f64 = 2048.;

  /// A layer sampling `sampler`; with `spec` (what `sampler` was made from)
  /// its patches are built by the shared worker pool, without it inline.
  fn new(
    ico: &Geometry,
    sampler: S,
    spec: Option<SamplerSpec>,
    slot: u8,
    config: LayerConfig,
    cache_capacity: usize,
  ) -> Self {
    let roots = Self::build_roots(ico, &sampler);
    let workers = spec.as_ref().and_then(|_| LeafWorkers::shared());
    let layer = Self {
      sampler,
      config,
      roots,
      cache: LeafCache::new(cache_capacity),
      generation: 0,
      visible: true,
      slot,
      tag: next_layer_tag(),
      builds: LeafBuilds::new(workers),
    };
    layer.send_spec(spec.as_ref());
    layer
  }

  /// Tells the workers which sampler this layer's current tag uses.
  fn send_spec(&self, spec: Option<&SamplerSpec>) {
    if let (Some(workers), Some(spec)) = (&self.builds.workers, spec) {
      workers.send_spec(self.slot, self.tag, spec);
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

  /// Shows or hides the layer: hiding moves every on-screen patch into its
  /// node's stash, showing puts them back, so toggling never rebuilds.
  fn set_visible(&mut self, scene: &mut Scene, visible: bool) {
    if visible == self.visible {
      return;
    }
    self.visible = visible;
    fn visit(node: &mut QuadNode, prefix: &str, scene: &mut Scene, visible: bool) {
      if node.in_scene {
        if visible {
          if let Some(group) = node.stash.take() {
            let _ = Planet::add_leaf(scene, group);
          }
        } else {
          node.stash = scene.take_group(&node.node_name(prefix));
        }
      }
      if let Some(children) = node.children.as_mut() {
        for child in children.iter_mut() {
          visit(child, prefix, scene, visible);
        }
      }
    }
    for root in &mut self.roots {
      visit(root, self.config.prefix, scene, visible);
    }
  }

  /// Removes every patch group this layer has in `scene` and drops stashed groups.
  fn remove_from_scene(&mut self, scene: &mut Scene) {
    fn visit(node: &mut QuadNode, prefix: &str, scene: &mut Scene) {
      node.stash = None;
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

  /// Synchronously populates the 20 root faces and splits them around
  /// `focus_points` to a coarse level ([`LodParams::for_preload`]); later updates
  /// refine it on the workers.
  fn preload(&mut self, scene: &mut Scene, renderer: &Renderer, focus_points: &[Vector3<f32>]) {
    self.show_roots(scene, renderer);
    self.update_pass(scene, renderer, focus_points, BuildBudget::unlimited(), false);
  }

  /// Builds and shows the 20 root leaves (the coarsest whole surface).
  fn show_roots(&mut self, scene: &mut Scene, renderer: &Renderer) {
    for root in &mut self.roots {
      if !root.in_scene && root.children.is_none() {
        let mut data = LeafJob::new(root, &self.config).build(&self.sampler);
        root.short_of = std::mem::take(&mut data.short_of);
        let group = Self::finalize_leaf(root, data, &self.config, self.config.with_collider, renderer);
        root.has_collider = self.config.with_collider;
        if Planet::add_leaf(scene, group).is_ok() {
          root.in_scene = true;
        }
      }
    }
  }

  /// Refines and coarsens the tree around `focus_points`, building new leaves
  /// and rebuilding stale ones (see [`Self::resample`]) within `budget`.
  fn update_with_budget(
    &mut self,
    scene: &mut Scene,
    renderer: &Renderer,
    focus_points: &[Vector3<f32>],
    budget: BuildBudget,
  ) {
    self.update_pass(scene, renderer, focus_points, budget, true);
  }

  /// The split rule for `focus_points`, each at its height above the surface
  /// (or above sea level, over a sea).
  fn lod_rule(sampler: &S, config: &LayerConfig, lod: LodParams, focus_points: &[Vector3<f32>]) -> LodRule {
    let eyes = focus_points.iter().map(|&point| {
      let offset = point - Vector3::from(Planet::CENTER);
      let up = offset.try_normalize(1e-6).unwrap_or_else(Vector3::y);
      (point, offset.norm() - sampler.rough_radius(up).max(Planet::RADIUS))
    });
    LodRule::new(lod, config.max_relief, eyes)
  }

  /// The triangle that's drawn in direction `dir`, from the planet's centre in its
  /// own frame, like its corners.
  fn facet(&self, dir: Vector3<f64>) -> Option<[Vector3<f64>; 3]> {
    let root = QuadNode::nearest(&self.roots, dir)?;
    root.facet(dir, &self.sampler, self.config.leaf_subdivisions)
  }

  /// Patches the surface is made of.
  fn leaf_count(&self) -> usize {
    fn count(node: &QuadNode) -> usize {
      node.children.as_ref().map_or(1, |children| children.iter().map(count).sum())
    }
    self.roots.iter().map(count).sum()
  }

  /// One refine/coarsen pass; `use_workers` false builds every patch inline.
  fn update_pass(
    &mut self,
    scene: &mut Scene,
    renderer: &Renderer,
    focus_points: &[Vector3<f32>],
    mut budget: BuildBudget,
    use_workers: bool,
  ) {
    if focus_points.is_empty() || !self.visible {
      return;
    }
    let lod = if use_workers { self.config.lod } else { self.config.lod.for_preload() };
    let ctx = UpdateCtx {
      sampler: &self.sampler,
      config: &self.config,
      generation: self.generation,
      renderer,
      focus_points,
      rule: Self::lod_rule(&self.sampler, &self.config, lod, focus_points),
      has_room: self.leaf_count() < Planet::MAX_PATCHES,
      use_workers,
    };
    // Nearest first, so the frame's build budget goes to the detail closest
    // to the camera and it fills in outward.
    self.roots.sort_by(|a, b| {
      let da = Planet::min_dist(a.center, focus_points);
      let db = Planet::min_dist(b.center, focus_points);
      da.total_cmp(&db)
    });
    for root in &mut self.roots {
      Self::update_node(root, &ctx, &mut self.cache, &mut self.builds, scene, &mut budget);
    }
    if use_workers {
      self.builds.dispatch(self.slot, self.tag, &self.sampler);
    }
  }


  /// Swaps in a new `sampler` and `config` without clearing the screen: every
  /// on-screen leaf is marked stale and rebuilt in place by later updates
  /// (within their frame budgets), so the old surface stays until replaced.
  fn resample(&mut self, sampler: S, spec: SamplerSpec, config: LayerConfig) {
    self.sampler = sampler;
    self.config = config;
    self.generation = self.generation.wrapping_add(1);
    self.cache.clear();
    self.tag = next_layer_tag();
    self.builds.reset();
    self.send_spec(Some(&spec));
  }

  /// As [`Self::resample`], with the sampler changed in place.
  fn reshape(&mut self, spec: &SamplerSpec, change: impl FnOnce(&mut S)) {
    change(&mut self.sampler);
    self.generation = self.generation.wrapping_add(1);
    self.cache.clear();
    self.tag = next_layer_tag();
    self.builds.reset();
    self.send_spec(Some(spec));
  }

  /// Builds every patch again, in place, from the same sampler.
  fn rebuild(&mut self) {
    self.generation = self.generation.wrapping_add(1);
    self.cache.clear();
    self.builds.reset();
  }

  /// Changes the tuning (LOD rule, colliders) for the same surface without
  /// rebuilding: patches stay on screen and in the cache, and ones missing a
  /// collider that the new tuning wants get it once a focus point comes near.
  fn retune(&mut self, change: impl FnOnce(&mut LayerConfig)) {
    change(&mut self.config);
  }

  /// Indices of `children` ordered by distance to the nearest focus point.
  fn nearest_first(children: &[QuadNode; 4], focus_points: &[Vector3<f32>]) -> [usize; 4] {
    let dist = children.each_ref().map(|c| Planet::min_dist(c.center, focus_points));
    let mut order = [0, 1, 2, 3];
    order.sort_by(|&a, &b| dist[a].total_cmp(&dist[b]));
    order
  }

  /// Caches a detached leaf group, unless it was built for an older generation or on
  /// ground only roughly known.
  fn cache_if_current(cache: &mut LeafCache, node: &QuadNode, ctx: &UpdateCtx<'_, S>, group: Group) {
    if node.generation == ctx.generation && node.short_of.is_empty() {
      cache.push(node.key, group);
    }
  }

  /// Recursively updates one quadtree node: merges distant leaves, rebuilds
  /// stale or collider-missing leaves in place, and splits nearby leaves once
  /// all four children are ready.
  fn update_node(
    node: &mut QuadNode,
    ctx: &UpdateCtx<'_, S>,
    cache: &mut LeafCache,
    builds: &mut LeafBuilds,
    scene: &mut Scene,
    budget: &mut BuildBudget,
  ) {
    let (config, prefix) = (ctx.config, ctx.config.prefix);
    if node.children.is_some() {
      if let Some(children) = node.children.as_mut() {
        for i in Self::nearest_first(children, ctx.focus_points) {
          Self::update_node(&mut children[i], ctx, cache, builds, scene, budget);
        }
      }

      let can_merge = node.children.as_ref().is_some_and(|children| {
        let all_leaves = children.iter().all(|c| c.children.is_none());
        if !all_leaves {
          return false;
        }
        node.buried
          || ctx.rule.should_merge(node.center, node.depth)
            && children.iter().all(|c| ctx.rule.should_merge(c.center, node.depth))
      });
      if !can_merge {
        return;
      }

      // Merging back to a cached parent is free; otherwise its patch is
      // requested and the merge waits until it's built.
      let with_collider = ctx.needs_collider(node);
      let cached = cache.has(node.key, with_collider);
      if !cached {
        builds.request(node, ctx, budget);
      }
      let parent_group = if cached {
        node.short_of.clear();
        cache.take(node.key)
      } else if builds.has(node.key) && budget.allows() {
        builds.take(node.key).map(|mut data| {
          node.place(ctx.sampler);
          node.short_of = std::mem::take(&mut data.short_of);
          budget.spent = true;
          Self::finalize_leaf(node, data, config, with_collider, ctx.renderer)
        })
      } else {
        None
      };
      let Some(parent_group) = parent_group else {
        return;
      };
      node.generation = ctx.generation;
      node.has_collider = parent_group.collider.is_some();
      if let Some(children) = node.children.take() {
        for child in children.into_iter() {
          if child.in_scene {
            if let Some(g) = scene.take_group(&child.node_name(prefix)) {
              Self::cache_if_current(cache, &child, ctx, g);
            }
          }
        }
      }
      if Planet::add_leaf(scene, parent_group).is_ok() {
        node.in_scene = true;
      }
      return;
    }

    // A stale leaf (built before the last resample), or a nearby one missing
    // its collider (built before the last retune), is rebuilt in place.
    // As is one on ground only roughly known, once its tiles are in.
    let short = !node.short_of.is_empty() && node.in_scene && {
      let broker = Broker::shared();
      broker.ready(&node.short_of, Planet::min_dist(node.center, ctx.focus_points));
      broker.better(&node.short_of)
    };
    let stale = short || node.generation != ctx.generation;
    let with_collider = ctx.needs_collider(node);
    if node.in_scene && (stale || with_collider && !node.has_collider) {
      builds.request(node, ctx, budget);
      if builds.has(node.key) && budget.allows() {
        if let Some(mut data) = builds.take(node.key) {
          node.place(ctx.sampler);
          node.short_of = std::mem::take(&mut data.short_of);
          let group = Self::finalize_leaf(node, data, config, with_collider, ctx.renderer);
          let _ = scene.take_group(&node.node_name(prefix));
          node.in_scene = Planet::add_leaf(scene, group).is_ok();
          node.generation = ctx.generation;
          node.has_collider = with_collider;
          budget.spent = true;
        }
      }
    }

    if !ctx.has_room || !node.should_split(&ctx.rule) {
      node.pending_children = None;
      return;
    }
    // All four children must be ready (cached or built) before the swap.
    let mut children = node.pending_children.take().unwrap_or_else(|| node.make_children(ctx.sampler));
    let mut all_ready = true;
    for child in children.iter() {
      if !cache.has(child.key, ctx.needs_collider(child)) {
        builds.request(child, ctx, budget);
        all_ready &= builds.has(child.key);
      }
    }
    if !all_ready || !budget.allows() {
      node.pending_children = Some(children);
      return;
    }
    let mut child_groups = Vec::with_capacity(4);
    for child in children.iter_mut() {
      child.generation = ctx.generation;
      let with_collider = ctx.needs_collider(child);
      let cached = cache.has(child.key, with_collider).then(|| cache.take(child.key)).flatten();
      child.short_of.clear();
      if ctx.sampler.earth().is_some() {
        // It was placed before its tiles came in.
        child.place(ctx.sampler);
      }
      let group = cached.unwrap_or_else(|| {
        let mut data = builds.take(child.key).expect("checked ready above");
        child.short_of = std::mem::take(&mut data.short_of);
        budget.spent = true;
        Self::finalize_leaf(child, data, config, with_collider, ctx.renderer)
      });
      child.has_collider = group.collider.is_some();
      child_groups.push(group);
    }

    if node.in_scene {
      if let Some(parent_group) = scene.take_group(&node.node_name(prefix)) {
        Self::cache_if_current(cache, node, ctx, parent_group);
      }
      node.in_scene = false;
    }
    for (child, group) in children.iter_mut().zip(child_groups) {
      if Planet::add_leaf(scene, group).is_ok() {
        child.in_scene = true;
      }
    }
    node.children = Some(children);

    if budget.allows() {
      if let Some(children) = node.children.as_mut() {
        for i in Self::nearest_first(children, ctx.focus_points) {
          Self::update_node(&mut children[i], ctx, cache, builds, scene, budget);
        }
      }
    }
  }

  /// Turns built patch geometry into a scene group: GPU mesh, plus a collider
  /// with `with_collider`.
  fn finalize_leaf(
    node: &QuadNode,
    data: PackedLeaf,
    config: &LayerConfig,
    with_collider: bool,
    renderer: &Renderer,
  ) -> Group {
    let started = now_ms();
    let group = Self::leaf_group(node, data, config, with_collider, renderer);
    UPLOADS.with(|u| {
      let (n, ms) = u.get();
      u.set((n + 1, ms + now_ms() - started));
    });
    group
  }

  /// How often (m) a layer's textures and bumps repeat: a whole number of
  /// its texture tiles (`uv_tile_scale` across the unit sphere), about
  /// [`Self::TEXTURE_PERIOD`]. Patches sample them at their origin less whole
  /// periods.
  fn texture_period(uv_tile_scale: f32) -> f64 {
    let tile = if uv_tile_scale > 0. { Planet::RADIUS as f64 / uv_tile_scale as f64 } else { Self::TEXTURE_PERIOD };
    tile * (Self::TEXTURE_PERIOD / tile).round().max(1.)
  }

  /// Uploads `data` into a GPU [`Mesh`] and wraps it in a [`Group`] positioned
  /// at the patch origin, attaching a static collider when `with_collider` is `true`.
  fn leaf_group(
    node: &QuadNode,
    data: PackedLeaf,
    config: &LayerConfig,
    with_collider: bool,
    renderer: &Renderer,
  ) -> Group {
    // Per-vertex colors, surface and UVs are in the packed vertices.
    let mut material = Material::vertex_color(Vec::new())
      .with_flat_normals(config.flat_shading)
      .with_bump(config.bump)
      .with_metallic(config.metallic)
      .with_reflectance(config.reflectance)
      .with_roughness(config.roughness)
      .with_alpha(config.alpha)
      .with_double_sided(config.double_sided)
      .with_triplanar(config.uv_tile_scale / Planet::RADIUS);
    if let Some(albedo_map) = &config.albedo_map {
      material = material.with_base_color_texture(albedo_map.clone());
    }
    let mut mesh = Mesh::new_packed(renderer, &data.vertices, &data.indices, data.bounds, &material);
    let period = Self::texture_period(config.uv_tile_scale);
    let offset = data.origin.map(|x| x.rem_euclid(period) as f32);
    mesh = mesh.with_texture_origin(offset, period as f32);
    if config.with_skirts && config.double_sided {
      mesh = mesh.with_skirts_both_ways(3 * 4u32.pow(config.leaf_subdivisions as u32));
    }
    let origin = Planet::center() + Vector3::from(data.origin);
    let group = Group::new(node.node_name(config.prefix))
      .with_mesh(mesh)
      .with_transform(Similarity3::from_parts(Translation3::from(origin), UnitQuaternion::identity(), 1.));
    // A collider without a rigid body is static and follows its node (and so
    // the planet's rotation, via `Scene::sync_static_colliders`). A fixed body
    // would pin the patch in world space instead: patches built after the
    // planet turned would appear unturned.
    if with_collider {
      group.with_collider(data.collider.build())
    } else {
      group
    }
  }
}

/// Manages a planet's terrain, ocean, grass, and ground-color maps in both
/// gameplay and the World Builder via two 20-root **Icosphere Triangle Quadtrees**:
/// - **Terrain**: opaque, coupled with Rapier `trimesh` colliders near focus
///   points and downward seam skirts. How detail spreads is set by [`LodParams`].
/// - **Water**: render-only (no collision), double-sided translucent PBR
///   dielectric with coast-masked waves, flat lakes, and sea ice.
pub struct Planet {
  /// Solid displaced terrain quadtree (with Rapier colliders).
  terrain: QuadtreeLayer<TerrainSampler>,
  /// Translucent PBR ocean quadtree (render-only).
  water: QuadtreeLayer<WaterSampler>,
  /// The planet's orientation about [`Self::CENTER`] (turned once on landing;
  /// see [`Self::rotate`]). Patches are built in the planet's own
  /// frame and placed under the [`Self::FRAME`] node, which carries it.
  rotation: UnitQuaternion<f64>,
  /// How detail is spread over both layers.
  lod: LodParams,
  /// What the workers build the land from.
  land: SamplerSpec,
  /// Its colors as a small map, for the light the ground reflects.
  colors: ColorMap,
  /// The grass around the eye.
  grass: GrassField,
  /// See [`Planet::set_grass_reach`].
  grass_reach: Option<f64>,
  /// Built of the real Earth before any of it was here: all of it is to be built again.
  waiting: bool,
}

#[cfg(test)]
impl Planet {
  /// The default planet, without its textures.
  pub(crate) fn for_tests() -> Self {
    let params = PlanetParams::default();
    Self::from_params_with_textures(&params, generate_albedo_map(8, &params.terrain.albedo_noise, 0.3))
  }
}

impl Planet {
  /// Planet radius in world units (metres): Earth's mean radius (6371 km) at
  /// 1 : 100. Positions are 64-bit on the CPU and drawn relative to the eye
  /// (see [`crate::scene`]'s Precision notes), which keeps millimetres at this
  /// size. Also caps gameplay camera zoom-out.
  pub const RADIUS: f32 = 63_710.;
  /// The radius before the planet grew to 1 : 100: settings saved without
  /// the radius they were made for were made for this one.
  pub const LEGACY_RADIUS: f32 = 6_378.1;
  /// Planet centre in world space.
  pub const CENTER: [f32; 3] = [0., -Self::RADIUS - 10., 0.];

  /// [`Self::CENTER`], for the 64-bit world of the scene and the physics.
  pub fn center() -> Vector3<f64> {
    Vector3::from(Self::CENTER).cast()
  }
  /// Chord edge length of an icosahedron face on a sphere of [`Self::RADIUS`].
  const ROOT_EDGE: f32 = 1.051_462_2 * Self::RADIUS;
  /// Most patches a layer splits into: past it, refining stops until others
  /// merge, so extreme detail settings can't stall the app.
  pub const MAX_PATCHES: usize = 4_000;
  /// Fixed subdivision inside every quadtree leaf (`4⁵ = 1024` triangles, 561
  /// vertices): big leaves, so few of them cover the view. Each is a draw or more, and
  /// draws are what a frame waits for, not triangles.
  pub const LEAF_SUBDIVISIONS: usize = 5;
  /// Patches have colliders within this distance (m) of a focus point: over
  /// two seconds' flight at the shuttle's top speed in air.
  const COLLIDER_REACH: f32 = 300.;
  /// Time (ms) per frame each layer may spend building leaves.
  const FRAME_BUDGET_MS: f64 = 2.0;
  /// Collision group of the terrain, for colliders that pass through it.
  pub const COLLISION_GROUP: CollisionGroup = CollisionGroup::GROUP_1;
  /// Maximum detached leaf `Group`s retained in each layer's LRU cache.
  const CACHE_CAPACITY: usize = 256;
  /// Depth below the terrain surface required before popping a fallen body back out,
  /// avoiding false triggers from small precision or slope-contact errors.
  const UNDERGROUND_BUFFER: f64 = 4.;
  /// Resolution of the tileable procedural albedo map.
  pub const NORMAL_MAP_SIZE: u32 = 128;

  /// Builds the static environment [`Group`] (`"skybox"`, `"sun"`).
  ///
  /// # Errors
  /// If a skybox image load fails.
  pub async fn new_environment(renderer: &Renderer) -> Result<Group, JsValue> {
    // Sunlight above the air, which is white; the air warms it on the way
    // down. Bright enough that sunlit natural albedos (grass ~0.08, sand ~0.35) land in the tone curve's
    // mid-tones, and the dark ocean still reads blue rather than black.
    let sun = Group::new(Self::SUN).with_light(Sun::new(
      -Vector3::from(super::SkyParams::NOON),
      Color::rgb(1., 0.98, 0.95),
      Planet::SUN_INTENSITY,
    ));
    Ok(
      Group::new("planet")
        .with_child(Backdrop::new(renderer).await?)
        .with_child(sun),
    )
  }

  /// Gameplay planet for `params`, using the already generated albedo texture.
  #[cfg(test)]
  fn from_params_with_textures(params: &PlanetParams, land_albedo_map: TextureSource) -> Self {
    let mut planet = Self::build(params, land_albedo_map, LodParams::default(), GroundView::Biomes);
    planet.terrain.retune(|c| c.with_collider = true);
    planet
  }

  /// Planet for `params` with detail spread by `lod`, without colliders; `view`
  /// says what colors the land.
  fn build(
    params: &PlanetParams,
    land_albedo_map: TextureSource,
    lod: LodParams,
    view: GroundView,
  ) -> Self {
    let (t, w) = (&params.terrain, &params.water);
    let ico = Geometry::from_genmesh(&IcoSphere::new());
    let terrain = QuadtreeLayer::new(
      &ico,
      Self::terrain_sampler(t, &params.climate, view),
      Some(Self::terrain_spec(params, view)),
      0,
      Self::terrain_config(t, land_albedo_map, lod, false, view),
      Self::CACHE_CAPACITY,
    );
    let water = QuadtreeLayer::new(
      &ico,
      Self::water_sampler(params),
      Some(Self::water_spec(params)),
      1,
      Self::water_config(w, t, lod),
      Self::CACHE_CAPACITY,
    );
    Self {
      terrain,
      water,
      rotation: UnitQuaternion::identity(),
      lod,
      land: Self::terrain_spec(params, view),
      colors: ColorMap::default(),
      grass: GrassField::new(),
      grass_reach: Some(GRASS_REACH as f64),
      waiting: t.source == TerrainSource::RealEarth && !Broker::shared().started(),
    }
  }

  /// Approximate edge length (m) of a patch at `depth`.
  fn edge_at(depth: u8) -> f32 {
    Self::ROOT_EDGE / (1u32 << depth) as f32
  }

  /// Edge length (m) of the triangles in a land patch at `depth`.
  pub fn triangle_at(depth: u8) -> f32 {
    Self::edge_at(depth) / (1u32 << Self::LEAF_SUBDIVISIONS) as f32
  }

  /// What the workers need to rebuild [`Self::terrain_sampler`].
  fn terrain_spec(p: &PlanetParams, view: GroundView) -> SamplerSpec {
    SamplerSpec::Terrain {
      params: p.terrain.clone(),
      climate: p.climate.clone(),
      view,
      grading: None,
    }
  }

  /// What the workers need to rebuild [`Self::water_sampler`].
  fn water_spec(p: &PlanetParams) -> SamplerSpec {
    SamplerSpec::Water { params: p.water.clone(), land: p.terrain.clone(), climate: p.climate.clone() }
  }

  /// Sampler for the land `t` in the climate `c`, colored as `view` says.
  fn terrain_sampler(t: &TerrainParams, c: &ClimateParams, view: GroundView) -> TerrainSampler {
    let mut sampler = TerrainSampler::from_params(t).in_climate(c);
    sampler.view = view;
    sampler
  }

  /// Sampler for the water of `p`, masked by its land (see [`WaterSampler`]).
  fn water_sampler(p: &PlanetParams) -> WaterSampler {
    WaterSampler::from_params(&p.water, &p.terrain).in_climate(&p.climate)
  }

  /// Terrain layer tuning. The builder's maps drop the albedo texture and bump
  /// so their colors read cleanly.
  fn terrain_config(
    t: &TerrainParams,
    land_albedo_map: TextureSource,
    lod: LodParams,
    with_collider: bool,
    view: GroundView,
  ) -> LayerConfig {
    let map = view != GroundView::Biomes;
    LayerConfig {
      prefix: "planet_q",
      leaf_subdivisions: Self::LEAF_SUBDIVISIONS,
      lod,
      frame_budget_ms: Self::FRAME_BUDGET_MS,
      max_relief: t.max_relief(),
      metallic: 1.0,
      reflectance: 0.04,
      roughness: 1.0,
      alpha: 1.,
      double_sided: false,
      albedo_map: (t.albedo_enabled && !map).then_some(land_albedo_map),
      bump: if map {
        ProceduralBump::NONE
      } else {
        t.effective_bump()
      },
      uv_tile_scale: t.uv_scale,
      with_collider,
      with_skirts: true,
      flat_shading: t.flat_shading,
    }
  }

  /// Sun strength (linear radiance scale before ACES tone mapping).
  pub const SUN_INTENSITY: f32 = 8.0;
  /// Scene node of the sun, turned by [`SkyParams::sun_transform`](super::SkyParams::sun_transform).
  pub const SUN: &'static str = "sun";

  /// Scene node every land and water patch hangs under; its transform is the
  /// planet's [`rotation`](Self::rotate) about [`Self::CENTER`].
  pub const FRAME: &'static str = "planet_frame";

  /// Adds a patch group under [`Self::FRAME`], creating the frame node on first use.
  fn add_leaf(scene: &mut Scene, group: Group) -> Result<(), JsValue> {
    if !scene.contains(Self::FRAME) {
      scene.add_group(Group::new(Self::FRAME))?;
    }
    scene.add_group_to(Self::FRAME, group)
  }

  /// Turns the planet by `rotation` about [`Self::CENTER`] (applied after its
  /// current orientation). The sky has to be turned along ([`Self::rotation`]).
  /// Static colliders follow at [`Scene::sync_static_colliders`].
  pub fn rotate(&mut self, scene: &mut Scene, rotation: UnitQuaternion<f64>) {
    self.rotation = UnitQuaternion::new_normalize((rotation * self.rotation).into_inner());
    self.apply_rotation(scene);
  }

  /// Writes [`Self::rotation`] to the [`Self::FRAME`] node: rotate about the centre.
  fn apply_rotation(&self, scene: &mut Scene) {
    scene.set_local_transform(Self::FRAME, Self::frame(self.rotation));
  }

  /// Turns everything by `rotation` about [`Self::CENTER`].
  pub fn frame(rotation: UnitQuaternion<f64>) -> Similarity3<f64> {
    let center = Self::center();
    Similarity3::from_parts(Translation3::from(center - rotation * center), rotation, 1.0)
  }

  /// The planet's orientation about [`Self::CENTER`], and that of the sky with
  /// it: where one lands is turned to the top, near the world's origin.
  pub fn rotation(&self) -> UnitQuaternion<f64> {
    self.rotation
  }

  /// A world-space point in the planet's own frame (where patches are built).
  fn to_planet_frame(&self, world: Vector3<f64>) -> Vector3<f32> {
    let center = Self::center();
    (center + self.rotation.inverse() * (world - center)).cast()
  }

  /// A world-space direction in the planet's own frame, for the samplers.
  fn unturned(&self, dir: Vector3<f64>) -> Vector3<f32> {
    (self.rotation.inverse() * dir).cast()
  }

  /// Highest the terrain can rise above [`Self::RADIUS`] (its Strength), in metres.
  pub fn max_relief(&self) -> f32 {
    self.terrain.config.max_relief
  }

  /// The ball under the lowest possible ground `(centre, radius)`: opaque,
  /// so the renderer skips whatever it hides.
  pub fn occluder(&self) -> (Point3<f64>, f64) {
    (Self::center().into(), (Self::RADIUS - self.terrain.config.max_relief) as f64)
  }

  /// Patch builds `(in flight on workers, built and waiting, workers running)`.
  pub fn build_queue(&self) -> (u32, u32, u32) {
    let (t, w) = (&self.terrain.builds, &self.water.builds);
    let workers = t.workers.as_ref().map_or(0, |w| w.count());
    ((t.pending.len() + w.pending.len()) as u32, (t.ready.len() + w.ready.len()) as u32, workers as u32)
  }

  /// Grows grass within `reach` metres of the eye (the **Settings** menu's
  /// **Grass**). `None`: what's grown goes and no more is scattered.
  pub fn set_grass_reach(&mut self, reach: Option<f64>) {
    self.grass_reach = reach;
  }

  /// Keeps grass off `cleared` (as the planet's turned now).
  pub fn clear_land(&mut self, cleared: Vec<Clearing>) {
    self.grass.clear_land(cleared.into_iter().map(|c| c.turned(self.rotation.inverse())).collect());
  }

  /// Shapes the land to `to` (as the planet's turned now), or lets it be as it was. Its
  /// patches are rebuilt in place, the nearest first.
  pub fn grade(&mut self, to: Option<Grading>) {
    let SamplerSpec::Terrain { grading, .. } = &mut self.land else { return };
    let turn = self.rotation.inverse();
    let to = to.map(|g| Grading {
      origin: (turn * Vector3::from(g.origin)).into(),
      axes: g.axes.map(|axis| (turn * Vector3::from(axis)).into()),
      ..g
    });
    if *grading != to {
      grading.clone_from(&to);
      self.terrain.reshape(&self.land, |land| land.grading = to);
    }
  }

  /// Changes how detail is spread, in place: patches split and merge into the
  /// new shape within the frame budget (see [`QuadtreeLayer::retune`]).
  pub fn set_lod(&mut self, lod: LodParams) {
    if lod == self.lod {
      return;
    }
    self.lod = lod;
    self.terrain.retune(|c| c.lod = lod);
    self.water.retune(|c| c.lod = lod);
  }

  /// Water layer tuning.
  fn water_config(w: &WaterParams, land: &TerrainParams, lod: LodParams) -> LayerConfig {
    let lakes = if land.source == TerrainSource::RealEarth { Earth::HIGHEST_LAKE * land.highest() } else { 0. };
    LayerConfig {
      prefix: "water_q",
      leaf_subdivisions: Self::LEAF_SUBDIVISIONS,
      lod,
      frame_budget_ms: Self::FRAME_BUDGET_MS,
      max_relief: (Self::RADIUS as f64 * w.displacement_amp) as f32 + lakes,
      metallic: 0.,
      // Water's (refractive index 1.33), half most things'.
      reflectance: 0.02,
      roughness: w.roughness,
      alpha: w.alpha,
      double_sided: true,
      albedo_map: None,
      bump: w.effective_bump(),
      uv_tile_scale: w.uv_scale,
      with_collider: false,
      // Thin skirts close the cracks where coarse and fine patches meet.
      with_skirts: true,
      flat_shading: w.flat_shading,
    }
  }

  /// Removes all terrain and water quadtree patches from `scene` and resets
  /// [`Self::FRAME`]'s rotation to identity, consuming the planet (used when
  /// returning from gameplay to the World Builder).
  pub fn remove_from_scene(mut self, scene: &mut Scene) {
    self.terrain.remove_from_scene(scene);
    self.water.remove_from_scene(scene);
    // The next planet starts unrotated.
    self.rotation = UnitQuaternion::identity();
    self.apply_rotation(scene);
  }

  /// Advances quadtree refinement, worker results, ground-color/cloud maps,
  /// grass tiles around `focus_points[0]`, and scene physics queries.
  ///
  /// Splits nearby leaves and merges distant sibling leaves around
  /// `focus_points` for both terrain and water layers within their per-frame
  /// budgets. Call once per frame before [`Scene::physics`].
  pub fn update(
    &mut self,
    scene: &mut Scene,
    renderer: &Renderer,
    focus_points: &[Vector3<f64>],
  ) {
    let local: Vec<Vector3<f32>> = focus_points.iter().map(|&p| self.to_planet_frame(p)).collect();
    let eye = focus_points.first().map(|&p| self.rotation.inverse() * (p - Self::center()));
    let focus_points = local.as_slice();
    let mut grass = Vec::new();
    let known = self.prepare_earth(focus_points);
    // Hand finished worker builds to their layers.
    if let Some(workers) = self.terrain.builds.workers.clone() {
      grass = workers.drain_grass();
      // Results for a replaced sampler (or an old planet) match neither tag.
      for (tag, key, data) in workers.drain() {
        if tag == self.terrain.tag {
          self.terrain.builds.accept(key, data);
        } else if tag == self.water.tag {
          self.water.builds.accept(key, data);
        }
      }
      if known {
        for map in self.colors.update(&workers, self.water.tag) {
          match map {
            Painted::Colors(pixels) => renderer.set_ground_colors(pixels),
            Painted::Clouds(pixels) => renderer.set_usual_clouds(&pixels),
          }
        }
      }
    }
    let terrain_budget = BuildBudget::new(self.terrain.config.frame_budget_ms);
    self
      .terrain
      .update_with_budget(scene, renderer, focus_points, terrain_budget);
    let water_budget = BuildBudget::new(self.water.config.frame_budget_ms);
    self
      .water
      .update_with_budget(scene, renderer, focus_points, water_budget);
    // Grass needs the land's patches no more than they need it: it's sampled
    // apart, and goes to the workers once the patches have had their turn.
    // None while the land is hidden (World Builder's Hide Land).
    let reach = self.grass_reach.filter(|_| self.terrain.visible);
    if let (Some(eye), Some(reach)) = (eye, reach) {
      renderer.set_grass_frame(Self::center(), self.rotation);
      let workers = self.terrain.builds.workers.clone().filter(|w| w.alive());
      let land = &self.terrain;
      self.grass.update(eye, reach, &land.roots, &land.sampler, land.tag, workers.as_deref(), grass, renderer);
    } else if reach.is_none() {
      self.grass.clear(renderer);
    }
    scene.refresh_queries();
  }

  /// Whether the land is known well enough to build on: always, unless it's the real
  /// Earth and its coarsest level isn't here. Takes in tiles that have come, fetches those
  /// under whoever is at `focus_points` (the main thread puts bodies on the ground by
  /// them), and gives the workers what every patch takes.
  fn prepare_earth(&mut self, focus_points: &[Vector3<f32>]) -> bool {
    /// Height above the ground (m) from which its finest tiles aren't needed yet.
    const HIGH: f32 = 2_000.;
    /// How far (m) around someone the finest tiles are kept here.
    const AROUND: f32 = 400.;
    let Some(earth) = self.terrain.sampler.earth() else {
      return true;
    };
    let broker = Broker::shared();
    broker.update(now_ms());
    if !broker.started() {
      return false;
    }
    if let Some(workers) = &self.terrain.builds.workers {
      workers.share_coarsest();
    }
    for point in focus_points {
      let offset = point - Vector3::from(Self::CENTER);
      let up = offset.try_normalize(1e-6).unwrap_or_else(Vector3::y);
      if offset.norm() - Self::RADIUS - earth.rough_height(up) < HIGH {
        broker.ready(&earth.needs_around(up, AROUND), 0.);
      }
    }
    if std::mem::take(&mut self.waiting) {
      self.terrain.rebuild();
      self.water.rebuild();
    }
    true
  }

  /// Fetches the real Earth's coarsest level if `land` is of it, a step each call. Says how
  /// it's coming along: nothing if it's here or isn't wanted, `Ok` while it's on its way,
  /// or why it can't be had.
  pub fn fetch_earth(land: &TerrainParams) -> Option<Result<(), String>> {
    if land.source != TerrainSource::RealEarth {
      return None;
    }
    let broker = Broker::shared();
    broker.update(now_ms());
    if broker.started() {
      return None;
    }
    Some(broker.error().map_or(Ok(()), Err))
  }

  /// Whether the ground within `reach` metres of `dir` (a world-space direction) is known
  /// as well as it can be: always, unless its tiles of the real Earth are still to come.
  /// Fetches them then.
  pub fn ground_known(&self, dir: Vector3<f64>, reach: f32) -> bool {
    let Some(earth) = self.terrain.sampler.earth() else { return true };
    Broker::shared().ready(&earth.needs_around(self.unturned(dir), reach), -1.)
  }

  /// Changes when more of the ground within `reach` metres of `dir` becomes known: what
  /// was planned on it is worth planning again then. See [`Self::ground_known`].
  pub fn ground_version(&self, dir: Vector3<f64>, reach: f32) -> usize {
    let Some(earth) = self.terrain.sampler.earth() else { return 0 };
    Broker::shared().arrived(&earth.needs_around(self.unturned(dir), reach))
  }

  /// Whether the exact ground at `dir` is known here, on the main thread.
  fn exact(&self, dir: Vector3<f64>) -> bool {
    self.terrain.sampler.earth().is_none_or(|earth| earth.exact(self.unturned(dir)))
  }

  /// Whether a world-space point is below the water's surface, waves included.
  pub fn is_underwater(&self, point: Point3<f64>) -> bool {
    let offset = point.coords - Self::center();
    offset.norm() < Self::RADIUS as f64 + self.water_rise(offset) as f64
  }

  /// The sea around an eye at world-space `point`, `seconds` into the waves, if
  /// any of the view starts under them.
  pub fn sea_around(&self, point: Point3<f64>, seconds: f64) -> Option<Underwater> {
    let offset = point.coords - Self::center();
    let mut depth = Self::RADIUS as f64 + self.water_rise(offset) as f64 - offset.norm();
    let at = self.rotation.inverse() * offset;
    let mut facing = at.normalize();
    // Near the surface it's the one that's drawn that counts, its triangles cutting
    // the waves' corners: a millimetre off is ten pixels on the near plane.
    if depth.abs() < 10. + self.water.config.max_relief as f64 {
      if let Some([a, b, c]) = self.water.facet(at) {
        facing = (b - a).cross(&(c - a)).normalize();
        depth = facing.dot(&(a - at));
      }
    }
    let facing = (self.rotation * facing).cast();
    (depth > -Underwater::REACH as f64).then(|| Underwater::new(at, depth as f32, facing, self.water.sampler.color, seconds))
  }

  /// Height (m) of the water's surface above sea level, `offset` from the centre.
  fn water_rise(&self, offset: Vector3<f64>) -> f32 {
    let up = self.unturned(offset.try_normalize(1e-6).unwrap_or_else(Vector3::y));
    self.water.sampler.elevation_for(up, 0.).0
  }

  /// Evaluates the exact terrain surface radius from [`Planet::CENTER`] along
  /// world-space unit direction `dir` (accounting for the planet's rotation).
  pub fn surface_radius(&self, dir: Vector3<f64>) -> f64 {
    Self::RADIUS as f64 + self.terrain.sampler.elevation_for(self.unturned(dir), 0.).0 as f64
  }

  /// If node `node`'s rigid body has fallen more than
  /// [`Self::UNDERGROUND_BUFFER`] units beneath the terrain surface, pops it
  /// back out to `surface_radius + clearance` and cancels inward radial velocity.
  pub fn rescue_underground(&self, scene: &mut Scene, node: &str, clearance: f64) {
    let Some(body) = scene.get_body_mut(node) else {
      return;
    };
    let center = Self::center();
    let offset = *body.translation() - center;
    let dist = offset.norm();
    let up = if dist > 1e-6 {
      offset / dist
    } else {
      Vector3::y()
    };
    if !self.exact(up) {
      // It may stand on ground that isn't known here yet.
      return;
    }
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

  /// Holds node `node`'s body up while it's near the ground but no ground
  /// collider has loaded under it yet (a patch's collider can arrive a few
  /// frames after the body, e.g. right after spawning), so it can't fall
  /// through ground that isn't there. It keeps its speed along the ground: a
  /// shuttle left at full throttle outruns the loading. Returns whether it was
  /// held.
  pub fn hold_until_ground_loaded(&self, scene: &mut Scene, node: &str) -> bool {
    /// Bodies farther than this (m) above the ground aren't held: they're flying.
    const NEAR: f64 = 50.;
    /// How far off (m) the ground may be while it's only roughly known.
    const ROUGH: f64 = 100.;
    let Some(body) = scene.get_body(node) else {
      return false;
    };
    let position = *body.translation();
    let offset = position - Self::center();
    let Some(up) = offset.try_normalize(1e-6) else {
      return false;
    };
    let off = if self.exact(up) { 0. } else { ROUGH };
    let height = offset.norm() - self.surface_radius(up);
    if height > NEAR + off {
      return false;
    }
    // Patches approximate the exact surface: look a little past it.
    let reach = height.max(0.) + Self::UNDERGROUND_BUFFER + 10. + off;
    if scene.cast_ray(Point3::from(position), -up, reach, Some(node)).is_some() {
      return false;
    }
    if let Some(body) = scene.get_body_mut(node) {
      let velocity = *body.linvel();
      body.set_linvel(velocity - up * velocity.dot(&up).min(0.), true);
    }
    true
  }

  /// Minimum Euclidean distance from `point` to any of `focus_points`.
  fn min_dist(point: Vector3<f32>, focus_points: &[Vector3<f32>]) -> f32 {
    focus_points
      .iter()
      .map(|p| (point - p).norm_squared())
      .fold(f32::INFINITY, f32::min)
      .sqrt()
  }

  /// Smooth normals for the `(n + 1)(n + 2) / 2` surface `points` of a patch
  /// on spherical triangle `[a, b, c]`, in row order (row `i` has weight
  /// `i / n` on `c`, column `j` weight `j / n` on `b`).
  ///
  /// Each normal is the area-weighted sum of the normals of the six triangles
  /// around the vertex. The stencil is symmetric, so patches meeting at an edge
  /// estimate the same normal there. Edge vertices need neighbors one step past
  /// the edge, so the grid is extended by a border ring sampled on the same
  /// lattice (barycentric weights down to `−1 / n`).
  fn grid_normals<S: SurfaceSampler>(
    [a, b, c]: [Vector3<f32>; 3],
    n: usize,
    points: &[Vector3<f64>],
    sampler: &S,
  ) -> Vec<[f32; 3]> {
    // Extended grid: i, j, k = n − i − j each ≥ −1, stored with i + 1, j + 1
    // (so the shifted coordinates sum to m = n + 3).
    let m = n + 3;
    let spacing = (b - a).norm() / n as f32;
    let index = |i: isize, j: isize| -> usize {
      let (ie, je) = ((i + 1) as usize, (j + 1) as usize);
      // Row ie of the extended triangle holds m + 1 − ie points.
      ie * (m + 1) - ie * (ie.saturating_sub(1)) / 2 + je
    };
    let mut grid = vec![Vector3::zeros(); (m + 1) * (m + 2) / 2];
    let mut inner = 0;
    for ie in 0..=m {
      for je in 0..=(m - ie) {
        let (i, j) = (ie as isize - 1, je as isize - 1);
        let k = n as isize - i - j;
        grid[index(i, j)] = if i >= 0 && j >= 0 && k >= 0 {
          inner += 1;
          // Already sampled: rows match `vertices`' order.
          points[(i as usize) * (n + 1) - (i as usize) * (i as usize).saturating_sub(1) / 2 + j as usize]
        } else if i.min(j).min(k) == -1 && [i, j, k].iter().filter(|&&w| w < 0).count() == 1 {
          let dir = Self::lattice_dir([a, b, c], n, i, j);
          dir * (Planet::RADIUS as f64 + sampler.elevation_for(dir.cast(), spacing).0 as f64)
        } else {
          // Corners outside two edges at once: never a neighbor.
          Vector3::zeros()
        };
      }
    }
    debug_assert_eq!(inner, points.len());

    let mut normals = Vec::with_capacity(points.len());
    for i in 0..=n as isize {
      for j in 0..=(n as isize - i) {
        // The six lattice neighbors in angular order around the vertex.
        let ring = [(i, j + 1), (i + 1, j), (i + 1, j - 1), (i, j - 1), (i - 1, j), (i - 1, j + 1)]
          .map(|(ni, nj)| grid[index(ni, nj)]);
        let p = grid[index(i, j)];
        let mut normal = Vector3::zeros();
        for k in 0..6 {
          normal += (ring[k] - p).cross(&(ring[(k + 1) % 6] - p));
        }
        if normal.dot(&p) < 0. {
          normal = -normal;
        }
        let normal = normal.try_normalize(1e-12).unwrap_or_else(|| p.normalize()).cast::<f32>();
        normals.push([normal.x, normal.y, normal.z]);
      }
    }
    normals
  }

  /// Subdivides one spherical triangle `corners` (`[a, b, c]` in CCW order)
  /// `subdivisions` times into `4^subdivisions` displaced surface triangles,
  /// plus downward visual skirts along its 3 edges when `skirt_drop > 0.0`.
  ///
  /// [`Self::grid_normals`] is always evaluated (extending the grid by a
  /// one-vertex border ring of `3 * (n + 2)` extra samples, 54 at
  /// [`Self::LEAF_SUBDIVISIONS`]) so biome painting knows each vertex's slope.
  /// When `smooth_normals` is `true` those area-weighted normals are stored on
  /// the mesh; when `false`, normals stay radial and the shader derives faceted
  /// triangle normals per pixel.
  fn subdivide_leaf<S: SurfaceSampler>(
    [a, b, c]: [Vector3<f32>; 3],
    [u_axis, v_axis]: [Vector3<f32>; 2],
    uv_tile_scale: f32,
    sampler: &S,
    subdivisions: usize,
    skirt_drop: f32,
    smooth_normals: bool,
  ) -> LeafData {
    let n = 1usize << subdivisions;
    let surface_verts = (n + 1) * (n + 2) / 2;
    let surface_tris = n * n;
    let extra_verts = if skirt_drop > 0. { 6 * (n + 1) } else { 0 };
    let extra_indices = if skirt_drop > 0. { 3 * n * 12 } else { 0 };

    let mut vertices = Vec::with_capacity(surface_verts + extra_verts);
    let mut normals = Vec::with_capacity(surface_verts + extra_verts);
    let mut tangents = Vec::with_capacity(surface_verts + extra_verts);
    let mut uvs = Vec::with_capacity(surface_verts + extra_verts);
    let mut dirs = Vec::with_capacity(surface_verts);
    let mut shapes = Vec::with_capacity(surface_verts);
    let mut colors = Vec::with_capacity(surface_verts + extra_verts);
    let mut pbr = Vec::with_capacity(surface_verts + extra_verts);
    let mut grass = Vec::with_capacity(surface_verts);
    let mut collider_vertices = Vec::with_capacity(surface_verts);
    let mut row_starts = Vec::with_capacity(n + 1);

    let spacing = (b - a).norm() / n as f32;
    // Positions in 64 bits from the planet's centre, 64 km out, until they're
    // made relative to the patch's own origin.
    let mut points = Vec::with_capacity(surface_verts);
    let mut flat_uvs = Vec::with_capacity(surface_verts);
    let [u_axis, v_axis] = [u_axis, v_axis].map(|axis| axis.cast::<f64>() * uv_tile_scale as f64);
    for i in 0..=n {
      row_starts.push(points.len() as u32);
      for j in 0..=(n - i) {
        let dir64 = Self::lattice_dir([a, b, c], n, i as isize, j as isize);
        let dir = dir64.cast::<f32>();
        let (elevation, extra) = sampler.elevation_for(dir, spacing);
        points.push(dir64 * (Planet::RADIUS as f64 + elevation as f64));
        normals.push([dir.x, dir.y, dir.z]);
        tangents.push([0.; 4]);
        flat_uvs.push([dir64.dot(&u_axis), dir64.dot(&v_axis)]);
        dirs.push(dir);
        shapes.push((Planet::RADIUS + elevation, extra));
      }
    }
    // The textures repeat every whole UV, so a whole number off changes nothing
    // but keeps the UVs small (they're tens of thousands across the planet).
    let uv_origin = flat_uvs[0].map(f64::floor);
    uvs.extend(flat_uvs.iter().map(|uv| [(uv[0] - uv_origin[0]) as f32, (uv[1] - uv_origin[1]) as f32]));
    let origin = Self::patch_origin(&points);
    for p in &points {
      let local = (p - origin).cast::<f32>();
      vertices.push([local.x, local.y, local.z]);
      collider_vertices.push(Point3::from(local));
    }

    let grid_normals = Self::grid_normals([a, b, c], n, &points, sampler);
    for (((dir, shape), normal), tangent) in dirs.iter().zip(shapes).zip(&grid_normals).zip(&mut tangents) {
      *tangent = sampler.surroundings(*dir, spacing, shape.1);
      let steepness = dir.dot(&Vector3::from(*normal)).clamp(-1., 1.).acos().to_degrees();
      let (color, surf, thick) = sampler.paint_with_grass(*dir, shape, steepness, spacing);
      colors.push(color);
      pbr.push(surf);
      grass.push(thick);
    }
    if smooth_normals {
      normals = grid_normals;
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
          tangents.push(tangents[top_idx as usize]);
          uvs.push(uvs[top_idx as usize]);
          colors.push(colors[top_idx as usize]);
          pbr.push(pbr[top_idx as usize]);
        }
        for s in 0..n as u32 {
          let t0 = edge[s as usize];
          let t1 = edge[s as usize + 1];
          let b0 = skirt_start + s;
          let b1 = b0 + 1;
          // Both windings: a skirt is seen from either side of its edge (from
          // the coarser neighbour or from the patch itself), and a back face is
          // culled (or, on double-sided water, shaded as an underside). Its
          // vertices carry the surface normal, so either face shades like the
          // surface above it and the crack it covers disappears.
          indices.extend_from_slice(&[t0, b0, t1, t1, b0, b1]);
          indices.extend_from_slice(&[t0, t1, b0, t1, b1, b0]);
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
      grass,
      uvs,
      collider_vertices,
      collider_indices,
      origin,
    }
  }

  /// Unit direction of lattice point `(i, j)` of spherical triangle `[a, b, c]`
  /// cut `n` times: weight `i / n` on `c` and `j / n` on `b`. Points one step
  /// past an edge (a weight of `−1 / n`) are allowed.
  fn lattice_dir([a, b, c]: [Vector3<f32>; 3], n: usize, i: isize, j: isize) -> Vector3<f64> {
    let k = n as isize - i - j;
    let [a, b, c] = [a, b, c].map(|v| v.cast::<f64>());
    (a * k as f64 + b * j as f64 + c * i as f64).normalize()
  }

  /// Where a patch's vertices are measured from: the whole metre nearest their
  /// middle. Relative to it they're at most a few km, which 32 bits hold to a
  /// fraction of a millimetre.
  fn patch_origin(points: &[Vector3<f64>]) -> Vector3<f64> {
    let sum: Vector3<f64> = points.iter().sum();
    (sum / points.len().max(1) as f64).map(f64::round)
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

    // The roots wind outward and tile the sphere: their solid angles sum to 4π.
    let mut keys = HashSet::new();
    let mut solid_angle = 0.0;
    for root in &roots {
      assert!(keys.insert(root.key), "duplicate root key");
      let [a, b, c] = root.corners;
      assert!((b - a).cross(&(c - a)).dot(&(a + b + c)) > 0., "root {} wound inward", root.root_face);
      // Van Oosterom–Strackee: tan(Ω/2) = a·(b×c) / (1 + a·b + b·c + c·a).
      let num = a.dot(&b.cross(&c));
      let den = 1.0 + a.dot(&b) + b.dot(&c) + c.dot(&a);
      solid_angle += 2.0 * num.atan2(den);
    }
    assert!((solid_angle - 4.0 * std::f32::consts::PI).abs() < 1e-3, "roots cover {solid_angle} sr");
    // Mean chord edge matches ROOT_EDGE.
    let mean_edge = roots
      .iter()
      .map(|r| {
        let [a, b, c] = r.corners;
        ((a - b).norm() + (b - c).norm() + (c - a).norm()) / 3.0
      })
      .sum::<f32>()
      / roots.len() as f32;
    assert!((mean_edge * Planet::RADIUS - Planet::ROOT_EDGE).abs() < 1.0, "mean root edge {mean_edge}");

    let children = roots[0].make_children(&sampler);
    for child in children.iter() {
      assert!(keys.insert(child.key), "duplicate quadtree key");
      let data = Planet::subdivide_leaf(
        child.corners,
        child.uv_axes,
        params.terrain.uv_scale,
        &sampler,
        Planet::LEAF_SUBDIVISIONS,
        2.0,
        true,
      );
      assert_eq!(data.collider_indices.len(), 1_024);
      assert_eq!(data.collider_vertices.len(), 561);
      for &[a, b, c] in &data.collider_indices {
        let [pa, pb, pc] = [a, b, c].map(|i| data.centred(data.collider_vertices[i as usize].coords));
        let face = (pb - pa).cross(&(pc - pa));
        let outward = pa + pb + pc;
        assert!(face.dot(&outward) > 0., "leaf triangle [{a}, {b}, {c}] wound inward");
      }
    }
  }

  #[test]
  fn waves_keep_off_the_land_and_lakes() {
    let params = PlanetParams::default();
    let land = TerrainSampler::from_params(&params.terrain);
    let water = WaterSampler::from_params(&params.water, &params.terrain);
    let wave = (params.water.displacement_amp * Planet::RADIUS as f64) as f32;
    let (mut on_land, mut on_lakes, mut open_sea, mut tallest) = (0, 0, 0, 0f32);
    for i in 0..40_000 {
      // Fibonacci sphere: even coverage.
      let y = 1. - 2. * (i as f32 + 0.5) / 40_000.;
      let a = i as f32 * 2.399_963;
      let dir = Vector3::new((1. - y * y).sqrt() * a.cos(), y, (1. - y * y).sqrt() * a.sin());
      let (ground, sea) = (land.radius(dir), water.radius(dir));
      if ground >= Planet::RADIUS {
        on_land += 1;
        assert_eq!(sea, Planet::RADIUS, "no waves on land at {dir:?}");
      } else {
        assert!(sea > ground, "the seabed stays covered: sea {sea}, ground {ground}");
        if water.open_sea().at(dir) == 0. {
          on_lakes += 1;
          assert_eq!(sea, Planet::RADIUS, "no waves on lakes at {dir:?}");
        } else if Planet::RADIUS - ground > params.water.shore_fade {
          open_sea += 1;
          tallest = tallest.max((sea - Planet::RADIUS).abs());
        }
      }
    }
    assert!(on_lakes > 200 && on_lakes < open_sea / 10, "lakes {on_lakes}, open sea {open_sea}");
    assert!(on_land > 1000 && open_sea > 1000, "land {on_land}, open sea {open_sea}");
    assert!(tallest > 0.5 * wave, "full waves in the open sea: {tallest} of {wave}");
    let (fade, deep) = (params.water.shore_fade, WaterSampler::DEEP_WAVES * wave);
    let mask = |disp: f32, depth: f32, distance: f32| WaterSampler::shore_mask(disp, depth, distance, fade, deep);
    assert_eq!(mask(wave, 0., 0.), 0., "none at the coast");
    assert_eq!(mask(wave, -50., 10.), 0., "none on land");
    // Far from the coast, crests are full once the water is a little deeper
    // than they are high (well short of where the depth fade would get them).
    let shallow = 2. * wave / WaterSampler::CREST_SHARE;
    assert!(shallow < 0.7 * deep);
    let far = mask(wave, shallow, 4. * fade);
    assert!((far - wave).abs() < 0.02 * wave, "full crests far out in {shallow} m of water: {far} of {wave}");
    let deep_sea = mask(wave, 2. * deep, 10.);
    assert!((deep_sea - wave).abs() < 0.01 * wave, "full strength in deep water: {deep_sea} of {wave}");
    // Smooth walking out from the coast over gentle and steep seabeds, crests
    // and troughs alike: no kinks where the fade or the cap set in (once a
    // hard cut-off for troughs).
    for seabed in [0.01, 0.1, 1.0] {
      for disp in [wave, -wave, 0.3 * wave] {
        let at = |distance: f32| mask(disp, seabed * distance, distance);
        let mut last = 0.;
        for k in 1..(fade * 30.) as usize {
          let distance = k as f32 * 0.05;
          let slope = (at(distance) - at(distance - 0.05)) / 0.05;
          assert!((slope - last).abs() < 0.01, "kink {distance} m out over a {seabed} seabed for {disp}: {last} to {slope}");
          assert!(at(distance) > -seabed * distance, "{} at {distance} m out bares the seabed", at(distance));
          last = slope;
        }
      }
    }
  }

  /// The coast calms only the water by it: shallow seas keep their swell.
  #[test]
  fn shallow_seas_keep_their_waves() {
    let params = PlanetParams::default();
    let land = TerrainSampler::from_params(&params.terrain);
    let water = WaterSampler::from_params(&params.water, &params.terrain);
    let wave = (params.water.displacement_amp * Planet::RADIUS as f64) as f32;
    let deep = WaterSampler::DEEP_WAVES * wave;
    let (mut sea, mut shallow, mut calm, mut calm_shallow) = (0, 0, 0, 0);
    for i in 0..20_000 {
      let y = 1. - 2. * (i as f32 + 0.5) / 20_000.;
      let a = i as f32 * 2.399_963;
      let dir = Vector3::new((1. - y * y).sqrt() * a.cos(), y, (1. - y * y).sqrt() * a.sin());
      let depth = Planet::RADIUS - land.radius(dir);
      if depth <= 0. || water.open_sea().at(dir) < 1. || land.sea_ice(dir) > 0. {
        continue;
      }
      let distance = if depth < deep { water.coast_distance(dir) } else { f32::INFINITY };
      let damped = WaterSampler::shore_mask(wave, depth, distance, params.water.shore_fade, deep) < 0.9 * wave;
      sea += 1;
      calm += usize::from(damped);
      if depth < 50. {
        shallow += 1;
        calm_shallow += usize::from(damped);
      }
    }
    let share = |n: usize, of: usize| n as f32 / of.max(1) as f32;
    println!("calmed: {:.1}% of the open sea, {:.1}% of it under 50 m", 100. * share(calm, sea), 100. * share(calm_shallow, shallow));
    assert!(sea > 5000 && shallow > 300, "{sea} sea, {shallow} shallow");
    assert!(share(calm, sea) < 0.08, "{:.3} of the open sea calmed", share(calm, sea));
  }

  /// Water surface slopes (rise per metre) walking across coasts, 2 m apart:
  /// within `near` m of land, and in the open sea; and the highest rise within
  /// 30 m of land.
  fn coast_profile(water: &WaterSampler, land: &TerrainSampler, near: f32) -> ([f32; 3], [f32; 3], f32, usize) {
    const STEP: f32 = 2.0;
    let (mut coast, mut open, mut highest, mut crossings) = (vec![], vec![], 0f32, 0);
    for k in 0..400 {
      let y = 1. - 2. * (k as f32 + 0.5) / 400.;
      let a = k as f32 * 2.399_963;
      let start = Vector3::new((1. - y * y).sqrt() * a.cos(), y, (1. - y * y).sqrt() * a.sin());
      let (t1, _) = tangent_frame(start);
      // 6 km lines.
      let n = 3000;
      let at = |i: usize| (start + t1 * (i as f32 * STEP / Planet::RADIUS)).normalize();
      let ground: Vec<f32> = (0..n).map(|i| land.radius(at(i)) - Planet::RADIUS).collect();
      if ground.iter().all(|g| *g < 0.) || ground.iter().all(|g| *g >= 0.) {
        continue;
      }
      let sea: Vec<f32> = (0..n).map(|i| water.radius(at(i)) - Planet::RADIUS).collect();
      // Distance (m) to the nearest land along the line.
      let mut to_land = vec![f32::MAX; n];
      let mut last = f32::MAX;
      for i in 0..n { last = if ground[i] >= 0. { 0. } else { last + STEP }; to_land[i] = last; }
      last = f32::MAX;
      for i in (0..n).rev() { last = if ground[i] >= 0. { 0. } else { last + STEP }; to_land[i] = to_land[i].min(last); }
      crossings += ground.windows(2).filter(|w| (w[0] >= 0.) != (w[1] >= 0.)).count();
      for i in 1..n {
        // Sea ice flattens the waves under it, along its own, wandering edge.
        if ground[i] >= 0. || ground[i - 1] >= 0. || land.sea_ice(at(i)) > 0. || land.sea_ice(at(i - 1)) > 0. { continue; }
        let slope = (sea[i] - sea[i - 1]).abs() / STEP;
        if to_land[i] <= near { coast.push(slope) } else if to_land[i] > 1000. { open.push(slope) }
        if to_land[i] <= 30. { highest = highest.max(sea[i]); }
      }
    }
    let q = |v: &mut Vec<f32>| {
      v.sort_by(f32::total_cmp);
      [0.5, 0.99, 1.0].map(|p| v.get(((v.len().max(1) - 1) as f32 * p) as usize).copied().unwrap_or(0.))
    };
    (q(&mut coast), q(&mut open), highest, crossings)
  }

  /// No wall of water along the coasts: the swell fades in smoothly. (With
  /// waves faded over the first 13 m of depth, and troughs cut off hard, the
  /// water rose as steep as 0.99 by the shore. Faded over 100 m of depth, as
  /// steep as 0.23, but a fifth of the sea was calm.) By the odd sea cliff
  /// the distance misses, the water slopes up to [`WaterSampler::CREST_SHARE`]
  /// of the cliff (0.75 at most), and may stand 4 m high within 30 m of it.
  #[test]
  fn water_slopes_gently_against_the_coast() {
    let params = PlanetParams::default();
    let land = TerrainSampler::from_params(&params.terrain);
    let water = WaterSampler::from_params(&params.water, &params.terrain);
    let ([_, p99, most], _, highest, crossings) = coast_profile(&water, &land, 200.);
    println!("coast: slope p99 {p99}, most {most}; highest within 30 m {highest} m; {crossings} coasts crossed");
    assert!(crossings > 100, "{crossings} coasts crossed");
    assert!(p99 < 0.065 && most < 0.85, "slopes by the coast: p99 {p99}, most {most}");
    assert!(highest < 4.5, "{highest} m high within 30 m of the coast");
  }

  #[test]
  #[ignore]
  fn ocean_depth_histogram() {
    let params = PlanetParams::default();
    let land = TerrainSampler::from_params(&params.terrain);
    let mut depths = vec![];
    for i in 0..40_000 {
      let y = 1. - 2. * (i as f32 + 0.5) / 40_000.;
      let a = i as f32 * 2.399_963;
      let dir = Vector3::new((1. - y * y).sqrt() * a.cos(), y, (1. - y * y).sqrt() * a.sin());
      let d = Planet::RADIUS - land.radius(dir);
      if d > 0. { depths.push(d); }
    }
    depths.sort_by(f32::total_cmp);
    let q = |p: f32| depths[((depths.len() - 1) as f32 * p) as usize];
    println!("terrain amp {} m; ocean share {:.2}; depth p10 {:.1} p25 {:.1} p50 {:.1} p75 {:.1} p90 {:.1} max {:.1}",
      params.terrain.displacement_amp * Planet::RADIUS as f64, depths.len() as f32 / 40_000., q(0.1), q(0.25), q(0.5), q(0.75), q(0.9), q(1.0));
  }

  #[test]
  #[ignore]
  fn water_leaf_cost_with_shore_mask() {
    let params = PlanetParams::default();
    let ico = Geometry::from_genmesh(&IcoSphere::new());
    let mut flat = params.water.clone();
    flat.displacement_amp = 0.;
    for (name, w) in [("no waves (no mask)", &flat), ("waves + shore mask", &params.water)] {
      let sampler = WaterSampler::from_params(w, &params.terrain);
      let roots = QuadtreeLayer::build_roots(&ico, &sampler);
      let mut leaves = vec![];
      for r in roots.iter().take(4) {
        for c in r.make_children(&sampler).iter() {
          leaves.extend((*c.make_children(&sampler)).iter().map(|n| (n.corners, n.uv_axes)));
        }
      }
      let start = std::time::Instant::now();
      for (corners, axes) in &leaves {
        std::hint::black_box(Planet::subdivide_leaf(*corners, *axes, w.uv_scale, &sampler, Planet::LEAF_SUBDIVISIONS, 0.0, true));
      }
      println!("{name}: {:.0} us per water leaf", start.elapsed().as_secs_f64() * 1e6 / leaves.len() as f64);
    }
  }

  #[test]
  fn water_patches_carry_waves_within_their_strength() {
    let mut params = PlanetParams::default();
    // A 10 m swell.
    params.water.displacement_amp = 0.001;
    let sampler = WaterSampler::from_params(&params.water, &params.terrain);
    let ico = Geometry::from_genmesh(&IcoSphere::new());
    let roots = QuadtreeLayer::build_roots(&ico, &sampler);
    assert_eq!(roots.len(), 20);

    let data = Planet::subdivide_leaf(
      roots[0].corners,
      roots[0].uv_axes,
      params.water.uv_scale,
      &sampler,
      Planet::LEAF_SUBDIVISIONS,
      0.0,
      true,
    );
    assert_eq!(data.geometry.vertices.len(), 561);
    assert_eq!(data.geometry.indices.len(), 1_024 * 3);
    assert_eq!(data.geometry.tangents.len(), 561);
    assert_eq!(data.uvs.len(), 561);

    let max_expected = (Planet::RADIUS as f64 * params.water.displacement_amp * 1.6) as f32;
    let mut min_r = f32::INFINITY;
    let mut max_r = f32::NEG_INFINITY;
    for v in &data.geometry.vertices {
      let r = data.centred(*v).norm() as f32;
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
  fn grid_normals_track_the_surface_and_agree_across_patch_seams() {
    let params = PlanetParams::default();
    let sampler = TerrainSampler::from_params(&params.terrain);
    let ico = Geometry::from_genmesh(&IcoSphere::new());
    let roots = QuadtreeLayer::build_roots(&ico, &sampler);
    // Descend to two siblings at depth 6 (~160 m patches): children 0 and 3
    // share the edge between midpoints ab and ca.
    let mut node = roots[3].make_children(&sampler);
    for _ in 0..5 {
      let next = node[3].make_children(&sampler);
      node = next;
    }
    let build = |q: &QuadNode| {
      Planet::subdivide_leaf(q.corners, q.uv_axes, 1.0, &sampler, Planet::LEAF_SUBDIVISIONS, 0.0, true)
    };
    let (left, right) = (build(&node[0]), build(&node[3]));
    let mut worst_seam = 0.0_f32;
    for (pa, na) in left.geometry.vertices.iter().zip(&left.geometry.normals) {
      for (pb, nb) in right.geometry.vertices.iter().zip(&right.geometry.normals) {
        if (left.centred(*pa) - right.centred(*pb)).norm() < 1e-3 {
          let angle = Vector3::from(*na).angle(&Vector3::from(*nb)).to_degrees();
          worst_seam = worst_seam.max(angle);
        }
      }
    }
    assert!(worst_seam < 2.0, "normals differ across the seam by {worst_seam}°");

    // Close to the analytic finite-difference normal, and facing outward.
    for (p, n) in left.geometry.vertices.iter().zip(&left.geometry.normals) {
      let p = left.centred(*p).cast::<f32>();
      let n = Vector3::from(*n);
      let dir = p.normalize();
      let reference = Vector3::from(sampler.normal(dir, p.norm()));
      assert!(n.dot(&dir) > 0.5, "normal should face outward");
      assert!(n.angle(&reference).to_degrees() < 25.0, "normal strays from the surface");
    }
  }

  #[test]
  fn water_reflects_half_as_much_head_on_as_the_land() {
    let params = PlanetParams::default();
    let land = Planet::terrain_config(&params.terrain, TextureSource::Url(String::new()), LodParams::default(), true, GroundView::Biomes);
    let water = Planet::water_config(&params.water, &params.terrain, LodParams::default());
    assert_eq!((land.reflectance, water.reflectance), (0.04, 0.02));
    assert_eq!(water.metallic, 0.0);
  }

  #[test]
  fn saves_with_the_old_metallic_settings_load_and_the_ground_stays_no_metal() {
    let mut raw = serde_json::to_value(TerrainParams::default()).unwrap();
    (raw["metallic_layered"], raw["metallic"], raw["metallic_blend"]) = (true.into(), 0.4.into(), 0.2.into());
    raw["biomes"]["savanna"]["metallic"] = 0.5.into();
    let loaded: TerrainParams = serde_json::from_value(raw).unwrap();
    assert_eq!(loaded, TerrainParams::default(), "the old settings are dropped");
    let s = TerrainSampler::from_params(&loaded);
    assert!(s.biomes.biomes.iter().all(|(_, surface)| surface.pbr[1] == 0.0));
  }

  #[test]
  fn bodies_near_the_ground_wait_for_its_collider() {
    use rapier3d::prelude::{ColliderBuilder, RigidBodyBuilder};
    let params = PlanetParams::default();
    let planet = Planet::from_params_with_textures(&params, generate_albedo_map(8, &params.terrain.albedo_noise, 0.3));
    let mut scene = Scene::new();
    let center = Planet::center();
    let up = Vector3::y();
    let ground = center + up * planet.surface_radius(up);
    let body = RigidBodyBuilder::dynamic().translation(ground + up * 2.).linvel(Vector3::x() * 90. - up * 10.).build();
    scene
      .add_group(Group::new("walker").with_body(body).with_collider(ColliderBuilder::ball(0.5).build()))
      .unwrap();
    scene.physics();
    assert!(planet.hold_until_ground_loaded(&mut scene, "walker"), "no ground collider yet: held");
    let velocity = *scene.get_body("walker").unwrap().linvel();
    assert!(velocity.y.abs() < 0.1 && (velocity.x - 90.).abs() < 0.1, "it goes on along the ground: {velocity}");
    scene.get_body_mut("walker").unwrap().set_translation(ground + up * 2., true);

    // Once a patch's collider is under it, it moves freely.
    let patch = Group::new("patch").with_collider(ColliderBuilder::cuboid(20., 1., 20.).translation(ground - up).build());
    Planet::add_leaf(&mut scene, patch).unwrap();
    scene.physics();
    assert!(!planet.hold_until_ground_loaded(&mut scene, "walker"));

    // Far above the ground (flying), it's never held.
    scene.get_body_mut("walker").unwrap().set_translation(ground + up * 500., true);
    assert!(!planet.hold_until_ground_loaded(&mut scene, "walker"));
  }

  #[test]
  fn packed_patches_hold_interleaved_vertices_bounds_and_collider() {
    let params = PlanetParams::default();
    let sampler = TerrainSampler::from_params(&params.terrain);
    let ico = Geometry::from_genmesh(&IcoSphere::new());
    let root = &QuadtreeLayer::build_roots(&ico, &sampler)[0];
    let cfg = Planet::terrain_config(&params.terrain, TextureSource::Url(String::new()), LodParams::default(), true, GroundView::Biomes);
    let data = LeafJob::new(root, &cfg).run(&sampler);
    let (first, count, tris) = (data.geometry.vertices[0], data.geometry.vertices.len(), data.collider_indices.len());
    let packed = data.pack();
    let Floats::Rust(v) = &packed.vertices else { panic!("built here, so Rust") };
    assert_eq!(v.len(), count * crate::renderer::PBR_VERTEX_FLOATS);
    assert_eq!(&v[..3], &first, "positions lead each vertex");
    let (center, radius) = packed.bounds;
    for p in v.chunks_exact(crate::renderer::PBR_VERTEX_FLOATS) {
      let d = ((p[0] - center[0]).powi(2) + (p[1] - center[1]).powi(2) + (p[2] - center[2]).powi(2)).sqrt();
      assert!(d <= radius * 1.0001, "every vertex inside the bounds");
    }
    let (cv, ci) = packed.collider.into_parts();
    assert!(!cv.is_empty() && ci.len() == tris);
  }

  #[test]
  fn rotating_the_planet_turns_its_surface_patches_and_colliders() {
    use rapier3d::prelude::ColliderBuilder;
    let params = PlanetParams::default();
    let mut planet = Planet::from_params_with_textures(&params, generate_albedo_map(8, &params.terrain.albedo_noise, 0.3));
    let mut scene = Scene::new();
    // A static collider in the planet's own frame, like a terrain patch's.
    let center = Planet::center();
    let top = center + Vector3::y() * Planet::RADIUS as f64;
    let patch = Group::new("patch").with_collider(
      ColliderBuilder::cuboid(5.0, 1.0, 5.0).translation(top).build(),
    );
    Planet::add_leaf(&mut scene, patch).unwrap();

    // Turn the planet a quarter turn about z: the zenith moves to -x.
    let quarter = UnitQuaternion::from_axis_angle(&Vector3::z_axis(), std::f64::consts::FRAC_PI_2);
    let before = planet.surface_radius(Vector3::y());
    planet.rotate(&mut scene, quarter);
    let moved = quarter * Vector3::y();
    assert!((planet.surface_radius(moved) - before).abs() < 1e-3, "surface turns with the planet");
    assert!((planet.to_planet_frame(center + moved * 50.0) - (center + Vector3::y() * 50.0).cast()).norm() < 1e-2);

    // The collider follows after syncing: a ray down onto the new spot hits it.
    scene.sync_static_colliders();
    let target = center + moved * Planet::RADIUS as f64;
    let origin = target + moved * 20.0;
    let hit = scene.cast_ray(Point3::from(origin), -moved, 100.0, None);
    assert!(hit.is_some_and(|toi| (toi - 19.0).abs() < 0.5), "collider at the rotated position: {hit:?}");

    // Taking the patch out and putting it back keeps it on the rotated planet.
    let group = scene.take_group("patch").unwrap();
    Planet::add_leaf(&mut scene, group).unwrap();
    scene.sync_static_colliders();
    let hit = scene.cast_ray(Point3::from(origin), -moved, 100.0, None);
    assert!(hit.is_some_and(|toi| (toi - 19.0).abs() < 0.5), "re-added collider: {hit:?}");

    // A patch first built after the turn, shaped like `finalize_leaf`'s (node
    // at the centre, collider relative to it), lands on the turned planet too,
    // mesh and collider, and physics syncs don't move it back.
    let fresh = Group::new("fresh")
      .with_transform(Similarity3::from_parts(Translation3::from(Planet::CENTER), UnitQuaternion::identity(), 1.))
      .with_collider(ColliderBuilder::cuboid(5.0, 1.0, 5.0).translation(Vector3::y() * Planet::RADIUS as f64).build());
    scene.take_group("patch");
    Planet::add_leaf(&mut scene, fresh).unwrap();
    scene.physics();
    scene.sync_transforms();
    let node_up = scene.world_transform("fresh").unwrap().isometry.rotation * Vector3::y();
    assert!((node_up - moved).norm() < 1e-4, "patch turned with the planet: {node_up:?}");
    let hit = scene.cast_ray(Point3::from(origin), -moved, 100.0, None);
    assert!(hit.is_some_and(|toi| (toi - 19.0).abs() < 0.5), "fresh collider: {hit:?}");
  }

  #[test]
  fn albedo_map_spread_across_frames_matches_one_shot() {
    let t = TerrainParams::default();
    let whole = generate_albedo_map(32, &t.albedo_noise, t.albedo_strength);
    let mut job = AlbedoJob::new(32, &t.albedo_noise, t.albedo_strength);
    let mut frames = 0;
    // An already-passed deadline still makes one row of progress per call.
    while !job.advance(f64::NEG_INFINITY) {
      frames += 1;
    }
    assert_eq!(frames, 31, "one row per call");
    let (TextureSource::Rgba { pixels: a, .. }, TextureSource::Rgba { pixels: b, .. }) =
      (whole, job.finish())
    else {
      panic!("albedo maps are raw RGBA");
    };
    assert_eq!(a, b);
  }

  #[test]
  fn bump_settings_map_to_renderer_and_legacy_normal_fields_are_ignored() {
    let mut t = TerrainParams::default();
    assert!(t.effective_bump().is_active(), "normal map defaults on");
    t.normal_enabled = false;
    assert_eq!(t.effective_bump(), ProceduralBump::NONE, "disabled normal map is no bump");
    t.normal_enabled = true;
    t.bump = BumpParams {
      noise: NoiseParams {
        seed: 7,
        size: 0.0024,
        details: 16,
        persistence: 0.604,
        lacunarity: 11.6,
      },
      strength: 0.3,
    };
    let bump = t.effective_bump();
    assert!(bump.is_active());
    let u = bump.uniforms();
    assert!((u[0] - 0.6278).abs() < 1e-4, "size 0.0024 is a 1.6 m cell: {}", u[0]);
    assert_eq!(&u[1..4], &[16.0, 0.604, 11.6]);
    assert_eq!(u[4], 1.0, "fully bumped normal");
    assert!((u[5] - 0.4778).abs() < 1e-4, "depth = strength x feature size: {}", u[5]);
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
    assert_eq!(w.color, WaterParams::DEFAULT_COLOR, "saves without a water color keep the default blue");
    let lin = WaterParams::default().linear_color();
    // A dark blue: blue dominant, well under 10 % reflectance.
    assert!(lin[2] > lin[1] && lin[1] > lin[0] && lin[2] < 0.1, "default water color: {lin:?}");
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
    let ridged_a = SimplexFbm::from_noise(&base, SPHERE_NOISE_SPAN);
    let ridged_b = SimplexFbm::from_noise(&wide, SPHERE_NOISE_SPAN);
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
    let mut t = TerrainParams::default();
    (t.biomes.desert.finish.roughness, t.biomes.savanna.finish.roughness) = (0.65, 0.04);
    // A quarter desert and three quarters savanna.
    let mut shares = [0.0; 8];
    (shares[1], shares[2]) = (0.75, 0.25);
    let pbr = |t: &TerrainParams| {
      let rock = Surface::new(&t.biomes.highland.finish, t);
      BiomeMap::new(t).surface(&shares, (rock, 0.0)).pbr
    };

    // Smooth (blend = 0) follows the shares.
    t.roughness_blend = 0.0;
    let [r, m] = pbr(&t);
    assert!((r - 0.1925).abs() < 1e-4 && m == 0.0, "linear {r} {m}");

    // Sharp (blend = 1) takes the larger share.
    t.roughness_blend = 1.0;
    let [r, m] = pbr(&t);
    assert!((r - 0.04).abs() < 1e-3 && m == 0.0, "sharp {r} {m}");
  }

  #[test]
  fn single_roughness_overrides_layered_biome_values() {
    let t = TerrainParams { roughness_layered: false, roughness: 0.8, ..TerrainParams::default() };
    let all = |t: &TerrainParams| {
      let s = TerrainSampler::from_params(t);
      let mut all = s.biomes.biomes.map(|(_, surface)| surface.pbr).to_vec();
      all.extend(s.seabed.map(|(_, surface)| surface.pbr));
      all.extend([s.shore.pbr, s.highland.1.pbr, s.cliff.1.pbr]);
      all
    };
    assert!(all(&t).iter().all(|pbr| *pbr == [0.8, 0.0]), "single roughness is uniform, and nothing is metal");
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
    t.biomes.underwater = Biome { start: -10.0, finish: Finish { color: [210, 120, 80], roughness: 0.48 } };
    t.biomes.taiga.temperature = 3.5;
    t.biomes.taiga.finish.color = [1, 2, 3];
    t.albedo_strength = 0.5;
    t.roughness_blend = 0.75;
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

  /// `(depth, distance)` of every land patch for a camera `height` m up.
  fn land_leaves(lod: LodParams, height: f32) -> Vec<(u8, f32)> {
    let params = PlanetParams::default();
    let sampler = TerrainSampler::from_params(&params.terrain);
    let cfg = Planet::terrain_config(&params.terrain, TextureSource::Url(String::new()), lod, false, GroundView::Biomes);
    let dir = Vector3::new(0.3, 0.8, 0.52).normalize();
    let eye = Vector3::from(Planet::CENTER) + dir * (sampler.radius(dir).max(Planet::RADIUS) + height);
    let rule = QuadtreeLayer::lod_rule(&sampler, &cfg, lod, &[eye]);
    fn visit(node: &QuadNode, s: &TerrainSampler, rule: &LodRule, eye: Vector3<f32>, out: &mut Vec<(u8, f32)>) {
      if node.should_split(rule) {
        assert!(!rule.should_merge(node.center, node.depth), "splits and merges depth {}", node.depth);
        for child in node.make_children(s).iter() {
          visit(child, s, rule, eye, out);
        }
      } else {
        out.push((node.depth, (node.center - eye).norm()));
      }
    }
    let mut leaves = Vec::new();
    for root in QuadtreeLayer::build_roots(&Geometry::from_genmesh(&IcoSphere::new()), &sampler) {
      visit(&root, &sampler, &rule, eye, &mut leaves);
    }
    leaves
  }

  #[test]
  fn detail_changes_gradually_all_the_way_up() {
    let lod = LodParams::default();
    let finest = |leaves: &[(u8, f32)]| leaves.iter().map(|l| l.0).max().unwrap();
    let mut last = land_leaves(lod, 2.0);
    assert_eq!(finest(&last) as usize + Planet::LEAF_SUBDIVISIONS, lod.finest_triangle().0, "full detail on the ground");
    let mut height = 2.0;
    while height < 20_000.0 {
      height *= 1.15;
      let next = land_leaves(lod, height);
      let (a, b) = (finest(&last), finest(&next));
      assert!(b == a || b + 1 == a, "depth {a} to {b} at {height} m");
      let ratio = next.len() as f32 / last.len() as f32;
      // The even area below changes level as one: four patches for one.
      assert!((0.5..2.0).contains(&ratio), "{} to {} patches at {height} m", last.len(), next.len());
      // At most about 2,800 (from 20 m to 1 km up), about twice the old,
      // coarser default's: a frame encodes them in about 3 ms.
      assert!(next.len() < 3_000, "{} patches at {height} m", next.len());
      last = next;
    }
  }

  #[test]
  fn detail_is_even_across_the_view_from_above() {
    for height in [0.05, 0.1, 0.3, 1.0, 2.0].map(|r| r * Planet::RADIUS) {
      let leaves = land_leaves(LodParams::default(), height);
      let finest = leaves.iter().map(|l| l.0).max().unwrap();
      // Out to the sides of a 16:9 view looking straight down.
      let coarsest = leaves.iter().filter(|l| l.1 < height * 1.6).map(|l| l.0).min().unwrap_or(finest);
      assert!(finest - coarsest <= 1, "depths {coarsest} to {finest} in view {height} m up");
    }
  }

  #[test]
  fn ground_detail_is_finest_underfoot_and_drops_before_the_horizon() {
    // The camera at its farthest on-foot zoom (15 m) above the player's head.
    let height = 15.0 + 1.8;
    let horizon = (2.0 * Planet::RADIUS * height).sqrt();
    let leaves = land_leaves(LodParams::default(), height);
    let mut depths: Vec<u8> = leaves.iter().filter(|l| l.1 < horizon).map(|l| l.0).collect();
    depths.sort();
    depths.dedup();
    assert!(depths.len() >= 3, "levels to the horizon: {depths:?}");
    let finest = LodParams::default().finest;
    let reach = leaves.iter().filter(|l| l.0 == finest).map(|l| l.1).fold(0.0, f32::max);
    assert!(reach < horizon / 3.0, "full detail reaches {reach} of {horizon} m");
  }

  #[test]
  fn water_skirts_hang_below_and_rise_above_the_surface() {
    let params = PlanetParams::default();
    let sampler = WaterSampler::from_params(&params.water, &params.terrain);
    let roots = QuadtreeLayer::build_roots(&Geometry::from_genmesh(&IcoSphere::new()), &sampler);
    let config = Planet::water_config(&params.water, &params.terrain, LodParams::default());
    let job = LeafJob::new(&roots[0], &config);
    let data = job.run(&sampler);
    let g = &data.geometry;
    let count = g.vertices.len();
    assert!([g.normals.len(), g.tangents.len(), data.uvs.len(), data.colors.len(), data.pbr.len()].iter().all(|&n| n == count));

    let surface = data.collider_indices.len() * 3;
    let skirts = (g.indices.len() - surface) / 2;
    assert!(skirts > 0);
    assert_eq!(g.indices[skirts..skirts + surface], *data.collider_indices.as_flattened(), "the surface sits in the middle");
    // How far a skirt's far edge is from the surface edge it starts at.
    let offsets = |indices: &[u32]| -> Vec<f32> {
      let radius = |i: u32| data.centred(g.vertices[i as usize]).norm() as f32;
      // Every other triangle pair starts `[top, bottom, ..]`.
      indices.chunks_exact(12).map(|quad| radius(quad[1]) - radius(quad[0])).collect()
    };
    assert!(offsets(&g.indices[..skirts]).iter().all(|o| (o + job.skirt_drop).abs() < 0.01), "hanging first");
    assert!(offsets(&g.indices[skirts + surface..]).iter().all(|o| (o - job.skirt_drop).abs() < 0.01), "rising last");

    // Nothing sees the land from below: one set is enough.
    let land = Planet::terrain_config(&params.terrain, TextureSource::Url(String::new()), LodParams::default(), true, GroundView::Biomes);
    assert!(!LeafJob::new(&roots[0], &land).seen_from_below);
  }

  #[test]
  fn the_facet_by_the_eye_is_one_of_the_mesh() {
    let params = PlanetParams::default();
    let sampler = WaterSampler::from_params(&params.water, &params.terrain);
    let mut roots = QuadtreeLayer::build_roots(&Geometry::from_genmesh(&IcoSphere::new()), &sampler);
    let config = Planet::water_config(&params.water, &params.terrain, LodParams::default());
    // A leaf far down, by the way to it.
    let way = [3usize, 1, 0, 2, 3, 3, 1, 2, 0, 3];
    let mut leaf = &mut roots[7];
    for &child in &way {
      leaf.children = Some(leaf.make_children(&sampler));
      leaf = &mut leaf.children.as_mut().unwrap()[child];
    }
    let data = LeafJob::new(leaf, &config).run(&sampler);
    let mut missed = 0f64;
    for tri in &data.collider_indices {
      let corners = tri.map(|i| data.centred(data.geometry.vertices[i as usize]));
      let middle = (corners[0] + corners[1] + corners[2]) / 3.;
      let root = QuadNode::nearest(&roots, middle).unwrap();
      let facet = root.facet(middle, &sampler, config.leaf_subdivisions).unwrap();
      let off = |i: usize, j: usize| (facet[i] - corners[j]).norm();
      missed = missed.max((0..3).map(|i| (0..3).map(|j| off(i, j)).fold(f64::MAX, f64::min)).fold(0., f64::max));
    }
    assert!(missed < 1e-3, "corners {missed} m off");
  }

  #[test]
  fn neighbouring_patches_are_at_most_two_levels_apart() {
    // The skirts are sized for three (see `LeafJob::new`).
    struct Ball;
    impl SurfaceSampler for Ball {
      fn elevation_for(&self, _dir: Vector3<f32>, _spacing: f32) -> (f32, f32) {
        (0., 0.)
      }

      fn paint(&self, _: Vector3<f32>, _: (f32, f32), _: f32, _: f32) -> ([f32; 3], [f32; 2]) {
        ([1.; 3], [1.; 2])
      }
    }
    let sampler = Ball;
    let roots = QuadtreeLayer::build_roots(&Geometry::from_genmesh(&IcoSphere::new()), &sampler);
    let holds = |node: &QuadNode, p: Vector3<f32>| {
      let [a, b, c] = node.corners;
      a.cross(&b).dot(&p) >= 0. && b.cross(&c).dot(&p) >= 0. && c.cross(&a).dot(&p) >= 0.
    };
    // Depth of the leaf at `p`, and that leaf's corners.
    let leaf_at = |p: Vector3<f32>, rule: &LodRule| {
      let mut node = QuadNode::new(0, 0, 0, roots.iter().find(|r| holds(r, p))?.corners, roots[0].uv_axes, &sampler);
      while node.should_split(rule) {
        node = node.make_children(&sampler).into_iter().find(|c| holds(c, p))?;
      }
      Some((node.depth, node.corners))
    };
    let dir = Vector3::new(0.3, 0.8, 0.52).normalize();
    let side = dir.cross(&Vector3::x()).normalize();
    for falloff in [LodParams::default().falloff, LodParams::FALLOFF.1] {
      for height in [2., 10., 100., 1_000., 10_000.] {
        let lod = LodParams { falloff, finest: 13, ..Default::default() };
        let eye = Vector3::from(Planet::CENTER) + dir * (Planet::RADIUS + height);
        let rule = LodRule::new(lod, 0., [(eye, height)].into_iter());
        let mut checked = 0;
        for i in 0..4_000 {
          // Points around the eye, closer together near it.
          let turn = UnitQuaternion::from_axis_angle(&nalgebra::Unit::new_normalize(dir), i as f32 * 2.399_963);
          let p = (dir + turn * side * (i as f32 / 4_000.).powi(6) * 3.).normalize();
          let Some((depth, [a, b, c])) = leaf_at(p, &rule) else { continue };
          let middle = (a + b + c) / 3.;
          for edge in [(a + b) / 2., (b + c) / 2., (c + a) / 2.] {
            let Some((other, _)) = leaf_at((edge + (edge - middle) * 0.02).normalize(), &rule) else { continue };
            assert!(depth.abs_diff(other) <= 2, "depths {depth} and {other} touch {height} m up with falloff {falloff}");
            checked += 1;
          }
        }
        assert!(checked > 6_000, "checked {checked}");
      }
    }
  }

  #[test]
  fn the_smallest_triangles_still_have_clean_normals() {
    // Flat water: every normal should point straight up, whatever the depth.
    let sampler = WaterSampler::from_params(&WaterParams { displacement_amp: 0., ..Default::default() }, &TerrainParams::default());
    let roots = QuadtreeLayer::build_roots(&Geometry::from_genmesh(&IcoSphere::new()), &sampler);
    for root in &roots {
      let (mut corners, mut worst) = (root.corners, 0f32);
      for depth in 1..=LodParams::FINEST.1 {
        corners = QuadNode::split_corners(corners)[if depth % 3 == 0 { 3 } else { depth as usize % 3 }];
        let data = Planet::subdivide_leaf(corners, root.uv_axes, 1., &sampler, Planet::LEAF_SUBDIVISIONS, 0., true);
        worst = data.geometry.vertices.iter().zip(&data.geometry.normals)
          .map(|(v, n)| data.centred(*v).normalize().cast::<f32>().cross(&Vector3::from(*n)).norm().asin().to_degrees())
          .fold(0., f32::max);
      }
      assert!(worst < 1.5, "normals {worst}° off at the deepest level");
    }
  }

  #[test]
  fn the_panels_patch_estimate_is_close() {
    let relief = (Planet::RADIUS as f64 * PlanetParams::default().terrain.displacement_amp) as f32;
    let sharper = LodParams { detail: 4.0, sharp_area: 2.0, falloff: 1.3, finest: 10 };
    for lod in [LodParams::default(), sharper] {
      for height in [6.0, 1_000.0, 10_000.0] {
        let (real, estimate) = (land_leaves(lod, height).len() as f32, lod.outlook(height, relief).patches as f32);
        assert!((0.6..1.6).contains(&(estimate / real)), "{estimate} for {real} patches at {height} m with {lod:?}");
      }
    }
  }

  #[test]
  fn stored_lod_settings_are_kept_in_range() {
    let wild = LodParams { detail: 1e9, sharp_area: f32::NAN, falloff: 0.0, finest: 200 }.clamped();
    assert_eq!(wild, LodParams { detail: 5.0, sharp_area: LodParams::default().sharp_area, falloff: 1.0, finest: LodParams::FINEST.1 });
    assert_eq!(LodParams::default().clamped(), LodParams::default());
    // Saved for the planet before it grew ten times as wide: the old default
    // becomes the new one.
    assert_eq!(LodParams { finest: 12, ..Default::default() }.from_legacy(), LodParams::default());
  }

  #[test]
  fn rescue_underground_ignores_small_error_and_pops_out_when_deep() {
    let params = PlanetParams::default();
    let planet = Planet::from_params_with_textures(&params, generate_albedo_map(8, &params.terrain.albedo_noise, 0.3));
    let center = Planet::center();
    let up = Vector3::y();
    let surface_r = planet.surface_radius(up);

    let mut scene = Scene::new();
    let shallow_pos = center + up * (surface_r - 1.0);
    scene
      .add_group(
        Group::new("test").with_body(
          rapier3d::dynamics::RigidBodyBuilder::dynamic()
            .translation(shallow_pos)
            .linvel(Vector3::new(0., -5., 0.))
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
    params.tectonics.ridge_contrast = 1.0;
    // Straight, smooth-walled: the warp and terraces have tests of their own.
    params.tectonics.warp = 0.0;
    params.tectonics.terraces = 0;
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

  /// The default mountains and rifts over two antipodal plates (seam on the
  /// `x = 0` great circle), colliding (a mountain belt) or `apart` (a rift),
  /// with the ridges bent by `warp`.
  fn belt_sampler(apart: bool, warp: f32) -> TerrainSampler {
    let mut params = two_plate_params();
    let defaults = TectonicParams::default();
    params.tectonics.ridge = defaults.ridge;
    params.tectonics.terraces = defaults.terraces;
    params.tectonics.warp = warp;
    let spin = if apart { 0.5 } else { -0.5 };
    TerrainSampler::from_params_and_plates(
      &params,
      two_plates(true, 0.0, Vector3::new(0.0, spin, 0.0), true, 0.0, Vector3::new(0.0, -spin, 0.0)),
    )
  }

  /// Point `k` of a line `step` radians apart along the belt, `x` out from its middle.
  fn along_belt(x: f32, k: usize, step: f32) -> Vector3<f32> {
    let phi = k as f32 * step;
    Vector3::new(x, phi.cos(), phi.sin()).normalize()
  }

  #[test]
  fn open_simplex_reaches_every_kernel_point_and_stays_in_range() {
    let noise = ContinuousOpenSimplex::new(9);
    let mut wide = 0.0;
    let mut max = 0.0_f64;
    for k in 0..20_000 {
      let f = k as f64;
      let p = [(f * 0.618).sin() * 40.0, (f * 0.414).cos() * 40.0, f * 0.0137 - 130.0];
      let v = noise.get(p);
      max = max.max(v.abs());
      // A wider lattice neighborhood adds nothing: REACH covers the kernel.
      let stretch = (p[0] + p[1] + p[2]) * ContinuousOpenSimplex::STRETCH;
      let cell = p.map(|c| (c + stretch).floor() as i32);
      let mut all = 0.0;
      for i in -3..=4 {
        for j in -3..=4 {
          for l in -3..=4 {
            let v = [cell[0] + i, cell[1] + j, cell[2] + l];
            let sq = (v[0] + v[1] + v[2]) as f64 * ContinuousOpenSimplex::SQUISH;
            let d = [p[0] - v[0] as f64 - sq, p[1] - v[1] as f64 - sq, p[2] - v[2] as f64 - sq];
            let t = 2.0 - (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]);
            if t > 0.0 {
              let g = ContinuousOpenSimplex::gradient(hash_cell(v[0], v[1], v[2], 9));
              all += t.powi(4) * (d[0] * g[0] + d[1] * g[1] + d[2] * g[2]);
            }
          }
        }
      }
      wide = f64::max(wide, (all / ContinuousOpenSimplex::NORM - v).abs());
    }
    assert!(wide < 1e-12, "missed kernel contributions: {wide}");
    assert!((0.5..=1.05).contains(&max), "OpenSimplex should span about ±1, max |v| = {max}");
  }

  #[test]
  fn ridges_and_rifts_are_continuous_and_stay_inside_the_boundaries() {
    for apart in [false, true] {
      let s = belt_sampler(apart, 0.5);
      // Another seed changes the belt, not the plate interiors beyond it.
      let mut other = two_plate_params();
      other.tectonics.ridge.seed += 1;
      let spin = if apart { 0.5 } else { -0.5 };
      let other = TerrainSampler::from_params_and_plates(
        &other,
        two_plates(true, 0.0, Vector3::new(0.0, spin, 0.0), true, 0.0, Vector3::new(0.0, -spin, 0.0)),
      );
      for x in [0.6, 1.0] {
        for k in 0..200 {
          let dir = along_belt(x, k, 1e-2);
          assert_eq!(s.evaluate_height(dir), other.evaluate_height(dir), "apart={apart}: interior changed");
        }
      }
      // No jumps: at 0.1 m apart, the surface moves smoothly (terrace walls
      // and crests included). A quarter turn on, where the plates move fastest.
      const FASTEST: usize = 1_000_000;
      for x in [0.0, 0.03, 0.08, 0.15] {
        let mut max_step = 0.0_f32;
        let mut prev = s.evaluate_height(along_belt(x, FASTEST, 1.5e-6));
        for k in FASTEST + 1..FASTEST + 20_000 {
          let h = s.evaluate_height(along_belt(x, k, 1.5e-6));
          assert!(h.is_finite());
          max_step = max_step.max((h - prev).abs());
          prev = h;
        }
        assert!(max_step < 2e-3, "apart={apart}: height jumps by {max_step} over 0.1 m at x = {x}");
      }
    }
  }

  #[test]
  fn mountains_have_crests_and_go_up_and_down_along_the_belt() {
    let s = belt_sampler(false, 0.5);
    let shapes: Vec<Landform> = (0..4000)
      .map(|k| {
        let dir = along_belt(0.02, k, 2e-4);
        s.shape(dir, &s.eval_tectonic_field(dir, 0.0), 0.0)
      })
      .collect();
    let share = |test: fn(f32) -> bool| shapes.iter().filter(|l| test(l.ridge)).count() as f32 / shapes.len() as f32;
    let (crests, floors) = (share(|r| r > 0.5), share(|r| r < -0.5));
    assert!(crests > 0.01 && floors == 0.0, "{crests} crest, {floors} canyon floor");
    let (lo, hi) = shapes.iter().fold((f32::MAX, f32::MIN), |(a, b), l| (a.min(l.height), b.max(l.height)));
    assert!(hi - lo > 0.05, "the belt is flat ({lo}..{hi})");
  }

  #[test]
  fn ridge_noise_spans_its_usual_range() {
    // Whatever the sharpness and octaves, the 5th and 95th percentiles of
    // the mountains land near 0 and 1, on many more points than they're
    // measured on.
    let mut settings = Vec::new();
    for (sharpness, persistence, details) in [(0.8, 0.4, 8), (0.0, 0.4, 8), (1.0, 0.7, 8), (0.5, 0.2, 3)] {
      let mut t = TectonicParams::default();
      (t.sharpness, t.ridge.persistence, t.ridge.details) = (sharpness, persistence, details);
      settings.push(t);
    }
    for t in settings {
      let ridges = Ridges::new(&t);
      let mut mountains = Vec::new();
      for k in 0..20_000 {
        let y = 1.0 - 2.0 * (k as f64 + 0.5) / 20_000.0;
        let (r, turn) = ((1.0 - y * y).sqrt(), k as f64 * 2.399_963);
        let p = [r * turn.cos(), y, r * turn.sin()];
        mountains.push(ridges.mountains(p, 0.0).0);
      }
      mountains.sort_by(f32::total_cmp);
      let (low, high) = (mountains[mountains.len() / 20], mountains[mountains.len() * 19 / 20]);
      assert!(
        low.abs() < 0.06 && (high - 1.0).abs() < 0.06,
        "sharpness {}, persistence {}: 5% at {low}, 95% at {high}",
        t.sharpness,
        t.ridge.persistence
      );
    }
  }

  #[test]
  fn coarse_meshes_average_the_detail_they_leave_out() {
    // A patch too coarse for the finest ridges has their average height there,
    // not a different terrain: the land doesn't jump when patches split.
    let s = belt_sampler(false, 0.5);
    let fine_step = 1.0 / Planet::RADIUS;
    let mut worst = 0f32;
    for k in 0..40 {
      let dir = along_belt(0.03, k, 3e-3);
      let spacing = 60.0 / Planet::RADIUS;
      let coarse = s.landform(dir, &s.eval_tectonic_field(dir, spacing), spacing).height;
      // The fine surface averaged over about one coarse triangle.
      let (t1, t2) = tangent_frame(dir);
      let mut sum = 0.0;
      for i in -15..=15 {
        for j in -15..=15 {
          let d = (dir + (t1 * i as f32 + t2 * j as f32) * fine_step * 2.0).normalize();
          sum += s.landform(d, &s.eval_tectonic_field(d, 0.0), 0.0).height;
        }
      }
      worst = worst.max((coarse - sum / 961.0).abs());
    }
    let relief = TectonicParams::default().mountain_height;
    assert!(worst < 0.15 * relief, "coarse patches are {worst} off the fine average (relief {relief})");
  }

  #[test]
  fn rifts_are_as_deep_as_set_all_along_with_ledges_and_trenches_are_smooth() {
    // Two plates parting (land) or colliding (sea), around where they're fastest.
    let sampler = |land: bool, terraces: u32, warp: f32| {
      let mut params = two_plate_params();
      params.tectonics.ridge = TectonicParams::default().ridge;
      (params.tectonics.terraces, params.tectonics.warp) = (terraces, warp);
      let spin = if land { 0.5 } else { -0.5 };
      let spins = [spin, -spin].map(|s| Vector3::new(0.0, s, 0.0));
      TerrainSampler::from_params_and_plates(&params, two_plates(land, 0.0, spins[0], land, 0.0, spins[1]))
    };
    let at = |s: &TerrainSampler, x: f32, phi: f32, spacing: f32| {
      s.eval_tectonic_field(Vector3::new(x, phi.sin(), phi.cos()).normalize(), spacing)
    };
    const ACROSS: usize = 1200;
    let across = |k: usize| (k as f32 / ACROSS as f32 - 0.5) * 0.24;
    let profile = |s: &TerrainSampler, phi: f32| -> Vec<f32> { (0..=ACROSS).map(|k| at(s, across(k), phi, 0.0).rift_carve).collect() };
    let deepest = |v: &[f32]| v.iter().copied().fold(0.0, f32::max);

    for warp in [0.0, 0.5] {
      let samplers = [0, 4, 8].map(|n| sampler(true, n, warp));
      let depth = samplers[0].rifts.depth;
      for phi in (0..60).map(|k| (k as f32 - 30.0) * 8e-3) {
        let [smooth, rest @ ..] = samplers.each_ref().map(|s| deepest(&profile(s, phi)) / (depth * phi.cos()));
        assert!((smooth - 1.0).abs() < Rifts::VARIATION, "{smooth} of the full depth at {phi}");
        assert!(rest.iter().all(|d| (d - smooth).abs() < 5e-3), "terraces change the depth at {phi}: {smooth}, {rest:?}");
      }
    }

    // Gentle treads on most of the wall, which go on along the rift: the terraces
    // are the same shares of the depth in every cross-section.
    let level = |s: &TerrainSampler, phi: f32| {
      let v = profile(s, phi);
      let full = deepest(&v);
      let wall: Vec<usize> = (1..ACROSS).filter(|&k| (0.15..0.66).contains(&(v[k] / full))).collect();
      wall.iter().filter(|&&k| (v[k + 1] - v[k - 1]).abs() < 1.5e-3 * full).count() as f32 / wall.len() as f32
    };
    let (smooth, stepped) = (sampler(true, 0, 0.0), sampler(true, 4, 0.0));
    for phi in [-0.2, 0.0, 0.1] {
      assert!(level(&smooth, phi) < 0.35 && level(&stepped, phi) > 0.65, "{} {}", level(&smooth, phi), level(&stepped, phi));
    }
    let on_ledge = |phi: f32| at(&stepped, 0.073, phi, 0.0).rift_carve / deepest(&profile(&stepped, phi));
    // The tread halfway down the valley (0.073 off its middle), above the gorge.
    let halfway = 0.5 * (1.0 - Rifts::GORGE_DEPTH);
    let ledge: Vec<f32> = (0..100).map(|k| on_ledge(k as f32 * 2e-3) - halfway).collect();
    // The next one is 0.15 higher.
    assert!(ledge.iter().all(|off| off.abs() < 0.06), "the ledge breaks off: {ledge:?}");

    // The canyon floor is the gorge, and nothing else.
    let ridge = |x: f32| {
      let dir = Vector3::new(x, 0.0, 1.0).normalize();
      stepped.shape(dir, &stepped.eval_tectonic_field(dir, 0.0), 0.0).ridge
    };
    assert!(ridge(0.0) < -0.95 && [-0.09, -0.02, 0.02, 0.09].iter().all(|&x| ridge(x).abs() < 1e-3));

    // Coarse meshes get what the fine ones average to.
    let spacing = 0.01;
    for x in [0.0, 0.03, 0.06] {
      let mean = (0..=100).map(|k| at(&stepped, x + (k as f32 / 100.0 - 0.5) * 2.0 * spacing, 0.0, 0.0).rift_carve).sum::<f32>() / 101.0;
      let coarse = at(&stepped, x, 0.0, spacing).rift_carve;
      assert!((coarse - mean).abs() < 0.06 * stepped.rifts.depth, "{coarse} at {x}, {mean} on average");
    }

    // Trenches: no terraces, off the boundary, narrower than a bell.
    let (plain, asked) = (sampler(false, 0, 0.5), sampler(false, 8, 0.5));
    for phi in [-0.2, 0.0, 0.1] {
      let v = profile(&plain, phi);
      assert_eq!(v, profile(&asked, phi));
      let middle = (0..=ACROSS).max_by(|a, b| v[*a].total_cmp(&v[*b])).unwrap();
      let full = Rifts::TRENCH * plain.rifts.depth * phi.cos();
      assert!(across(middle).abs() > 0.05 && (v[middle] / full - 1.0).abs() < Rifts::VARIATION, "{} at {}", v[middle] / full, across(middle));
    }

    // Where rifts meet they dig hardly any deeper than one does.
    let planet = TerrainSampler::from_params(&TerrainParams::default());
    let points = (0..40_000).map(|k| {
      let (y, turn) = (1.0 - (k as f32 + 0.5) / 20_000.0, k as f32 * 2.399_963);
      Vector3::new((1.0 - y * y).sqrt() * turn.cos(), y, (1.0 - y * y).sqrt() * turn.sin())
    });
    let most = points.map(|dir| planet.eval_tectonic_field(dir, 0.0).rift_carve).fold(0.0, f32::max);
    let one = Rifts::TRENCH * (1.0 + Rifts::VARIATION) * planet.rifts.depth;
    assert!(most < 1.1 * one, "{most} where one trench digs up to {one}");
  }

  #[test]
  fn mid_ocean_ridges_are_smooth_swells_with_a_crack_and_hills_along_them() {
    // Two ocean plates parting along the `x = 0` great circle.
    let sampler = |hill_height: f32| {
      let mut params = two_plate_params();
      params.tectonics.hill_height = hill_height;
      let spins = [0.5, -0.5].map(|s| Vector3::new(0.0, s, 0.0));
      TerrainSampler::from_params_and_plates(&params, two_plates(false, 0.0, spins[0], false, 0.0, spins[1]))
    };
    let at = |x: f32, phi: f32| Vector3::new(x, phi.sin(), phi.cos()).normalize();
    let bare = sampler(0.0);
    let height = |x: f32| bare.evaluate_height(at(x, 0.0));

    // Beyond the crack's lips the floor sinks all the way, on both sides alike, most
    // by the ridge and with no edge where a belt would end.
    let slopes: Vec<f32> = (6..60).map(|k| (height(k as f32 * 0.01) - height((k + 1) as f32 * 0.01)) / 0.01).collect();
    assert!(slopes.iter().all(|s| *s > 0.0), "{slopes:?}");
    assert!(slopes[0] > 3.0 * slopes[slopes.len() - 1], "{slopes:?}");
    assert!(slopes.windows(2).all(|w| (w[1] - w[0]).abs() < 0.2), "{slopes:?}");
    assert!((height(0.3) - height(-0.3)).abs() < 0.01);
    // A crack, with lips above the swell and a floor below it.
    let lip = (0..40).map(|k| height(k as f32 * 1e-3)).fold(f32::MIN, f32::max);
    assert!(height(0.0) < height(0.06) - 0.05 && lip > height(0.06) + 0.01, "{} {lip} {}", height(0.0), height(0.06));

    // Hills are longer along the ridge than across, and don't lift the floor.
    let hilly = sampler(0.1);
    let hill = |x: f32, phi: f32| hilly.eval_tectonic_field(at(x, phi), 0.0).sea_floor - bare.eval_tectonic_field(at(x, phi), 0.0).sea_floor;
    let (mut across, mut along, mut mean) = (0.0, 0.0, 0.0);
    for k in 0..4000 {
      let (x, phi) = (0.1 + 0.2 * (k as f32 * 0.618).fract(), 0.4 * (k as f32 * 0.414).fract());
      let here = hill(x, phi);
      across += (hill(x + 5e-3, phi) - here).abs() / 4000.0;
      along += (hill(x, phi + 5e-3) - here).abs() / 4000.0;
      mean += here / 4000.0;
    }
    assert!(across > 2.0 * along && across > 0.01, "across {across}, along {along}");
    assert!(mean.abs() < 0.01, "{mean}");

    // On a whole planet they leave the land as it is and the sea a sea.
    let planet = |hill_height: f32| {
      let mut params = TerrainParams::default();
      params.tectonics.hill_height = hill_height;
      TerrainSampler::from_params(&params)
    };
    let (plain, hills) = (planet(0.0), planet(TectonicParams::MAX_HILL_HEIGHT));
    let mut rough = 0;
    for k in 0..20_000 {
      let (y, turn) = (1.0 - (k as f32 + 0.5) / 10_000.0, k as f32 * 2.399_963);
      let dir = Vector3::new((1.0 - y * y).sqrt() * turn.cos(), y, (1.0 - y * y).sqrt() * turn.sin());
      let (a, b) = (plain.evaluate_height(dir), hills.evaluate_height(dir));
      if plain.eval_tectonic_field(dir, 0.0).land_mask > 0.3 {
        assert_eq!(a, b, "land changed at {dir:?}");
      }
      assert_eq!(a > 0.0, b > 0.0, "a coast moved at {dir:?}");
      rough += usize::from((a - b).abs() > 1e-3);
      // No seams where plates and the hills' directions meet, 0.1 m apart.
      let next = hills.evaluate_height((dir + tangent_frame(dir).0 * 1.5e-6).normalize());
      assert!((next - b).abs() < 2e-3, "a step of {} at {dir:?}", next - b);
    }
    assert!(rough > 4000, "hills on {rough} of 20000 points");
    // Worlds saved before there were hills get the usual ones.
    let old: TectonicParams = serde_json::from_str(r#"{"seed": 5}"#).unwrap();
    assert_eq!((old.hill_size, old.hill_height), (TectonicParams::default().hill_size, TectonicParams::default().hill_height));
  }

  #[test]
  fn eroded_saves_get_the_ridged_defaults_unless_changed() {
    let old = r#"{"tectonics": {"ridge": {"seed": 1, "size": 4.5, "details": 3, "persistence": 0.2, "lacunarity": 2.0},
      "ridge_contrast": 4.0, "erosion": {"enabled": true}}}"#;
    let p: TerrainParams = serde_json::from_str(old).unwrap();
    assert_eq!((p.tectonics.ridge.clone(), p.tectonics.ridge_contrast), (TectonicParams::RIDGES, TectonicParams::CONTRAST));
    let tuned = old.replace("\"size\": 4.5", "\"size\": 9.0").replace("4.0, \"erosion", "2.5, \"erosion");
    let p: TerrainParams = serde_json::from_str(&tuned).unwrap();
    assert_eq!((p.tectonics.ridge.size, p.tectonics.ridge_contrast), (9.0, 2.5), "changed settings stay");
  }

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
    // Every 2.5 m: a slope moves a little per step, a jump stays a jump.
    for k in -1200..=1200 {
      let theta = (k as f32) * 4e-4;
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
    println!("subduction: largest step {max_step}");
    assert!(
      max_step < 0.02,
      "subduction profile must cross the seam smoothly without step discontinuity, max_step={max_step}"
    );

    // 4. Ocean–Ocean Divergent: broad mid-ocean ridge rise (its crack has a test of its own).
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
    assert!(
      h_ridge_flank > h_oo_int + 0.03,
      "mid-ocean ridge flank ({h_ridge_flank}) should rise above abyssal plain ({h_oo_int})"
    );
  }

  #[test]
  fn debug_color_returns_finite_rgb_and_highlights_seam_types() {
    let sampler = TerrainSampler::from_params(&TerrainParams::default());
    let golden = std::f32::consts::PI * (3.0 - 5.0_f32.sqrt());
    for k in 0..2000 {
      let y = 1.0 - 2.0 * (k as f32 + 0.5) / 2000.0;
      let r = (1.0 - y * y).sqrt();
      let dir = Vector3::new(r * (golden * k as f32).cos(), y, r * (golden * k as f32).sin());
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
    // Biomes were an unnamed list of elevation stops.
    obj.remove("biomes");
    let stop = |m: f64| serde_json::json!({"altitude": m, "color": [1, 2, 3], "roughness": 0.5, "metallic": 0.1});
    obj.insert("palette".into(), [-370.0, -74.0, 0.0, 74.0, 259.0, 370.0].map(stop).to_vec().into());
    let migrated: TerrainParams = serde_json::from_value(json).unwrap();
    assert!((migrated.displacement_amp - 740.0 / Planet::RADIUS as f64).abs() < 1e-6, "strength = deeper of the two");
    assert_eq!(migrated.tectonics.mountain_height, TectonicParams::default().mountain_height);
    assert_eq!(migrated.tectonics.rift_depth, TectonicParams::default().rift_depth);
    assert!((migrated.tectonics.edge_twist - 0.54).abs() < 1e-6);
    // 740 m metre stops become percentages of the 740 m strength.
    let b = migrated.biomes;
    let starts = [b.ocean_deep.start, b.underwater.start, b.shoreline.start, b.inland, b.highland.start];
    for (start, pct) in starts.into_iter().zip([-50.0, -10.0, 0.0, 10.0, 35.0]) {
      assert!((start - pct).abs() < 1e-3, "{start} vs {pct}");
    }
    // The colors stay: the green's becomes that of all that grows.
    for finish in [b.ocean_deep.finish, b.shoreline.finish, b.forest.finish, b.savanna.finish, b.highland.finish, b.snowcap.finish] {
      assert_eq!((finish.color, finish.roughness), ([1, 2, 3], 0.5));
    }
    assert_eq!((b.cliff_face, b.desert), (Biomes::default().cliff_face, Biomes::default().desert));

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
        let ts = s.eval_tectonic_field(dir, 0.0);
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
        if s.height_from_field(dir, &ts, 0.0) <= 0.0 {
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
  fn edge_twist_matches_previous_warp_and_bends_scale_with_plate_count() {
    let t = TectonicParams { plate_count: 16, edge_twist: 0.54, ..TectonicParams::default() };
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
    let legacy_json = r#"{"displacement_amp": 0.015, "flat_shading": true}"#;
    let decoded: TerrainParams = serde_json::from_str(legacy_json).unwrap();
    assert_eq!(decoded.displacement_amp, 0.015);
    assert_eq!(decoded.biomes, Biomes::default());
    assert!(decoded.flat_shading);
    assert_eq!(decoded.tectonics, TectonicParams::default());
    assert!(decoded.normal_enabled, "normal map defaults on");
    assert!(decoded.albedo_enabled, "albedo texture defaults on");
  }
}


#[cfg(test)]
mod earth_fit {
  use super::*;

  /// Elevation band boundaries (km) for [`EARTH_PCT`].
  const EDGES_KM: [f32; 13] = [-7., -6., -5., -4., -3., -2., -1., 0., 1., 2., 3., 4., 5.];
  /// Earth hypsometry: % of total surface per 1 km elevation band (approx., ETOPO).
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

  /// Settings fitted to Earth's hypsometric curve: 16 plates, ~45% continental
  /// crust of which tilt drowns shelves to leave ~29% land, narrow mountain
  /// belts, and shallow-relief trenches.
  fn earth_fitted() -> TerrainParams {
    let mut p = TerrainParams::default();
    let t = &mut p.tectonics;
    t.plate_count = 16;
    t.land_ratio = 0.45;
    t.edge_twist = 0.54;
    t.tilt = 0.75;
    t.boundary_width = 0.04;
    t.mountain_height = 0.5;
    t.rift_depth = 0.2;
    p
  }

  #[test]
  fn default_trenches_go_deeper_than_the_peaks_go_high_as_on_earth() {
    let t = TerrainParams::default();
    assert_eq!((t.tectonics.mountain_height, t.tectonics.rift_depth), (0.25, 0.6));
    let s = TerrainSampler::from_params(&t);
    let n = 20_000;
    let golden = std::f32::consts::PI * (3.0 - 5f32.sqrt());
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    for i in 0..n {
      let y = 1.0 - 2.0 * (i as f32 + 0.5) / n as f32;
      let r = (1.0 - y * y).sqrt();
      let th = golden * i as f32;
      let h = s.evaluate_height(Vector3::new(r * th.cos(), y, r * th.sin()));
      (lo, hi) = (lo.min(h), hi.max(h));
    }
    assert!(-lo > hi, "deepest {lo} should outdo highest {hi}");
    // Peaks stay clear of the height limit (1), which would flatten them.
    assert!(hi < 0.96, "highest {hi}");
  }

  #[test]
  fn strength_loads_within_its_range() {
    let r = Planet::RADIUS as f64;
    let load = |m: f64| serde_json::from_value::<TerrainParams>(serde_json::json!({ "displacement_amp": m / r })).unwrap().highest();
    assert!((load(49_400.) - 2_000.).abs() < 0.5);
    assert!((load(20.) - 100.).abs() < 0.5);
    assert!((load(319.) - 319.).abs() < 0.5);
  }

  #[test]
  fn earth_fitted_terrain_matches_earth_hypsometry() {
    let h = heights(&earth_fitted(), &[1, 7, 42, 99, 1234, 2024], 6_000);
    let land = h.iter().filter(|&&v| v > 0.0).count() as f32 / h.len() as f32;
    assert!((0.25..0.33).contains(&land), "Earth is ~29% land, got {land}");
    let err = earth_error(&h);
    assert!(err < 30.0, "elevation bands should track Earth's hypsometry, error {err}");
  }
}

#[cfg(test)]
mod lod_bench {
  use super::*;
  use std::time::Instant;

  /// Patches per depth from the ground to high orbit, for a few settings.
  #[test]
  #[ignore]
  fn lod_leaf_counts() {
    let params = PlanetParams::default();
    let land = TerrainSampler::from_params(&params.terrain);
    let water = WaterSampler::from_params(&params.water, &params.terrain);
    let ico = Geometry::from_genmesh(&IcoSphere::new());
    fn count<S: SurfaceSampler>(node: &QuadNode, s: &S, rule: &LodRule, hist: &mut [usize; 14]) {
      if node.should_split(rule) {
        for ch in node.make_children(s).iter() { count(ch, s, rule, hist); }
      } else {
        hist[node.depth as usize] += 1;
      }
    }
    let dir = Vector3::new(0.3, 0.8, 0.52).normalize();
    let ground = Vector3::from(Planet::CENTER) + dir * land.radius(dir).max(Planet::RADIUS);
    let default = LodParams::default();
    for lod in [
      default,
      LodParams { falloff: 2.0, ..default },
      LodParams { falloff: 4.0, ..default },
      LodParams { detail: 4.0, ..default },
      LodParams { finest: 13, ..default },
    ] {
      println!("{lod:?}");
      let land_cfg = Planet::terrain_config(&params.terrain, TextureSource::Url(String::new()), lod, true, GroundView::Biomes);
      let water_cfg = Planet::water_config(&params.water, &params.terrain, lod);
      for height in [2.0_f32, 6.0, 17.0, 60.0, 80.0, 300.0, 1_000.0, 2_000.0, 5_000.0, 10_000.0, 20_000.0] {
        let focus = [ground + dir * height];
        let (mut l, mut w) = ([0usize; 14], [0usize; 14]);
        let rule = QuadtreeLayer::lod_rule(&land, &land_cfg, land_cfg.lod, &focus);
        for r in &QuadtreeLayer::build_roots(&ico, &land) { count(r, &land, &rule, &mut l); }
        let rule = QuadtreeLayer::lod_rule(&water, &water_cfg, water_cfg.lod, &focus);
        for r in &QuadtreeLayer::build_roots(&ico, &water) { count(r, &water, &rule, &mut w); }
        let about = lod.outlook(height, land_cfg.max_relief);
        println!("  {height} m: land {} (~{}) {l:?} | water {} {w:?}", l.iter().sum::<usize>(), about.patches, w.iter().sum::<usize>());
      }
    }
  }

  /// Patches on foot beside the parked shuttle, with every focus point.
  #[test]
  #[ignore]
  fn on_foot_patch_counts() {
    let params = PlanetParams::default();
    let land = TerrainSampler::from_params(&params.terrain);
    let water = WaterSampler::from_params(&params.water, &params.terrain);
    let ico = Geometry::from_genmesh(&IcoSphere::new());
    fn count<S: SurfaceSampler>(node: &QuadNode, s: &S, rule: &LodRule) -> usize {
      if node.should_split(rule) { node.make_children(s).iter().map(|ch| count(ch, s, rule)).sum() } else { 1 }
    }
    for dir in [Vector3::new(0.3, 0.8, 0.52), Vector3::new(0.1, 1., 0.), Vector3::new(-0.6, 0.5, 0.3)] {
      let dir = dir.normalize();
      let side = dir.cross(&Vector3::x()).normalize();
      let ground = Vector3::from(Planet::CENTER) + dir * land.radius(dir).max(Planet::RADIUS);
      let (eye, player, shuttle) = (ground + dir * 4. - side * 8., ground + dir, ground + dir * 5. + side * 25.);
      let land_cfg = Planet::terrain_config(&params.terrain, TextureSource::Url(String::new()), LodParams::default(), true, GroundView::Biomes);
      let water_cfg = Planet::water_config(&params.water, &params.terrain, LodParams::default());
      for (name, focus) in [("eye", vec![eye]), ("eye + player", vec![eye, player]), ("all three", vec![eye, player, shuttle])] {
        let rule = QuadtreeLayer::lod_rule(&land, &land_cfg, land_cfg.lod, &focus);
        let l: usize = QuadtreeLayer::build_roots(&ico, &land).iter().map(|r| count(r, &land, &rule)).sum();
        let rule = QuadtreeLayer::lod_rule(&water, &water_cfg, water_cfg.lod, &focus);
        let w: usize = QuadtreeLayer::build_roots(&ico, &water).iter().map(|r| count(r, &water, &rule)).sum();
        println!("{name}: land {l} water {w}, ground {:.0} m", land.radius(dir) - Planet::RADIUS);
      }
    }
  }

  /// Main-thread cost of a ground-level game frame, minus the GPU calls
  /// (which only the browser can time): leaf builds (a worker's job), what
  /// the main thread does with each result, and the per-frame physics and
  /// transform passes with that many terrain colliders.
  #[test]
  #[ignore]
  fn main_thread_breakdown() {
    use rapier3d::prelude::{ColliderBuilder, RigidBodyBuilder};
    let params = PlanetParams::default();
    let sampler = TerrainSampler::from_params(&params.terrain);
    let ico = Geometry::from_genmesh(&IcoSphere::new());
    let cfg = Planet::terrain_config(&params.terrain, TextureSource::Url(String::new()), LodParams::default(), true, GroundView::Biomes);
    let up = Vector3::<f64>::y();
    let ground = Planet::center() + up * sampler.radius(up.cast()).max(Planet::RADIUS) as f64;
    let focus = [ground + up * 2., ground + up * 6.].map(|p| p.cast::<f32>());
    let rule = QuadtreeLayer::lod_rule(&sampler, &cfg, cfg.lod, &focus);
    fn collect(node: QuadNode, s: &TerrainSampler, rule: &LodRule, out: &mut Vec<QuadNode>) {
      if node.should_split(rule) {
        for ch in *node.make_children(s) { collect(ch, s, rule, out); }
      } else {
        out.push(node);
      }
    }
    let mut nodes = Vec::new();
    for r in QuadtreeLayer::build_roots(&ico, &sampler) { collect(r, &sampler, &rule, &mut nodes); }
    let n = nodes.len() as f64;

    let start = Instant::now();
    let built: Vec<LeafData> = nodes.iter().map(|node| LeafJob::new(node, &cfg).run(&sampler)).collect();
    let build = start.elapsed().as_secs_f64() / n;
    let verts = built.iter().map(|d| d.geometry.vertices.len()).sum::<usize>() as f64 / n;
    let tris = built.iter().map(|d| d.geometry.indices.len() / 3).sum::<usize>() as f64 / n;

    // Packing for upload (interleaving, bounds): now on the worker, after
    // which the main thread does one JS-side copy into the GPU buffer.
    let start = Instant::now();
    for d in &built {
      let d = LeafData {
        geometry: Geometry {
          vertices: d.geometry.vertices.clone(),
          normals: d.geometry.normals.clone(),
          tangents: d.geometry.tangents.clone(),
          indices: d.geometry.indices.clone(),
        },
        colors: d.colors.clone(),
        pbr: d.pbr.clone(),
        grass: Vec::new(),
        uvs: d.uvs.clone(),
        collider_vertices: Vec::new(),
        collider_indices: Vec::new(),
        origin: d.origin,
      };
      std::hint::black_box(d.pack());
    }
    let pack = start.elapsed().as_secs_f64() / n;

    let start = Instant::now();
    let colliders: Vec<_> = built
      .iter()
      .map(|d| LeafCollider::Rust(d.collider_vertices.clone(), d.collider_indices.clone()).build())
      .collect();
    let collider = start.elapsed().as_secs_f64() / n;

    let mut scene = Scene::new();
    for (i, (c, d)) in colliders.into_iter().zip(&built).enumerate() {
      let g = Group::new(format!("leaf{i}"))
        .with_transform(Similarity3::from_parts(Translation3::from(Planet::center() + d.origin), UnitQuaternion::identity(), 1.))
        .with_collider(c);
      Planet::add_leaf(&mut scene, g).unwrap();
    }
    scene.sync_static_colliders();
    let body = RigidBodyBuilder::dynamic().translation(ground + up * 1.5).ccd_enabled(true).build();
    scene.add_group(Group::new("walker").with_body(body).with_collider(ColliderBuilder::capsule_y(0.68, 0.32).build())).unwrap();
    for _ in 0..30 { scene.physics(); }
    let steps = 240;
    let start = Instant::now();
    for _ in 0..steps {
      scene.get_body_mut("walker").unwrap().set_linvel(Vector3::new(3., -1., 0.), true);
      scene.physics();
    }
    let physics = start.elapsed().as_secs_f64() / steps as f64;
    let start = Instant::now();
    for _ in 0..steps { scene.sync_transforms(); std::hint::black_box(scene.meshes()); }
    let transforms = start.elapsed().as_secs_f64() / steps as f64;

    let us = |s: f64| format!("{:.0} µs", s * 1e6);
    println!("ground frame: {} land leaves, {verts:.0} vertices / {tris:.0} triangles each", nodes.len());
    println!("per leaf  | build (worker) {} | pack (worker, incl. clone) {} | collider (main) {}", us(build), us(pack), us(collider));
    println!("per frame | physics step {} | transforms + mesh list {}", us(physics), us(transforms));
  }

  #[test]
  #[ignore]
  fn one_frame_jobs() {
    let params = PlanetParams::default();
    let t = Instant::now();
    let a = &params.terrain;
    std::hint::black_box(generate_albedo_map(Planet::NORMAL_MAP_SIZE, &a.albedo_noise, a.albedo_strength));
    println!("albedo map: {:?}", t.elapsed());
    let t = Instant::now();
    std::hint::black_box(TerrainSampler::from_params(a));
    println!("terrain sampler: {:?}", t.elapsed());
    let sampler = TerrainSampler::from_params(a);
    let ico = Geometry::from_genmesh(&IcoSphere::new());
    let roots = QuadtreeLayer::build_roots(&ico, &sampler);
    let t = Instant::now();
    for r in &roots {
      std::hint::black_box(Planet::subdivide_leaf(r.corners, r.uv_axes, 10.0, &sampler, 3, 50.0, false));
    }
    println!("20 root leaves: {:?}", t.elapsed());
  }

  /// What looking around adds to building 64 neighbouring patches in the
  /// mountains, at each level: nothing is known at first, everything the second time.
  #[test]
  #[ignore]
  fn surroundings_cost() {
    let params = PlanetParams::default().terrain;
    let ico = Geometry::from_genmesh(&IcoSphere::new());
    for depth in 3..=12u8 {
      let sampler = TerrainSampler::from_params(&params);
      let roots = QuadtreeLayer::build_roots(&ico, &sampler);
      // Down to where the land is highest.
      let height = |c: &[Vector3<f32>; 3]| sampler.radius((c[0] + c[1] + c[2]).normalize());
      let mut corners = roots.iter().map(|r| r.corners).max_by(|a, b| height(a).total_cmp(&height(b))).unwrap();
      for _ in 0..depth - 3 {
        corners = QuadNode::split_corners(corners).into_iter().max_by(|a, b| height(a).total_cmp(&height(b))).unwrap();
      }
      let mut leaves = vec![corners];
      for _ in 0..3 {
        leaves = leaves.into_iter().flat_map(QuadNode::split_corners).collect();
      }
      let axes = [Vector3::x(), Vector3::y()];
      let run = || {
        let start = Instant::now();
        for c in &leaves {
          std::hint::black_box(Planet::subdivide_leaf(*c, axes, 10., &sampler, Planet::LEAF_SUBDIVISIONS, 5., true));
        }
        start.elapsed().as_secs_f64() * 1e6 / leaves.len() as f64
      };
      let (new, known) = (run(), run());
      let triangle = (leaves[0][0] - leaves[0][1]).norm() * Planet::RADIUS / (1 << Planet::LEAF_SUBDIVISIONS) as f32;
      println!("{triangle:>7.2} m triangles: {new:.0} µs a patch, {known:.0} µs once known: +{:.0} %", (new / known - 1.) * 100.);
    }
  }

  #[test]
  #[ignore]
  fn leaf_build_breakdown() {
    let params = PlanetParams::default();
    for warp in [0.0, 0.5] {
      let mut t = params.terrain.clone();
      t.tectonics.warp = warp;
      let sampler = TerrainSampler::from_params(&t);
      let ico = Geometry::from_genmesh(&IcoSphere::new());
      let roots = QuadtreeLayer::build_roots(&ico, &sampler);
      // Descend to depth 8 along a fixed path in several roots.
      let mut leaves = Vec::new();
      for root in roots.iter().take(20) {
        let mut stack = vec![(root.corners, root.uv_axes, 0u8)];
        while let Some((c, uv, d)) = stack.pop() {
          if d == LodParams::default().finest { leaves.push((c, uv)); if leaves.len() % 20 == 0 { break; } continue; }
          let kids = QuadNode::split_corners(c);
          stack.push((kids[0], uv, d + 1));
          stack.push((kids[3], uv, d + 1));
        }
      }
      let leaves = &leaves[..leaves.len().min(200)];
      let n = leaves.len() as f64;

      let start = Instant::now();
      let mut samples = 0usize;
      for (c, _) in leaves {
        for i in 0..=8usize { for j in 0..=(8 - i) {
          let (wa, wb, wc) = ((8 - i - j) as f32 / 8., j as f32 / 8., i as f32 / 8.);
          let dir = (c[0] * wa + c[1] * wb + c[2] * wc).normalize();
          std::hint::black_box(sampler.sample(dir)); samples += 1;
        }}
      }
      let heights = start.elapsed().as_secs_f64() / n;

      let start = Instant::now();
      let mut built = Vec::new();
      for (c, uv) in leaves {
        built.push(Planet::subdivide_leaf(*c, *uv, 10.0, &sampler, 3, 5.0, true));
      }
      let full = start.elapsed().as_secs_f64() / n;

      let start = Instant::now();
      for (c, uv) in leaves {
        std::hint::black_box(Planet::subdivide_leaf(*c, *uv, 10.0, &sampler, 3, 5.0, false));
      }
      let flat = start.elapsed().as_secs_f64() / n;

      let start = Instant::now();
      for d in built {
        std::hint::black_box(LeafCollider::Rust(d.collider_vertices, d.collider_indices).build());
      }
      let collider = start.elapsed().as_secs_f64() / n;
      println!(
        "warp={warp}: {} leaves, {} samples/leaf | heights only {:.0} µs | smooth leaf {:.0} µs | flat leaf {:.0} µs | collider {:.0} µs",
        n, samples / n as usize, heights * 1e6, full * 1e6, flat * 1e6, collider * 1e6
      );
    }
  }
}

/// CPU port of the shader's procedural bump (`pbr.wgsl`: `gradient_noise_tiled`,
/// `bump_height_gradient`, `apply_bump`) to measure the surface slopes a
/// [`ProceduralBump`] produces, so its defaults can be set from target slopes.
#[cfg(test)]
mod bump_slope {
  use super::*;

  fn pcg3d(v: [u32; 3]) -> [u32; 3] {
    let mut v = v.map(|x| x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223));
    v[0] = v[0].wrapping_add(v[1].wrapping_mul(v[2]));
    v[1] = v[1].wrapping_add(v[2].wrapping_mul(v[0]));
    v[2] = v[2].wrapping_add(v[0].wrapping_mul(v[1]));
    v = v.map(|x| x ^ (x >> 16));
    v[0] = v[0].wrapping_add(v[1].wrapping_mul(v[2]));
    v[1] = v[1].wrapping_add(v[2].wrapping_mul(v[0]));
    v[2] = v[2].wrapping_add(v[0].wrapping_mul(v[1]));
    v
  }

  fn lattice_gradient(c: [i64; 3], seed: u32) -> Vector3<f64> {
    let s = [
      seed.wrapping_mul(0x9E37_79B9),
      seed.wrapping_mul(0x85EB_CA6B),
      seed.wrapping_mul(0xC2B2_AE35),
    ];
    let h = pcg3d([c[0] as i32 as u32 ^ s[0], c[1] as i32 as u32 ^ s[1], c[2] as i32 as u32 ^ s[2]]);
    Vector3::from(h.map(|x| ((x >> 8) as f32 * (2.0 / 16_777_215.0) - 1.0) as f64))
  }

  /// The shader's quintic gradient noise at `x`, in `f64` so central differences
  /// of it match the analytic derivative the shader uses.
  fn noise_value(x: Vector3<f64>, seed: u32) -> f64 {
    let i = x.map(f64::floor);
    let f = x - i;
    let u = f.map(|t| t * t * t * (t * (t * 6.0 - 15.0) + 10.0));
    let c = [i.x as i64, i.y as i64, i.z as i64];
    let corner = |dx: i64, dy: i64, dz: i64| {
      let g = lattice_gradient([c[0] + dx, c[1] + dy, c[2] + dz], seed);
      g.dot(&(f - Vector3::new(dx as f64, dy as f64, dz as f64)))
    };
    let lerp = |a: f64, b: f64, t: f64| a + (b - a) * t;
    let x00 = lerp(corner(0, 0, 0), corner(1, 0, 0), u.x);
    let x10 = lerp(corner(0, 1, 0), corner(1, 1, 0), u.x);
    let x01 = lerp(corner(0, 0, 1), corner(1, 0, 1), u.x);
    let x11 = lerp(corner(0, 1, 1), corner(1, 1, 1), u.x);
    lerp(lerp(x00, x10, u.y), lerp(x01, x11, u.y), u.z)
  }

  /// RMS slope (tangent of the tilt) of `bump` on a flat horizontal surface,
  /// with every octave visible (a camera close enough to resolve them all).
  pub(super) fn rms_slope(bump: &ProceduralBump) -> f32 {
    let (size, persistence, lacunarity) = (bump.size as f64, bump.persistence as f64, bump.lacunarity as f64);
    let height = |p: Vector3<f64>| {
      let (mut freq, mut amp, mut max_amp, mut sum) = (1.0 / size, 1.0, 0.0, 0.0);
      for k in 0..bump.octaves {
        max_amp += amp;
        sum += noise_value(p * freq, bump.seed + k * 1013) * amp;
        amp *= persistence;
        freq *= lacunarity;
      }
      0.5 * sum / max_amp * bump.distance as f64
    };
    let finest = size / lacunarity.powi(bump.octaves as i32 - 1);
    let h = finest * 1e-4;
    let mut sum_sq = 0.0_f64;
    let count = 20_000;
    for k in 0..count {
      let t = k as f64;
      let p = Vector3::new((t * 0.618_034).fract() * 97.0, 3.7, (t * 0.414_214).fract() * 89.0) * size;
      let gx = (height(p + Vector3::x() * h) - height(p - Vector3::x() * h)) / (2.0 * h);
      let gz = (height(p + Vector3::z() * h) - height(p - Vector3::z() * h)) / (2.0 * h);
      sum_sq += gx * gx + gz * gz;
    }
    (sum_sq / count as f64).sqrt() as f32
  }

  #[test]
  fn unit_slope_matches_equal_octave_theory() {
    // Equal slope per octave (persistence 1/lacunarity): sqrt(n) octaves of
    // ~0.35 each, over the amplitude sum 2 - 2^(1-n).
    for n in [1_u32, 6, 8] {
      let bump = ProceduralBump { size: 1.0, octaves: n, persistence: 0.5, lacunarity: 2.0, distance: 1.0, strength: 1.0, seed: 7 };
      let theory = 0.352 * (n as f32).sqrt() / (2.0 - 2.0_f32.powi(1 - n as i32));
      let got = rms_slope(&bump);
      assert!((got - theory).abs() < 0.03, "{n} octaves: {got} vs {theory}");
    }
  }
}

/// The defaults' physical targets (book: *Realistic defaults*).
#[cfg(test)]
mod realistic_defaults {
  use super::*;

  /// Linear-light mean and relative RMS variation of an albedo multiplier map.
  fn albedo_map_stats(params: &NoiseParams, strength: f32) -> (f32, f32) {
    let TextureSource::Rgba { pixels, .. } = generate_albedo_map(Planet::NORMAL_MAP_SIZE, params, strength) else {
      panic!("albedo maps are raw RGBA");
    };
    let lin: Vec<f32> = pixels.chunks_exact(4).map(|p| srgb_u8_to_linear([p[0], p[0], p[0]])[0]).collect();
    let mean = lin.iter().sum::<f32>() / lin.len() as f32;
    let var = lin.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / lin.len() as f32;
    (mean, var.sqrt() / mean)
  }

  #[test]
  fn land_bump_is_sub_mesh_detail_with_natural_ground_slopes() {
    let bump = TerrainParams::default().effective_bump();
    assert!(bump.is_active(), "land normal map defaults on");
    // Base cell about twice the finest terrain triangle (~5 m): the bump adds
    // what the mesh cannot carry instead of re-shading relief it already has.
    assert!((8.0..=12.0).contains(&bump.size), "base cell {} m", bump.size);
    let finest = bump.size / bump.lacunarity.powi(bump.octaves as i32 - 1);
    assert!((0.02..=0.1).contains(&finest), "finest cell {finest} m");
    // Natural ground at 0.1-10 m baselines: ~5-9° RMS slope (rock and lava rougher).
    let slope = bump_slope::rms_slope(&bump).atan().to_degrees();
    assert!((5.0..=9.0).contains(&slope), "land RMS bump slope {slope}°");
  }

  #[test]
  fn water_bump_carries_the_resolved_share_of_cox_munk_slopes() {
    let water = WaterParams::default();
    let bump = water.effective_bump();
    // Wind 5 m/s: Cox-Munk mean square slope 0.003 + 0.00512 U, spread evenly
    // over the ~10.3 octaves from the 12.5 m peak waves to 1 cm capillaries.
    let total = 0.003 + 0.00512 * 5.0;
    let octaves = (12.5_f32 / 0.01).log2();
    let resolved = total * bump.octaves as f32 / octaves;
    let slope = bump_slope::rms_slope(&bump);
    assert!((slope - resolved.sqrt()).abs() < 0.015, "water RMS slope {slope} vs {}", resolved.sqrt());
    // Roughness is deliberately sharper than the unresolved slopes would give
    // (GGX alpha ~ their RMS, roughness ~0.3) to keep a bright sun glint, but
    // not mirror-like.
    let unresolved = (total - resolved).sqrt().sqrt();
    assert!(water.roughness < unresolved, "{} vs physical {unresolved}", water.roughness);
    assert!((0.04..=0.2).contains(&water.roughness), "water roughness {}", water.roughness);
    let swell = water.displacement_amp * Planet::RADIUS as f64;
    assert!((10.0..15.0).contains(&swell), "a 13 m swell, a quarter of the land's old: {swell}");
  }

  #[test]
  fn land_is_rough_dielectric_with_natural_albedos() {
    let t = TerrainParams::default();
    let (mean, variation) = albedo_map_stats(&t.albedo_noise, t.albedo_strength);
    assert!((mean - 0.733).abs() < 0.01, "palette colors assume a 0.733 albedo map mean, got {mean}");
    assert!((0.05..=0.12).contains(&variation), "albedo patchiness {variation}");
    let luminance = |c: [f32; 3]| (0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]) * mean;
    for (name, finish) in t.biomes.finishes() {
      // Whole landscapes as satellites see them: forests 0.02-0.07, dry grass
      // 0.1-0.2, desert 0.15-0.4, dark rock ~0.1, old snow ~0.7.
      let (lo, hi) = match name {
        "Ocean Deep" | "Underwater" => (0.02, 0.2),
        "Shoreline" => (0.3, 0.45),
        "Highland" | "Cliff Face" => (0.05, 0.15),
        "Rainforest" | "Forest" | "Taiga" => (0.02, 0.08),
        "Savanna" | "Grassland" | "Tundra" => (0.08, 0.2),
        "Desert" => (0.15, 0.4),
        _ => (0.6, 0.85),
      };
      let albedo = luminance(srgb_u8_to_linear(finish.color));
      assert!((lo..=hi).contains(&albedo), "albedo {albedo} of {name}");
      assert!(finish.roughness >= 0.5, "roughness {} of {name} reads as plastic", finish.roughness);
    }
    assert!(t.roughness >= 0.8);
    // Fully absorbed deep seabed matches the water, so the alpha leak is invisible.
    let seabed = srgb_u8_to_linear(t.biomes.ocean_deep.finish.color).map(|c| c * mean);
    for (got, want) in seabed.iter().zip(WaterParams::default().linear_color()) {
      assert!((got - want).abs() < 0.002, "deep seabed {seabed:?} vs water");
    }
  }
}

/// Relief measurements behind the terrain defaults (`cargo test --release
/// relief_report -- --ignored --nocapture`): land hypsometry, slopes at mesh
/// scale, and ridge density across mountain belts.
#[cfg(test)]
mod relief {
  use super::*;
  use crate::world::SkyParams;

  /// Land statistics of one terrain.
  pub(super) struct Relief {
    /// Fraction of the surface above sea level.
    pub land: f32,
    /// Land elevation percentiles (`% of Strength`) at 50, 75, 90, 95, 98, 99 %.
    pub pct: [f32; 6],
    /// Sorted land elevations (`%`), for band-area queries.
    pub land_alt: Vec<f32>,
    /// Slope percentiles (degrees, 3.2 m baseline) on lowland (< 15 %) land.
    pub low_slope: [f32; 3],
    /// Slope percentiles (degrees, 3.2 m baseline) in mountain belts.
    pub mtn_slope: [f32; 3],
    /// Fraction of lowland land steeper than 35°.
    pub low_steep: f32,
    /// Ridge crests (local maxima with ≥ 2 m prominence within 64 m) per km across mountain belts.
    pub ridges_per_km: f32,
    /// Mean crest sharpness: height above the mean of points 12.8 m either side (m).
    pub crest_sharpness: f32,
    /// Mountain ridges per km across belts: crests of the ~45 m box-smoothed
    /// profile with ≥ 5 m prominence on both sides within ~190 m.
    pub major_per_km: f32,
    /// Median and 90th-percentile slope (degrees) at a ~38 m baseline in belts:
    /// the ridge-and-valley steepness visible from a distance.
    pub ridge_slope: [f32; 2],
    /// Fraction of land inside mountain belts.
    pub belt_share: f32,
    /// Range-scale ridges per km in belts: crests of the ~134 m box-smoothed
    /// profile with ≥ 6.5 m prominence on both sides within ~380 m (what the
    /// orbit view's coarse triangles can show).
    pub range_per_km: f32,
    /// Range-scale slope (degrees, ~128 m baseline) in belts: median and p90.
    pub range_slope: [f32; 2],
    /// Share of land above 20 % that lies outside the belts (smooth plate tilt).
    pub high_plain_share: f32,
  }

  fn fib(k: usize, count: usize) -> Vector3<f32> {
    let golden = std::f32::consts::PI * (3.0 - 5.0_f32.sqrt());
    let y = 1.0 - 2.0 * (k as f32 + 0.5) / count as f32;
    let r = (1.0 - y * y).sqrt();
    let th = golden * k as f32;
    Vector3::new(r * th.cos(), y, r * th.sin())
  }

  fn percentile(sorted: &[f32], q: f32) -> f32 {
    if sorted.is_empty() {
      return f32::NAN;
    }
    sorted[((sorted.len() - 1) as f32 * q).round() as usize]
  }

  /// Fraction of `alt` (sorted land elevations) at or above `level` %.
  pub(super) fn share_above(alt: &[f32], level: f32) -> f32 {
    let i = alt.partition_point(|&a| a < level);
    (alt.len() - i) as f32 / alt.len().max(1) as f32
  }

  pub(super) fn measure(p: &TerrainParams, count: usize) -> Relief {
    measure_sampler(p, TerrainSampler::from_params(p), count)
  }

  fn measure_sampler(p: &TerrainParams, s: TerrainSampler, count: usize) -> Relief {
    let max_disp = (Planet::RADIUS as f64 * p.displacement_amp) as f32;
    let r_of = |d: Vector3<f32>| s.radius(d);
    const BASELINE: f32 = 3.2;
    let step = BASELINE / Planet::RADIUS;
    let mut land_alt = Vec::new();
    let (mut low, mut mtn) = (Vec::new(), Vec::new());
    let mut belts = Vec::new();
    let (mut high, mut high_plain) = (0usize, 0usize);
    for k in 0..count {
      let dir = fib(k, count);
      let ts = s.eval_tectonic_field(dir, 0.0);
      let h = s.height_from_field(dir, &ts, 0.0);
      if h <= 0.0 {
        continue;
      }
      let alt = h * 100.0;
      land_alt.push(alt);
      if alt >= 20.0 {
        high += 1;
        if ts.uplift <= 0.1 {
          high_plain += 1;
        }
      }
      let (t1, t2) = tangent_frame(dir);
      let r0 = Planet::RADIUS + h * max_disp;
      let g1 = (r_of((dir + t1 * step).normalize()) - r0) / BASELINE;
      let g2 = (r_of((dir + t2 * step).normalize()) - r0) / BASELINE;
      let slope = (g1 * g1 + g2 * g2).sqrt().atan().to_degrees();
      if ts.uplift > 0.1 {
        mtn.push(slope);
        if belts.len() < 400 {
          belts.push((dir, t1));
        }
      } else if alt < 15.0 {
        low.push(slope);
      }
    }
    land_alt.sort_by(f32::total_cmp);
    low.sort_by(f32::total_cmp);
    mtn.sort_by(f32::total_cmp);
    let q = |v: &[f32]| [percentile(v, 0.5), percentile(v, 0.9), percentile(v, 0.99)];
    let low_steep = low.iter().filter(|&&a| a > 35.0).count() as f32 / low.len().max(1) as f32;

    // Transects 2.6 km long, 6.4 m spacing, across belt points.
    let (spacing, n) = (6.4_f32, 400usize);
    let (mut crests, mut sharp, mut km, mut major) = (0usize, 0.0_f32, 0.0_f32, 0usize);
    let mut ridge_slopes = Vec::new();
    let mut inside_km = 0.0_f32;
    let (mut range_crests, mut range_slopes) = (0usize, Vec::new());
    for &(dir, t) in &belts {
      let pts: Vec<Vector3<f32>> = (0..n)
        .map(|i| {
          let a = (i as f32 - n as f32 * 0.5) * spacing / Planet::RADIUS;
          (dir + t * a).normalize()
        })
        .collect();
      let prof: Vec<f32> = pts.iter().map(|&d| r_of(d)).collect();
      let inside: Vec<bool> = pts.iter().map(|&d| s.eval_tectonic_field(d, 0.0).uplift > 0.2).collect();
      km += (n - 1) as f32 * spacing / 1000.0;
      for i in 2..n - 2 {
        let h = prof[i];
        if h > prof[i - 1] && h >= prof[i + 1] {
          // Prominence against the lowest point within 64 m either side.
          let lo_l = prof[i.saturating_sub(10)..i].iter().cloned().fold(f32::INFINITY, f32::min);
          let lo_r = prof[i + 1..(i + 11).min(n)].iter().cloned().fold(f32::INFINITY, f32::min);
          if h - lo_l.max(lo_r) >= 2.0 {
            crests += 1;
            sharp += h - 0.5 * (prof[i - 2] + prof[i + 2]);
          }
        }
      }
      // 40 m box-smoothed profile: gullies out, mountain ridges in.
      let sm: Vec<f32> = (3..n - 3).map(|i| prof[i - 3..=i + 3].iter().sum::<f32>() / 7.0).collect();
      for i in 1..sm.len() - 1 {
        if inside[i + 3] && sm[i] > sm[i - 1] && sm[i] >= sm[i + 1] {
          let lo_l = sm[i.saturating_sub(30)..i].iter().cloned().fold(f32::INFINITY, f32::min);
          let lo_r = sm[i + 1..(i + 31).min(sm.len())].iter().cloned().fold(f32::INFINITY, f32::min);
          if sm[i] - lo_l.max(lo_r) >= 5.0 {
            major += 1;
          }
        }
      }
      // 130 m box-smoothed profile: the mountain range's own ridges.
      let big: Vec<f32> = (10..n - 10).map(|i| prof[i - 10..=i + 10].iter().sum::<f32>() / 21.0).collect();
      for i in 1..big.len() - 1 {
        if inside[i + 10] && big[i] > big[i - 1] && big[i] >= big[i + 1] {
          let lo_l = big[i.saturating_sub(60)..i].iter().cloned().fold(f32::INFINITY, f32::min);
          let lo_r = big[i + 1..(i + 61).min(big.len())].iter().cloned().fold(f32::INFINITY, f32::min);
          if big[i] - lo_l.max(lo_r) >= 6.5 {
            range_crests += 1;
          }
        }
      }
      for i in (0..n - 20).step_by(20) {
        if inside[i] && inside[i + 20] {
          range_slopes.push(((prof[i + 20] - prof[i]).abs() / (20.0 * spacing)).atan().to_degrees());
        }
      }
      inside_km += inside.iter().filter(|&&b| b).count() as f32 * spacing / 1000.0;
      for i in (0..n - 6).step_by(6) {
        if !(inside[i] && inside[i + 6]) {
          continue;
        }
        ridge_slopes.push(((prof[i + 6] - prof[i]).abs() / (6.0 * spacing)).atan().to_degrees());
      }
    }
    ridge_slopes.sort_by(f32::total_cmp);
    range_slopes.sort_by(f32::total_cmp);
    Relief {
      land: land_alt.len() as f32 / count as f32,
      pct: [0.5, 0.75, 0.9, 0.95, 0.98, 0.99].map(|x| percentile(&land_alt, x)),
      land_alt,
      low_slope: q(&low),
      mtn_slope: q(&mtn),
      low_steep,
      ridges_per_km: crests as f32 / km.max(1e-3),
      crest_sharpness: sharp / crests.max(1) as f32,
      major_per_km: major as f32 / inside_km.max(1e-3),
      ridge_slope: [percentile(&ridge_slopes, 0.5), percentile(&ridge_slopes, 0.9)],
      range_per_km: range_crests as f32 / inside_km.max(1e-3),
      range_slope: [percentile(&range_slopes, 0.5), percentile(&range_slopes, 0.9)],
      high_plain_share: high_plain as f32 / high.max(1) as f32,
      belt_share: mtn.len() as f32 / (low.len() + mtn.len()).max(1) as f32,
    }
  }

  fn print(name: &str, r: &Relief) {
    let shares: Vec<String> = [2.0, 5.0, 10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0]
      .iter()
      .map(|&l| format!("≥{l}:{:.1}", 100.0 * share_above(&r.land_alt, l)))
      .collect();
    println!(
      "{name:<28} RANGE ridges/km {:.2} slope p50/90 {:.1}/{:.1}° | land ≥20% outside belts {:.0}%",
      r.range_per_km, r.range_slope[0], r.range_slope[1], r.high_plain_share * 100.0
    );
    println!(
      "{name:<28} belts {:.1}% of land | RIDGES/km {:.2} ridge-scale slope p50/90 {:.1}/{:.1}° | {}",
      r.belt_share * 100.0, r.major_per_km, r.ridge_slope[0], r.ridge_slope[1], shares.join(" ")
    );
    println!(
      "{name:<28} land {:>4.1}% | alt p50/75/90/95/98/99 {:>5.1} {:>5.1} {:>5.1} {:>5.1} {:>5.1} {:>5.1} | low slope p50/90/99 {:>4.1} {:>4.1} {:>4.1} (>35°: {:.1}%) | mtn slope {:>4.1} {:>4.1} {:>4.1} | ridges/km {:.2} sharp {:.2} m",
      r.land * 100.0, r.pct[0], r.pct[1], r.pct[2], r.pct[3], r.pct[4], r.pct[5],
      r.low_slope[0], r.low_slope[1], r.low_slope[2], r.low_steep * 100.0,
      r.mtn_slope[0], r.mtn_slope[1], r.mtn_slope[2], r.ridges_per_km, r.crest_sharpness,
    );
  }

  #[test]
  fn default_mountains_are_ridged_and_lowlands_walkable() {
    let new = measure(&TerrainParams::default(), 20_000);
    // Steep ridges and valleys inside mountain belts.
    assert!(new.ridge_slope[0] >= 8.0, "ridge-scale slope median {}°", new.ridge_slope[0]);
    assert!(new.ridge_slope[1] >= 22.0, "ridge-scale slope p90 {}°", new.ridge_slope[1]);
    // Long ridges 250 m to 2 km apart, as the ridged noise's coarsest octaves
    // make them, with finer ones branching off along their crests.
    assert!((0.5..4.0).contains(&new.major_per_km), "mountain ridges per km {}", new.major_per_km);
    // Peaks use the relief, but high ground stays rare, as on Earth, and
    // clear of the limit that flattens it.
    assert!((55.0..75.0).contains(&new.pct[5]), "p99 land altitude {}%", new.pct[5]);
    // Lowlands stay walkable.
    assert!(new.low_steep < 0.01, "lowland steeper than 35°: {}", new.low_steep);
    assert!(new.low_slope[1] < 8.0, "lowland slope p90 {}°", new.low_slope[1]);
  }

  /// Share of the land (by area) that each biome covers on the default planet, as
  /// seen from afar, then that of the beach, and how much of the sea is ice.
  #[test]
  fn every_biome_has_its_place_and_none_takes_over() {
    let s = TerrainSampler::from_params(&TerrainParams::default());
    let count = 30_000;
    let spacing = 52. / Planet::RADIUS;
    let (mut shares, mut beach, mut land, mut ice) = ([0.; 8], 0., 0., 0.);
    for k in 0..count {
      let dir = fib(k, count);
      let altitude = TerrainSampler::elevation_percent(s.shape_for(dir, spacing).0, s.highest());
      if altitude <= 0. {
        ice += s.sea_ice(dir);
        continue;
      }
      land += 1.;
      if altitude < s.inland {
        beach += 1.;
      }
      for (sum, share) in shares.iter_mut().zip(s.biomes.shares(s.climate.at(dir, altitude * 0.01 * s.highest()))) {
        *sum += share;
      }
    }
    for (name, share) in Biomes::CLIMATE_NAMES.iter().zip(shares) {
      println!("{name}: {:.1}%", share / land * 100.);
      assert!((0.02..0.35).contains(&(share / land)), "{name} covers {} of the land", share / land);
    }
    let ice = ice / (count as f32 - land);
    println!("beach: {:.1}%, sea ice {:.1}%", beach / land * 100., ice * 100.);
    assert!((0.1..0.3).contains(&(beach / land)) && (0.03..0.2).contains(&ice));
  }

  /// Puts the settings of `from` over those of `into`.
  fn merge(into: &mut serde_json::Value, from: serde_json::Value) {
    match (into, from) {
      (serde_json::Value::Object(into), serde_json::Value::Object(from)) => {
        from.into_iter().for_each(|(k, v)| merge(into.entry(k).or_insert(serde_json::Value::Null), v));
      }
      (into, from) => *into = from,
    }
  }

  fn write_bmp(name: &str, width: usize, height: usize, pixels: &[u8]) {
    let mut file = b"BM".to_vec();
    for v in [54 + pixels.len() as u32, 0, 54, 40, width as u32, height as u32, 1 | 24 << 16, 0, pixels.len() as u32, 0, 0, 0, 0] {
      file.extend_from_slice(&v.to_le_bytes());
    }
    file.extend_from_slice(pixels);
    std::fs::write(std::path::Path::new(&std::env::var("OUT").unwrap()).join(name), file).unwrap();
  }

  /// Draws the whole default planet as `biomes.bmp` in the folder `OUT`: a map with
  /// the equator across the middle and, above it, the globe from the side, from
  /// the north and from a tilt. `WORLD` holds settings to change (JSON).
  #[test]
  #[ignore]
  fn draw_biomes() {
    let mut json = serde_json::to_value(PlanetParams::default()).unwrap();
    merge(&mut json, std::env::var("WORLD").map_or(serde_json::json!({}), |t| serde_json::from_str(&t).unwrap()));
    let p: PlanetParams = serde_json::from_value(json).unwrap();
    let (s, water) = (TerrainSampler::from_params(&p.terrain).in_climate(&p.climate), Planet::water_sampler(&p));
    let axis = SkyParams::axis().into_inner();
    let (t1, t2) = tangent_frame(axis);
    let spacing = 26. / Planet::RADIUS;
    let look = |dir: Vector3<f32>| {
      let shape = s.shape_for(dir, spacing);
      if shape.0 < Planet::RADIUS {
        return water.paint(dir, (0., 1.), 0., spacing).0;
      }
      let (a, b) = tangent_frame(dir);
      let rise = |t: Vector3<f32>| (s.radius_for((dir + t * spacing).normalize(), spacing) - shape.0) / (spacing * Planet::RADIUS);
      let normal = Vector3::new(-rise(a), -rise(b), 1.).normalize();
      let light = 0.35 + 0.9 * normal.dot(&Vector3::new(-0.5, 0.4, 0.75).normalize()).max(0.);
      s.paint(dir, shape, normal.z.acos().to_degrees(), spacing).0.map(|c| c * light)
    };
    const N: usize = 400;
    let mut pixels = vec![0u8; 3 * N * 2 * N * 3];
    let mut put = |x: usize, y: usize, c: [f32; 3]| {
      for k in 0..3 {
        pixels[(y * 3 * N + x) * 3 + k] = (c[2 - k].clamp(0., 1.).powf(1. / 2.2) * 255.) as u8;
      }
    };
    for y in 0..N {
      for x in 0..3 * N {
        let (lon, lat) = ((x as f32 / (3 * N) as f32) * std::f32::consts::TAU, (y as f32 / N as f32 - 0.5) * std::f32::consts::PI);
        put(x, y, look(axis * lat.sin() + (t1 * lon.cos() + t2 * lon.sin()) * lat.cos()));
      }
    }
    let lean = |degrees: f32| {
      let (sin, cos) = degrees.to_radians().sin_cos();
      (t1 * cos + axis * sin, axis * cos - t1 * sin)
    };
    for (i, degrees) in [5., 90., -40.].into_iter().enumerate() {
      let (front, up) = lean(degrees);
      let right = up.cross(&front);
      for y in 0..N {
        for x in 0..N {
          let (u, v) = (x as f32 / N as f32 * 2.04 - 1.02, y as f32 / N as f32 * 2.04 - 1.02);
          let z2 = 1. - u * u - v * v;
          if z2 > 0. {
            put(i * N + x, N + y, look((front * z2.sqrt() + right * u + up * v).normalize()));
          }
        }
      }
    }
    write_bmp("biomes.bmp", 3 * N, 2 * N, &pixels);
  }

  /// Draws the default land from above, shaded from the north-west, as
  /// `relief.bmp` in the folder `OUT`: an easy way to see what a setting does.
  /// `TERRAIN` holds settings to change (JSON), `VIEWS` pairs of metres per
  /// pixel and per mesh triangle.
  #[test]
  #[ignore]
  fn draw_relief() {
    fn merge(into: &mut serde_json::Value, from: serde_json::Value) {
      match (into, from) {
        (serde_json::Value::Object(into), serde_json::Value::Object(from)) => {
          from.into_iter().for_each(|(k, v)| merge(into.entry(k).or_insert(serde_json::Value::Null), v));
        }
        (into, from) => *into = from,
      }
    }
    let Ok(out) = std::env::var("OUT") else { return };
    let mut json = serde_json::to_value(TerrainParams::default()).unwrap();
    merge(&mut json, std::env::var("TERRAIN").map_or(serde_json::json!({}), |t| serde_json::from_str(&t).unwrap()));
    let s = TerrainSampler::from_params(&serde_json::from_value(json).unwrap());
    let views = std::env::var("VIEWS").unwrap_or("6,1 20,82".into());
    let views: Vec<(f32, f32)> = views.split(' ').filter_map(|v| v.split_once(',')).map(|(a, b)| (a.parse().unwrap(), b.parse().unwrap())).collect();
    // The most mountainous place that's land.
    let up = (0..20_000)
      .map(|k| fib(k, 20_000))
      .filter(|d| s.eval_tectonic_field(*d, 0.0).base_elev > 0.05)
      .max_by(|a, b| s.eval_tectonic_field(*a, 0.0).uplift.total_cmp(&s.eval_tectonic_field(*b, 0.0).uplift))
      .unwrap();
    let (t1, t2) = tangent_frame(up);
    const N: usize = 640;
    let mut pixels = vec![0u8; N * N * views.len() * 3];
    let width = N * views.len();
    // Degrees to lean the view over from straight down.
    let lean = std::env::var("LEAN").map_or(0., |l| l.parse::<f32>().unwrap()).to_radians();
    for (v, (pixel, triangle)) in views.iter().enumerate() {
      let (pixel, spacing) = (pixel / Planet::RADIUS, triangle / Planet::RADIUS);
      // One colored height per vertex of the mesh, blended between them.
      let step = spacing.max(pixel);
      let cells = (N as f32 * pixel / step).ceil() as usize + 3;
      let at = |i: usize, j: usize| {
        let place = |i: usize| (i as f32 - cells as f32 * 0.5) * step;
        let dir = (up + t1 * place(i) + t2 * place(j)).normalize();
        (dir, s.shape_for(dir, spacing))
      };
      let grid: Vec<_> = (0..cells * cells).map(|i| at(i % cells, i / cells)).collect();
      let vertex = |i: usize, j: usize| {
        let h = |i: usize, j: usize| grid[j.min(cells - 1) * cells + i.min(cells - 1)].1.0;
        let slope = |a: f32, b: f32| (a - b) / (2. * step * Planet::RADIUS);
        let normal = Vector3::new(slope(h(i.saturating_sub(1), j), h(i + 1, j)), slope(h(i, j.saturating_sub(1)), h(i, j + 1)), 1.).normalize();
        let (dir, shape) = grid[j * cells + i];
        let r = shape.0;
        let color = s.paint(dir, shape, normal.z.acos().to_degrees(), step).0;
        let light = 0.25 + 2. * normal.dot(&Vector3::new(-0.6, 0.45, 0.6).normalize()).max(0.);
        let light = if r < Planet::RADIUS { 1.2 } else { light };
        let color = if r < Planet::RADIUS { [0.03, 0.12, 0.3] } else { color };
        Vector3::from(color) * light * 0.75
      };
      let shaded: Vec<Vector3<f32>> = (0..cells * cells).map(|i| if i % cells + 1 < cells && i / cells + 1 < cells { vertex(i % cells, i / cells) } else { Vector3::zeros() }).collect();
      let blend = |x: f32, y: f32| {
        let (i, j, fx, fy) = (x as usize, y as usize, x.fract(), y.fract());
        let of = |i: usize, j: usize| shaded[j * cells + i].push(grid[j * cells + i].1.0.max(Planet::RADIUS));
        (of(i, j) * (1. - fx) + of(i + 1, j) * fx) * (1. - fy) + (of(i, j + 1) * (1. - fx) + of(i + 1, j + 1) * fx) * fy
      };
      for x in 0..N {
        // Front to back: each point hides what's behind it.
        let mut filled = 0;
        for y in 0..4 * N {
          let y = y as f32 / 4.;
          let c = blend(x as f32 * pixel / step, y * pixel / step);
          let up = y * lean.cos() + (c.w - Planet::RADIUS) / (pixel * Planet::RADIUS) * lean.sin();
          while filled < N && (filled as f32) <= up {
            let o = (filled * width + v * N + x) * 3;
            for k in 0..3 {
              pixels[o + k] = (c[2 - k].clamp(0., 1.).powf(1. / 2.2) * 255.) as u8;
            }
            filled += 1;
          }
        }
      }
    }
    let mut file = b"BM".to_vec();
    for v in [54 + pixels.len() as u32, 0, 54, 40, width as u32, N as u32, 1 | 24 << 16, 0, pixels.len() as u32, 0, 0, 0, 0] {
      file.extend_from_slice(&v.to_le_bytes());
    }
    file.extend_from_slice(&pixels);
    std::fs::write(std::path::Path::new(&out).join("relief.bmp"), file).unwrap();
  }

  /// From afar the same share of the mountains has to be cliff.
  #[test]
  fn cliffs_look_the_same_from_afar() {
    let s = TerrainSampler::from_params(&TerrainParams::default());
    let cliffs = |metres: f32| {
      let spacing = metres / Planet::RADIUS;
      let mut cliffs = [0., 0.];
      for k in 0..20_000 {
        let dir = fib(k, 20_000);
        let ts = s.eval_tectonic_field(dir, 0.0);
        let shape = s.shape_for(dir, spacing);
        if ts.uplift < 0.1 || shape.0 < Planet::RADIUS + 5. {
          continue;
        }
        let (t1, t2) = tangent_frame(dir);
        let step = spacing.max(2e-4);
        let rise = |t: Vector3<f32>| {
          let at = |by: f32| s.radius_for((dir + t * by).normalize(), spacing);
          (at(step) - at(-step)) / (2. * step * Planet::RADIUS)
        };
        let steepness = rise(t1).hypot(rise(t2)).atan().to_degrees();
        // How far from the flat ground there to the cliff's own color, by blue.
        let [flat, color] = [0., steepness].map(|steepness| s.ground(dir, 30., steepness, 0., spacing).color[2]);
        let cliff = s.cliff.1.color[2];
        if (cliff - flat).abs() > 0.01 {
          cliffs[0] += (color - flat) / (cliff - flat);
          cliffs[1] += 1.;
        }
      }
      cliffs[0] / cliffs[1]
    };
    let near = cliffs(1.3);
    // Triangles of the levels seen from 600 m up to orbit.
    for metres in [6.5, 13., 26., 52.] {
      let far = cliffs(metres);
      println!("cliffs at {metres} m: {far:.3}, up close {near:.3}");
      assert!((0.6..1.7).contains(&(far / near)), "{far} at {metres} m, {near} up close");
    }
  }

  #[test]
  fn steep_ground_is_cliff_and_borders_wander() {
    let s = TerrainSampler::from_params(&TerrainParams::default());
    let dirs: Vec<_> = (0..2_000)
      .map(|i| {
        let a = i as f32 * 2.399_963;
        let y = 1. - 2. * (i as f32 + 0.5) / 2_000.;
        Vector3::new((1. - y * y).sqrt() * a.cos(), y, (1. - y * y).sqrt() * a.sin())
      })
      .collect();
    let same = |a: Surface, b: Surface| a.color.iter().zip(b.color).all(|(a, b)| (a - b).abs() < 1e-5);
    let share = |altitude: f32, steepness: f32, of: Surface| {
      dirs.iter().filter(|d| same(s.ground(**d, altitude, steepness, 0.0, 0.0), of)).count() as f32 / dirs.len() as f32
    };
    assert_eq!((share(30., 60., s.cliff.1), share(30., 10., s.cliff.1)), (1., 0.));
    assert_eq!(share(90., 70., s.cliff.1), 1., "snow slides off too");
    // No level line where the beach ends: both sides of it have some of each.
    let sand = |altitude: f32| share(altitude, 0., s.shore);
    println!("sand from {} up to {} of places", sand(s.inland * 0.9), sand(s.inland * 0.5));
    assert!((0.02..0.9).contains(&sand(s.inland * 0.6)), "{}", sand(s.inland * 0.6));
    // The sea's edge is sand everywhere, however steep.
    assert_eq!(share(0., 60., s.shore), 1.);
  }

  /// A place by the equator, one in the desert belts and one by the pole: the most
  /// typical of them all the way around.
  fn places(s: &TerrainSampler) -> [Vector3<f32>; 3] {
    let axis = SkyParams::axis().into_inner();
    let (t1, t2) = tangent_frame(axis);
    let typical = |latitude: f32, biome: usize| {
      let latitude = latitude.to_radians();
      (0..360)
        .map(|i| (i as f32).to_radians())
        .map(|lon| axis * latitude.sin() + (t1 * lon.cos() + t2 * lon.sin()) * latitude.cos())
        .max_by(|a, b| {
          let score = |d: Vector3<f32>| -(s.biomes.biomes[biome].0.precipitation - s.climate.at_sea_level(d).precipitation).abs();
          score(*a).total_cmp(&score(*b))
        })
        .unwrap()
    };
    [typical(0., 0), typical(25., 2), typical(88., Biomes::SNOW)]
  }

  #[test]
  fn ground_follows_the_climate() {
    let s = TerrainSampler::from_params(&TerrainParams { border_strength: 0.0, drainage: 1.0, ..Default::default() });
    let [wet, dry, cold] = places(&s);
    let at = |dir, altitude, ridge| s.ground(dir, altitude, 0., ridge, 0.).color;
    let of = |biome: usize| s.biomes.biomes[biome].1.color;
    let like = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.02);
    assert!(like(at(wet, 15., 0.), of(0)), "rainforest at the equator");
    assert!(like(at(dry, 15., 0.), of(2)), "desert further out");
    assert!(like(at(cold, 15., 0.), of(Biomes::SNOW)), "snow at the poles");
    assert!(like(at(cold, 2., 0.), of(Biomes::SNOW)), "even on the beach");
    // Up a mountain by the equator: forest, then rock, then snow on top.
    let sea_level = s.climate.at_sea_level(wet).temperature;
    let where_its = |temperature: f32| (sea_level - temperature) / ClimateParams::default().peak_cooling * 100.;
    let (rock, snow) = (where_its(-7.), where_its(-19.));
    assert!(like(at(wet, rock, 0.), s.highland.1.color), "bare rock {rock}% up: {:?}", at(wet, rock, 0.));
    assert!(like(at(wet, snow, 0.), of(Biomes::SNOW)), "snow {snow}% up");
    // Below the snow line ridges are white and gullies aren't.
    let white = |ridge| at(wet, where_its(-11.), ridge)[2];
    assert!(white(0.7) > 2. * white(-0.05), "ridge {} gully {}", white(0.7), white(-0.05));
    assert!(like(at(wet, 30., -1.), at(wet, 0.01, 0.)), "gravel in the gullies");
  }

  /// However coarse the mesh, two biomes never meet within less than a few metres,
  /// and the shares always add up.
  #[test]
  fn biomes_blend_into_each_other() {
    let s = TerrainSampler::from_params(&TerrainParams::default());
    for temperature in -30..35 {
      for rain in 0..60 {
        let c = Conditions { temperature: temperature as f32, precipitation: rain as f32 * 50. };
        let shares = s.biomes.shares(c);
        assert!((shares.iter().sum::<f32>() - 1.).abs() < 1e-5);
        let next = s.biomes.shares(Conditions { temperature: c.temperature + 0.05, ..c });
        assert!(shares.iter().zip(next).all(|(a, b)| (a - b).abs() < 0.05), "a hard border at {c:?}");
      }
    }
  }

  #[test]
  fn the_sea_is_frozen_at_the_poles_only() {
    let p = PlanetParams::default();
    let water = Planet::water_sampler(&p);
    let [wet, _, cold] = places(&water.land);
    assert_eq!(water.paint(wet, (0., 1.), 0., 0.), (p.water.linear_color(), [1., 1.]));
    let (color, _) = water.paint(cold, (0., 1.), 0., 0.);
    assert_eq!(color, WaterSampler::ICE);
    assert_eq!(water.shape_for(cold, 0.), (Planet::RADIUS, 0.), "no waves in the ice");
    // A colder world freezes further, and the workers hear of it.
    let mut snowball = p.clone();
    snowball.climate.sun_strength = 0.5;
    assert_eq!(Planet::water_sampler(&snowball).paint(wet, (0., 1.), 0., 0.).0, WaterSampler::ICE);
    let spec = serde_json::to_string(&Planet::water_spec(&snowball)).unwrap();
    let SamplerSpec::Water { climate, .. } = serde_json::from_str(&spec).unwrap() else { panic!() };
    assert_eq!(climate, snowball.climate);
  }

  /// Worlds saved while biomes went by elevation alone.
  #[test]
  fn old_biomes_load_into_the_climate() {
    let stop = |start: f64, color: [u8; 3]| serde_json::json!({"start": start, "color": color, "roughness": 0.9, "metallic": 0.});
    let old = |green: [u8; 3], rock_start: f64| {
      let mut json = serde_json::to_value(PlanetParams::default()).unwrap();
      json.as_object_mut().unwrap().remove("climate");
      json["terrain"]["biomes"] = serde_json::json!({
        "ocean_deep": stop(-25., [29, 61, 84]), "underwater": stop(-3., [128, 120, 92]), "shoreline": stop(0., [194, 182, 159]),
        "green": stop(8., green), "highland": stop(rock_start, [148, 141, 135]), "snowcap": stop(86., [250, 250, 255]),
        "cliff_face": stop(45., [126, 117, 107]),
      });
      serde_json::from_value::<PlanetParams>(json).unwrap()
    };
    // Untouched, it takes on the new look; what had been changed stays.
    let world = old([62, 106, 48], 66.);
    let mut expected = Biomes::default();
    expected.cliff_face.start = 45.;
    (expected.snowcap.finish.color, expected.snowcap.finish.roughness) = ([250, 250, 255], 0.9);
    expected.shoreline.finish.roughness = 0.9;
    expected.ocean_deep.finish.roughness = 0.9;
    assert_eq!(world.terrain.biomes, expected);
    assert_eq!(world.climate, ClimateParams::default());
    let purple = old([120, 40, 160], 50.).terrain.biomes;
    assert_eq!((purple.forest.finish.color, purple.rainforest.finish.color), ([120, 40, 160], [120, 40, 160]));
    assert_eq!((purple.highland.start, purple.desert), (50., Biomes::default().desert));
    // Saved again, it stays the same.
    let again: PlanetParams = serde_json::from_str(&serde_json::to_string(&world).unwrap()).unwrap();
    assert_eq!(again, world);
  }

  #[test]
  fn saves_without_the_new_settings_keep_their_terrain() {
    let p: TerrainParams = serde_json::from_str(r#"{"tectonics": {"seed": 3}}"#).unwrap();
    assert_eq!(p.tectonics.ridge_contrast, 0.0, "old ridge shaping");
    assert_eq!(p.band_transition, TerrainParams::LINEAR_BANDS, "old linear band blend");
    let s = TerrainSampler::from_params(&p);
    assert_eq!((s.ridge_floor, s.ridge_gain), (0.25, 0.75));
  }

  #[test]
  #[ignore]
  fn relief_report() {
    let base = TerrainParams::default();
    print("default", &measure(&base, 40_000));
    // Slopes of all land over 3 m, at several Strengths.
    let sampler = TerrainSampler::from_params(&base);
    let step = 1.5 / Planet::RADIUS;
    let rises: Vec<f32> = (0..40_000)
      .map(|k| fib(k, 40_000))
      .filter(|dir| sampler.evaluate_height(*dir) > 0.0)
      .map(|dir| {
        let (t1, t2) = tangent_frame(dir);
        let rise = |t: Vector3<f32>| {
          let at = |by: f32| sampler.evaluate_height((dir + t * by).normalize());
          (at(step) - at(-step)) / (2.0 * step)
        };
        rise(t1).hypot(rise(t2))
      })
      .collect();
    for metres in [32.0, 64.0, 96.0, 128.0, 160.0] {
      let mut slopes: Vec<f32> = rises.iter().map(|r| (r * metres / Planet::RADIUS).atan().to_degrees()).collect();
      slopes.sort_by(f32::total_cmp);
      let [p50, p90, p99] = [0.5, 0.9, 0.99].map(|q| percentile(&slopes, q));
      let steep = 100.0 * slopes.iter().filter(|s| **s > 35.0).count() as f32 / slopes.len() as f32;
      println!("Strength {metres} m: slope p50/90/99 {p50:.1}/{p90:.0}/{p99:.0}°, {steep:.1}% steeper than 35°");
    }
    let only = std::env::var("RELIEF").ok();
    for (name, f) in variants() {
      if only.as_deref().is_some_and(|o| !name.contains(o)) {
        continue;
      }
      let mut p = base.clone();
      f(&mut p);
      print(name, &measure(&p, 40_000));
    }
  }



  fn variants() -> Vec<(&'static str, fn(&mut TerrainParams))> {
    vec![
      ("seed 7", |p| p.tectonics.seed = 7),
      ("seed 99", |p| p.tectonics.seed = 99),
      ("seed 2024", |p| p.tectonics.seed = 2024),
    ]
  }

}


/// Walking on real terrain patches: the player, physics and LOD together,
/// without the GPU.
#[cfg(test)]
mod walking {
  use super::*;
  use crate::game::{Gravity, Player};
  use crate::input::{Event, InputState};

  const DT: f64 = 1. / 60.;

  /// What a walk felt like, after the first second (getting up to speed).
  #[derive(Debug, Default)]
  struct Walk {
    /// Share of steps touching the ground.
    grounded: f64,
    /// Along-ground speed (m/s): slowest step, mean, fastest step.
    speed: (f64, f64, f64),
    /// Steps slower than 80 % of the mean.
    stuck: usize,
    /// Highest the soles got above the exact ground (m), and its mean.
    hop: (f64, f64),
    /// Largest and mean change in vertical speed between steps (m/s).
    jolt: (f64, f64),
    /// Steps held for missing ground.
    held: usize,
    /// Highest the soles got in the first second, set down from 0.1 m up.
    landing: f64,
  }

  /// Ground collider patches around `focus`, as the game would show them.
  struct Ground {
    planet: Planet,
    ico: Geometry,
    shown: HashMap<String, ()>,
    swaps: bool,
  }

  impl Ground {
    fn new(swaps: bool) -> Self {
      let params = PlanetParams::default();
      let planet = Planet::from_params_with_textures(&params, generate_albedo_map(8, &params.terrain.albedo_noise, 0.3));
      let ico = Geometry::from_genmesh(&IcoSphere::new());
      Self { planet, ico, shown: HashMap::new(), swaps }
    }

    fn update(&mut self, scene: &mut Scene, focus: &[Vector3<f64>]) {
      let focus: &[Vector3<f32>] = &focus.iter().map(|p| p.cast()).collect::<Vec<_>>();
      fn collect(node: QuadNode, s: &TerrainSampler, rule: &LodRule, focus: &[Vector3<f32>], out: &mut Vec<QuadNode>) {
        if node.should_split(rule) {
          for ch in *node.make_children(s) { collect(ch, s, rule, focus, out); }
        } else if Planet::min_dist(node.center, focus) < 120. + node.edge_length() {
          out.push(node);
        }
      }
      if !self.swaps && !self.shown.is_empty() { return; }
      let sampler = &self.planet.terrain.sampler;
      let cfg = Planet::terrain_config(&PlanetParams::default().terrain, TextureSource::Url(String::new()), LodParams::default(), true, GroundView::Biomes);
      let rule = QuadtreeLayer::lod_rule(sampler, &cfg, cfg.lod, focus);
      let mut nodes = Vec::new();
      for r in QuadtreeLayer::build_roots(&self.ico, sampler) { collect(r, sampler, &rule, focus, &mut nodes); }
      let want: HashMap<String, QuadNode> = nodes.into_iter().map(|n| (n.node_name("t"), n)).collect();
      self.shown.retain(|name, _| {
        let keep = want.contains_key(name);
        if !keep { scene.take_group(name); }
        keep
      });
      for (name, node) in want {
        if self.shown.contains_key(&name) { continue; }
        let d = LeafJob::new(&node, &cfg).run(sampler);
        let group = Group::new(name.clone())
          .with_transform(Similarity3::from_parts(Translation3::from(Planet::center() + d.origin), UnitQuaternion::identity(), 1.))
          .with_collider(d.pack().collider.build());
        Planet::add_leaf(scene, group).unwrap();
        self.shown.insert(name, ());
      }
      scene.refresh_queries();
    }
  }

  /// Walks `seconds` from `dir` in a straight line.
  fn walk(dir: Vector3<f64>, heading: f64, run: bool, seconds: f64, swaps: bool) -> Walk {
    let mut ground = Ground::new(swaps);
    let center = Planet::center();
    let start = center + dir * (ground.planet.surface_radius(dir) + Player::HEIGHT / 2. + 0.1);
    let mut scene = Scene::new();
    scene
      .add_group(Group::new(Player::NODE).with_body(Player::make_body(start)).with_collider(Player::make_collider()))
      .unwrap();
    let mut player = Player::new(Player::NODE, Gravity::new(center, Planet::RADIUS as f64));
    let side = dir.cross(&Vector3::x()).normalize();
    let forward = UnitQuaternion::from_axis_angle(&nalgebra::Unit::new_normalize(dir), heading) * side;
    let mut input = InputState::default();
    let mut w = Walk { speed: (f64::INFINITY, 0., 0.), ..Default::default() };
    let (mut speeds, mut hops, mut jolts) = (vec![], vec![], vec![]);
    let mut last_v = 0.;
    let steps = (seconds / DT) as usize;
    let mut last = start;
    for step in 0..steps {
      if step == 30 {
        input.apply([Event::KeyDown("KeyW".to_owned())]);
        if run { input.apply([Event::KeyDown("ShiftLeft".to_owned())]); }
      }
      if step % 6 == 0 { ground.update(&mut scene, &[last, last + dir * 2.]); }
      let up = (last - center).normalize();
      let right = forward.cross(&up).normalize();
      player.update_with_basis(&mut scene, forward, right, &input, DT).unwrap();
      let held = ground.planet.hold_until_ground_loaded(&mut scene, Player::NODE);
      scene.physics();
      let pos = *scene.get_body(Player::NODE).unwrap().translation();
      let moved = (pos - last) / DT;
      let up = (pos - center).normalize();
      let v_up = moved.dot(&up);
      let speed = (moved - up * v_up).norm();
      let hop = (pos - center).norm() - Player::HEIGHT / 2. - ground.planet.surface_radius(up);
      last = pos;
      w.landing = w.landing.max(if step < 90 { hop } else { 0. });
      if step >= 90 {
        w.grounded += (hop < 0.1) as u8 as f64;
        w.held += held as usize;
        speeds.push(speed);
        hops.push(hop);
        jolts.push((v_up - last_v).abs());
      }
      last_v = v_up;
    }
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    let max = |v: &[f64]| v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    w.grounded /= speeds.len() as f64;
    w.speed = (speeds.iter().copied().fold(f64::INFINITY, f64::min), mean(&speeds), max(&speeds));
    w.stuck = speeds.iter().filter(|s| **s < 0.8 * w.speed.1).count();
    w.hop = (max(&hops), mean(&hops));
    w.jolt = (max(&jolts), mean(&jolts));
    w
  }

  /// Straight walks over dry land that's never steeper than `max_grade`
  /// along the way: `(start, heading)`.
  /// Searched for in 32 bits, as they always were, so they stay the same
  /// places: the headings are large angles whose sines differ in 64.
  fn routes(count: usize, max_grade: f64) -> Vec<(Vector3<f64>, f64)> {
    let max_grade = max_grade as f32;
    let sampler = TerrainSampler::from_params(&PlanetParams::default().terrain);
    let mut out = Vec::new();
    for i in 0..4000 {
      let y = 1. - 2. * (i as f32 + 0.5) / 4000.;
      let (a, s) = (i as f32 * 2.399963, (1. - y * y).sqrt());
      let dir = Vector3::new(s * a.cos(), y, s * a.sin());
      let heading = i as f32;
      let side = dir.cross(&Vector3::x()).normalize();
      let forward = UnitQuaternion::from_axis_angle(&nalgebra::Unit::new_normalize(dir), heading) * side;
      let heights: Vec<f32> =
        (0..=80).map(|m| sampler.radius((dir + forward * (m as f32 / Planet::RADIUS)).normalize())).collect();
      if heights.iter().all(|r| *r > Planet::RADIUS + 5.)
        && heights.windows(2).all(|w| (w[1] - w[0]).abs() < max_grade)
        // Not a plain: some rise or fall on the way.
        && heights.iter().any(|r| (r - heights[0]).abs() > 80. * max_grade * 0.2)
      {
        out.push((dir.cast(), heading as f64));
      }
    }
    let step = (out.len() / count).max(1);
    out.into_iter().step_by(step).take(count).collect()
  }

  #[test]
  fn walking_straight_over_hills_is_steady() {
    // Gentle enough that the pull downhill hardly changes the pace.
    let routes = routes(6, 0.35);
    assert_eq!(routes.len(), 6);
    for (i, (dir, heading)) in routes.into_iter().enumerate() {
      // With patches changing detail underfoot, as in the game.
      let w = walk(dir, heading, i % 2 == 1, 6., true);
      assert_eq!((w.held, w.stuck), (0, 0), "never stuck: {w:?}");
      assert!(w.grounded > 0.99, "feet stay on the ground: {w:?}");
      assert!(w.speed.0 > 0.85 * w.speed.1 && w.speed.2 < 1.1 * w.speed.1, "even speed: {w:?}");
      assert!(w.hop.0 < 0.15, "no hops: {w:?}");
      assert!(w.landing < 0.15, "not thrown up when set down: {w:?}");
      assert!(w.jolt.1 < 0.3, "no bouncing: {w:?}");
    }
  }

  #[test]
  fn a_long_fall_lands_on_the_ground() {
    let (dir, _) = routes(1, 0.5)[0];
    let mut ground = Ground::new(false);
    let center = Planet::center();
    let surface = center + dir * ground.planet.surface_radius(dir);
    let mut body = Player::make_body(surface + dir * 60.);
    // About as fast as a fall gets in air: a metre a step.
    body.set_linvel(-dir * 60., true);
    let mut scene = Scene::new();
    scene.add_group(Group::new(Player::NODE).with_body(body).with_collider(Player::make_collider())).unwrap();
    ground.update(&mut scene, &[surface]);
    let mut player = Player::new(Player::NODE, Gravity::new(center, Planet::RADIUS as f64));
    let forward = dir.cross(&Vector3::x()).normalize();
    let mut lowest = f64::MAX;
    for _ in 0..180 {
      player.update_with_basis(&mut scene, forward, forward.cross(&dir), &InputState::default(), DT).unwrap();
      scene.physics();
      let offset = scene.get_body(Player::NODE).unwrap().translation() - center;
      lowest = lowest.min(offset.norm() - Player::HEIGHT / 2. - ground.planet.surface_radius(offset.normalize()));
    }
    assert!(lowest > -0.6, "sank {lowest} m");
    let offset = scene.get_body(Player::NODE).unwrap().translation() - center;
    let rest = offset.norm() - Player::HEIGHT / 2. - ground.planet.surface_radius(offset.normalize());
    assert!(rest.abs() < 0.1, "stands on it: {rest}");
  }

  #[test]
  fn standing_on_a_slope_does_not_slide() {
    let (dir, _) = routes(1, 0.5)[0];
    let mut ground = Ground::new(false);
    let center = Planet::center();
    let start = center + dir * (ground.planet.surface_radius(dir) + Player::HEIGHT / 2. + 0.3);
    let mut scene = Scene::new();
    scene
      .add_group(Group::new(Player::NODE).with_body(Player::make_body(start)).with_collider(Player::make_collider()))
      .unwrap();
    ground.update(&mut scene, &[start]);
    let mut player = Player::new(Player::NODE, Gravity::new(center, Planet::RADIUS as f64));
    let input = InputState::default();
    let forward = dir.cross(&Vector3::x()).normalize();
    let mut settled = start;
    for step in 0..240 {
      player.update_with_basis(&mut scene, forward, forward.cross(&dir), &input, DT).unwrap();
      scene.physics();
      if step == 60 { settled = *scene.get_body(Player::NODE).unwrap().translation(); }
    }
    let moved = (scene.get_body(Player::NODE).unwrap().translation() - settled).norm();
    assert!(moved < 0.01, "slid {moved} m in 3 s");
  }

  #[test]
  fn the_shuttle_lies_flat_on_the_ground_where_it_is_set_down() {
    use crate::game::Shuttle;
    let (hull, points, feelers) = Shuttle::test_hull();
    let center = Planet::center();
    std::thread::scope(|s| {
      for (i, (dir, heading)) in routes(4, 0.5).into_iter().enumerate() {
        let (hull, points, feelers) = (hull.clone(), &points, feelers.clone());
        s.spawn(move || {
          let mut ground = Ground::new(false);
          let place = center + dir * (Planet::RADIUS as f64 + 200.);
          let side = UnitQuaternion::from_axis_angle(&nalgebra::Unit::new_normalize(dir), heading) * dir.cross(&Vector3::x()).normalize();
          let body = rapier3d::dynamics::RigidBodyBuilder::dynamic()
            .sleeping(false).translation(place).lock_rotations().build();
          let mut scene = Scene::new();
          scene.add_group(Group::new(Shuttle::NODE).with_body(body).with_collider(hull)).unwrap();
          scene.get_body_mut(Shuttle::NODE).unwrap().set_rotation(UnitQuaternion::face_towards(&side, &dir), true);
          scene
            .add_group(Group::new(Player::NODE).with_body(Player::make_body(place + side.cross(&dir) * 14.)).with_collider(Player::make_collider()))
            .unwrap();
          let mut player = Player::new(Player::NODE, Gravity::new(center, Planet::RADIUS as f64)).with_shuttle_feelers(feelers);
          player.spawn_beside_shuttle(&mut scene, |d| ground.planet.surface_radius(d));
          let pose = |scene: &Scene| *scene.get_body(Shuttle::NODE).unwrap().position();
          let parked = pose(&scene).translation.vector;
          ground.update(&mut scene, &[parked]);
          // Gap between the hull and the ground: at its lowest, and under the ends.
          let gap = |scene: &Scene, p: Point3<f64>| {
            let d = (pose(scene) * p).coords - center;
            d.norm() - ground.planet.surface_radius(d.normalize())
          };
          let lowest = |scene: &Scene| points.iter().map(|p| gap(scene, *p)).fold(f64::MAX, f64::min);
          let mut run = |scene: &mut Scene, seconds: f64| {
            let (mut fastest, start) = (0f64, pose(scene));
            for _ in 0..(seconds / DT) as usize {
              player.update_with_basis(scene, side, side.cross(&dir), &InputState::default(), DT).unwrap();
              scene.physics();
              fastest = fastest.max(scene.get_body(Shuttle::NODE).unwrap().linvel().norm());
            }
            (fastest, (pose(scene).translation.vector - start.translation.vector).norm(), pose(scene).rotation.angle_to(&start.rotation).to_degrees())
          };
          // How far the hull is from lying along the ground under it (degrees).
          let tilt = |scene: &Scene| {
            let p = pose(scene);
            let ground_at = |x: f64, z: f64| {
              let d = (p * Point3::new(x, -5., z)).coords - center;
              center + d.normalize() * ground.planet.surface_radius(d.normalize())
            };
            let mean = |x: std::ops::Range<i32>, z: std::ops::Range<i32>| {
              let at: Vec<_> = x.flat_map(|x| z.clone().map(move |z| ground_at(x as f64, z as f64))).collect();
              at.iter().sum::<Vector3<f64>>() / at.len() as f64
            };
            let normal = (mean(-3..4, 8..17) - mean(-3..4, -17..-8)).cross(&(mean(6..12, 5..12) - mean(-11..-5, 5..12)));
            normal.angle(&(p.rotation * Vector3::y())).to_degrees()
          };
          let at_start = lowest(&scene);
          let t = std::time::Instant::now();
          let (first, rest) = (run(&mut scene, 3.), run(&mut scene, 2.));
          let per_step = t.elapsed() / 300;
          println!("{i}: start {at_start:.2} settling {first:.2?} resting {rest:.3?} lowest {:.2} tilt {:.1} step {per_step:?}", lowest(&scene), tilt(&scene));
          assert!(at_start > -0.4, "not set down inside a hill: {at_start}");
          assert!(first.0 < 3. && first.2 < 4., "not thrown about: {first:?}");
          assert!(rest.1 < 0.05 && rest.2 < 0.5, "stays where it is: {rest:?}");
          assert!((-0.4..0.3).contains(&lowest(&scene)), "on the ground: {}", lowest(&scene));
          assert!(tilt(&scene) < 9., "flat: {}", tilt(&scene));
          // Dropped with a wing and the nose low, it ends up flat too.
          let body = scene.get_body_mut(Shuttle::NODE).unwrap();
          let tilted = *body.rotation() * UnitQuaternion::from_euler_angles(-0.15, 0., 0.25);
          body.set_rotation(tilted, true);
          let up = *body.translation() + dir * 4.;
          body.set_translation(up, true);
          let (landing, rest) = (run(&mut scene, 5.), run(&mut scene, 1.));
          println!("{i}: dropped {landing:.2?} resting {rest:.3?} lowest {:.2} tilt {:.1}", lowest(&scene), tilt(&scene));
          assert!(rest.1 < 0.05 && rest.2 < 0.5, "comes to rest: {rest:?}");
          assert!((-0.4..0.3).contains(&lowest(&scene)), "on the ground: {}", lowest(&scene));
          assert!(tilt(&scene) < 9., "flat: {}", tilt(&scene));
          // A fast dive doesn't get through.
          let body = scene.get_body_mut(Shuttle::NODE).unwrap();
          let up = *body.translation() + dir * 60.;
          body.set_translation(up, true);
          body.set_linvel(-dir * 400., true);
          run(&mut scene, 2.);
          println!("{i}: dived, lowest {:.2}", lowest(&scene));
          assert!((-0.6..1.).contains(&lowest(&scene)), "through the ground: {}", lowest(&scene));
        });
      }
    });
  }
}

