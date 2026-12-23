//! Launch-time spawn point prompt. See [`SpawnPrompt`].

use std::rc::Rc;

use fluid::Context;
use fluid_macro::html;
use web_sys::Element;

use crate::game::Unfit;
use crate::ui::{key_chip, keyed_button, toggle, AppState, SpawnPlace, HINT_CARD};

/// Prompt shown while choosing where the shuttle spawns
/// ([`AppState::choosing_spawn`]): a hint at the top (drag to fly over the
/// planet, or why there's no spawning there), and at the bottom **Back** (or
/// Escape), then, past a divider, **Ground** or **Orbit** (or Tab) and
/// **Spawn** (or Enter), with their keys on them. They're there because the
/// mouse isn't captured by the player controls yet.
pub struct SpawnPrompt;

impl SpawnPrompt {
  /// Builds the prompt element owned by `ctx`; append it to the DOM to display it.
  pub fn new(ctx: &Context, app_state: &Rc<AppState>) -> Element {
    let show = app_state.clone();
    let hide = app_state.clone();
    let on_confirm = app_state.clone();
    let on_back = app_state.clone();
    let (place_now, place_set) = (app_state.clone(), app_state.clone());
    let (hint, warn, blocked) = (app_state.clone(), app_state.clone(), app_state.clone());
    ctx.run(|| {
      let back = keyed_button("Back", "Esc", move |_| on_back.back_to_builder());
      let place = toggle(
        "Spawn place",
        &[("Ground", SpawnPlace::Ground), ("Orbit", SpawnPlace::Orbit)],
        move || place_now.spawn_place(),
        move |p| place_set.set_spawn_place(p),
      );
      let _ = place.set_attribute(
        "title",
        "Ground: on a runway below, on foot beside the shuttle. Orbit: going round above the air and the mountains, aboard",
      );
      let spawn = keyed_button("Spawn", "↵", move |_| on_confirm.confirm_spawn());
      html! {
        div
          class="pointer-events-none fixed inset-x-0 bottom-12 z-20 flex-col items-center"
          class:flex={ move || show.choosing_spawn() }
          class:hidden={ move || !hide.choosing_spawn() }
        {
          p
            class={ format!("{HINT_CARD} select-none whitespace-nowrap px-4 py-2 text-sm font-medium text-white") }
            class:"!border-rose-400/70"={ move || warn.spawn_blocked().is_some() }
          {
            span { { move || hint.spawn_blocked().map_or("Drag to fly over the planet", Unfit::reason).to_owned() } }
          }
          span class="pointer-events-auto flex items-center gap-3" {
            { back }
            span class="h-6 w-px bg-white/25" aria-hidden="true" {}
            span class="flex items-center gap-2" { { place } { key_chip("Tab") } }
            span class:"pointer-events-none opacity-40"={ move || blocked.spawn_blocked().is_some() } { { spawn } }
          }
        }
      }
    })
  }
}
