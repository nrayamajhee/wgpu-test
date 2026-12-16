//! DOM user interface built with `fluid` and its shared [`AppState`].

#[doc(hidden)]
mod app_state;
#[doc(hidden)]
mod pause_menu;

#[doc(inline)]
pub use app_state::AppState;
#[doc(inline)]
pub use pause_menu::PauseMenu;
