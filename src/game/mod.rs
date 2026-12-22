//! Gameplay: the [`Player`] capsule and [`Shuttle`].

pub mod motion;
mod chase;
pub mod flight;
mod flight_watch;
mod gait;
mod player;
pub mod save;
mod shuttle;

pub use chase::Chase;
pub use flight_watch::FlightWatch;
pub use gait::Gait;
#[allow(unused_imports)]
pub use player::{MovementSpeed, Player};
pub use shuttle::Shuttle;
