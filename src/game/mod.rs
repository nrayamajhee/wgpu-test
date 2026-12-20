//! Gameplay: the [`Player`] capsule and [`Shuttle`].

pub mod motion;
mod chase;
mod gait;
mod player;
mod shuttle;

pub use chase::Chase;
pub use gait::Gait;
#[allow(unused_imports)]
pub use player::{MovementSpeed, Player};
pub use shuttle::Shuttle;
