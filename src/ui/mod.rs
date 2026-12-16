//! DOM user interface built with `fluid` and its shared [`AppState`].

mod app_state;
mod fps_counter;
mod loading;
mod pause_menu;

pub use app_state::AppState;
pub use fps_counter::FpsCounter;
pub use loading::{LoadingScreen, LoadingState};
pub use pause_menu::PauseMenu;
