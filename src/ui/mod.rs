//! DOM user interface built with `fluid`, Tailwind CSS v4, composable
//! [`components`], and shared reactive stores ([`AppState`], [`LoadingState`],
//! [`WorldGeneratorState`]).

mod app_state;
pub mod components;
mod fps_counter;
mod loading;
mod pause_menu;
mod world_generator;

pub use app_state::{AppMode, AppState};
pub use components::{accordion, button, link_button, reactive_button, toggle};
pub use fps_counter::FpsCounter;
pub use loading::{LoadingScreen, LoadingState};
pub use pause_menu::PauseMenu;
pub use world_generator::{WorldGeneratorState, WorldGeneratorUI};
