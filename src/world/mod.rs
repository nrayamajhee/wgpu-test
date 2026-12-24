//! World environment: skybox [`Backdrop`], [`Moon`], [`SkyParams`]/[`CloudParams`],
//! [`Climate`], and the procedural [`Planet`].
//!
//! Scene-node builders ([`Backdrop::new`], [`Moon::new`], [`Planet::new_environment`])
//! return a [`Group`](crate::scene::Group) for
//! [`Scene::add_group`](crate::scene::Scene::add_group).

mod backdrop;
mod climate;
mod garden;
mod moon;
mod planet;
mod rainfall;
mod sky;

pub use backdrop::Backdrop;
#[allow(unused_imports)]
pub use climate::{Climate, ClimateParams, Conditions, UsualClouds};
pub use garden::Garden;
pub use moon::Moon;
pub use sky::{CloudParams, SkyParams, SkyTime};
// The `leaf-worker` binary's entry point (unused by the app itself).
#[allow(unused_imports)]
pub use planet::run_leaf_worker;
pub use planet::{
  Clearing, Grading, Plot,
  take_upload_stats, worker_memory, Biomes, BumpParams, ClimateBiome, EarthParams, Finish, GroundView, LodParams, NoiseParams, Planet, PlanetParams, PlanetPreview, TectonicParams, TerrainParams, TerrainSource, Underfoot, Vegetation, WaterParams,
};
