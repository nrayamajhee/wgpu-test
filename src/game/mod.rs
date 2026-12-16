//! Gameplay: the [`Player`] capsule and [`Shuttle`].

#[doc(hidden)]
mod player;
#[doc(hidden)]
mod shuttle;

#[doc(inline)]
#[allow(unused_imports)]
pub use player::{MovementSpeed, Player};
#[doc(inline)]
pub use shuttle::Shuttle;
