//! DOM user interface built with `fluid`, Tailwind CSS v4, composable
//! [`components`], and shared reactive stores ([`AppState`], [`LoadingState`],
//! [`WorldGeneratorState`]).

mod app_state;
mod breadcrumb;
pub mod components;
mod flight_panel;
mod fps_counter;
mod loading;
mod menu;
mod perf;
mod spawn_prompt;
mod world_generator;

pub use app_state::{AppMode, AppState, BuilderTab};
pub use breadcrumb::breadcrumb;
pub use components::{
  accordion, button, card_stack, icon_button, icons, link_button, noise_group, section, toggle,
  toggle_buttons, toggle_icon_button, ToggleButton,
};
pub use flight_panel::FlightPanel;
pub use fps_counter::FpsCounter;
pub use loading::{yield_frame, LoadingScreen, LoadingState};
pub use menu::MainMenu;
pub use perf::{FrameSample, PerfOverlay};
pub use spawn_prompt::SpawnPrompt;
pub use world_generator::{WorldGeneratorState, WorldGeneratorUI};
