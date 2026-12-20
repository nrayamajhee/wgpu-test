//! Gameplay: the [`Player`] capsule and [`Shuttle`].

pub mod motion;
mod gait;
mod player;
mod shuttle;

pub use gait::Gait;
#[allow(unused_imports)]
pub use player::{MovementSpeed, Player};
pub use shuttle::Shuttle;
