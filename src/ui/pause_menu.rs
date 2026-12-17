//! Pause overlay UI. See [`PauseMenu`].

use std::rc::Rc;

use fluid::Context;
use fluid_macro::html;
use web_sys::Element;

use crate::ui::{button, link_button, reactive_button, AppState};

/// Overlay with **Resume**, **fullscreen toggle**, **Docs** and **API Docs**
/// buttons.
///
/// Both docs links are relative (`docs/` for the mdBook and `docs/api/` for
/// rustdoc), so they resolve under any Trunk `public_url`; both are built by
/// `scripts/build-docs.nu`.
///
/// Shown while [`AppState::paused`] is true and [`AppState::generating`] is
/// false. Buttons only act on [`AppState`]; the frame loop applies the
/// resulting state.
pub struct PauseMenu;

impl PauseMenu {
  /// Builds the overlay element owned by `ctx`; append it to the DOM to
  /// display it.
  pub fn new(ctx: &Context, app_state: &Rc<AppState>) -> Element {
    let show_app = app_state.clone();
    let hide_app = app_state.clone();
    let on_resume = app_state.clone();
    let fs_label_app = app_state.clone();
    let on_fullscreen = app_state.clone();

    ctx.run(|| {
      html! {
        div
          class="fixed inset-0 z-10 place-items-end justify-items-center overflow-y-auto bg-black/50 backdrop-blur-[30px]"
          class:grid={ move || show_app.paused() && !show_app.generating() }
          class:hidden={ move || !(hide_app.paused() && !hide_app.generating()) }
        {
          div class="flex h-full box-border flex-col justify-between rounded-[var(--radius-ui)] p-5" {
            h1 class="select-none text-center text-3xl font-bold tracking-tight text-white" {
              "Pause Menu"
            }
            div class="flex flex-col gap-5 p-5" {
              { button("Resume", move |_| on_resume.resume()) }
              { reactive_button(
                move || {
                  if fs_label_app.fullscreen() {
                    "Exit fullscreen".to_owned()
                  } else {
                    "Go fullscreen".to_owned()
                  }
                },
                move |_| on_fullscreen.toggle_fullscreen(),
              ) }
              { link_button("Docs", "docs/") }
              { link_button("API Docs", "docs/api/") }
            }
          }
        }
      }
    })
  }
}
