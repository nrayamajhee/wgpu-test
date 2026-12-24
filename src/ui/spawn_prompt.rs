//! Launch-time spawn point prompt. See [`SpawnPrompt`].

use std::rc::Rc;

use fluid::Context;
use fluid_macro::html;
use web_sys::Element;

use crate::ui::{key_chip, keyed_button, toggle, AppState, SpawnPlace, HINT_CARD};

/// Prompt shown while choosing where to spawn ([`AppState::choosing_spawn`]), in two
/// steps: placing the runway, then picking where to start from
/// ([`SpawnPlace`], or Tab). A hint at the top says what to do, or why the runway
/// can't go there; at the bottom are **Back** (or Escape), and past a divider what
/// goes on (or Enter), with their keys on them, and for the runway, those that turn it. They're there because the
/// mouse isn't captured by the player controls yet.
pub struct SpawnPrompt;

impl SpawnPrompt {
  /// Builds the prompt element owned by `ctx`; append it to the DOM to display it.
  pub fn new(ctx: &Context, app_state: &Rc<AppState>) -> Element {
    let show = app_state.clone();
    let hide = app_state.clone();
    let (on_place, on_confirm) = (app_state.clone(), app_state.clone());
    let on_back = app_state.clone();
    let (place_now, place_set) = (app_state.clone(), app_state.clone());
    let (hint, warn, blocked) = (app_state.clone(), app_state.clone(), app_state.clone());
    let placed = || {
      let app_state = app_state.clone();
      move || app_state.runway_placed()
    };
    let (first, second, unplaced, picking, turnable) = (placed(), placed(), placed(), placed(), placed());
    ctx.run(|| {
      let back = keyed_button("Back", "Esc", move |_| on_back.back_from_spawn());
      let place = toggle(
        "Spawn place",
        &SpawnPlace::ALL.map(|place| (place.label(), place)),
        move || place_now.spawn_place(),
        move |p| place_set.set_spawn_place(p),
      );
      let _ = place.set_attribute(
        "title",
        "Hangar: on foot, the car beside the shuttle. Runway: aboard, ready to take off, the car stowed. Orbit: aboard, going round above the air and the mountains, the car stowed",
      );
      let place_runway = keyed_button("Place runway", "↵", move |_| on_place.confirm_spawn());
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
            span {
              {
                move || match hint.spawn_blocked() {
                  Some(why) => why.reason(),
                  None if hint.runway_placed() => "Runway placed. Choose where to start",
                  None => "Drag to find a place for the runway",
                }
                .to_owned()
              }
            }
          }
          span class="pointer-events-auto flex items-center gap-3" {
            { back }
            span class="h-6 w-px bg-white/25" aria-hidden="true" {}
            span
              class="select-none text-sm font-medium text-white/90"
              title="Hold R to turn the runway clockwise, or Shift and R to turn it the other way"
              class:hidden={ move || turnable() }
            {
              "Turn" { key_chip("R") } { key_chip("⇧R") }
            }
            span class:hidden={ move || first() } class:"pointer-events-none opacity-40"={ move || blocked.spawn_blocked().is_some() } { { place_runway } }
            span class="items-center gap-2" class:flex={ move || second() } class:hidden={ move || !unplaced() } { { place } { key_chip("Tab") } }
            span class:hidden={ move || !picking() } { { spawn } }
          }
        }
      }
    })
  }
}
