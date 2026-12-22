//! Gameplay simulation: on-foot movement ([`Player`], [`motion`], [`Gait`]),
//! shuttle [`flight`] and telemetry ([`Shuttle`], [`FlightWatch`]), chase
//! camera ([`Chase`]), and saved games ([`save`]).
//!
//! See the book's *Movement* and *Flight* chapters for the physics model.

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
