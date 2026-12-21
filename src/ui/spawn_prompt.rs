//! Launch-time spawn point prompt. See [`SpawnPrompt`].

use std::rc::Rc;

use fluid::Context;
use fluid_macro::html;
use web_sys::Element;

use crate::ui::{button, AppState};

/// Prompt shown while choosing where the shuttle spawns
/// ([`AppState::choosing_spawn`]): a hint at the top (drag to fly over the
/// planet), and **Back to World Builder** (or Escape) and **Confirm Spawn
/// Point** (or the Enter key) at the bottom. The buttons are there because the
/// mouse isn't captured by the player controls yet.
pub struct SpawnPrompt;

impl SpawnPrompt {
  /// Builds the prompt element owned by `ctx`; append it to the DOM to display it.
  pub fn new(ctx: &Context, app_state: &Rc<AppState>) -> Element {
    let show = app_state.clone();
    let hide = app_state.clone();
    let on_confirm = app_state.clone();
    let on_back = app_state.clone();
    ctx.run(|| {
      let back = button("Back to World Builder", move |_| on_back.back_to_builder());
      let confirm = button("Confirm Spawn Point", move |_| on_confirm.confirm_spawn());
      html! {
        div
          class="pointer-events-none fixed inset-x-0 top-20 bottom-12 z-20 flex-col items-center justify-between"
          class:flex={ move || show.choosing_spawn() }
          class:hidden={ move || !hide.choosing_spawn() }
        {
          p class="select-none text-center text-lg font-medium text-white [text-shadow:0_1px_8px_rgba(0,0,0,0.6)]" {
            "Drag to fly over the planet. Press "
            kbd class="mx-1 inline-flex items-center gap-1 rounded-ui border border-glass-border bg-glass px-2 py-0.5 font-sans text-base" {
              span { "↵" }
              "Enter"
            }
            " to land here, "
            kbd class="mx-1 inline-flex items-center gap-1 rounded-ui border border-glass-border bg-glass px-2 py-0.5 font-sans text-base" {
              "Esc"
            }
            " to go back."
          }
          span class="pointer-events-auto flex gap-3" { { back } { confirm } }
        }
      }
    })
  }
}
