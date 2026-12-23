//! Gameplay simulation: on-foot movement ([`Player`], [`Gravity`],
//! [`Environment`], [`Gait`]), shuttle flight and telemetry ([`Shuttle`],
//! [`Flight`], [`FlightWatch`], [`Telemetry`], [`OrbitGuide`]), the car
//! ([`Vehicle`]), chase camera ([`Chase`]), key prompts ([`Prompts`]), and saved games ([`GameSave`]).
//!
//! See the book's *Movement*, *Driving* and *Flight* chapters for the physics model.

mod airfield;
mod chase;
mod flight;
mod flight_watch;
mod gait;
mod motion;
mod orbit_guide;
mod player;
mod prompts;
mod save;
mod shuttle;
mod vehicle;

pub use airfield::{Airfield, Unfit};
pub use chase::Chase;
#[allow(unused_imports)]
pub use flight::{AttitudeMode, Flight, FlightState, Path, Pose, Telemetry, ThrottleMode};
pub use flight_watch::FlightWatch;
pub use gait::{Gait, Motion, Movement};
pub use motion::{Environment, Gravity};
pub use orbit_guide::{Cue, OrbitGuide, Pitch};
#[allow(unused_imports)]
pub use player::{Craft, Hold, MovementSpeed, Player};
pub use prompts::{Offer, Prompts};
#[allow(unused_imports)]
pub use save::{BodyState, GameSave, Settings};
pub use shuttle::Shuttle;
pub use vehicle::{Drive, Paint, Setup, Vehicle, Wheels};
