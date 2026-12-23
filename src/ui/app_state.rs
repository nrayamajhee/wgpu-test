//! UI-owned application state ([`AppState`]), read and applied by the frame loop.

use std::cell::Cell;
use std::rc::Rc;

use fluid::{listen, Context, ListenerOptions, Signal};
use gloo_utils::window;
use web_sys::{Event, HtmlCanvasElement, KeyboardEvent};

use crate::renderer::get_window_dimension;
use crate::ui::Units;

/// Where the shuttle spawns: on the ground below the chosen place, or in orbit
/// over it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SpawnPlace {
  /// Landed below the chosen point, with the player on foot beside the shuttle.
  #[default]
  Ground,
  /// In orbit above the atmosphere and terrain, with the player aboard.
  Orbit,
}

/// Exponential focal-length factor per wheel delta unit (~14% per 100-unit step).
const LENS_PER_WHEEL: f64 = 0.0013;
/// How long (ms) the FOV readout stays visible after Cmd or Ctrl + scroll adjusts the lens.
const FOV_SHOWN_MS: u32 = 1_500;

/// Cooldown (ms) after the user releases pointer lock before re-capturing is
/// safe: Chrome rejects requests for ~1 s after Escape.
const GRAB_COOLDOWN_MS: f64 = 1_500.;
/// Minimum wait (ms) after a browser `pointerlockerror` before retrying capture.
const GRAB_RETRY_MS: f64 = 500.;

/// Keeps `wait` at the tenths of a second left until `ready_at`, every tenth,
/// down to 0.
fn count_down(wait: Rc<Signal<u32>>, ready_at: Rc<Cell<f64>>) {
  let left = ((ready_at.get() - fluid::now()) / 100.).ceil().max(0.) as u32;
  wait.set_if_changed(left);
  if left > 0 {
    gloo_timers::callback::Timeout::new(100, move || count_down(wait, ready_at)).forget();
  }
}

/// `localStorage` key for the gameplay camera's focal length (mm).
const LENS_KEY: &str = "moksha.camera.lens";
/// `localStorage` key for the **Grass** setting (`"on"` or `"off"`).
const GRASS_KEY: &str = "moksha.settings.grass";
/// `localStorage` key for the **Ambient Occlusion** setting (`"on"` or `"off"`).
const OCCLUSION_KEY: &str = "moksha.settings.occlusion";
/// `localStorage` key for the **Shadows** setting (`"on"` or `"off"`).
const SHADOWS_KEY: &str = "moksha.settings.shadows";
/// `localStorage` key for the **Units** setting (`"metric"`, else imperial).
const UNITS_KEY: &str = "moksha.settings.units";

/// Active application flow stage (`Menu -> Create -> Game`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AppMode {
  /// Main menu (Create, saved games, Settings, Book/Docs links, and Resume/Save/Load once a world exists).
  Menu,
  /// World Builder: planet, LOD, atmosphere, biomes, and showcase views.
  Create,
  /// Full-resolution geodesic quadtree planet gameplay (paused shows [`MainMenu`](crate::ui::MainMenu)).
  Game,
}

/// World Builder tab selecting what is shown and which settings card stack is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuilderTab {
  /// Planet shape, ground, and water settings.
  Planet,
  /// Terrain level-of-detail settings (opens with wireframe on and clouds hidden).
  Lod,
  /// Air, sun, moon phase, and cloud settings.
  Atmosphere,
  /// Climate and biome thresholds, colors, and albedo settings.
  Biomes,
  /// Showcase view of the moon (no settings).
  Moon,
  /// Showcase view of the shuttle hovering at launch height (no settings).
  Shuttle,
  /// Showcase view of the car at launch height (no settings).
  Vehicle,
  /// Showcase view of the player at launch height (no settings).
  Player,
}

impl BuilderTab {
  /// Every tab with its display label, in tab-bar order.
  pub const ALL: [(&'static str, Self); 8] = [
    ("Planet", Self::Planet),
    ("LOD", Self::Lod),
    ("Atmosphere", Self::Atmosphere),
    ("Biomes", Self::Biomes),
    ("Moon", Self::Moon),
    ("Shuttle", Self::Shuttle),
    ("Vehicle", Self::Vehicle),
    ("Player", Self::Player),
  ];

  /// Whether this tab moves the camera away from the planet to a showcase
  /// subject with no settings (`Moon`, `Shuttle`, `Vehicle`, or `Player`).
  pub fn visits(self) -> bool {
    matches!(self, Self::Moon | Self::Shuttle | Self::Vehicle | Self::Player)
  }
}

/// Reactive UI state: active [`AppMode`], pause, fullscreen, settings, and canvas size.
///
/// The UI layer and browser listeners **write** here; nothing in the UI
/// touches the renderer. The frame loop **reads** it every frame and applies
/// changes: the [`Renderer`](crate::renderer::Renderer) and
/// [`Viewport`](crate::renderer::Viewport) resize when [`size`](AppState::size)
/// changes, and simulation stops while [`paused`](AppState::paused).
/// Signals also drive [`MainMenu`](crate::ui::MainMenu), the breadcrumb, and
/// [`WorldGeneratorUI`](crate::ui::WorldGeneratorUI) markup via fluid effects.
///
/// # Events handled
/// - `pointerlockchange`: sets `paused` when pointer lock is lost (Escape with
///   pointer captured is intercepted by the browser, unlocking the pointer and
///   pausing); clears `awaiting_click` once captured again.
/// - `pointerlockerror`: when Chrome refuses capture during cooldown, pauses
///   at "Click to play" and starts the [`Self::grab_wait`] countdown.
/// - `fullscreenchange`: syncs `fullscreen`; exiting fullscreen while playing
///   pauses (the browser intercepts Escape in fullscreen).
/// - `pointerdown` on the canvas: captures the pointer when playing unlocked or
///   at "Click to play" ([`Self::await_click`]), once any cooldown has elapsed.
/// - `keydown`: during spawn choice, `Enter` confirms on ground, `Shift + Enter`
///   confirms in orbit, and `Escape` returns to the World Builder. `P` and
///   in-game `Escape` are handled by [`MainMenu`](crate::ui::MainMenu).
/// - `resize`: updates [`Self::size`] to the window's inner dimensions.
pub struct AppState {
  /// Whether the document is fullscreen.
  fullscreen: Rc<Signal<bool>>,
  /// Whether the game is paused. Starts `true`.
  paused: Rc<Signal<bool>>,
  /// Timestamp ([`fluid::now`], ms) of the last pause, used to ignore an Escape
  /// key event that also triggered pointer unlock.
  paused_at: Rc<Cell<f64>>,
  /// Paused at "Click to play" ([`Self::await_click`]): the menu is closed and
  /// clicking the canvas captures the pointer and resumes.
  awaiting_click: Rc<Signal<bool>>,
  /// Whether the temporary FOV readout is shown ([`Self::zoom_lens`]).
  fov_shown: Rc<Signal<bool>>,
  /// Monotonic counter so only the latest [`Self::zoom_lens`] timer hides the FOV readout.
  fov_showing: Rc<Cell<u32>>,
  /// Tenths of a second until a click may capture the pointer again; `0` when ready.
  grab_wait: Rc<Signal<u32>>,
  /// Set by [`Self::pause`] before exiting pointer lock so cooldown only tracks
  /// user-initiated unlocks (e.g. Escape).
  releasing: Rc<Cell<bool>>,
  /// Whether the player's customizing the car in the game ([`Self::set_car_view`]).
  car_view: Rc<Signal<bool>>,
  /// Current flow mode (`Menu -> Create -> Game`). Starts in [`AppMode::Menu`].
  mode: Rc<Signal<AppMode>>,
  /// Active World Builder tab.
  tab: Rc<Signal<BuilderTab>>,
  /// Whether the World Builder camera is away from the planet (visiting the
  /// moon, shuttle, or player, or flying there/back). Set by the frame loop.
  camera_away: Rc<Signal<bool>>,
  /// Whether a launched gameplay world exists (enables **Resume**).
  world_ready: Rc<Signal<bool>>,
  /// Whether a world is launching (loading through camera flight to the
  /// shuttle): hides the menu and top-bar buttons until [`Self::end_launch`].
  launching: Rc<Signal<bool>>,
  /// Whether the player is choosing the spawn location (between loading and
  /// camera descent).
  choosing_spawn: Rc<Signal<bool>>,
  /// Set when the spawn location is confirmed; consumed by the frame loop.
  spawn_confirmed: Rc<Cell<bool>>,
  /// Chosen shuttle spawn placement (`Ground` or `Orbit`) for the current launch.
  spawn_place: Rc<Signal<SpawnPlace>>,
  /// Gameplay camera focal length (mm, full-frame equivalent; see [`Self::LENS`]),
  /// persisted in `localStorage`.
  lens: Rc<Signal<f64>>,
  /// Whether grass rendering is enabled (**Settings -> Grass**), persisted in `localStorage`.
  grass: Rc<Signal<bool>>,
  /// Whether the menu's **Settings** page is open (the paused world keeps
  /// rendering behind it so changes preview live).
  settings_open: Rc<Signal<bool>>,
  /// Whether ambient occlusion is enabled (**Settings -> Ambient Occlusion**),
  /// persisted in `localStorage`.
  occlusion: Rc<Signal<bool>>,
  /// Whether directional shadows are enabled (**Settings -> Shadows**),
  /// persisted in `localStorage`.
  shadows: Rc<Signal<bool>>,
  /// What readings are shown in (**Settings -> Units**), persisted in `localStorage`.
  units: Rc<Signal<Units>>,
  /// Pending **Main Menu** leave request from a paused game, consumed by the frame loop.
  leave_requested: Cell<bool>,
  /// Target canvas size `(width, height)` in pixels (window inner dimensions).
  size: Rc<Signal<(u32, u32)>>,
  /// Canvas element that pointer lock targets on resume.
  canvas: HtmlCanvasElement,
}

impl AppState {
  /// Creates the signals in `context` and registers the window/document
  /// listeners owned by `context`. `canvas` is the element pointer lock targets.
  pub fn new(context: &Context, canvas: HtmlCanvasElement) -> Self {
    let window = window();
    let document = Rc::new(window.document().expect("should have a document"));
    let fullscreen = context.create_signal(document.fullscreen());
    let paused = context.create_signal(true);
    let paused_at = Rc::new(Cell::new(f64::NEG_INFINITY));
    let awaiting_click = context.create_signal(false);
    let fov_shown = context.create_signal(false);
    let fov_showing = Rc::new(Cell::new(0));
    let grab_wait = context.create_signal(0u32);
    let grab_ready_at = Rc::new(Cell::new(f64::NEG_INFINITY));
    let releasing = Rc::new(Cell::new(false));
    let released_at = Rc::new(Cell::new(f64::NEG_INFINITY));
    let car_view = context.create_signal(false);
    let mode = context.create_signal(AppMode::Menu);
    let tab = context.create_signal(BuilderTab::Planet);
    let camera_away = context.create_signal(false);
    let world_ready = context.create_signal(false);
    let launching = context.create_signal(false);
    let choosing_spawn = context.create_signal(false);
    let spawn_confirmed = Rc::new(Cell::new(false));
    let spawn_place = context.create_signal(SpawnPlace::Ground);
    let lens = context.create_signal(Self::stored_lens());
    let grass = context.create_signal(Self::stored_switch(GRASS_KEY));
    let settings_open = context.create_signal(false);
    let occlusion = context.create_signal(Self::stored_switch(OCCLUSION_KEY));
    let shadows = context.create_signal(Self::stored_switch(SHADOWS_KEY));
    let units = context.create_signal(Self::stored_units());
    Units::follow(units.clone());
    let size = context.create_signal(get_window_dimension());

    context.run(|| {
      {
        let (paused, paused_at, awaiting) = (paused.clone(), paused_at.clone(), awaiting_click.clone());
        let (released_at, releasing) = (released_at.clone(), releasing.clone());
        let doc = document.clone();
        let car_view = car_view.clone();
        listen::<Event>(&document, "pointerlockchange", ListenerOptions::new(), move |_| {
          let now = doc.pointer_lock_element().is_none();
          // Let go to look at the car, which goes on playing.
          if now && car_view.value() {
            releasing.set(false);
            return;
          }
          car_view.set_if_changed(false);
          if now && !paused.value() {
            paused_at.set(fluid::now());
          }
          // Let go by the user (Escape, as a rule), Chrome refuses the
          // pointer again for about a second.
          if now && !releasing.replace(false) {
            released_at.set(fluid::now());
          }
          if !now {
            awaiting.set_if_changed(false);
          }
          paused.set_if_changed(now);
        })
        .owned();
      }
      {
        // Refused the pointer (Chrome, too soon after the user let it go):
        // wait, paused, at "Click to play", counting down to when a click
        // may. Browsers that don't refuse (Firefox) never get here.
        let (paused, paused_at, awaiting, mode, ready) =
          (paused.clone(), paused_at.clone(), awaiting_click.clone(), mode.clone(), world_ready.clone());
        let (wait, ready_at, released_at) = (grab_wait.clone(), grab_ready_at.clone(), released_at.clone());
        listen::<Event>(&document, "pointerlockerror", ListenerOptions::new(), move |_| {
          if mode.value() != AppMode::Game || !ready.value() {
            return;
          }
          if !paused.value() {
            paused_at.set(fluid::now());
            paused.set(true);
          }
          ready_at.set((released_at.get() + GRAB_COOLDOWN_MS).max(fluid::now() + GRAB_RETRY_MS));
          awaiting.set_if_changed(true);
          count_down(wait.clone(), ready_at.clone());
        })
        .owned();
      }
      {
        let fullscreen = fullscreen.clone();
        let document = document.clone();
        let (paused, paused_at, mode, ready, launching) =
          (paused.clone(), paused_at.clone(), mode.clone(), world_ready.clone(), launching.clone());
        let car_view = car_view.clone();
        listen::<Event>(&window, "fullscreenchange", ListenerOptions::new(), move |_| {
          fullscreen.set_if_changed(document.fullscreen());
          // Leaving fullscreen while playing pauses: it's Esc, which the
          // browser kept, or the window going.
          let playing = mode.value() == AppMode::Game && ready.value() && !launching.value() && !paused.value();
          if !document.fullscreen() && playing {
            car_view.set_if_changed(false);
            paused_at.set(fluid::now());
            paused.set(true);
          }
        })
        .owned();
      }
      {
        let size = size.clone();
        listen::<Event>(&window, "resize", ListenerOptions::new(), move |_| {
          size.set_if_changed(get_window_dimension());
        })
        .owned();
      }
      {
        let mode = mode.clone();
        let launching = launching.clone();
        let choosing_spawn = choosing_spawn.clone();
        let spawn_confirmed = spawn_confirmed.clone();
        let canvas = canvas.clone();
        let tab = tab.clone();
        let spawn_place = spawn_place.clone();
        {
          // Playing without the pointer (the browser refused it on resuming),
          // or at "Click to play": a click on the world captures it, which
          // plays.
          let (paused, mode, launching, doc, target, awaiting) =
            (paused.clone(), mode.clone(), launching.clone(), document.clone(), canvas.clone(), awaiting_click.clone());
          let ready_at = grab_ready_at.clone();
          let car_view = car_view.clone();
          listen::<Event>(&canvas, "pointerdown", ListenerOptions::new(), move |_| {
            let playing = mode.value() == AppMode::Game && (!paused.value() || awaiting.value()) && !launching.value();
            // Not while the browser would still refuse: the countdown says when.
            if playing && !car_view.value() && doc.pointer_lock_element().is_none() && fluid::now() >= ready_at.get() {
              target.request_pointer_lock();
            }
          })
          .owned();
        }
        listen::<KeyboardEvent>(&window, "keydown", ListenerOptions::new(), move |e| {
          // Return spawns on the ground, Shift + Return in orbit (and, being
          // a user gesture, may capture the pointer for the player controls).
          if choosing_spawn.value() && matches!(e.code().as_str(), "Enter" | "NumpadEnter") && !e.repeat() {
            spawn_place.set_if_changed(if e.shift_key() { SpawnPlace::Orbit } else { SpawnPlace::Ground });
            choosing_spawn.set(false);
            spawn_confirmed.set(true);
            canvas.request_pointer_lock();
            return;
          }
          // Escape goes back to the World Builder (the pointer isn't captured
          // yet, so the browser leaves Escape to the page).
          if choosing_spawn.value() && e.key() == "Escape" && !e.repeat() && !e.default_prevented() {
            choosing_spawn.set(false);
            spawn_confirmed.set(false);
            launching.set_if_changed(false);
            mode.set_if_changed(AppMode::Create);
            tab.set_if_changed(BuilderTab::Planet);
          }
        })
        .owned();
      }
    });

    Self {
      fullscreen,
      paused,
      paused_at,
      awaiting_click,
      fov_shown,
      fov_showing,
      grab_wait,
      releasing,
      car_view,
      mode,
      tab,
      camera_away,
      world_ready,
      launching,
      choosing_spawn,
      spawn_confirmed,
      spawn_place,
      lens,
      grass,
      settings_open,
      occlusion,
      shadows,
      units,
      leave_requested: Cell::new(false),
      size,
      canvas,
    }
  }

  /// Whether the document is fullscreen.
  pub fn fullscreen(&self) -> bool {
    self.fullscreen.value()
  }

  /// Whether the game is paused.
  pub fn paused(&self) -> bool {
    self.paused.value()
  }

  /// Active flow stage (`Menu`, `Create`, or `Game`).
  pub fn mode(&self) -> AppMode {
    self.mode.value()
  }

  /// Transitions to `mode` and resets the World Builder tab to [`BuilderTab::Planet`].
  pub fn set_mode(&self, mode: AppMode) {
    self.mode.set_if_changed(mode);
    // The World Builder opens on the planet, and the menu shows it.
    self.tab.set_if_changed(BuilderTab::Planet);
  }

  /// Opens the World Builder's `tab`.
  pub fn open_tab(&self, tab: BuilderTab) {
    self.tab.set_if_changed(tab);
  }

  /// The World Builder's open tab.
  pub fn tab(&self) -> BuilderTab {
    self.tab.value()
  }

  /// Whether the World Builder is open at `tab`.
  pub fn viewing(&self, tab: BuilderTab) -> bool {
    self.generating() && self.tab() == tab
  }

  /// Whether the World Builder's settings show: not beside the moon, the
  /// shuttle or the player, which have none, nor until the camera is back.
  pub fn show_settings(&self) -> bool {
    self.generating() && !self.tab().visits() && !self.camera_away.value()
  }

  /// Tells whether the World Builder's camera is away from the planet.
  pub fn set_camera_away(&self, away: bool) {
    self.camera_away.set_if_changed(away);
  }

  /// Whether the World Builder UI is active.
  pub fn generating(&self) -> bool {
    self.mode() == AppMode::Create
  }

  /// Whether a launched gameplay world exists (it may be paused behind the menu).
  pub fn world_ready(&self) -> bool {
    self.world_ready.value()
  }

  /// Whether gameplay is paused (pointer unlocked) while in [`AppMode::Game`],
  /// once the world has finished launching.
  pub fn game_paused(&self) -> bool {
    self.mode() == AppMode::Game && self.paused() && !self.launching()
  }

  /// Whether the [`MainMenu`](crate::ui::MainMenu) overlay is visible: on the main
  /// menu itself, or while gameplay is paused (not at "Click to play").
  pub fn show_menu(&self) -> bool {
    self.mode() == AppMode::Menu || (self.game_paused() && !self.awaiting_click())
  }

  /// Paused at "Click to play" ([`Self::await_click`]).
  pub fn awaiting_click(&self) -> bool {
    self.awaiting_click.value()
  }

  /// Resumes as far as a key that can't capture the pointer may (Escape):
  /// the menu closes and "Click to play" shows, the game still paused, until
  /// a click on the world captures the pointer and plays.
  pub fn await_click(&self) {
    if self.world_ready() && self.paused() {
      self.set_mode(AppMode::Game);
      self.awaiting_click.set_if_changed(true);
    }
  }

  /// Tenths of a second until a click may capture the pointer, while "Click
  /// to play" waits for the browser to allow it again; 0 once it may.
  pub fn grab_wait(&self) -> u32 {
    self.grab_wait.value()
  }

  /// Back from "Click to play" to the pause menu.
  pub fn stop_awaiting_click(&self) {
    self.awaiting_click.set_if_changed(false);
  }

  /// Whether it paused just now (under 0.4 s ago): the Escape that paused it
  /// (by letting the pointer go) may still be arriving, as in some browsers.
  pub fn just_paused(&self) -> bool {
    fluid::now() - self.paused_at.get() < 400.
  }

  /// Opens the main menu (a running world stays paused behind it).
  pub fn open_menu(&self) {
    self.set_mode(AppMode::Menu);
  }

  /// Captures the pointer for the player controls, so the game runs once it's
  /// up rather than showing the paused menu (call from a click or key press:
  /// pointer lock needs a user gesture).
  pub fn capture_pointer(&self) {
    self.canvas.request_pointer_lock();
  }

  /// Leaves the running game for the main menu: the frame loop discards the
  /// world ([`Self::take_leave_request`]) and shows the menu as at start.
  pub fn leave_game(&self) {
    if self.world_ready() {
      self.leave_requested.set(true);
      self.set_mode(AppMode::Menu);
    }
  }

  /// A pending [`Self::leave_game`], once.
  pub fn take_leave_request(&self) -> bool {
    self.leave_requested.replace(false)
  }

  /// Opens the World Builder (`Create`). When a world
  /// is running, the frame loop tears it down and rebuilds the preview from the
  /// current parameters so it can be edited and relaunched.
  pub fn create(&self) {
    self.set_mode(AppMode::Create);
  }

  /// Exits the World Builder into [`AppMode::Game`] (paused until **Resume**).
  pub fn finish_generating(&self) {
    self.world_ready.set_if_changed(true);
    self.mode.set_if_changed(AppMode::Game);
  }

  /// Starts launching a world: leaves the World Builder for
  /// [`AppMode::Game`] with the menu and top bar buttons hidden until
  /// [`Self::end_launch`].
  pub fn begin_launch(&self) {
    self.launching.set_if_changed(true);
    self.finish_generating();
  }

  /// The launched world has landed: the top bar buttons appear, and the game
  /// runs (or shows the paused menu if the pointer isn't captured).
  pub fn end_launch(&self) {
    self.launching.set_if_changed(false);
    self.choosing_spawn.set_if_changed(false);
  }

  /// Starts the spawn choice: the player orbits the planet, the shuttle
  /// below them, until [`Self::confirm_spawn`].
  pub fn begin_spawn_choice(&self) {
    self.spawn_confirmed.set(false);
    self.choosing_spawn.set_if_changed(true);
  }

  /// Where the shuttle spawns: on the ground or in orbit.
  pub fn spawn_place(&self) -> SpawnPlace {
    self.spawn_place.value()
  }


  /// Valid range of the gameplay camera focal length in mm (full-frame
  /// equivalent), from ultra-wide to short telephoto.
  pub const LENS: (f64, f64) = (10., 100.);
  /// Default gameplay camera focal length (20 mm full-frame equivalent: 84°
  /// horizontal on 3:2 or wider, 54° vertical on 16:9).
  pub const DEFAULT_LENS: f64 = 20.;

  /// The game camera's lens (mm, full-frame equivalent): the **Settings**
  /// menu's **Field of View**, which shows it in degrees across. The World
  /// Builder keeps its own wide view.
  pub fn lens(&self) -> f64 {
    self.lens.value()
  }

  /// Lengthens the lens for a scroll up of `wheel` (negative; down shortens
  /// it), by the same share for each step, and shows the field of view for a
  /// moment ([`Self::fov_shown`]).
  pub fn zoom_lens(&self, wheel: f64) {
    self.set_lens(self.lens() * (-wheel * LENS_PER_WHEEL).exp());
    self.fov_shown.set_if_changed(true);
    let showing = self.fov_showing.get() + 1;
    self.fov_showing.set(showing);
    let (shown, now) = (self.fov_shown.clone(), self.fov_showing.clone());
    gloo_timers::callback::Timeout::new(FOV_SHOWN_MS, move || {
      if now.get() == showing {
        shown.set_if_changed(false);
      }
    })
    .forget();
  }

  /// Whether the field of view shows at the bottom (just changed by Cmd or
  /// Ctrl + scroll).
  pub fn fov_shown(&self) -> bool {
    self.fov_shown.value()
  }

  /// Uses a `mm` lens (kept in [`Self::LENS`]) from now on, remembered in
  /// local storage.
  pub fn set_lens(&self, mm: f64) {
    let mm = mm.clamp(Self::LENS.0, Self::LENS.1);
    self.lens.set_if_changed(mm);
    if let Some(storage) = window().local_storage().ok().flatten() {
      let _ = storage.set_item(LENS_KEY, &mm.to_string());
    }
  }

  /// Whether the menu's **Settings** page is open (the paused world keeps
  /// rendering behind it so setting changes preview live).
  pub fn settings_open(&self) -> bool {
    self.settings_open.value()
  }

  /// Marks the **Settings** page open or closed.
  pub fn set_settings_open(&self, open: bool) {
    self.settings_open.set_if_changed(open);
  }

  /// Grass grows on the land (on unless switched off).
  pub fn grass(&self) -> bool {
    self.grass.value()
  }

  /// Grows grass or not from now on, remembered in local storage.
  pub fn set_grass(&self, on: bool) {
    self.grass.set_if_changed(on);
    Self::store_switch(GRASS_KEY, on);
  }

  /// Contact shading, ambient occlusion, is on (unless switched off).
  pub fn occlusion(&self) -> bool {
    self.occlusion.value()
  }

  /// Turns contact shading on or off from now on, remembered in local storage.
  pub fn set_occlusion(&self, on: bool) {
    self.occlusion.set_if_changed(on);
    Self::store_switch(OCCLUSION_KEY, on);
  }

  /// The sun (or the moon) casts shadows (unless switched off).
  pub fn shadows(&self) -> bool {
    self.shadows.value()
  }

  /// Casts shadows or not from now on, remembered in local storage.
  pub fn set_shadows(&self, on: bool) {
    self.shadows.set_if_changed(on);
    Self::store_switch(SHADOWS_KEY, on);
  }

  /// What readings are shown in.
  pub fn units(&self) -> Units {
    self.units.value()
  }

  /// Shows readings in `units` from now on, remembered in local storage.
  pub fn set_units(&self, units: Units) {
    self.units.set_if_changed(units);
    if let Some(storage) = window().local_storage().ok().flatten() {
      let _ = storage.set_item(UNITS_KEY, if units == Units::Metric { "metric" } else { "imperial" });
    }
  }

  /// The units last chosen.
  fn stored_units() -> Units {
    let stored = window().local_storage().ok().flatten().and_then(|s| s.get_item(UNITS_KEY).ok().flatten());
    if stored.as_deref() == Some("metric") { Units::Metric } else { Units::default() }
  }

  /// Writes a boolean setting (`"on"` or `"off"`) to `localStorage` under `key`.
  fn store_switch(key: &str, on: bool) {
    if let Some(storage) = window().local_storage().ok().flatten() {
      let _ = storage.set_item(key, if on { "on" } else { "off" });
    }
  }

  /// Reads a stored boolean setting under `key`, defaulting to `true` unless `"off"`.
  fn stored_switch(key: &str) -> bool {
    let stored = window().local_storage().ok().flatten().and_then(|s| s.get_item(key).ok().flatten());
    stored.as_deref() != Some("off")
  }

  /// Reads the stored camera focal length (mm), clamped to [`Self::LENS`], or [`Self::DEFAULT_LENS`].
  fn stored_lens() -> f64 {
    window()
      .local_storage()
      .ok()
      .flatten()
      .and_then(|s| s.get_item(LENS_KEY).ok().flatten())
      .and_then(|v| v.parse::<f64>().ok())
      .filter(|v| v.is_finite())
      .map_or(Self::DEFAULT_LENS, |v| v.clamp(Self::LENS.0, Self::LENS.1))
  }

  /// Whether the player is choosing the spawn point.
  pub fn choosing_spawn(&self) -> bool {
    self.choosing_spawn.value()
  }

  /// Confirms the spawn point and captures the pointer for the player controls
  /// (call from a click or key press: pointer lock needs a user gesture).
  pub fn confirm_spawn(&self, place: SpawnPlace) {
    if self.choosing_spawn.value() {
      self.spawn_place.set_if_changed(place);
      self.choosing_spawn.set(false);
      self.spawn_confirmed.set(true);
      self.canvas.request_pointer_lock();
    }
  }

  /// Leaves the spawn choice for the World Builder, the world discarded (the
  /// frame loop tears it down and reopens the builder from the same view).
  pub fn back_to_builder(&self) {
    if self.choosing_spawn.value() {
      self.choosing_spawn.set(false);
      self.spawn_confirmed.set(false);
      self.launching.set_if_changed(false);
      self.create();
    }
  }

  /// Consumes a pending spawn confirmation.
  pub fn take_spawn_confirm(&self) -> bool {
    self.spawn_confirmed.replace(false)
  }

  /// Whether a world is launching.
  pub fn launching(&self) -> bool {
    self.launching.value()
  }

  /// Marks the gameplay world as discarded (e.g. when re-entering the World Builder).
  pub fn discard_world(&self) {
    self.world_ready.set_if_changed(false);
  }

  /// Target canvas size `(width, height)` in pixels.
  pub fn size(&self) -> (u32, u32) {
    self.size.value()
  }

  /// Returns to the running world and asks for pointer lock on the canvas. The
  /// world runs at once; the pointer is captured if the browser grants it (a
  /// click does; Escape, which isn't a gesture to browsers, doesn't, and nor
  /// does a click within about a second of Escape letting it go), else at the
  /// next click on the world. Does nothing if no world has been launched.
  pub fn resume(&self) {
    if !self.world_ready() {
      return;
    }
    self.set_mode(AppMode::Game);
    // Refused (see `pointerlockerror`), it waits at "Click to play".
    self.awaiting_click.set_if_changed(false);
    self.paused.set_if_changed(false);
    self.canvas.request_pointer_lock();
  }

  /// Whether the player's customizing the car, the camera going round it, with the
  /// pointer free to drag it round and to click the car's card.
  pub fn car_view(&self) -> bool {
    self.car_view.value()
  }

  /// Starts customizing the car, or goes back to playing. Going back captures
  /// the pointer again, so call it soon after a key press; if the browser
  /// refuses, the game waits at "Click to play".
  pub fn set_car_view(&self, on: bool) {
    if on == self.car_view.value() {
      return;
    }
    self.car_view.set(on);
    let document = window().document().expect("should have a document");
    if !on {
      self.canvas.request_pointer_lock();
    } else if document.pointer_lock_element().is_some() {
      self.releasing.set(true);
      document.exit_pointer_lock();
    }
  }

  /// Pauses the running world and lets the pointer go (`P`, or Escape playing
  /// without it).
  pub fn pause(&self) {
    self.car_view.set_if_changed(false);
    self.awaiting_click.set_if_changed(false);
    if !self.paused.value() {
      self.paused_at.set(fluid::now());
      self.paused.set(true);
    }
    let document = window().document().expect("should have a document");
    if document.pointer_lock_element().is_some() {
      self.releasing.set(true);
      document.exit_pointer_lock();
    }
  }

  /// Enters or exits document fullscreen and updates the signal. Must run
  /// inside a user gesture. The resulting window `resize` updates
  /// [`size`](AppState::size).
  pub fn toggle_fullscreen(&self) {
    let document = window().document().expect("should have a document");
    if self.fullscreen() {
      document.exit_fullscreen();
      self.fullscreen.set_if_changed(false);
    } else {
      document
        .document_element()
        .expect("document should have document element")
        .request_fullscreen()
        .unwrap();
      self.fullscreen.set_if_changed(true);
    }
  }
}
