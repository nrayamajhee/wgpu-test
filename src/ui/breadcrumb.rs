//! Top-left navigation breadcrumb. See [`breadcrumb`].

use std::rc::Rc;

use fluid_macro::html;
use web_sys::Element;

use crate::ui::{AppMode, AppState};

/// Reactive top-left breadcrumb rooted at the **Moksha** game title:
///
/// - `Moksha` on the main menu (the title alone)
/// - `Moksha / Create / Water | Land` (World Builder; the active stage is
///   highlighted and the other is a link that switches to it)
/// - `Moksha / Paused` (paused gameplay)
///
/// Outside the main menu, clicking `Moksha` returns to it. Hidden during active
/// (unpaused) gameplay.
pub fn breadcrumb(app_state: &Rc<AppState>) -> Element {
  let nav_show = app_state.clone();
  let nav_hide = app_state.clone();
  let root_link = app_state.clone();
  let root_current = app_state.clone();
  let on_menu = app_state.clone();
  let create_show = app_state.clone();
  let create_hide = app_state.clone();
  let paused_show = app_state.clone();
  let paused_hide = app_state.clone();

  let visible = |app: &AppState| app.mode() != AppMode::Game || app.paused();

  // The root crumb is a link-style button overriding the frosted `button` base style.
  let crumb_link = "border-0 bg-transparent p-0 text-3xl font-bold tracking-tight backdrop-blur-none hover:bg-transparent hover:text-white focus:bg-transparent focus:text-white active:translate-y-0";
  let crumb_current = "text-3xl font-bold tracking-tight text-white";
  let separator = "text-3xl font-light text-white/35";

  html! {
    nav
      aria-label="Breadcrumb"
      class="select-none items-baseline gap-3"
      class:flex={ move || visible(&nav_show) }
      class:hidden={ move || !visible(&nav_hide) }
    {
      button
        type="button"
        class={ crumb_link }
        class:"pointer-events-auto text-white/55"={ move || root_link.mode() != AppMode::Menu }
        class:"pointer-events-none text-white"={ move || root_current.mode() == AppMode::Menu }
        @click={ move |_| on_menu.open_menu() }
      {
        "Moksha"
      }
      span
        class="items-baseline gap-3"
        class:flex={ move || create_show.generating() }
        class:hidden={ move || !create_hide.generating() }
      {
        span class={ separator } { "/" }
        span class={ crumb_current } { "Create" }
        span class={ separator } { "/" }
        { stage_crumb(app_state, AppMode::Water) }
        span class={ separator } { "|" }
        { stage_crumb(app_state, AppMode::Terrain) }
      }
      span
        class="items-baseline gap-3"
        class:flex={ move || paused_show.game_paused() }
        class:hidden={ move || !paused_hide.game_paused() }
      {
        span class={ separator } { "/" }
        span class={ crumb_current } { "Paused" }
      }
    }
  }
}

/// One **Water** / **Land** World Builder stage crumb: highlighted while active,
/// otherwise a dimmed link that switches to that stage.
fn stage_crumb(app_state: &Rc<AppState>, stage: AppMode) -> Element {
  let label = stage.create_stage_label().unwrap_or_default();
  let active = app_state.clone();
  let inactive = app_state.clone();
  let current = app_state.clone();
  let on_select = app_state.clone();
  html! {
    button
      type="button"
      class="border-0 bg-transparent p-0 text-3xl font-bold tracking-tight backdrop-blur-none hover:bg-transparent hover:text-white focus:bg-transparent focus:text-white active:translate-y-0"
      class:"pointer-events-none text-white"={ move || active.mode() == stage }
      class:"pointer-events-auto text-white/55"={ move || inactive.mode() != stage }
      aria-current={ move || if current.mode() == stage { "step" } else { "false" } }
      @click={ move |_| on_select.set_mode(stage) }
    {
      { label }
    }
  }
}
