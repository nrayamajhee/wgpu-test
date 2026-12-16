//! World environment: skybox [`Backdrop`] and the [`Planet`].
//!
//! Each builder returns a [`Group`](crate::scene::Group) for
//! [`Scene::add_group`](crate::scene::Scene::add_group).

#[doc(hidden)]
mod backdrop;
#[doc(hidden)]
mod planet;

#[doc(inline)]
pub use backdrop::Backdrop;
#[doc(inline)]
pub use planet::Planet;
