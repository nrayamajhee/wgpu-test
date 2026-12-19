//! Top-left navigation breadcrumb. See [`breadcrumb`].

use std::rc::Rc;

use fluid_macro::html;
use web_sys::Element;

use crate::ui::{AppMode, AppState};

/// Reactive top-left breadcrumb:
///
/// - `Main Menu / Create / Water | Land` (World Builder; `Main Menu` is a link
///   back to the main menu styled like the stage links, `Create` a small gray label, the active
///   stage is highlighted and the other is a link that switches to it)
///
/// Shown only in the World Builder (the pause menu has its own centered title).
pub fn breadcrumb(app_state: &Rc<AppState>) -> Element {
  let nav_show = app_state.clone();
  let nav_hide = app_state.clone();
  let on_menu = app_state.clone();
  let create_show = app_state.clone();
  let create_hide = app_state.clone();

  let visible = |app: &AppState| app.generating();

  // `Main Menu` is a link-style button styled like an inactive stage crumb,
  // overriding the frosted `button` base style.
  let menu_link = "pointer-events-auto border-0 bg-transparent p-0 text-[24px] font-bold tracking-tight text-white/55 backdrop-blur-none hover:bg-transparent hover:text-white focus:bg-transparent focus:text-white active:translate-y-0";
  let small_crumb = "text-[14px] font-semibold text-white/45";
  let small_separator = "text-[14px] text-white/30";
  let separator = "text-[24px] font-light text-white/35";

  html! {
    nav
      aria-label="Breadcrumb"
      class="select-none items-baseline gap-3"
      class:flex={ move || visible(&nav_show) }
      class:hidden={ move || !visible(&nav_hide) }
    {
      span
        class="items-baseline gap-2"
        class:flex={ move || create_show.generating() }
        class:hidden={ move || !create_hide.generating() }
      {
        button
          type="button"
          class={ menu_link }
          @click={ move |_| on_menu.open_menu() }
        {
          "Main Menu"
        }
        span class={ small_separator } { "/" }
        span class={ small_crumb } { "Create" }
        span class={ small_separator } { "/" }
        { stage_crumb(app_state, AppMode::Water) }
        span class={ separator } { "|" }
        { stage_crumb(app_state, AppMode::Terrain) }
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
      class="border-0 bg-transparent p-0 text-[24px] font-bold tracking-tight backdrop-blur-none hover:bg-transparent hover:text-white focus:bg-transparent focus:text-white active:translate-y-0"
      class:"pointer-events-none text-white"={ move || active.mode() == stage }
      class:"pointer-events-auto text-white/55"={ move || inactive.mode() != stage }
      aria-current={ move || if current.mode() == stage { "step" } else { "false" } }
      @click={ move |_| on_select.set_mode(stage) }
    {
      { label }
    }
  }
}
