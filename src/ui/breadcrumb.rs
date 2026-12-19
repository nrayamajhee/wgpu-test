//! Top-left navigation breadcrumb. See [`breadcrumb`].

use std::rc::Rc;

use fluid_macro::html;
use web_sys::Element;

use crate::ui::AppState;

/// Reactive top-left breadcrumb: `Main Menu / Create` in the World Builder
/// (`Main Menu` is a link back to the main menu; `Create` is the current page).
///
/// Shown only in the World Builder (the pause menu has its own centered title).
pub fn breadcrumb(app_state: &Rc<AppState>) -> Element {
  let nav_show = app_state.clone();
  let nav_hide = app_state.clone();
  let on_menu = app_state.clone();

  // `Main Menu` is a link-style button, overriding the frosted `button` base style.
  let menu_link = "pointer-events-auto border-0 bg-transparent p-0 text-[24px] font-bold tracking-tight text-white/55 backdrop-blur-none hover:bg-transparent hover:text-white focus:bg-transparent focus:text-white active:translate-y-0";
  let separator = "text-[24px] font-light text-white/35";
  let current = "text-[24px] font-bold tracking-tight text-white";

  html! {
    nav
      aria-label="Breadcrumb"
      class="select-none items-baseline gap-3"
      class:flex={ move || nav_show.generating() }
      class:hidden={ move || !nav_hide.generating() }
    {
      button
        type="button"
        class={ menu_link }
        @click={ move |_| on_menu.open_menu() }
      {
        "Main Menu"
      }
      span class={ separator } { "/" }
      span class={ current } aria-current="page" { "Create" }
    }
  }
}
