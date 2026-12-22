//! World environment: skybox [`Backdrop`] and the [`Planet`].
//!
//! Each builder returns a [`Group`](crate::scene::Group) for
//! [`Scene::add_group`](crate::scene::Scene::add_group).

mod backdrop;
pub mod climate;
mod moon;
mod planet;
mod sky;

pub use backdrop::Backdrop;
pub use moon::Moon;
pub use sky::{CloudParams, SkyParams};
// The `leaf-worker` binary's entry point (unused by the app itself).
#[allow(unused_imports)]
pub use planet::run_leaf_worker;
pub use planet::{
  take_upload_stats, Biomes, BumpParams, ClimateBiome, Finish, GroundView, LodOutlook, LodParams, NoiseParams, Planet, PlanetParams, PlanetPreview, TectonicParams, TerrainParams, Underfoot, WaterParams,
};
