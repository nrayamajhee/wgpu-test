//! World environment: skybox [`Backdrop`] and the [`Planet`].
//!
//! Each builder returns a [`Group`](crate::scene::Group) for
//! [`Scene::add_group`](crate::scene::Scene::add_group).

mod backdrop;
mod planet;

pub use backdrop::Backdrop;
pub use planet::{
  BiomeStop, BumpParams, NoiseParams, Planet, PlanetParams, PlanetPreview, TerrainParams,
  WaterParams,
};
