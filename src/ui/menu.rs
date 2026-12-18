//! Unified main / pause menu overlay. See [`MainMenu`].

use std::rc::Rc;

use fluid::Context;
use fluid_macro::html;
use web_sys::Element;

use crate::ui::{
  button, icon_button, icons, link_button, reactive_button, AppState, WorldGeneratorState,
};

/// Main menu, styled like the World Builder: the planet stays visible behind a
/// light dim (the **Moksha** title sits top left in the breadcrumb) and a
/// left-aligned stack of actions fills the bottom-left corner:
///
/// - **Resume** — once a world is running.
/// - **Saved worlds** — a list of named worlds (water and land together), each
///   with a **Load** button that launches it without the builder and a
///   **Delete** button (when no world is running). The last launched world is
///   highlighted.
/// - **Create** — opens the World Builder; from a paused game it reopens the
///   builder on the current world's settings for editing and relaunch.
/// - **Fullscreen** toggle, **Docs** and **API Docs** — always available.
///
/// The same overlay doubles as the pause screen (the breadcrumb then reads
/// `Moksha / Paused`). Both docs links are relative (`docs/` for the mdBook and
/// `docs/api/` for rustdoc), built by `scripts/build-docs.nu`.
///
/// Shown while [`AppState::show_menu`] is true. Buttons only act on [`AppState`]
/// and [`WorldGeneratorState`]; the frame loop applies the resulting state.
pub struct MainMenu;

impl MainMenu {
  /// Builds the overlay element owned by `ctx`; append it to the DOM to display it.
  pub fn new(
    ctx: &Context,
    app_state: &Rc<AppState>,
    world_gen: &Rc<WorldGeneratorState>,
  ) -> Element {
    let show_app = app_state.clone();
    let hide_app = app_state.clone();
    let resume_show = app_state.clone();
    let resume_hide = app_state.clone();
    let on_resume = app_state.clone();
    let saved_show_app = app_state.clone();
    let saved_show_gen = world_gen.clone();
    let saved_hide_app = app_state.clone();
    let saved_hide_gen = world_gen.clone();
    let list_gen = world_gen.clone();
    let row_gen = world_gen.clone();
    let on_create = app_state.clone();
    let fs_label_app = app_state.clone();
    let on_fullscreen = app_state.clone();

    ctx.run(|| {
      html! {
        div
          class="fixed inset-0 z-10 bg-black/25"
          class:block={ move || show_app.show_menu() }
          class:hidden={ move || !hide_app.show_menu() }
        {
          div class="fixed bottom-5 left-5 flex w-60 flex-col gap-2.5 [&_.button]:text-left [&_button]:text-left" {
            span
              class:contents={ move || resume_show.world_ready() }
              class:hidden={ move || !resume_hide.world_ready() }
            {
              { button("Resume", move |_| on_resume.resume()) }
            }
            div
              class="panel-scroll pointer-events-auto mb-2.5 max-h-[240px] flex-col divide-y divide-white/10 overflow-y-auto rounded-[var(--radius-ui)] border-2 border-white/10 bg-white/20 px-3 backdrop-blur-[10px]"
              class:flex={ move || !saved_show_app.world_ready() && saved_show_gen.has_worlds() }
              class:hidden={ move || saved_hide_app.world_ready() || !saved_hide_gen.has_worlds() }
            {
              div class="py-2 text-xs font-semibold uppercase tracking-wide text-white/55" { "Saved Worlds" }
              for |list_gen, row_gen| name in list_gen.world_names(), key = name.clone() {
                { Self::world_row(&name, &row_gen) }
              }
            }
            { button("Create", move |_| on_create.create()) }
            { reactive_button(
              move || {
                if fs_label_app.fullscreen() {
                  "Exit Fullscreen".to_owned()
                } else {
                  "Fullscreen".to_owned()
                }
              },
              move |_| on_fullscreen.toggle_fullscreen(),
            ) }
            { link_button("Docs", "docs/") }
            { link_button("API Docs", "docs/api/") }
          }
        }
      }
    })
  }

  /// One saved world row: its name (highlighted when it was launched last),
  /// a **Load** icon button that launches it, and a **Delete** icon button.
  fn world_row(name: &str, world_gen: &Rc<WorldGeneratorState>) -> Element {
    let last_gen = world_gen.clone();
    let other_gen = world_gen.clone();
    let on_load = world_gen.clone();
    let on_delete = world_gen.clone();
    let delete_name = name.to_owned();
    let (last_name, other_name, load_name) = (name.to_owned(), name.to_owned(), name.to_owned());
    let label = name.to_owned();
    html! {
      div class="flex items-center gap-2 py-2" {
        span
          class="flex-1 truncate text-sm"
          class:"font-semibold text-white"={ move || last_gen.last_world().as_deref() == Some(last_name.as_str()) }
          class:"text-white/80"={ move || other_gen.last_world().as_deref() != Some(other_name.as_str()) }
        {
          { label }
        }
        { icon_button(icons::LOAD, "Load", move |_| { on_load.launch_world(&load_name); }) }
        { icon_button(icons::DELETE, "Delete", move |_| { on_delete.delete_world(&delete_name); }) }
      }
    }
  }
}
