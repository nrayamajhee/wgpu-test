//! Unified main / pause menu overlay. See [`MainMenu`].

use std::rc::Rc;

use fluid::{listen, Context, ListenerOptions};
use gloo_utils::{body, window};
use fluid_macro::html;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlInputElement, KeyboardEvent};

use crate::renderer::{Detail, Frost, Graded, Level, Quality, Viewport};
use crate::ui::components::HINT_LOOK;
use crate::ui::{
  button, confirm, keyed_button, toggle, icon_button, icons, labeled_icon_button, link_button, more_menu, yield_frame, AppState, Confirm, Look, Panels, Side,
  key_chip, GameSaves, LoadingState, MenuItem, Units, WorldGeneratorState, HINT_CARD,
};

/// Active page inside [`MainMenu`] (`Save` and `Load` only show while a world
/// is running).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
  Main,
  Save,
  Load,
  Settings,
}

/// Main menu, styled like the World Builder: the planet stays visible behind a
/// light dim and one centered vertical stack holds every action:
///
/// - **Resume** (`P`) — once a world is running.
/// - **Save** — once a world is running: a list of saved games ([`GameSaves`]),
///   and **New**, which opens a row atop it to save as a new one (offering a
///   fresh `game-…` name). Each row saves over that game: at once for the
///   running game's own save (marked **Current**), after asking for any other.
///   Shows a brief **Saved as …** notice.
/// - **Load** — once a world is running: the saved games without the **⋮**
///   (**Edit** / **Delete**) menu; loading asks first, as the running game's
///   unsaved progress is lost.
/// - **Saved games** — when no world is running: the saved games, latest first,
///   each with its world and save timestamp, a **Load** button, and a **⋮**
///   menu with **Edit** (opens its world in the World Builder) and **Delete**
///   (asks first). Saved worlds belong to the World Builder.
/// - **Create** — when no world is running: opens the World Builder.
/// - **Settings** — always: the game camera's **Field of View** (degrees
///   across, with the full-frame lens equivalent: 20 mm by default),
///   **Units** ([`Units`], imperial by default), and the graphics settings ([`Quality`]). With it open
///   while paused, the world behind is drawn live and unblurred. Kept in
///   saved games ([`Settings`](crate::game::Settings)); a reload starts from the defaults.
/// - **Main Menu** — once a world is running: leaves it for the main menu
///   (asking first, as unsaved progress is lost).
/// - **Book** (`docs/`, the mdBook) and **Docs** (`docs/api/`, rustdoc), built
///   by `scripts/build-docs.nu`.
///
/// **Save** and **Load** open in place of the main stack, with **Back**, and
/// **Settings** at both sides, with the breadcrumb to go back by. The same overlay doubles as the pause screen with a centered top
/// breadcrumb (**Paused** or `Pause / …`). Its root also renders the brief
/// bottom-center **FOV** toast after `Cmd`/`Ctrl` + scroll and the **"Click to
/// play"** prompt ([`AppState::await_click`]), and registers the global `P`
/// and `Escape` pause-menu shortcuts.
///
/// Shown while [`AppState::show_menu`] is true. Buttons only act on
/// [`AppState`], [`WorldGeneratorState`], and [`GameSaves`]; the frame loop
/// applies the resulting state.
pub struct MainMenu;

/// A row of the **Settings**: its name and its `control`.
fn setting(name: &'static str, control: Element) -> Element {
  html! {
    div class="flex flex-col gap-1.5 py-3" {
      span class="text-sm text-white/90" { { name } }
      { control }
    }
  }
}

/// A [`toggle`] for one part of the [`Quality`].
fn quality_toggle<T: Copy + PartialEq + 'static>(
  app: &Rc<AppState>,
  label: &str,
  options: &[(&str, T)],
  get: impl Fn(&Quality) -> T + 'static,
  set: impl Fn(&mut Quality, T) + 'static,
) -> Element {
  let (now, app) = (app.clone(), app.clone());
  toggle(label, options, move || get(&now.quality()), move |value| {
    let mut quality = app.quality();
    set(&mut quality, value);
    app.set_quality(quality);
  })
}

/// A [`Graded`] `part` of the [`Quality`]: its level, and under it what that comes
/// to, headed `details`, which folds away. Changing any of it makes the level **Custom**.
fn graded<T: Graded>(app: &Rc<AppState>, name: &'static str, details: &'static str, part: fn(&mut Quality) -> &mut T) -> Element {
  let level = quality_toggle(app, name, T::LEVELS, move |q| part(&mut q.clone()).level(), move |q, level| {
    let part = part(q);
    *part = part.at(level);
  });
  let sliders: Vec<Element> = T::DETAILS.iter().map(|detail| detail_slider(app, name, part, detail)).collect();
  let app = app.clone();
  folding(name, level, details, move || part(&mut app.quality()).on(), sliders)
}

/// A [`setting`], and under it, while `shown`, its `rows`, headed `details`, which fold away.
fn folding(name: &'static str, control: Element, details: &'static str, shown: impl Fn() -> bool + 'static, rows: Vec<Element>) -> Element {
  let chevron = html! {
    span class="-rotate-90 text-white/60 transition-transform group-open/details:rotate-0" {}
  };
  chevron.set_inner_html(icons::CHEVRON);
  html! {
    div class="flex flex-col" {
      { setting(name, control) }
      details open={ true } class="group/details mb-2" class:hidden={ move || !shown() } {
        summary class="flex cursor-pointer list-none select-none items-center justify-between py-1.5 text-sm text-white/90 [&::-webkit-details-marker]:hidden" {
          span { { details } }
          { chevron }
        }
        { rows }
      }
    }
  }
}

/// The **Frosted Glass** settings: the [`Frost`]'s switch, and under it one for each
/// of its sections, which fold away.
fn frosted(app: &Rc<AppState>) -> Element {
  const ON_OFF: [(&str, bool); 2] = [("On", true), ("Off", false)];
  let switch = quality_toggle(app, "Frosted glass", &ON_OFF, |q| q.frost.on, |q, on| q.frost.on = on);
  let sections: Vec<Element> = Frost::SECTIONS
    .iter()
    .map(|section| {
      let label = format!("Frosted glass: {}", section.name);
      let field = section.field;
      let switch = quality_toggle(app, &label, &ON_OFF, move |q| *field(&mut q.frost.clone()), move |q, on| *field(&mut q.frost) = on);
      html! {
        div class="flex items-center justify-between gap-2 py-1.5 text-sm text-white/90" title={ section.about } {
          span { { section.name } }
          div class="w-24 shrink-0" { { switch } }
        }
      }
    })
    .collect();
  let app = app.clone();
  folding("Frosted Glass", switch, "Frosted Glass Detail", move || app.quality().frost.on, sections)
}

/// A slider and a number box for one `detail` of a [`graded`] part.
fn detail_slider<T: Graded>(
  app: &Rc<AppState>,
  of: &'static str,
  part: fn(&mut Quality) -> &mut T,
  detail: &'static Detail<T>,
) -> Element {
  let (least, most, step) = detail.range;
  let now = {
    let app = app.clone();
    Rc::new(move || format!("{}", detail.get(*part(&mut app.quality()))))
  };
  let (in_box, on_slider) = (now.clone(), now);
  let change = {
    let app = app.clone();
    Rc::new(move |e: web_sys::Event| {
      let Some(input) = e.target().and_then(|t| t.dyn_into::<HtmlInputElement>().ok()) else { return };
      let mut quality = app.quality();
      let part = part(&mut quality);
      let now = detail.get(*part);
      let value = detail.fit(input.value().parse().unwrap_or(f64::NAN), now);
      if value != now {
        *part = part.at(Level::Custom);
        *(detail.field)(part) = value;
        app.set_quality(quality);
      }
      // What was typed may not be what it came to.
      input.set_value(&format!("{value}"));
    })
  };
  let (typed, slid) = (change.clone(), change);
  html! {
    div class="flex flex-col gap-1.5 py-2" title={ detail.about } {
      div class="flex items-center justify-between text-sm text-white/90" {
        span { { detail.name } }
        // Read when done typing: halfway to 1024 is 10.
        input
          type="number"
          aria-label={ format!("{of}: {} value", detail.name) }
          min={ least }
          max={ most }
          step={ step }
          class="w-20 rounded-[var(--radius-ui)] border-2 border-white/15 bg-black/30 px-2 py-0.5 text-right text-sm tabular-nums text-white focus:border-white/30 focus:outline-none"
          prop:value={ move || in_box() }
          @change={ move |e: web_sys::Event| typed(e) }
        {}
      }
      input
        type="range"
        aria-label={ format!("{of}: {}", detail.name) }
        min={ least }
        max={ most }
        step={ step }
        prop:value={ move || on_slider() }
        @input={ move |e: web_sys::Event| slid(e) }
      {}
    }
  }
}

/// What a saved game row needs to load its game.
struct Loader {
  games: Rc<GameSaves>,
  world_gen: Rc<WorldGeneratorState>,
  app_state: Rc<AppState>,
  loading: Rc<LoadingState>,
  view: Rc<fluid::Signal<View>>,
  /// A game is loading: the menu hides until the launch takes over.
  busy: Rc<fluid::Signal<bool>>,
}

impl Loader {
  /// Loads the saved game `name`: hides the menu and shows the loading
  /// screen at once, lets it paint, then starts the load (whose first steps
  /// tear down a running world and rebuild the planet, and keep the page
  /// busy). Captures the pointer (from the click), so the game runs, not
  /// paused, once it lands.
  fn load(self: &Rc<Self>, name: &str) {
    self.app_state.capture_pointer();
    self.view.set(View::Main);
    self.busy.set(true);
    self.loading.set_status("Loading Game");
    let (this, name) = (self.clone(), name.to_owned());
    wasm_bindgen_futures::spawn_local(async move {
      // Animation callbacks run before the paint: the second frame's come
      // after the first one's paint.
      yield_frame().await;
      yield_frame().await;
      if !this.games.load(&name, &this.world_gen) {
        this.busy.set(false);
        this.loading.finish();
      }
    });
  }
}

impl MainMenu {
  /// Builds the menu, owned by `ctx`.
  pub fn new(
    ctx: &Context,
    app_state: &Rc<AppState>,
    world_gen: &Rc<WorldGeneratorState>,
    games: &Rc<GameSaves>,
    loading: &Rc<LoadingState>,
  ) -> Element {
    let view = ctx.create_signal(View::Main);
    let busy = ctx.create_signal(false);
    let loader = Rc::new(Loader {
      games: games.clone(),
      world_gen: world_gen.clone(),
      app_state: app_state.clone(),
      loading: loading.clone(),
      view: view.clone(),
      busy: busy.clone(),
    });
    // The launch hides the menu from here on.
    {
      let (app, busy) = (app_state.clone(), busy.clone());
      ctx.run(|| {
        fluid::create_effect(move || {
          if app.launching() {
            busy.set_if_changed(false);
          }
        })
      });
    }
    // P pauses, letting the pointer go, and paused, from any of the menu's
    // pages or "Click to play", resumes, capturing it again (a key press is a
    // gesture that may). Not while typing a name, nor with a dialog open (it
    // takes the keys).
    {
      let (app, view, games) = (app_state.clone(), view.clone(), games.clone());
      ctx.run(|| {
        listen::<KeyboardEvent>(&window(), "keydown", ListenerOptions::new(), move |e| {
          let typing = e.target().is_some_and(|t| t.dyn_ref::<HtmlInputElement>().is_some());
          if e.key() == "Escape" {
            Self::on_escape(&app, &view, &games, &e);
            return;
          }
          if e.code() != "KeyP" || e.repeat() || e.default_prevented() || typing {
            return;
          }
          if app.mode() != crate::ui::AppMode::Game || !app.world_ready() || app.launching() || app.choosing_spawn() {
            return;
          }
          if !app.paused() {
            app.pause();
          } else {
            games.clear_last_saved();
            view.set(View::Main);
            app.resume();
          }
        })
        .owned();
      });
    }
    let (show_app, hide_app, blur_app) = (app_state.clone(), app_state.clone(), app_state.clone());
    let (blur_view, dim_app, dim_view) = (view.clone(), app_state.clone(), view.clone());
    // On the Settings page the world behind is drawn live (see
    // `AppState::settings_open`), clear, to show what the settings change.
    {
      let (app, view) = (app_state.clone(), view.clone());
      ctx.run(|| {
        fluid::create_effect(move || {
          let open = view.value() == View::Settings && app.show_menu();
          app.set_settings_open(open);
        })
      });
    }
    {
      let app = app_state.clone();
      ctx.run(|| {
        fluid::create_effect(move || {
          let frost = app.quality().frost;
          for section in &Frost::SECTIONS {
            let _ = body().class_list().toggle_with_force(section.off_class, !frost.blurs(section));
          }
        })
      });
    }
    let (show_busy, hide_busy) = (busy.clone(), busy.clone());
    let (paused_show, paused_hide) = (app_state.clone(), app_state.clone());
    let (crumb_show, crumb_hide) = ((app_state.clone(), view.clone()), (app_state.clone(), view.clone()));
    // Which stack shows: the main one, Settings, or Save or Load with a world
    // running.
    let shows = |want: View| {
      let (app, view) = (app_state.clone(), view.clone());
      move || {
        let at = view.value();
        let at = if app.world_ready() || at == View::Settings { at } else { View::Main };
        at == want
      }
    };
    let (main_show, main_hide) = (shows(View::Main), shows(View::Main));
    let (save_show, save_hide) = (shows(View::Save), shows(View::Save));
    let (load_show, load_hide) = (shows(View::Load), shows(View::Load));
    let (settings_show, settings_hide) = (shows(View::Settings), shows(View::Settings));
    let open_settings = view.clone();
    let (ready_show, ready_hide) = (app_state.clone(), app_state.clone());

    let (on_resume, resume_games, resume_view) = (app_state.clone(), games.clone(), view.clone());
    let (open_save, open_save_games) = (view.clone(), games.clone());
    let open_load = view.clone();
    let (on_create, create_view) = (app_state.clone(), view.clone());
    let (create_show, create_hide) = (app_state.clone(), app_state.clone());
    let (leave_show, leave_hide) = (app_state.clone(), app_state.clone());
    let (on_leave, leave_view) = (app_state.clone(), view.clone());
    let (list_show_app, list_show_games) = (app_state.clone(), games.clone());
    let (list_hide_app, list_hide_games) = (app_state.clone(), games.clone());
    let list_games = games.clone();
    let row_games = loader.clone();
    let save_view = Self::save_view(games, &view, ctx.create_signal(false));
    let load_view = Self::load_view(&loader);
    let shown = app_state.clone();
    let panels = Panels::new(ctx, move || shown.settings_open());
    let settings_view = Self::settings_view(app_state, &panels);

    let (fov_show, fov_hide, fov_text) = (app_state.clone(), app_state.clone(), app_state.clone());
    let (click_show, click_hide, click_wait, click_hidden) = (app_state.clone(), app_state.clone(), app_state.clone(), app_state.clone());
    ctx.run(|| {
      html! {
      div class="contents" {
        // The field of view, for a moment after Cmd or Ctrl + scroll changed it.
        p
          role="status"
          class={ format!("{HINT_LOOK} pointer-events-none fixed bottom-4 left-1/2 z-20 -translate-x-1/2 select-none items-center gap-2 whitespace-nowrap px-3 py-1.5 text-sm font-medium tabular-nums text-white") }
          class:flex={ move || fov_show.fov_shown() && fov_show.mode() == crate::ui::AppMode::Game }
          class:hidden={ move || !(fov_hide.fov_shown() && fov_hide.mode() == crate::ui::AppMode::Game) }
        {
          span class="text-white/60" { "FOV" }
          span { { move || {
            let (w, h) = fov_text.size();
            let aspect = w.max(1) as f64 / h.max(1) as f64;
            let mm = fov_text.lens();
            format!("{:.0}° · {mm:.0} mm", Viewport::lens_fov_across(mm, aspect).to_degrees())
          } } }
        }
        // Resumed by Escape, which can't capture the pointer: the game waits,
        // still paused, for a click on the world.
        p
          role="status"
          class={ format!("{HINT_CARD} pointer-events-none select-none items-center gap-2 whitespace-nowrap px-4 py-2 text-sm font-medium text-white") }
          class:flex={ move || click_show.awaiting_click() }
          class:hidden={ move || !click_hide.awaiting_click() }
        {
          span class="flex items-center gap-1 text-white/70" { { key_chip("Esc") } "menu" }
          span class="text-white/55" { "·" }
          // Until the browser allows the pointer again, how long to wait. Its
          // room is kept while hidden, so the card keeps its width.
          span {
            "Click to play"
            span class="tabular-nums" class:invisible={ move || click_hidden.grab_wait() == 0 } {
              { move || format!(" in {:.1} s", click_wait.grab_wait().max(1) as f32 / 10.) }
            }
          }
        }
        div
          class="fixed inset-0 z-[25] place-items-center"
          // Paused, the game behind blurs, as behind a dialog: the flight
          // panel and the notes (z-20) too, not the top bar (z-30). Not on
          // the Settings page, which shows what it changes.
          class:"bg-black/25"={ move || dim_view.value() != View::Settings || !dim_app.world_ready() }
          class:frost-pause={ move || blur_app.paused() && blur_view.value() != View::Settings }
          class:grid={ move || show_app.show_menu() && !show_busy.value() }
          class:hidden={ move || !hide_app.show_menu() || hide_busy.value() }
        {
          // Pause title, top center on the top bar's row: a breadcrumb back
          // from Save, Load, or Settings.
          div
            class="pointer-events-none fixed inset-x-0 top-0 h-16 items-center justify-center"
            class:flex={ move || paused_show.game_paused() }
            class:hidden={ move || !paused_hide.game_paused() }
          {
            { Self::crumbs(&view, "Pause") }
          }
          // From the main menu, where the World Builder's is.
          div
            class="pointer-events-none fixed left-5 top-0 h-16 items-center"
            class:flex={ move || !crumb_show.0.world_ready() && crumb_show.1.value() == View::Settings }
            class:hidden={ move || crumb_hide.0.world_ready() || crumb_hide.1.value() != View::Settings }
          {
            { Self::crumbs(&view, "Main Menu") }
          }
          div
            class="flex-col items-center gap-2.5 [&>button]:w-40 [&>span>button]:w-40 [&>.button]:w-40"
            class:flex={ move || main_show() }
            class:hidden={ move || !main_hide() }
          {
            span
              class:contents={ move || ready_show.world_ready() }
              class:hidden={ move || !ready_hide.world_ready() }
            {
              { keyed_button("Resume", "P", move |_| {
                resume_games.clear_last_saved();
                resume_view.set(View::Main);
                on_resume.resume();
              }) }
              { button("Save", move |_| {
                open_save_games.clear_last_saved();
                open_save.set(View::Save);
              }) }
              { button("Load", move |_| open_load.set(View::Load)) }
            }
            div
              class="panel-scroll pointer-events-auto mb-2.5 max-h-[240px] w-72 flex-col divide-y-2 divide-white/10 overflow-y-auto rounded-[var(--radius-ui)] border-2 border-white/10 bg-black/35 px-3 frost-menu"
              class:flex={ move || !list_show_app.world_ready() && list_show_games.has_games() }
              class:hidden={ move || list_hide_app.world_ready() || !list_hide_games.has_games() }
            {
              div class="py-2 text-xs font-semibold uppercase tracking-wide text-white/55" { "Saved Games" }
              for |list_games, row_games| name in list_games.names(), key = name.clone() {
                { Self::game_row(&name, &row_games, true) }
              }
            }
            span
              class:contents={ move || !create_hide.world_ready() }
              class:hidden={ move || create_show.world_ready() }
            {
              { button("Create", move |_| {
                create_view.set(View::Main);
                on_create.create();
              }) }
            }
            { button("Settings", move |_| open_settings.set(View::Settings)) }
            div class="my-6 h-px w-40 bg-white/20" {}
            span
              class:contents={ move || leave_show.world_ready() }
              class:hidden={ move || !leave_hide.world_ready() }
            {
              { button("Main Menu", move |_| {
                let (app, view) = (on_leave.clone(), leave_view.clone());
                confirm(Confirm {
                  title: "Leave game".to_owned(),
                  subject: "Back to the main menu".to_owned(),
                  message: "Anything not saved in the running game is lost.".to_owned(),
                  confirm: "Leave",
                  danger: true,
                  on_confirm: Box::new(move || {
                    view.set(View::Main);
                    app.leave_game();
                  }),
                });
              }) }
            }
            { link_button("Book", "docs/") }
            { link_button("Docs", "docs/api/") }
          }
          div
            class:contents={ move || save_show() }
            class:hidden={ move || !save_hide() }
          {
            { save_view }
          }
          div
            class:contents={ move || load_show() }
            class:hidden={ move || !load_hide() }
          {
            { load_view }
          }
          div
            class:contents={ move || settings_show() }
            class:hidden={ move || !settings_hide() }
          {
            { settings_view }
          }
        }
      }
      }
    })
  }

  /// Handles `Escape` when it reaches the page (the browser consumes it while
  /// pointer lock or fullscreen is active, which pauses instead): playing
  /// without pointer lock, pauses; paused, returns to the main pause page from
  /// Save, Load, Settings, or "Click to play"; on the main pause page, enters
  /// "Click to play" ([`AppState::await_click`]) unless just paused. On the
  /// main menu, returns to the main page (e.g. from Settings). A dialog, a
  /// **⋮** menu, or an active text input consumes `Escape` first.
  fn on_escape(app: &AppState, view: &fluid::Signal<View>, games: &GameSaves, e: &KeyboardEvent) {
    if e.repeat() || e.default_prevented() {
      return;
    }
    // On the main menu itself: back to the main page (e.g. from Settings).
    if app.mode() == crate::ui::AppMode::Menu {
      if view.value() != View::Main {
        view.set(View::Main);
      }
      return;
    }
    if app.mode() != crate::ui::AppMode::Game || !app.world_ready() || app.launching() || app.choosing_spawn() {
      return;
    }
    if app.awaiting_click() {
      app.stop_awaiting_click();
    } else if !app.paused() {
      app.pause();
    } else if view.value() != View::Main {
      view.set(View::Main);
    } else if !app.just_paused() {
      games.clear_last_saved();
      app.await_click();
    }
  }

  /// Pause header breadcrumb: **Paused**, or `Pause / Save Game`,
  /// `Pause / Load Game`, or `Pause / Settings`, with **Pause** (`root`) linking back
  /// (styled like the World Builder breadcrumb).
  fn crumbs(view: &Rc<fluid::Signal<View>>, root: &'static str) -> Element {
    let link = "pointer-events-auto border-0 bg-transparent p-0 text-[24px] font-bold tracking-tight text-white/55 backdrop-blur-none hover:bg-transparent hover:text-white focus:bg-transparent focus:text-white active:translate-y-0";
    let separator = "text-[24px] font-light text-white/35";
    let current = "text-[24px] font-bold tracking-tight text-white";
    let (main_show, main_hide) = (view.clone(), view.clone());
    let (sub_show, sub_hide, back, page) = (view.clone(), view.clone(), view.clone(), view.clone());
    html! {
      nav aria-label="Breadcrumb" class="flex select-none items-baseline gap-3" {
        span
          class={ current }
          class:inline={ move || main_show.value() == View::Main }
          class:hidden={ move || main_hide.value() != View::Main }
        {
          "Paused"
        }
        span
          class="items-baseline gap-3"
          class:flex={ move || sub_show.value() != View::Main }
          class:hidden={ move || sub_hide.value() == View::Main }
        {
          button type="button" class={ link } @click={ move |_| back.set(View::Main) } { { root } }
          span class={ separator } { "/" }
          span class={ current } aria-current="page" {
            { move || match page.value() {
              View::Save => "Save Game",
              View::Load => "Load Game",
              _ => "Settings",
            } }
          }
        }
      }
    }
  }

  /// How long the **Saved as** notice stays up (ms).
  const SAVED_MS: u32 = 2500;
  /// Shared Tailwind classes for a divided card of rows in the **Save** and
  /// **Load** views.
  const CARD: &'static str = "panel-scroll pointer-events-auto flex max-h-[min(420px,60vh)] w-80 flex-col divide-y-2 divide-white/10 overflow-y-auto rounded-[var(--radius-ui)] border-2 border-white/10 bg-black/35 px-3 frost-menu";

  /// The **Save** view: **New**, which opens a card in its place to name a
  /// new save (offering a fresh name) with **Save**, the saved games to save
  /// over, what it last saved as, and **Back**.
  fn save_view(games: &Rc<GameSaves>, view: &Rc<fluid::Signal<View>>, adding: Rc<fluid::Signal<bool>>) -> Element {
    let input_el = html! {
      input
        type="text"
        placeholder="New save name"
        aria-label="New save name"
        spellcheck="false"
        class="min-w-0 flex-1 rounded-[var(--radius-ui)] border-2 border-white/15 bg-black/30 px-2 py-1 text-sm text-white focus:border-white/30 focus:outline-none"
      {}
    };
    let Ok(input) = input_el.clone().dyn_into::<HtmlInputElement>() else {
      return input_el;
    };
    // The new save's row shows after **New**, until it saves or closes.
    {
      let (adding, view) = (adding.clone(), view.clone());
      fluid::create_effect(move || {
        if view.value() != View::Save {
          adding.set_if_changed(false);
        }
      });
    }
    let open_new = {
      let (input, games, adding) = (input.clone(), games.clone(), adding.clone());
      move |_| {
        adding.set(true);
        games.clear_last_saved();
        // A fresh name, focused and selected to type over (once shown).
        input.set_value(&games.fresh_name());
        let input = input.clone();
        gloo_timers::callback::Timeout::new(0, move || {
          let _ = input.focus();
          input.select();
        })
        .forget();
      }
    };
    let save_new = {
      let (input, games, adding) = (input.clone(), games.clone(), adding.clone());
      Rc::new(move || {
        games.save_as(&input.value());
        adding.set(false);
      })
    };
    {
      let (save_new, adding) = (save_new.clone(), adding.clone());
      listen::<KeyboardEvent>(&input_el, "keydown", ListenerOptions::new(), move |e| match e.key().as_str() {
        "Enter" => save_new(),
        // Closes the row, and only that (the pause menu's Escape skips it).
        "Escape" => {
          adding.set(false);
          e.prevent_default();
        }
        _ => {}
      })
      .owned();
    }
    let (row_show, row_hide) = (adding.clone(), adding.clone());
    let cancel_new = adding.clone();
    let (new_show, new_hide) = (adding.clone(), adding.clone());
    let (empty_show, empty_hide) = (games.clone(), games.clone());
    let (status_show, status_hide, status_text) = (games.clone(), games.clone(), games.clone());
    // The notice goes after a while, as the stall note does; a later save
    // starts it over.
    {
      let (games, shown) = (games.clone(), Rc::new(std::cell::Cell::new(0u32)));
      fluid::create_effect(move || {
        if games.last_saved().is_none() {
          return;
        }
        let this = shown.get() + 1;
        shown.set(this);
        let (games, shown) = (games.clone(), shown.clone());
        gloo_timers::callback::Timeout::new(Self::SAVED_MS, move || {
          if shown.get() == this {
            games.clear_last_saved();
          }
        })
        .forget();
      });
    }
    let (list_games, row_games) = (games.clone(), games.clone());
    let back = view.clone();
    html! {
      div class="flex flex-col items-center gap-2.5 [&>button]:w-40 [&>span>button]:w-40" {
      span
        class:contents={ move || !new_show.value() }
        class:hidden={ move || new_hide.value() }
      {
        { button("New", open_new) }
      }
      // The new save's name, a card of its own in New's place.
      div
        class="pointer-events-auto w-80 items-center gap-2 rounded-[var(--radius-ui)] border-2 border-white/10 bg-black/35 px-3 py-2 frost-menu"
        class:flex={ move || row_show.value() }
        class:hidden={ move || !row_hide.value() }
      {
        { input_el }
        { labeled_icon_button(icons::SAVE, "Save", move |_| save_new()) }
        { icon_button(icons::CANCEL, "Cancel", move |_| cancel_new.set(false)) }
      }
      div class={ Self::CARD } {
        div
          class="py-3 text-sm text-white/60"
          class:block={ move || !empty_show.has_games() }
          class:hidden={ move || empty_hide.has_games() }
        {
          "No saved games yet."
        }
        for |list_games, row_games| name in list_games.names(), key = name.clone() {
          { Self::save_row(&name, &row_games) }
        }
      }
      // A notice at the top, as the spawn point prompt and stall note are.
      p
        role="status"
        class={ format!("{HINT_CARD} select-none whitespace-nowrap px-4 py-2 text-sm font-medium text-white") }
        class:block={ move || status_show.last_saved().is_some() }
        class:hidden={ move || status_hide.last_saved().is_none() }
      {
        { move || status_text.last_saved().map(|name| format!("Saved as {name}")).unwrap_or_default() }
      }
      { button("Back", move |_| back.set(View::Main)) }
      }
    }
  }

  /// One row of the **Save** view: the saved game, and a button that saves
  /// over it: at once for the running game's own save (marked **current**),
  /// after asking for any other.
  fn save_row(name: &str, games: &Rc<GameSaves>) -> Element {
    let (current_show, current_hide) = (games.clone(), games.clone());
    let (show_name, hide_name) = (name.to_owned(), name.to_owned());
    let (on_save, save_name) = (games.clone(), name.to_owned());
    let label = name.to_owned();
    let detail = Self::detail(games, name);
    html! {
      div class="flex items-center gap-2 py-2" {
        div class="flex min-w-0 flex-1 flex-col" {
          span class="flex items-center gap-1.5 text-sm font-semibold text-white" {
            span class="truncate" { { label } }
            span
              class="shrink-0 rounded-full bg-sky-400/25 px-1.5 py-0.5 text-[10px] font-semibold uppercase tracking-wide text-sky-200"
              class:inline-block={ move || current_show.current().as_deref() == Some(show_name.as_str()) }
              class:hidden={ move || current_hide.current().as_deref() != Some(hide_name.as_str()) }
            {
              "Current"
            }
          }
          span class="truncate text-[11px] text-white/55" { { detail } }
        }
        { icon_button(icons::SAVE, "Save over", move |_| {
          let (games, name) = (on_save.clone(), save_name.clone());
          if games.current().as_deref() == Some(name.as_str()) {
            games.save_as(&name);
            return;
          }
          confirm(Confirm {
            title: "Save over game".to_owned(),
            subject: name.clone(),
            message: "That saved game is replaced by this one.".to_owned(),
            confirm: "Save over",
            danger: true,
            on_confirm: Box::new(move || games.save_as(&name)),
          });
        }) }
      }
    }
  }

  /// The **Load** view: saved games without the **⋮** (**Edit** / **Delete**)
  /// menu, and **Back**.
  fn load_view(loader: &Rc<Loader>) -> Element {
    let (empty_show, empty_hide) = (loader.games.clone(), loader.games.clone());
    let list_games = loader.games.clone();
    let row_games = loader.clone();
    let back = loader.view.clone();
    html! {
      div class="flex flex-col items-center gap-2.5" {
      div class={ Self::CARD } {
        div
          class="py-3 text-sm text-white/60"
          class:block={ move || !empty_show.has_games() }
          class:hidden={ move || empty_hide.has_games() }
        {
          "No saved games yet."
        }
        for |list_games, row_games| name in list_games.names(), key = name.clone() {
          { Self::game_row(&name, &row_games, false) }
        }
      }
      { button("Back", move |_| back.set(View::Main)) }
      }
    }
  }

  /// The **Settings** view, in two `panels`. On the left what takes one choice: the
  /// game camera's **Field of View**, **Units**, and the simple graphics
  /// settings ([`Quality`]). On the right those with a level ([`graded`]).
  fn settings_view(app: &Rc<AppState>, panels: &Rc<Panels>) -> Element {
    let row = "flex flex-col gap-1.5 py-3";
    let caption = "flex items-baseline justify-between text-sm text-white/90";
    let (lens_label, lens_get, lens_set) = (app.clone(), app.clone(), app.clone());
    let (range_min, range_max) = (app.clone(), app.clone());
    let aspect = |app: &AppState| {
      let (w, h) = app.size();
      w.max(1) as f64 / h.max(1) as f64
    };
    let on_off = [("On", true), ("Off", false)];
    let (units_get, units_set) = (app.clone(), app.clone());
    let (min, max) = AppState::LENS;
    let general = html! {
          div class="divide-y-2 divide-white/10" {
            label class={ row } {
              span class={ caption } {
                span { "Field of View" }
                span class="tabular-nums text-white/60" { { move || {
                  let (mm, aspect) = (lens_label.lens(), aspect(&lens_label));
                  format!("{:.0}° · {mm:.0} mm", Viewport::lens_fov_across(mm, aspect).to_degrees())
                } } }
              }
              input
                type="range"
                aria-label="Field of view across (degrees)"
                // The ends exactly the range's lenses (not whole degrees, which
                // would stop short of them), moved through smoothly.
                min={ move || format!("{}", Viewport::lens_fov_across(max, aspect(&range_min)).to_degrees()) }
                max={ move || format!("{}", Viewport::lens_fov_across(min, aspect(&range_max)).to_degrees()) }
                step="any"
                prop:value={ move || format!("{}", Viewport::lens_fov_across(lens_get.lens(), aspect(&lens_get)).to_degrees()) }
                @input={ move |e: web_sys::Event| {
                  let Some(input) = e.target().and_then(|t| t.dyn_into::<HtmlInputElement>().ok()) else { return };
                  if let Ok(across) = input.value().parse::<f64>() {
                    lens_set.set_lens(Viewport::lens_for_fov_across(across.to_radians(), aspect(&lens_set)));
                  }
                } }
              {}
            }
            div class={ row } {
              span class={ caption } { span { "Units" } }
              { toggle("Units", &Units::ALL, move || units_get.units(), move |units| units_set.set_units(units)) }
            }
            { setting("Render Scale", quality_toggle(app, "Render scale", &Quality::SCALES, |q| q.scale, |q, scale| q.scale = scale)) }
            { setting("Anti-Aliasing", quality_toggle(app, "Anti-aliasing (MSAA)", &[("Off", false), ("MSAA 4x", true)], |q| q.antialiased, |q, on| q.antialiased = on)) }
            { setting("Ambient Occlusion", quality_toggle(app, "Ambient occlusion", &on_off, |q| q.occlusion, |q, on| q.occlusion = on)) }
            { frosted(app) }
          }
    };
    let detail = vec![
      graded(app, "Terrain", "Terrain Detail", |q| &mut q.terrain),
      graded(app, "Shadows", "Shadow Detail", |q| &mut q.shadows),
      graded(app, "Grass", "Grass Detail", |q| &mut q.grass),
      graded(app, "Clouds", "Cloud Detail", |q| &mut q.clouds),
    ];
    let left = panels.panel(Side::Left, Look::Settings, || "General".to_owned(), vec![general], Vec::new());
    let right = panels.panel(Side::Right, Look::Settings, || "Detail".to_owned(), detail, Vec::new());
    html! {
      div class="panel-scroll pointer-events-none fixed inset-x-5 top-[72px] bottom-5 flex items-start justify-between gap-2.5 max-md:pointer-events-auto max-md:flex-col max-md:items-center max-md:justify-start max-md:overflow-y-auto" {
        { left }
        { right }
      }
    }
  }

  /// A saved game's world and when it was saved.
  fn detail(games: &GameSaves, name: &str) -> String {
    games
      .summary(name)
      .map(|(world, at)| format!("{world} · {}", saved_when(at)))
      .unwrap_or_default()
  }

  /// One saved game row: its name, its world and when it was saved, a
  /// **Load** button that puts it back, and, if `deletable` (the main
  /// menu without a game), a **⋮** menu with **Edit**, which opens its world
  /// in the World Builder, and **Delete**. With a game running,
  /// loading asks first. Loading shows the loading screen at once
  /// ([`Loader::load`]).
  fn game_row(name: &str, loader: &Rc<Loader>, deletable: bool) -> Element {
    let games = &loader.games;
    let (on_load, load_name) = (loader.clone(), name.to_owned());
    let (on_delete, delete_name) = (games.clone(), name.to_owned());
    let (on_edit, edit_name) = (loader.clone(), name.to_owned());
    let label = name.to_owned();
    let detail = Self::detail(games, name);
    let menu = deletable.then(|| more_menu(
      "More",
      vec![MenuItem {
        label: "Edit",
        danger: false,
        action: Box::new(move || {
          if on_edit.games.edit_world(&edit_name, &on_edit.world_gen) {
            on_edit.view.set(View::Main);
            on_edit.app_state.create();
          }
        }),
      }, MenuItem {
        label: "Delete",
        danger: true,
        action: Box::new(move || {
          let (games, name) = (on_delete.clone(), delete_name.clone());
          confirm(Confirm {
            title: "Delete game".to_owned(),
            subject: name.clone(),
            message: "The saved game is gone for good. Its world stays.".to_owned(),
            confirm: "Delete",
            danger: true,
            on_confirm: Box::new(move || {
              games.delete(&name);
            }),
          });
        }),
      }],
    ));
    html! {
      div class="flex items-center gap-2 py-2" {
        div class="flex min-w-0 flex-1 flex-col" {
          span class="truncate text-sm font-semibold text-white" { { label } }
          span class="truncate text-[11px] text-white/55" { { detail } }
        }
        { labeled_icon_button(icons::LOAD, "Load", move |_| {
          let (loader, name) = (on_load.clone(), load_name.clone());
          let load = move || loader.load(&name);
          if !on_load.app_state.world_ready() {
            load();
            return;
          }
          confirm(Confirm {
            title: "Load game".to_owned(),
            subject: load_name.clone(),
            message: "Anything not saved in the running game is lost.".to_owned(),
            confirm: "Load",
            danger: false,
            on_confirm: Box::new(load),
          });
        }) }
        { menu }
      }
    }
  }
}

/// When a game was saved (`ms` since 1970), in the browser's own words.
fn saved_when(ms: f64) -> String {
  #[cfg(target_arch = "wasm32")]
  {
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms));
    String::from(date.to_locale_string("default", &wasm_bindgen::JsValue::UNDEFINED))
  }
  #[cfg(not(target_arch = "wasm32"))]
  format!("{ms:.0}")
}
