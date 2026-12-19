//! Gameplay: the [`Player`] capsule and [`Shuttle`].

pub mod motion;
mod player;
mod shuttle;

#[allow(unused_imports)]
pub use player::{MovementSpeed, Player};
pub use shuttle::Shuttle;
