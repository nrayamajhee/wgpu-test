//! DOM user interface built with `fluid`, Tailwind CSS v4, composable
//! [`components`], and shared reactive stores ([`AppState`], [`LoadingState`],
//! [`WorldGeneratorState`]).

mod app_state;
mod breadcrumb;
pub mod components;
mod fps_counter;
mod loading;
mod menu;
mod world_generator;

pub use app_state::{AppMode, AppState};
pub use breadcrumb::breadcrumb;
pub use components::{
  button, icon_button, icons, link_button, panel, reactive_button, section, toggle,
};
pub use fps_counter::FpsCounter;
pub use loading::{LoadingScreen, LoadingState};
pub use menu::MainMenu;
pub use world_generator::{WorldGeneratorState, WorldGeneratorUI};
