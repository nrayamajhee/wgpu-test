//! DOM user interface built with `fluid`, Tailwind CSS v4, composable
//! [`components`], overlays ([`MainMenu`], [`WorldGeneratorUI`],
//! [`FlightPanel`], [`VehiclePanel`], [`OrbitCoach`], [`PerfOverlay`], [`ConfirmDialog`], [`SpawnPrompt`],
//! [`LoadingScreen`], [`FpsCounter`]), and shared reactive stores
//! ([`AppState`], [`LoadingState`], [`WorldGeneratorState`], [`GameSaves`]).

mod app_state;
mod attitude_indicator;
mod heading_indicator;
mod breadcrumb;
mod components;
mod dialog;
mod flight_panel;
mod fps_counter;
mod game_saves;
mod loading;
mod menu;
mod orbit_guide;
mod perf;
mod spawn_prompt;
mod units;
mod vehicle_panel;
mod world_generator;

pub use app_state::{AppMode, AppState, BuilderTab, SpawnPlace};
pub use attitude_indicator::attitude_indicator;
pub use heading_indicator::heading_indicator;
pub use breadcrumb::breadcrumb;
pub use components::{
  accordion, button, card, card_stack, compact_button, compact_toggle, icon_button, icons, key_chip, keyed_button, HINT_CARD, labeled_icon_button, link_button, more_menu, noise_group, section,
  toggle, toggle_buttons, toggle_icon_button, MenuItem, ToggleButton, Tone,
};
pub use dialog::{confirm, Confirm, ConfirmDialog};
pub use flight_panel::FlightPanel;
pub use fps_counter::FpsCounter;
pub use game_saves::GameSaves;
pub use loading::{yield_frame, LoadingScreen, LoadingState};
pub use menu::MainMenu;
pub use orbit_guide::OrbitCoach;
pub use perf::{FrameSample, PerfOverlay};
pub use spawn_prompt::SpawnPrompt;
pub use units::Units;
pub use vehicle_panel::VehiclePanel;
pub use world_generator::{WorldGeneratorState, WorldGeneratorUI};
