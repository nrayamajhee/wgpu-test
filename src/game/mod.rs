//! Gameplay simulation: on-foot movement ([`Player`], [`Gravity`],
//! [`Environment`], [`Gait`]), shuttle flight and telemetry ([`Shuttle`],
//! [`Flight`], [`FlightWatch`], [`Telemetry`]), chase camera ([`Chase`]), and
//! saved games ([`GameSave`]).
//!
//! See the book's *Movement* and *Flight* chapters for the physics model.

mod chase;
mod flight;
mod flight_watch;
mod gait;
mod motion;
mod player;
mod save;
mod shuttle;

pub use chase::Chase;
#[allow(unused_imports)]
pub use flight::{AttitudeMode, Flight, FlightState, Path, Pose, Telemetry, ThrottleMode};
pub use flight_watch::FlightWatch;
pub use gait::Gait;
pub use motion::{Environment, Gravity};
#[allow(unused_imports)]
pub use player::{MovementSpeed, Player};
#[allow(unused_imports)]
pub use save::{BodyState, GameSave};
pub use shuttle::Shuttle;
