//! Launch-time spawn point prompt. See [`SpawnPrompt`].

use std::rc::Rc;

use fluid::Context;
use fluid_macro::html;
use web_sys::Element;

use crate::ui::{keyed_button, AppState, SpawnPlace, HINT_CARD};

/// Prompt shown while choosing where the shuttle spawns
/// ([`AppState::choosing_spawn`]): a hint at the top (drag to fly over the
/// planet), and at the bottom **Back** (or Escape), then, past a divider,
/// **Spawn on Ground** (or Enter) and **Spawn in Orbit** over the place (or
/// Shift + Enter), the buttons with their keys on them. They're there because
/// the mouse isn't captured by the player controls yet.
pub struct SpawnPrompt;

impl SpawnPrompt {
  /// Builds the prompt element owned by `ctx`; append it to the DOM to display it.
  pub fn new(ctx: &Context, app_state: &Rc<AppState>) -> Element {
    let show = app_state.clone();
    let hide = app_state.clone();
    let (on_ground, on_orbit) = (app_state.clone(), app_state.clone());
    let on_back = app_state.clone();
    ctx.run(|| {
      let back = keyed_button("Back", "Esc", move |_| on_back.back_to_builder());
      let ground = keyed_button("Spawn on Ground", "↵", move |_| on_ground.confirm_spawn(SpawnPlace::Ground));
      let _ = ground.set_attribute("title", "Landed below the place, on foot beside the shuttle");
      let orbit = keyed_button("Spawn in Orbit", "⇧ ↵", move |_| on_orbit.confirm_spawn(SpawnPlace::Orbit));
      let _ = orbit.set_attribute("title", "Going round above the air and the mountains, aboard");
      html! {
        div
          class="pointer-events-none fixed inset-x-0 bottom-12 z-20 flex-col items-center"
          class:flex={ move || show.choosing_spawn() }
          class:hidden={ move || !hide.choosing_spawn() }
        {
          p class={ format!("{HINT_CARD} select-none whitespace-nowrap px-4 py-2 text-sm font-medium text-white") } {
            "Drag to fly over the planet"
          }
          span class="pointer-events-auto flex items-center gap-3" {
            { back }
            span class="h-6 w-px bg-white/25" aria-hidden="true" {}
            { ground }
            { orbit }
          }
        }
      }
    })
  }
}
