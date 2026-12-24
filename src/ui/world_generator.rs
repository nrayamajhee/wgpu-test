//! World Builder state ([`WorldGeneratorState`]) and tabbed UI
//! ([`WorldGeneratorUI`]) for editing terrain, water, climate, biomes, LOD,
//! atmosphere, and clouds on the live [`PlanetPreview`](crate::world::PlanetPreview)
//! (see the book's *World Builder* chapter).
//!
//! Flow: `Menu -> Create -> Game`.
//! Worlds are saved whole under a name in browser `localStorage` as one JSON
//! map (`name -> PlanetParams`) under `world.saves`. Games played on them are
//! saved separately ([`GameSaves`](crate::ui::GameSaves)).

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use fluid::{create_effect, listen, Context, ListenerOptions, Signal};
use fluid_macro::html;
use gloo_utils::window;
use serde::{de::DeserializeOwned, Serialize};
use wasm_bindgen::JsCast;
use web_sys::{
  Element, Event, HtmlCanvasElement, HtmlInputElement, KeyboardEvent, PointerEvent, WheelEvent,
};

use crate::renderer::Graded;
use crate::game::{Motion, Paint};
use crate::ui::components::HINT_LOOK;
use crate::ui::{
  accordion, breadcrumb, button, compact_button, key_chip, keyed_button, confirm, icon_button, icons, more_menu, noise_group, toggle,
  Confirm, MenuItem, HINT_CARD,
  toggle_icon_button,
  AppState, BuilderTab, Look, Panels, Side, Tone, Units,
};
use crate::world::{Biomes, ClimateBiome, EarthParams, Finish, TectonicParams, TerrainParams, TerrainSource, BumpParams, NoiseParams, Planet, PlanetParams, SkyParams, Vegetation, WaterParams};
use crate::world::{CloudParams, GroundView, SkyTime};

/// `localStorage` key storing the map of saved worlds (`name -> PlanetParams`).
const WORLDS_STORAGE_KEY: &str = "world.saves";

/// `localStorage` key storing the name of the last launched world.
const LAST_WORLD_NAME_STORAGE_KEY: &str = "world.last_name";

/// Legacy `localStorage` key holding the full [`PlanetParams`] of the last
/// launched world, from before worlds were saved by name.
const LEGACY_LAST_WORLD_STORAGE_KEY: &str = "world.last";

/// Name given to the world migrated from [`LEGACY_LAST_WORLD_STORAGE_KEY`].
const LEGACY_WORLD_NAME: &str = "Last World";

/// `localStorage` key for the air and sun settings, shared by every world.
const SKY_STORAGE_KEY: &str = "world.sky.v3";

/// The same, from when the air was 8 km high by default ([`SkyParams::with_taller_air`]).
const LOWER_SKY_STORAGE_KEY: &str = "world.sky.v2";

/// `localStorage` key for the car's paint in new games.
const PAINT_STORAGE_KEY: &str = "vehicle.paint";

/// Legacy `localStorage` key for [`SKY_STORAGE_KEY`] from when the planet had
/// radius [`Planet::LEGACY_RADIUS`]; migrated and scaled when the newer keys are absent.
const LEGACY_SKY_STORAGE_KEY: &str = "world.sky";

/// Ratio of [`Planet::RADIUS`] to [`Planet::LEGACY_RADIUS`], used to scale
/// migrated sky settings.
fn growth() -> f32 {
  Planet::RADIUS / Planet::LEGACY_RADIUS
}

/// Reads one JSON value from browser `localStorage`, or `None` if absent or invalid.
#[cfg(target_arch = "wasm32")]
pub(crate) fn read_json<T: DeserializeOwned>(key: &str) -> Option<T> {
  let storage = window().local_storage().ok()??;
  let raw = storage.get_item(key).ok()??;
  serde_json::from_str(&raw).ok()
}

/// Reads one JSON value from browser `localStorage` (always `None` outside `wasm32`).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read_json<T: DeserializeOwned>(_key: &str) -> Option<T> {
  None
}

/// Persists one JSON value to browser `localStorage`.
#[cfg(target_arch = "wasm32")]
pub(crate) fn write_json<T: Serialize>(key: &str, value: &T) {
  let Ok(Some(storage)) = window().local_storage() else {
    return;
  };
  if let Ok(json) = serde_json::to_string(value) {
    let _ = storage.set_item(key, &json);
  }
}

/// Persists one JSON value to browser `localStorage` (no-op outside `wasm32`).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn write_json<T: Serialize>(_key: &str, _value: &T) {}

/// Generates a unique `{prefix}-{hex}` identifier (e.g. `world-3f9a1c0b`) not
/// present in `existing`.
#[cfg(target_arch = "wasm32")]
pub(crate) fn generate_id<T>(prefix: &str, existing: &BTreeMap<String, T>, _nonce: &Cell<u32>) -> String {
  loop {
    let n = (js_sys::Math::random() * (u32::MAX as f64)) as u32;
    let id = format!("{prefix}-{n:08x}");
    if !existing.contains_key(&id) {
      return id;
    }
  }
}

/// Generates a deterministic unique `{prefix}-{hex}` identifier not present in
/// `existing`, advancing `nonce` (used outside `wasm32`, e.g. in unit tests).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn generate_id<T>(prefix: &str, existing: &BTreeMap<String, T>, nonce: &Cell<u32>) -> String {
  loop {
    let n = nonce.get().wrapping_add(1);
    nonce.set(n);
    let id = format!("{prefix}-{n:08x}");
    if !existing.contains_key(&id) {
      return id;
    }
  }
}

/// Reactive store holding live [`PlanetParams`], shared [`SkyParams`], named saved worlds (`world.saves`), preview/debug toggles,
/// launch requests, and canvas orbit-drag input for the World Builder.
pub struct WorldGeneratorState {
  /// Reactive owner context used to register canvas event listeners.
  ctx: Context,
  /// Active planet parameters (terrain, water, and climate).
  params: Rc<Signal<PlanetParams>>,
  /// Atmosphere, sun, moon, and cloud settings, shared across every world.
  sky: Rc<Signal<SkyParams>>,
  /// The time of day and month set here, which new games start at. [`Self::sky`]
  /// has the running game's own.
  time: Cell<SkyTime>,
  /// Height (m) of the air set here, as [`Self::sky`] has the running game's own.
  air: Cell<f32>,
  /// Camera position in the planet's body frame (m), whose local solar time
  /// the Atmosphere tab displays and edits.
  view_place: Rc<Signal<[f32; 3]>>,
  /// Saved worlds (`name -> PlanetParams`, water and land together).
  worlds: Rc<Signal<BTreeMap<String, PlanetParams>>>,
  /// Name of the world last loaded or saved (the "current world").
  active_world: Rc<Signal<Option<String>>>,
  /// Open save form's prefilled world name, or `None` when closed.
  save_draft: Rc<Signal<Option<String>>>,
  /// Name of the last launched world, whose settings the menu backdrop shows.
  last_world: Rc<Signal<Option<String>>>,
  /// Whether the water layer is hidden in the World Builder (to see the seabed).
  hide_water_in_terrain: Rc<Signal<bool>>,
  /// Whether the land is hidden in the World Builder (to see the sea alone).
  hide_land: Rc<Signal<bool>>,
  /// Whether the clouds are hidden in the World Builder (to see the ground).
  hide_clouds: Rc<Signal<bool>>,
  /// Which biome's grass is looked at on the **Vegetation** tab; all of them if none.
  plot: Rc<Signal<Option<usize>>>,
  /// What the globe's colored by in the World Builder (biomes, plates, or a climate map).
  ground_view: Rc<Signal<GroundView>>,
  /// Wireframe debug overlay.
  show_wireframe: Rc<Signal<bool>>,
  /// Whether surfaces show ambient occlusion alone (debug view).
  show_occlusion: Rc<Signal<bool>>,
  /// Whether grass is colored by its LOD layer (debug view).
  show_grass_lod: Rc<Signal<bool>>,
  /// Whether the physics shapes are drawn over the scene (debug view).
  show_collision: Rc<Signal<bool>>,
  /// What the player is doing on the Player tab.
  motion: Rc<Signal<Motion>>,
  /// Whether the shuttle's landing gear is down on the Shuttle tab.
  gear_down: Rc<Signal<bool>>,
  /// The car's paint, on the Vehicle tab and in the game.
  paint: Rc<Signal<Paint>>,
  /// Pending launch request, consumed by the frame loop.
  launch_requested: Cell<bool>,
  /// See [`Self::show_earth_status`].
  earth_status: Rc<Signal<Option<Result<(), String>>>>,
  /// Linear congruential generator state for [`Self::random_seed`].
  seed_nonce: Cell<u32>,
  /// Deterministic counter used by [`generate_id`] outside `wasm32`.
  id_nonce: Cell<u32>,
  /// Active canvas pointers `(pointer_id, (x, y))` in client pixels.
  pointers: Rc<RefCell<Vec<(i32, (f32, f32))>>>,
  /// Accumulated orbit drag `(dx, dy)` in pixels.
  drag_delta: Rc<Cell<(f32, f32)>>,
  /// Accumulated zoom as a log distance factor (`> 0` out, `< 0` in).
  zoom_delta: Rc<Cell<f32>>,
}

impl WorldGeneratorState {
  /// Creates the generator state from the saved worlds in `localStorage`,
  /// starting from the last launched world when there is one (else defaults).
  ///
  /// On first run after the switch to named worlds, the legacy last launched
  /// world (`world.last`) is kept as a world named `Last World`. The old
  /// per-layer `world.water` / `world.terrain` presets are left untouched.
  pub fn new(ctx: &Context) -> Self {
    let (worlds, last_name) = match read_json::<BTreeMap<String, PlanetParams>>(WORLDS_STORAGE_KEY) {
      Some(worlds) => (worlds, read_json::<String>(LAST_WORLD_NAME_STORAGE_KEY)),
      None => {
        let mut worlds = BTreeMap::new();
        let mut last = None;
        if let Some(legacy) = read_json::<PlanetParams>(LEGACY_LAST_WORLD_STORAGE_KEY) {
          worlds.insert(LEGACY_WORLD_NAME.to_owned(), legacy);
          last = Some(LEGACY_WORLD_NAME.to_owned());
          write_json(WORLDS_STORAGE_KEY, &worlds);
          write_json(LAST_WORLD_NAME_STORAGE_KEY, &last);
        }
        (worlds, last)
      }
    };
    let worlds: BTreeMap<String, PlanetParams> = worlds.into_iter().map(|(name, p)| (name, p.for_this_planet())).collect();
    let last_name = last_name.filter(|name| worlds.contains_key(name));
    let initial = last_name.as_ref().and_then(|name| worlds.get(name).cloned());

    let sky = read_json::<SkyParams>(SKY_STORAGE_KEY)
      .or_else(|| read_json::<SkyParams>(LOWER_SKY_STORAGE_KEY).map(SkyParams::with_taller_air))
      .or_else(|| read_json::<SkyParams>(LEGACY_SKY_STORAGE_KEY).map(|s| s.grown(growth())))
      .unwrap_or_default()
      .westward()
      .clamped()
      .with_smaller_clouds();
    Self {
      ctx: ctx.clone(),
      // Start from the last launched world when there is one, so the menu backdrop
      // and the World Builder both show its full water and land configuration.
      params: ctx.create_signal(initial.unwrap_or_default()),
      sky: ctx.create_signal(sky),
      time: Cell::new(sky.time()),
      air: Cell::new(sky.height),
      view_place: ctx.create_signal([0., 0., 1.]),
      worlds: ctx.create_signal(worlds),
      active_world: ctx.create_signal(last_name.clone()),
      save_draft: ctx.create_signal(None),
      last_world: ctx.create_signal(last_name),
      hide_water_in_terrain: ctx.create_signal(false),
      hide_land: ctx.create_signal(false),
      hide_clouds: ctx.create_signal(false),
      plot: ctx.create_signal(None),
      ground_view: ctx.create_signal(GroundView::Biomes),
      show_wireframe: ctx.create_signal(false),
      show_occlusion: ctx.create_signal(false),
      show_grass_lod: ctx.create_signal(false),
      show_collision: ctx.create_signal(false),
      motion: ctx.create_signal(Motion::Idle),
      gear_down: ctx.create_signal(true),
      paint: ctx.create_signal(read_json(PAINT_STORAGE_KEY).unwrap_or_default()),
      launch_requested: Cell::new(false),
      earth_status: ctx.create_signal(None),
      seed_nonce: Cell::new(1),
      id_nonce: Cell::new(0),
      pointers: Rc::new(RefCell::new(Vec::new())),
      drag_delta: Rc::new(Cell::new((0., 0.))),
      zoom_delta: Rc::new(Cell::new(0.)),
    }
  }

  /// Wires the World Builder camera controls to `canvas`:
  /// - **Drag** (mouse click-drag, one-finger swipe) orbits.
  /// - **Scroll** (touchpad two-finger scroll, both axes) orbits.
  /// - **Cmd + scroll** (Ctrl + scroll off macOS) zooms, as does a touchpad
  ///   pinch (which browsers report as Ctrl + scroll) and a two-finger pinch
  ///   on touch screens.
  pub fn register_preview_controls(&self, canvas: &HtmlCanvasElement) {
    /// Zoom per pixel of Ctrl + scroll, as a log distance factor.
    const ZOOM_PER_PIXEL: f32 = 0.01;
    /// Scroll pixels per line, for line-mode (mouse wheel) scroll events.
    const LINE_PIXELS: f32 = 16.;

    fn position(e: &PointerEvent) -> (f32, f32) {
      (e.client_x() as f32, e.client_y() as f32)
    }
    /// Centroid and spread of the first two pointers.
    fn pinch(points: &[(i32, (f32, f32))]) -> ((f32, f32), f32) {
      let ((ax, ay), (bx, by)) = (points[0].1, points[1].1);
      (((ax + bx) / 2., (ay + by) / 2.), (ax - bx).hypot(ay - by))
    }

    self.ctx.run(|| {
      let pointers = self.pointers.clone();
      let target = canvas.clone();
      listen::<PointerEvent>(canvas, "pointerdown", ListenerOptions::new(), move |e| {
        // Keep receiving moves when the pointer leaves the canvas mid-drag.
        let _ = target.set_pointer_capture(e.pointer_id());
        let mut points = pointers.borrow_mut();
        points.retain(|&(id, _)| id != e.pointer_id());
        points.push((e.pointer_id(), position(&e)));
      })
      .owned();

      let pointers = self.pointers.clone();
      let drag = self.drag_delta.clone();
      let zoom = self.zoom_delta.clone();
      listen::<PointerEvent>(canvas, "pointermove", ListenerOptions::new(), move |e| {
        let mut points = pointers.borrow_mut();
        let Some(i) = points.iter().position(|&(id, _)| id == e.pointer_id()) else {
          return;
        };
        let before = (points.len() >= 2).then(|| pinch(&points));
        let (px, py) = points[i].1;
        let (x, y) = position(&e);
        points[i].1 = (x, y);
        let (dx, dy) = drag.get();
        match before {
          // One pointer: orbit by its movement.
          None => drag.set((dx + x - px, dy + y - py)),
          // Two or more: the centroid orbits and the spread zooms.
          Some(((cx, cy), spread)) => {
            let ((nx, ny), next_spread) = pinch(&points);
            drag.set((dx + nx - cx, dy + ny - cy));
            if spread > 1. && next_spread > 1. {
              zoom.set(zoom.get() + (spread / next_spread).ln());
            }
          }
        }
      })
      .owned();

      for name in ["pointerup", "pointercancel"] {
        let pointers = self.pointers.clone();
        listen::<PointerEvent>(canvas, name, ListenerOptions::new(), move |e| {
          pointers.borrow_mut().retain(|&(id, _)| id != e.pointer_id());
        })
        .owned();
      }

      let pointers = self.pointers.clone();
      listen::<Event>(&window(), "blur", ListenerOptions::new(), move |_| {
        pointers.borrow_mut().clear();
      })
      .owned();

      let drag = self.drag_delta.clone();
      let zoom = self.zoom_delta.clone();
      // Not passive, so modified scrolling doesn't zoom the page.
      let options = ListenerOptions::new().passive(false);
      listen::<WheelEvent>(canvas, "wheel", options, move |e| {
        e.prevent_default();
        let scale = if e.delta_mode() == WheelEvent::DOM_DELTA_LINE {
          LINE_PIXELS
        } else {
          1.
        };
        let (sx, sy) = (e.delta_x() as f32 * scale, e.delta_y() as f32 * scale);
        if e.meta_key() || e.ctrl_key() {
          zoom.set(zoom.get() + sy * ZOOM_PER_PIXEL);
        } else {
          // Scrolling moves the planet like dragging it the opposite way.
          let (dx, dy) = drag.get();
          drag.set((dx - sx, dy - sy));
        }
      })
      .owned();
    });
  }

  /// Drains the accumulated orbit drag `(dx, dy)` in pixels and zoom as a log
  /// distance factor.
  pub fn take_preview_orbit(&self) -> ((f32, f32), f32) {
    let d = self.drag_delta.replace((0., 0.));
    let z = self.zoom_delta.replace(0.);
    (d, z)
  }

  /// Current [`PlanetParams`] snapshot (subscribes reactive `fluid` effects).
  pub fn params(&self) -> PlanetParams {
    self.params.cloned()
  }

  /// Mutates [`PlanetParams`] in place and notifies reactive subscribers.
  pub fn update(&self, f: impl FnOnce(&mut PlanetParams)) {
    self.params.update(f);
  }

  /// Current air and sun settings (subscribes reactive `fluid` effects).
  pub fn sky(&self) -> SkyParams {
    self.sky.cloned()
  }

  /// Changes the air and sun settings and remembers them, the time included: not for
  /// use in a game, whose time is its own.
  pub fn update_sky(&self, f: impl FnOnce(&mut SkyParams)) {
    let mut sky = self.sky.cloned();
    f(&mut sky);
    let sky = sky.clamped();
    write_json(SKY_STORAGE_KEY, &sky);
    self.time.set(sky.time());
    self.air.set(sky.height);
    self.sky.set(sky);
  }

  /// Puts the sun and moon where they were in a saved game at `time`, or with none
  /// back where they were last set here, and the top of the air at `height` (m), or
  /// back as set too. Not remembered: they're the game's.
  pub fn show_sky(&self, time: Option<SkyTime>, height: Option<f32>) {
    let sky = SkyParams { height: height.unwrap_or(self.air.get()), ..self.sky.cloned() };
    self.sky.set_if_changed(sky.at(time.unwrap_or(self.time.get())));
  }

  /// Height (m) of the air as set here, whatever the game's is.
  pub fn air_set(&self) -> f32 {
    self.air.get()
  }

  /// Advances the sun and moon by `dt` s of day-cycle time plus
  /// `hours_per_second * dt` hours. Not persisted to avoid per-frame storage writes.
  pub fn move_sun(&self, dt: f32, hours_per_second: f32) {
    let mut sky = self.sky.cloned();
    sky.advance(dt);
    sky.pass(hours_per_second * dt);
    if sky != self.sky.cloned() {
      self.sky.set(sky);
    }
  }

  /// Local solar time (hours, `0..24`) under the camera.
  fn view_time(&self) -> f32 {
    self.sky().local_time(self.view_place.cloned().into())
  }

  /// Updates the camera position in the planet's body frame (m) for the
  /// Atmosphere tab's local solar time display.
  pub fn set_view_place(&self, place: nalgebra::Vector3<f32>) {
    if self.view_place.cloned() != <[f32; 3]>::from(place) {
      self.view_place.set(place.into());
    }
  }

  /// Saved worlds (`name -> PlanetParams`).
  #[cfg(test)]
  pub fn worlds(&self) -> BTreeMap<String, PlanetParams> {
    self.worlds.cloned()
  }

  /// Saved world names, sorted.
  pub fn world_names(&self) -> Vec<String> {
    self.worlds.with(|w| w.keys().cloned().collect())
  }

  /// Whether any world is saved.
  pub fn has_worlds(&self) -> bool {
    self.worlds.with(|w| !w.is_empty())
  }

  /// Name of the world last loaded or saved, if any.
  pub fn active_world(&self) -> Option<String> {
    self.active_world.cloned()
  }

  /// Name of the last launched world, if it is still saved.
  pub fn last_world(&self) -> Option<String> {
    self.last_world.cloned()
  }

  /// Default name offered when saving: the current world's name (so saving
  /// updates it), or a fresh unique name such as `world-3f9a1c0b`.
  pub fn default_save_name(&self) -> String {
    self.active_world().unwrap_or_else(|| self.fresh_save_name())
  }

  /// Generates a fresh unique `world-…` name not yet in `worlds`.
  fn fresh_save_name(&self) -> String {
    self.worlds.with(|w| generate_id("world", w, &self.id_nonce))
  }

  /// Writes `worlds` to `localStorage` and updates the reactive signal.
  fn persist_worlds(&self, worlds: BTreeMap<String, PlanetParams>) {
    write_json(WORLDS_STORAGE_KEY, &worlds);
    self.worlds.set(worlds);
  }

  /// Opens the save form, prefilled with [`Self::default_save_name`].
  pub fn begin_save(&self) {
    self.save_draft.set(Some(self.default_save_name()));
  }

  /// Closes the save form without saving.
  pub fn cancel_save(&self) {
    self.save_draft.set_if_changed(None);
  }

  /// The open save form's default name, if the form is open.
  pub fn save_draft(&self) -> Option<String> {
    self.save_draft.cloned()
  }

  /// Saves the whole world (water and land) as `name` (trimmed; blank falls
  /// back to [`Self::default_save_name`]), overwriting a world of the same
  /// name. Marks it as the current world, closes the save form, and returns
  /// the saved name.
  pub fn save_named(&self, name: &str) -> String {
    let trimmed = name.trim();
    let name = if trimmed.is_empty() {
      self.default_save_name()
    } else {
      trimmed.to_owned()
    };
    let mut worlds = self.worlds.cloned();
    worlds.insert(name.clone(), self.params.cloned());
    self.persist_worlds(worlds);
    self.active_world.set(Some(name.clone()));
    self.cancel_save();
    name
  }

  /// Loads the saved world `name` (water and land) into the builder; returns
  /// `false` if no saved world has that name.
  pub fn load_world(&self, name: &str) -> bool {
    let Some(world) = self.worlds.with(|w| w.get(name).cloned()) else {
      return false;
    };
    self.update(|p| *p = world);
    self.active_world.set(Some(name.to_owned()));
    true
  }

  /// Deletes the saved world `name`; returns `false` if not found.
  pub fn delete_world(&self, name: &str) -> bool {
    let mut worlds = self.worlds.cloned();
    if worlds.remove(name).is_none() {
      return false;
    }
    self.persist_worlds(worlds);
    if self.active_world.with(|a| a.as_deref() == Some(name)) {
      self.active_world.set(None);
    }
    if self.last_world.with(|l| l.as_deref() == Some(name)) {
      self.last_world.set(None);
      write_json(LAST_WORLD_NAME_STORAGE_KEY, &None::<String>);
    }
    true
  }

  /// Generates the next pseudo-random seed in `0..1000` for a seed field's dice button.
  pub fn random_seed(&self) -> u32 {
    let n = self.seed_nonce.get().wrapping_mul(1664525).wrapping_add(1013904223);
    self.seed_nonce.set(n);
    (n >> 16) % 1000
  }

  /// Whether water is hidden in the World Builder (to see the seabed).
  pub fn hide_water_in_terrain(&self) -> bool {
    self.hide_water_in_terrain.value()
  }

  /// Toggles whether the water sphere is hidden in the World Builder.
  pub fn toggle_hide_water(&self) {
    self.hide_water_in_terrain.update(|hidden| *hidden = !*hidden);
  }

  /// Whether the land is hidden in the World Builder (to see the sea and its
  /// waves alone).
  pub fn hide_land(&self) -> bool {
    self.hide_land.value()
  }

  /// Toggles whether the land is hidden in the World Builder.
  pub fn toggle_hide_land(&self) {
    self.hide_land.update(|hidden| *hidden = !*hidden);
  }

  /// Whether the clouds are hidden in the World Builder (to see the ground).
  pub fn hide_clouds(&self) -> bool {
    self.hide_clouds.value()
  }

  /// Toggles whether the clouds are hidden in the World Builder.
  pub fn toggle_hide_clouds(&self) {
    self.hide_clouds.update(|hidden| *hidden = !*hidden);
  }

  /// Which biome's grass is looked at on the **Vegetation** tab, by its place in
  /// [`Biomes::CLIMATE_NAMES`]; all of them if none.
  pub fn plot(&self) -> Option<usize> {
    self.plot.value()
  }

  /// What the World Builder colors the globe with: its biomes, its tectonic
  /// plates, or a map of the temperature, the rain or the usual clouds.
  pub fn ground_view(&self) -> GroundView {
    self.ground_view.value()
  }

  /// Colors the globe with `view`, as [`Self::ground_view`].
  pub fn set_ground_view(&self, view: GroundView) {
    self.ground_view.set_if_changed(view);
  }

  /// Whether every triangle edge is drawn over the scene (a debug view, in
  /// any mode), e.g. to see the terrain's level of detail.
  pub fn show_wireframe(&self) -> bool {
    self.show_wireframe.value()
  }

  /// Toggles the wireframe overlay.
  pub fn toggle_wireframe(&self) {
    self.show_wireframe.update(|shown| *shown = !*shown);
  }

  /// Whether surfaces show how much of their surroundings they see, in place of
  /// color and light (a debug view, in any mode).
  pub fn show_occlusion(&self) -> bool {
    self.show_occlusion.value()
  }

  /// Toggles the ambient occlusion view.
  pub fn toggle_occlusion(&self) {
    self.show_occlusion.update(|shown| *shown = !*shown);
  }

  /// Whether the grass level-of-detail debug view is active (colors grass by LOD layer).
  pub fn show_grass_lod(&self) -> bool {
    self.show_grass_lod.value()
  }

  /// Toggles the grass level-of-detail debug view.
  pub fn toggle_grass_lod(&self) {
    self.show_grass_lod.update(|shown| *shown = !*shown);
  }

  /// Whether the physics shapes of the player, shuttle and terrain are drawn
  /// over the scene (a debug view, in any mode).
  pub fn show_collision(&self) -> bool {
    self.show_collision.value()
  }

  /// What the player is doing on the Player tab.
  pub fn motion(&self) -> Motion {
    self.motion.value()
  }

  /// Whether the shuttle's landing gear is down on the Shuttle tab.
  pub fn gear_down(&self) -> bool {
    self.gear_down.value()
  }

  pub fn paint(&self) -> Paint {
    self.paint.value()
  }

  /// Paints the car in `paint`, and in new games from now on.
  pub fn choose_paint(&self, paint: Paint) {
    write_json(PAINT_STORAGE_KEY, &paint);
    self.show_paint(paint);
  }

  /// Paints the car in `paint` (a saved game's), without remembering it for new
  /// games.
  pub fn show_paint(&self, paint: Paint) {
    self.paint.set_if_changed(paint);
  }

  /// Toggles the collision view.
  pub fn toggle_collision(&self) {
    self.show_collision.update(|shown| *shown = !*shown);
  }

  /// Restores the settings on `tab` to their defaults, leaving other tabs untouched.
  pub fn reset(&self, tab: BuilderTab) {
    match tab {
      BuilderTab::Terrain => self.update(|p| {
        let mut land = with_biomes_of(PlanetParams::default(), p).terrain;
        land.vegetation = p.terrain.vegetation.clone();
        land.source = p.terrain.source;
        p.terrain = land;
      }),
      BuilderTab::Ocean => self.update(|p| p.water = WaterParams::default()),
      BuilderTab::Biomes => self.update(|p| *p = with_biomes_of(p.clone(), &PlanetParams::default())),
      BuilderTab::Vegetation => self.update(|p| p.terrain.vegetation = Vegetation::default()),
      BuilderTab::Atmosphere => self.update_sky(|s| *s = SkyParams::default()),
      BuilderTab::Moon | BuilderTab::Shuttle | BuilderTab::Vehicle | BuilderTab::Player => {}
    }
  }

  /// Requests a launch into full gameplay with the current settings.
  ///
  /// Reuses the active world if unchanged, else adopts any saved world with
  /// identical parameters, else saves under a fresh name (never overwriting a
  /// named world silently). Records the chosen name as [`Self::last_world`].
  pub fn request_launch(&self) {
    let cur = self.params.cloned();
    let unchanged = self
      .active_world()
      .filter(|name| self.worlds.with(|w| w.get(name) == Some(&cur)));
    let name = match unchanged.or_else(|| {
      self.worlds.with(|w| w.iter().find(|(_, world)| **world == cur).map(|(n, _)| n.clone()))
    }) {
      Some(name) => {
        self.active_world.set(Some(name.clone()));
        name
      }
      None => self.save_named(&self.fresh_save_name()),
    };
    self.cancel_save();
    write_json(LAST_WORLD_NAME_STORAGE_KEY, &Some(&name));
    self.last_world.set(Some(name));
    self.launch_requested.set(true);
  }

  /// Launches a world with settings `planet` (a saved game's), skipping the
  /// World Builder: as the saved world `name` if that still has them, else as
  /// any saved world that does, else saved anew.
  pub fn launch_planet(&self, planet: PlanetParams, name: &str) {
    self.edit_planet(planet, name);
    self.request_launch();
  }

  /// Puts the settings `planet` (a saved game's world) in the builder: as the
  /// saved world `name` if that still has them, else unsaved, so a **Save**
  /// is needed to keep changes and no saved world changes by itself.
  pub fn edit_planet(&self, planet: PlanetParams, name: &str) {
    let planet = planet.for_this_planet();
    let same = self.worlds.with(|w| w.get(name) == Some(&planet));
    self.update(|p| *p = planet);
    self.active_world.set(same.then(|| name.to_owned()));
  }

  /// Whether a launch is asked for and not yet taken.
  pub fn launch_pending(&self) -> bool {
    self.launch_requested.get()
  }

  /// Shows how the real Earth is coming along ([`Planet::fetch_earth`]).
  pub fn show_earth_status(&self, status: Option<Result<(), String>>) {
    self.earth_status.set_if_changed(status);
  }

  /// Whether the land is the real Earth's.
  fn on_earth(&self) -> bool {
    self.params.with(|p| p.terrain.source == TerrainSource::RealEarth)
  }

  /// Has the land be `source`'s, keeping the settings of both.
  fn choose_source(&self, source: TerrainSource) {
    self.update(|p| p.terrain.source = source);
    if self.on_earth() && self.ground_view() == GroundView::Plates {
      // It has none.
      self.set_ground_view(GroundView::Biomes);
    }
  }

  /// Consumes and returns any pending launch request.
  pub fn take_launch_request(&self) -> bool {
    self.launch_requested.replace(false)
  }
}

/// `planet` with the settings on the Biomes tab taken from `other`: the climate,
/// where the biomes lie and their colors. How rough each biome is belongs to
/// the Terrain tab.
fn with_biomes_of(mut planet: PlanetParams, other: &PlanetParams) -> PlanetParams {
  planet.climate = other.climate.clone();
  let (land, from) = (&mut planet.terrain, &other.terrain);
  let mut biomes = from.biomes.clone();
  for (finish, (_, own)) in biomes.finishes_mut().zip(land.biomes.finishes()) {
    *finish = Finish { color: finish.color, ..*own };
  }
  land.biomes = biomes;
  land.drainage = from.drainage;
  land.border_noise = from.border_noise.clone();
  land.border_strength = from.border_strength;
  land.band_transition = from.band_transition;
  land.albedo_enabled = from.albedo_enabled;
  land.albedo_noise = from.albedo_noise.clone();
  land.albedo_strength = from.albedo_strength;
  planet
}

/// Specification for one numeric range slider in [`WorldGeneratorUI`].
struct SliderSpec {
  label: &'static str,
  min: f64,
  max: f64,
  step: f64,
  decimals: usize,
  get: fn(&PlanetParams) -> f64,
  set: fn(&mut PlanetParams, f64),
}

/// Bounds and label for one inline `<input type="number">` or slider row in
/// [`WorldGeneratorUI`].
struct NumberSpec {
  label: &'static str,
  min: f64,
  max: f64,
  step: f64,
}

/// Tabbed World Builder UI and shared top bar hosting the navigation
/// [`breadcrumb()`], [`BuilderTab`] switcher, [`FpsCounter`](crate::ui::FpsCounter),
/// and debug/fullscreen toggles.
pub struct WorldGeneratorUI;

impl WorldGeneratorUI {
  /// Subtitle shown on [`noise_group`]s backed by OpenSimplex fBm
  /// (`Fbm<OpenSimplex>` and `SimplexFbm` in `planet.rs`).
  const OPEN_SIMPLEX_FBM: &str = "fBm · OpenSimplex";
  /// Subtitle shown on [`noise_group`]s backed by two-octave SuperSimplex
  /// domain warps (`WarpField` in `planet.rs`).
  const SUPER_SIMPLEX_WARP: &str = "Domain warp · SuperSimplex fBm";

  /// Builds `(top_bar, ui)` owned by `ctx`; append both elements to `document.body`.
  ///
  /// - `top_bar`: [`breadcrumb()`] (left), [`BuilderTab`] switcher (center, while
  ///   in the World Builder), [`FpsCounter`](crate::ui::FpsCounter) and Wireframe /
  ///   Ambient Occlusion / Grass LOD / Collision / Fullscreen toggles (right,
  ///   hidden while launching), plus the grass-LOD legend.
  /// - `ui`: the Player tab's animation bar, and the World Builder overlay (shown while [`AppState::show_settings`] is
  ///   true) with per-tab left/right scrollable card stacks, saved-worlds card
  ///   (bottom-left), active ground-view legend, and bottom action bar.
  pub fn new(
    ctx: &Context,
    app_state: &Rc<AppState>,
    state: &Rc<WorldGeneratorState>,
    fps_element: Element,
  ) -> (Element, Element) {
    ctx.run(|| {
      // --- Top Panel (navigation breadcrumb on left, FPS counter and fullscreen toggle on right) ---
      let fs_state = app_state.clone();
      let on_fullscreen = app_state.clone();
      let fullscreen_button = toggle_icon_button(
        icons::FULLSCREEN,
        icons::EXIT_FULLSCREEN,
        "Fullscreen",
        move || fs_state.fullscreen(),
        move |_| on_fullscreen.toggle_fullscreen(),
      );
      // Debug: every triangle edge drawn over the scene, in any mode.
      let (wire_state, on_wire) = (state.clone(), state.clone());
      let wireframe_button = toggle_icon_button(
        icons::WIREFRAME,
        icons::WIREFRAME_ON,
        "Wireframe",
        move || wire_state.show_wireframe(),
        move |_| on_wire.toggle_wireframe(),
      );
      // Debug: ambient occlusion in place of color and light, in any mode.
      let occlusion_state = state.clone();
      let on_occlusion = state.clone();
      let occlusion_button = toggle_icon_button(
        icons::OCCLUSION,
        icons::OCCLUSION_ON,
        "Ambient Occlusion",
        move || occlusion_state.show_occlusion(),
        move |_| on_occlusion.toggle_occlusion(),
      );
      // Debug: grass in a color for its level of detail, in any mode.
      let grass_lod_state = state.clone();
      let on_grass_lod = state.clone();
      let grass_lod_button = toggle_icon_button(
        icons::GRASS_LOD,
        icons::GRASS_LOD_ON,
        "Grass Level of Detail",
        move || grass_lod_state.show_grass_lod(),
        move |_| on_grass_lod.toggle_grass_lod(),
      );
      // Debug: the shapes the physics uses, in any mode.
      let (collision_state, on_collision) = (state.clone(), state.clone());
      let collision_button = toggle_icon_button(
        icons::COLLISION,
        icons::COLLISION_ON,
        "Collision Shapes",
        move || collision_state.show_collision(),
        move |_| on_collision.toggle_collision(),
      );
      let launching = app_state.clone();
      let launching_wire = app_state.clone();
      let launching_occlusion = app_state.clone();
      let launching_grass_lod = app_state.clone();
      let launching_collision = app_state.clone();
      let (tabs_show, tabs_hide) = (app_state.clone(), app_state.clone());
      let (subject, on_subject) = (app_state.clone(), app_state.clone());
      let (planet_show, planet_hide) = (app_state.clone(), app_state.clone());
      let (tab_state, on_tab) = (app_state.clone(), app_state.clone());
      let top_bar = html! {
        header class="pointer-events-none fixed inset-x-0 top-0 z-30 flex h-16 items-center justify-between px-5" {
          { breadcrumb(app_state) }
          // What to look at, in the middle, and under it what of the planet to set.
          div
            class="absolute left-1/2 top-3 -translate-x-1/2 flex-col items-center gap-2 [&>div]:pointer-events-auto"
            class:flex={ move || tabs_show.generating() }
            class:hidden={ move || !tabs_hide.generating() }
          {
            { toggle("Show", &BuilderTab::SUBJECTS, move || subject.tab().subject(), move |to| on_subject.open_subject(to)) }
            div class:block={ move || planet_show.tab().subject().is_none() } class:hidden={ move || planet_hide.tab().subject().is_some() } {
              { toggle("Settings of the planet", &BuilderTab::PLANET, move || tab_state.tab(), move |tab| on_tab.open_tab(tab)) }
            }
          }
          div class="ml-auto flex items-center gap-3" {
            { fps_element }
            // Buttons appear last: hidden while a world launches.
            span class="pointer-events-auto" class:hidden={ move || launching_wire.launching() } { { wireframe_button } }
            span class="pointer-events-auto" class:hidden={ move || launching_occlusion.launching() } { { occlusion_button } }
            span class="pointer-events-auto" class:hidden={ move || launching_grass_lod.launching() } { { grass_lod_button } }
            span class="pointer-events-auto" class:hidden={ move || launching_collision.launching() } { { collision_button } }
            span class="pointer-events-auto" class:hidden={ move || launching.launching() } { { fullscreen_button } }
          }
          { Self::grass_lod_key(state, app_state) }
        }
      };

      // --- Water Mode Sections ---
      // Strength first, then the wave noise.
      let mut water_disp_controls = vec![Self::slider(
        state,
        SliderSpec {
          label: "Strength",
          min: 0.,
          max: 1000.,
          step: 5.,
          decimals: 0,
          get: |p| p.water.displacement_amp * Planet::RADIUS as f64,
          set: |p, v| p.water.displacement_amp = v.clamp(0., 1000.) / Planet::RADIUS as f64,
        },
      )];
      water_disp_controls.push(noise_group(
        "Waves",
        Self::OPEN_SIMPLEX_FBM,
        Self::noise_controls(state, NoiseDomain::Planet, |p| &p.water.displacement, |p| &mut p.water.displacement),
      ));
      // How far out from the coast the waves take to build up.
      water_disp_controls.push(Self::slider(
        state,
        SliderSpec {
          label: "Shore Fade",
          min: 1.,
          max: WaterParams::MAX_SHORE_FADE as f64,
          step: 1.,
          decimals: 0,
          get: |p| p.water.shore_fade as f64,
          set: |p, v| p.water.shore_fade = v.clamp(1., WaterParams::MAX_SHORE_FADE as f64) as f32,
        },
      ));
      water_disp_controls.push(Self::shading_toggle(
        state,
        "Water shading mode",
        |p| p.water.flat_shading,
        |p, flat| p.water.flat_shading = flat,
      ));
      let water_disp = accordion("Displacement", water_disp_controls);

      let water_normal_controls = Self::bump_controls(
        state,
        |p| &p.water.bump,
        |p| &mut p.water.bump,
        |p| &p.water.bump.noise,
        |p| &mut p.water.bump.noise,
      );
      let water_normal = accordion(
        "Normal",
        Self::enable_toggle(
          state,
          "Water normal map",
          |p| p.water.normal_enabled,
          |p, on| p.water.normal_enabled = on,
          water_normal_controls,
        ),
      );

      let water_material = accordion(
        "Material",
        vec![
          Self::color_field(state, "Color", |p| p.water.color, |p, rgb| p.water.color = rgb),
          Self::slider(
            state,
            SliderSpec {
              label: "Roughness",
              min: 0.04,
              max: 0.6,
              step: 0.01,
              decimals: 2,
              get: |p| p.water.roughness as f64,
              set: |p, v| p.water.roughness = v as f32,
            },
          ),
          Self::slider(
            state,
            SliderSpec {
              label: "Alpha",
              min: 0.25,
              max: 1.0,
              step: 0.02,
              decimals: 2,
              get: |p| p.water.alpha as f64,
              set: |p, v| p.water.alpha = v as f32,
            },
          ),
        ],
      );

      // --- Terrain Mode Sections ---
      // Tier 1: Voronoi plate boundary mask (where ridges, rifts, and trenches form).
      let terrain_boundaries = accordion(
        "Plate Boundaries",
        vec![
          Self::seed_field(
            state,
            "Plate Seed",
            |p| p.terrain.tectonics.seed as f64,
            |p, v| p.terrain.tectonics.seed = v.round().max(0.) as u32,
          ),
          Self::slider(
            state,
            SliderSpec {
              label: "Plate Count",
              min: 4.,
              max: 64.,
              step: 1.,
              decimals: 0,
              get: |p| p.terrain.tectonics.plate_count as f64,
              set: |p, v| p.terrain.tectonics.plate_count = v.round().clamp(4., 64.) as usize,
            },
          ),
          Self::slider(
            state,
            SliderSpec {
              label: "Edge Twist",
              min: 0.0,
              max: 1.0,
              step: 0.01,
              decimals: 2,
              get: |p| p.terrain.tectonics.edge_twist as f64,
              set: |p, v| p.terrain.tectonics.edge_twist = v.clamp(0.0, 1.0) as f32,
            },
          ),
          Self::slider(
            state,
            SliderSpec {
              label: "Boundary Size",
              min: 0.04,
              max: 0.45,
              step: 0.01,
              decimals: 2,
              get: |p| p.terrain.tectonics.boundary_width as f64,
              set: |p, v| p.terrain.tectonics.boundary_width = v.clamp(0.04, 0.45) as f32,
            },
          ),
          Self::slider(
            state,
            SliderSpec {
              label: "Tilt",
              min: 0.0,
              max: 1.0,
              step: 0.01,
              decimals: 2,
              get: |p| p.terrain.tectonics.tilt as f64,
              set: |p, v| p.terrain.tectonics.tilt = v.clamp(0.0, 1.0) as f32,
            },
          ),
          Self::slider(
            state,
            SliderSpec {
              label: "Land Ratio",
              min: 0.0,
              max: 1.0,
              step: 0.02,
              decimals: 2,
              get: |p| p.terrain.tectonics.land_ratio as f64,
              set: |p, v| p.terrain.tectonics.land_ratio = v.clamp(0.0, 1.0) as f32,
            },
          ),
        ],
      );

      // Tier 2: ridged mountains inside the boundary mask, shaped by contrast and
      // sharpness. Rifts take their shape from the plates, and only their detail
      // from this noise.
      let mut terrain_ridge_noise = Self::noise_controls(
        state,
        NoiseDomain::Planet,
        |p| &p.terrain.tectonics.ridge,
        |p| &mut p.terrain.tectonics.ridge,
      );
      terrain_ridge_noise.extend([
        Self::slider(
          state,
          SliderSpec {
            label: "Contrast",
            min: 0.0,
            max: TectonicParams::MAX_CONTRAST as f64,
            step: 0.1,
            decimals: 1,
            get: |p| p.terrain.tectonics.ridge_contrast as f64,
            set: |p, v| p.terrain.tectonics.ridge_contrast = v.clamp(0.0, TectonicParams::MAX_CONTRAST as f64) as f32,
          },
        ),
        Self::slider(
          state,
          SliderSpec {
            label: "Sharpness",
            min: 0.0,
            max: 1.0,
            step: 0.05,
            decimals: 2,
            get: |p| p.terrain.tectonics.sharpness as f64,
            set: |p, v| p.terrain.tectonics.sharpness = v.clamp(0.0, 1.0) as f32,
          },
        ),
      ]);
      let terrain_ridges = accordion("Mountains & Rifts", vec![
        noise_group("Ridges & Rifts", "Ridged Multifractal · OpenSimplex", terrain_ridge_noise),
        noise_group("Roughness", Self::OPEN_SIMPLEX_FBM, vec![
          Self::slider(
            state,
            SliderSpec {
              label: "Roughness",
              min: 0.0,
              max: 1.0,
              step: 0.05,
              decimals: 2,
              get: |p| p.terrain.tectonics.roughness as f64,
              set: |p, v| p.terrain.tectonics.roughness = v.clamp(0.0, 1.0) as f32,
            },
          ),
        ]),
        noise_group("Warp", Self::SUPER_SIMPLEX_WARP, vec![
          Self::slider(
            state,
            SliderSpec {
              label: "Warp",
              min: 0.0,
              max: 1.0,
              step: 0.05,
              decimals: 2,
              get: |p| p.terrain.tectonics.warp as f64,
              set: |p, v| p.terrain.tectonics.warp = v.clamp(0.0, 1.0) as f32,
            },
          ),
        ]),
        Self::slider(
          state,
          SliderSpec {
            label: "Rift Terraces",
            min: 0.0,
            max: TectonicParams::MAX_TERRACES as f64,
            step: 1.0,
            decimals: 0,
            get: |p| p.terrain.tectonics.terraces as f64,
            set: |p, v| p.terrain.tectonics.terraces = v.round().clamp(0.0, TectonicParams::MAX_TERRACES as f64) as u32,
          },
        ),
        noise_group("Ocean Hills", "Billow · OpenSimplex", vec![
          Self::size_slider(
            state,
            "Size",
            (1.0, TectonicParams::MAX_HILL_SIZE),
            |p| p.terrain.tectonics.hill_size,
            |p, v| p.terrain.tectonics.hill_size = v,
            |_, size| Units::now().length(NoiseParams::planet_feature_m(size)),
          ),
          Self::slider(
            state,
            SliderSpec {
              label: "Height",
              min: 0.0,
              max: TectonicParams::MAX_HILL_HEIGHT as f64,
              step: 0.01,
              decimals: 2,
              get: |p| p.terrain.tectonics.hill_height as f64,
              set: |p, v| p.terrain.tectonics.hill_height = v.clamp(0.0, TectonicParams::MAX_HILL_HEIGHT as f64) as f32,
            },
          ),
        ]),
      ]);

      // First on the left: the overall relief, then how tall mountains and
      // deep rifts get within it.
      let terrain_disp = accordion(
        "Displacement",
        vec![
          Self::size_slider(
            state,
            "Strength",
            TerrainParams::STRENGTH,
            |p| p.terrain.displacement_amp * Planet::RADIUS as f64,
            |p, v| p.terrain.displacement_amp = v / Planet::RADIUS as f64,
            |_, m| Units::now().length(m),
          ),
          Self::slider(
            state,
            SliderSpec {
              label: "Mountain Height",
              min: 0.0,
              max: 1.0,
              step: 0.05,
              decimals: 2,
              get: |p| p.terrain.tectonics.mountain_height as f64,
              set: |p, v| p.terrain.tectonics.mountain_height = v.clamp(0.0, 1.0) as f32,
            },
          ),
          Self::slider(
            state,
            SliderSpec {
              label: "Rift Depth",
              min: 0.0,
              max: 1.0,
              step: 0.05,
              decimals: 2,
              get: |p| p.terrain.tectonics.rift_depth as f64,
              set: |p, v| p.terrain.tectonics.rift_depth = v.clamp(0.0, 1.0) as f32,
            },
          ),
          Self::shading_toggle(
            state,
            "Terrain shading mode",
            |p| p.terrain.flat_shading,
            |p, flat| p.terrain.flat_shading = flat,
          ),
        ],
      );

      let (source_get, source_set) = (state.clone(), state.clone());
      let terrain_source = accordion(
        "Land",
        vec![html! {
          div class="mt-2.5 flex items-center justify-between gap-2 text-sm" {
            span class="text-white/90" { "Source" }
            { toggle(
              "Where the land comes from",
              &[("Generated", TerrainSource::Procedural), ("Real Earth", TerrainSource::RealEarth)],
              move || source_get.params().terrain.source,
              move |source| source_set.choose_source(source),
            ) }
          }
        }],
      );
      let earth_relief = accordion(
        "Earth Elevation",
        vec![
          Self::slider(
            state,
            SliderSpec {
              label: "Exaggeration",
              min: EarthParams::EXAGGERATION.0 as f64,
              max: EarthParams::EXAGGERATION.1 as f64,
              step: 0.5,
              decimals: 1,
              get: |p| p.terrain.earth.exaggeration as f64,
              set: |p, v| p.terrain.earth.exaggeration = v as f32,
            },
          ),
          Self::slider(
            state,
            SliderSpec {
              label: "Fine Detail",
              min: 0.0,
              max: 1.0,
              step: 0.05,
              decimals: 2,
              get: |p| p.terrain.earth.micro_detail as f64,
              set: |p, v| p.terrain.earth.micro_detail = v as f32,
            },
          ),
          Self::shading_toggle(
            state,
            "Earth shading mode",
            |p| p.terrain.flat_shading,
            |p, flat| p.terrain.flat_shading = flat,
          ),
          html! {
            p class="mt-2.5 text-xs text-white/60" { "Heights: GEBCO Compilation Group" }
          },
        ],
      );
      // The cards of either source, while it's that one.
      let of_source = |source: TerrainSource, cards: Vec<Element>| -> Element {
        let (show, hide) = (state.clone(), state.clone());
        html! {
          div
            class:contents={ move || show.params().terrain.source == source }
            class:hidden={ move || hide.params().terrain.source != source }
          {
            { cards }
          }
        }
      };

      let terrain_normal_controls = Self::bump_controls(
        state,
        |p| &p.terrain.bump,
        |p| &mut p.terrain.bump,
        |p| &p.terrain.bump.noise,
        |p| &mut p.terrain.bump.noise,
      );
      let terrain_normal = accordion(
        "Normal",
        Self::enable_toggle(
          state,
          "Terrain normal map",
          |p| p.terrain.normal_enabled,
          |p, on| p.terrain.normal_enabled = on,
          terrain_normal_controls,
        ),
      );

      let mut terrain_albedo_noise_controls = vec![noise_group(
        "Albedo Noise",
        Self::OPEN_SIMPLEX_FBM,
        Self::noise_controls(
          state,
          NoiseDomain::Texture(terrain_tile_m),
          |p| &p.terrain.albedo_noise,
          |p| &mut p.terrain.albedo_noise,
        ),
      )];
      terrain_albedo_noise_controls.push(Self::slider(
        state,
        SliderSpec {
          label: "Lighten/Darken",
          min: 0.,
          max: 1.,
          step: 0.05,
          decimals: 2,
          get: |p| p.terrain.albedo_strength as f64,
          set: |p, v| p.terrain.albedo_strength = v.clamp(0., 1.) as f32,
        },
      ));
      let terrain_albedo_noise = accordion(
        "Albedo Texture",
        Self::enable_toggle(
          state,
          "Terrain albedo texture",
          |p| p.terrain.albedo_enabled,
          |p, on| p.terrain.albedo_enabled = on,
          terrain_albedo_noise_controls,
        ),
      );

      let [temperature, rain, variation] = Self::climate_controls(state);
      let climate = vec![accordion("Temperature", temperature), accordion("Rain and Snow", rain), accordion("Variation", variation)];
      let terrain_climate_biomes = accordion("Biomes by Climate", Self::climate_biome_controls(state));
      let mut biome_controls = Self::shape_biome_controls(state);
      biome_controls.push(Self::slider(
        state,
        SliderSpec {
          label: "Drainage",
          min: 0.,
          max: 1.,
          step: 0.05,
          decimals: 2,
          get: |p| p.terrain.drainage as f64,
          set: |p, v| p.terrain.drainage = v.clamp(0., 1.) as f32,
        },
      ));
      let terrain_biomes = accordion("Biomes by Shape", biome_controls);
      let mut border_controls = vec![noise_group(
        "Border Noise",
        Self::OPEN_SIMPLEX_FBM,
        Self::noise_controls(state, NoiseDomain::Planet, |p| &p.terrain.border_noise, |p| &mut p.terrain.border_noise),
      )];
      border_controls.insert(0, Self::slider(
        state,
        SliderSpec {
          label: "Wander",
          min: 0.,
          max: 1.,
          step: 0.05,
          decimals: 2,
          get: |p| p.terrain.border_strength as f64,
          set: |p, v| p.terrain.border_strength = v.clamp(0., 1.) as f32,
        },
      ));
      border_controls.insert(1, Self::slider(
        state,
        SliderSpec {
          label: "Blend",
          min: 0.,
          max: 30.,
          step: 0.5,
          decimals: 1,
          get: |p| p.terrain.band_transition as f64,
          set: |p, v| p.terrain.band_transition = v.clamp(0., 30.) as f32,
        },
      ));
      let terrain_borders = accordion("Biome Borders", border_controls);

      let mut terrain_rough_layered = Self::biome_pbr_sliders(
        state,
        0.04,
        1.0,
        |s| s.roughness as f64,
        |s, v| s.roughness = v.clamp(0.04, 1.0) as f32,
      );
      terrain_rough_layered.push(Self::slider(
        state,
        SliderSpec {
          label: "Blend",
          min: 0.0,
          max: 1.0,
          step: 0.02,
          decimals: 2,
          get: |p| p.terrain.roughness_blend as f64,
          set: |p, v| p.terrain.roughness_blend = v.clamp(0.0, 1.0) as f32,
        },
      ));
      let terrain_roughness = accordion(
        "Roughness",
        Self::mode_toggle(
          state,
          "Mode",
          "Terrain roughness mode",
          ("Single", "Layered"),
          |p| p.terrain.roughness_layered,
          |p, layered| p.terrain.roughness_layered = layered,
          vec![Self::slider(
            state,
            SliderSpec {
              label: "Roughness",
              min: 0.04,
              max: 1.0,
              step: 0.02,
              decimals: 2,
              get: |p| p.terrain.roughness as f64,
              set: |p, v| p.terrain.roughness = v.clamp(0.04, 1.0) as f32,
            },
          )],
          terrain_rough_layered,
        ),
      );

      // --- Reactive bindings for overlay visibility, mode groups, saves & bottom actions ---
      let overlay_show = app_state.clone();
      let overlay_hide = app_state.clone();
      let saves_state = state.clone();
      let save_row_state = state.clone();
      let card_show_state = state.clone();
      let card_hide_state = state.clone();
      let form_state = state.clone();

      let save_state = state.clone();
      let (reset_state, reset_tab) = (state.clone(), app_state.clone());
      // The real Earth has no plates to show.
      let views = [
        ("Biomes", GroundView::Biomes),
        ("Plates", GroundView::Plates),
        ("Temperature", GroundView::Temperature),
        ("Rain", GroundView::Rain),
        ("Clouds", GroundView::Clouds),
      ];
      let view_toggles: Vec<Element> = [TerrainSource::Procedural, TerrainSource::RealEarth]
        .into_iter()
        .map(|source| {
          let views: Vec<_> = views.iter().copied().filter(|v| source == TerrainSource::Procedural || v.1 != GroundView::Plates).collect();
          let (get, set) = (state.clone(), state.clone());
          of_source(source, vec![toggle("Ground View", &views, move || get.ground_view(), move |view| set.set_ground_view(view))])
        })
        .collect();
      let primary_click_state = state.clone();
      // Return launches, as the Launch button does: not while typing a name
      // (the save card takes it), nor with a dialog open (it takes it first).
      {
        let (launch_state, launch_app) = (state.clone(), app_state.clone());
        listen::<KeyboardEvent>(&window(), "keydown", ListenerOptions::new(), move |e| {
          if !matches!(e.code().as_str(), "Enter" | "NumpadEnter") || e.repeat() || e.default_prevented() {
            return;
          }
          let typing = e.target().is_some_and(|t| {
            t.dyn_ref::<HtmlInputElement>().is_some_and(|i| !matches!(i.type_().as_str(), "range" | "checkbox"))
          });
          if typing || !launch_app.generating() || launch_app.launching() || launch_state.launch_pending() {
            return;
          }
          // A focused button would take Return as a click of its own.
          e.prevent_default();
          launch_state.request_launch();
        })
        .owned();
      }

      let [heavens, air] = Self::sky_settings(state);
      let [clouds, cloud_look] = Self::cloud_settings(state);
      let [grass, thickness] = Self::vegetation_settings(state);
      // Shape on the left, surface on the right.
      let left = vec![
        Self::tab(app_state, BuilderTab::Terrain, vec![
          terrain_source,
          of_source(TerrainSource::RealEarth, vec![earth_relief]),
          of_source(TerrainSource::Procedural, vec![terrain_disp, terrain_boundaries, terrain_ridges]),
        ]),
        Self::tab(app_state, BuilderTab::Ocean, vec![water_disp]),
        Self::tab(app_state, BuilderTab::Biomes, climate),
        Self::tab(app_state, BuilderTab::Atmosphere, heavens.into_iter().chain(clouds).collect()),
        Self::tab(app_state, BuilderTab::Vegetation, grass),
      ];
      let right = vec![
        Self::tab(app_state, BuilderTab::Terrain, vec![terrain_normal, terrain_roughness]),
        Self::tab(app_state, BuilderTab::Ocean, vec![water_normal, water_material]),
        Self::tab(app_state, BuilderTab::Biomes, vec![terrain_climate_biomes, terrain_biomes, terrain_borders, terrain_albedo_noise]),
        Self::tab(app_state, BuilderTab::Atmosphere, air.into_iter().chain(cloud_look).collect()),
        Self::tab(app_state, BuilderTab::Vegetation, thickness),
      ];
      // Saved worlds, and the form to name one, at the foot of the left panel.
      let worlds = html! {
        div
          class="panel-scroll max-h-[240px] shrink-0 flex-col divide-y-2 divide-white/10 overflow-y-auto border-t-2 border-white/10 px-3"
          class:flex={ move || card_show_state.has_worlds() || card_show_state.save_draft().is_some() }
          class:hidden={ move || !card_hide_state.has_worlds() && card_hide_state.save_draft().is_none() }
        {
          if |form_state| form_state.save_draft().is_some() {
            { Self::save_form(&form_state) }
          }
          for |saves_state, save_row_state| name in saves_state.world_names(), key = name.clone() {
            { Self::save_row(&name, &save_row_state) }
          }
        }
      };
      let shown = app_state.clone();
      let panels = Panels::new(ctx, move || shown.generating() && !shown.launching());
      let titled = |names: fn(BuilderTab) -> &'static str| {
        let app = app_state.clone();
        move || names(app.tab()).to_owned()
      };
      let left = panels.panel(
        Side::Left,
        Look::Editor,
        titled(|tab| match tab {
          BuilderTab::Biomes => "Climate",
          BuilderTab::Atmosphere => "Sky",
          BuilderTab::Vegetation => "Grass",
          _ => "Shape",
        }),
        left,
        vec![worlds],
      );
      let right = panels.panel(
        Side::Right,
        Look::Editor,
        titled(|tab| match tab {
          BuilderTab::Biomes => "Ground",
          BuilderTab::Atmosphere => "Air and Weather",
          BuilderTab::Vegetation => "Where It Grows",
          _ => "Surface",
        }),
        right,
        Vec::new(),
      );
      let save_panels = panels.clone();
      let (globe_hide, plots_hide) = (app_state.clone(), app_state.clone());
      let (layers_show, layers_hide, layers_low, layers_high) = (app_state.clone(), app_state.clone(), app_state.clone(), app_state.clone());

      let settings = html! {
        div
          class="pointer-events-none fixed inset-0 z-20"
          class:block={ move || overlay_show.show_settings() }
          class:hidden={ move || !overlay_hide.show_settings() }
        {
          { Self::view_keys(state, app_state) }
          div class="pointer-events-none fixed left-5 top-[72px] bottom-[72px] flex" { { left } }
          div class="pointer-events-none fixed right-5 top-[72px] bottom-[72px] flex" { { right } }
          div class="fixed inset-x-5 bottom-5 grid grid-cols-[1fr_auto_1fr] items-end gap-2.5 [&_button]:pointer-events-auto" {
            div class="flex justify-start gap-2.5" {
              { button("Save", move |_| {
                // The name's typed in there.
                save_panels.open(Side::Left);
                save_state.begin_save();
              }) }
              { button("Reset", move |_| reset_state.reset(reset_tab.tab())) }
            }
            div {
              div class:hidden={ move || plots_hide.tab() != BuilderTab::Vegetation } { { Self::plot_buttons(state) } }
              // What to show of the globe, the same on every tab with it.
              div class:hidden={ move || globe_hide.tab().visits() } {
              { view_toggles }
              }
            }
            div class="flex justify-end gap-2.5" {
              { keyed_button("Launch", "↵", move |_| primary_click_state.request_launch()) }
            }
          }
        }
      };

      let ui = html! {
        div class="contents" {
          { settings }
          { Self::earth_notice(state) }
          // Over the middle of the bottom bar, or by itself where there's none.
          div
            class="pointer-events-none fixed inset-x-0 z-10 justify-center"
            class:"bottom-[66px]"={ move || layers_low.show_settings() }
            class:"bottom-5"={ move || !layers_high.show_settings() }
            class:flex={ move || layers_show.generating() && !layers_show.launching() }
            class:hidden={ move || !layers_hide.generating() || layers_hide.launching() }
          {
            div class="pointer-events-auto" { { Self::layer_buttons(state) } }
          }
          { Self::motion_panel(state, app_state, &panels) }
          { Self::gear_panel(state, app_state, &panels) }
          { Self::paint_panel(state, app_state, &panels) }
        }
      };

      (top_bar, ui)
    })
  }

  /// A row of a panel: `name`, and the `toggle` choosing it, all of them in line.
  fn choice(name: &str, toggle: Element) -> Element {
    html! {
      div class="grid grid-cols-[3.5rem_1fr] items-center gap-2 text-sm" {
        span class="text-white/90" { { name.to_owned() } }
        { toggle }
      }
    }
  }

  /// The car's panel, on the Vehicle tab and in the game while customizing it
  /// ([`AppState::car_view`]): a button for each ready-made
  /// paint, and a picker for any other color.
  fn paint_panel(state: &Rc<WorldGeneratorState>, app_state: &Rc<AppState>, panels: &Rc<Panels>) -> Element {
    let swatches: Vec<Element> = Paint::ALL
      .into_iter()
      .map(|(name, paint)| {
        let (lit, unlit, pressed, set) = (state.clone(), state.clone(), state.clone(), state.clone());
        html! {
          button
            type="button"
            title={ name }
            aria-label={ name }
            style={ format!("background:{}", rgb_to_hex(paint.0)) }
            class="h-9 rounded-[var(--radius-ui)] border-2 p-0 backdrop-blur-none transition-colors"
            class:"border-white ring-2 ring-white/35"={ move || lit.paint() == paint }
            class:"border-white/20 hover:border-white/60"={ move || unlit.paint() != paint }
            aria-pressed={ move || if pressed.paint() == paint { "true" } else { "false" } }
            @click={ move |_| set.choose_paint(paint) }
          {}
        }
      })
      .collect();
    let (named, shown, set) = (state.clone(), state.clone(), state.clone());
    let name = move || Paint::ALL.iter().find(|(_, paint)| *paint == named.paint()).map_or("Custom", |(name, _)| *name).to_owned();
    let (hint_show, hint_hide) = (app_state.clone(), app_state.clone());
    let rows = html! {
      div class="flex flex-col gap-2.5 py-3 text-sm" {
        div class="flex items-center justify-between" {
          span class="text-white/90" { "Paint" }
          span class="text-white/60" { { move || name() } }
        }
        div role="group" aria-label="Paint" class="grid grid-cols-5 gap-1.5" { { swatches } }
        label class="flex items-center justify-between" {
          span class="text-white/90" { "Custom color" }
          input
            type="color"
            prop:value={ move || rgb_to_hex(shown.paint().0) }
            @input={ move |e: Event| {
              let input = e.target().and_then(|target| target.dyn_into::<HtmlInputElement>().ok());
              if let Some(color) = input.and_then(|input| hex_to_rgb(&input.value())) {
                set.choose_paint(Paint(color));
              }
            } }
          {}
        }
      }
    };
    let (show, hide) = (app_state.clone(), app_state.clone());
    html! {
      div
        class="pointer-events-none fixed left-5 top-[72px] bottom-5 z-20 w-[280px] flex-col"
        class:flex={ move || show.viewing(BuilderTab::Vehicle) || show.car_view() }
        class:hidden={ move || !hide.viewing(BuilderTab::Vehicle) && !hide.car_view() }
      {
        { panels.panel(Side::Left, Look::Short, || "Car".to_owned(), vec![rows], Vec::new()) }
        // In the game only: what to do, at the top as while choosing where to
        // spawn.
        p
          class={ format!("{HINT_CARD} select-none items-center whitespace-nowrap px-4 py-2 text-sm font-medium text-white") }
          class:flex={ move || hint_show.car_view() }
          class:hidden={ move || !hint_hide.car_view() }
        {
          span { "Drag to look around the car" }
          span class="mx-3 h-4 w-px bg-white/25" aria-hidden="true" {}
          span { "Press" }
          { key_chip("G") }
          span { "again to exit" }
        }
      }
    }
  }

  /// The Player tab's panel: a row for each thing the player does, with the
  /// animations of it. Clicking one shows it.
  fn motion_panel(state: &Rc<WorldGeneratorState>, app_state: &Rc<AppState>, panels: &Rc<Panels>) -> Element {
    /// Each row's label, and its motions with the short labels of their buttons.
    const ROWS: [(&str, &[(&str, Motion)]); 6] = [
      ("Idle", &[("Std", Motion::Idle)]),
      ("Walk", &[("Std", Motion::Walk)]),
      ("Run", &[("Std", Motion::RunFemale)]),
      ("Jump", &[("Std", Motion::JumpStart), ("Run", Motion::RunJump), ("Land", Motion::JumpLand)]),
      ("Crouch", &[("Idle", Motion::CrouchIdle), ("Walk", Motion::CrouchWalk)]),
      ("Drive", &[("Std", Motion::Driving)]),
    ];
    let rows: Vec<Element> = ROWS
      .into_iter()
      .map(|(name, motions)| {
        let (get, set) = (state.clone(), state.clone());
        Self::choice(name, toggle(name, motions, move || get.motion(), move |motion| {
          set.motion.set_if_changed(motion);
        }))
      })
      .collect();
    let rows = html! { div class="flex flex-col gap-2 py-3" { { rows } } };

    let (show, hide) = (app_state.clone(), app_state.clone());
    html! {
      div
        class="pointer-events-none fixed left-5 top-[72px] bottom-5 z-20 w-[280px] flex-col"
        class:flex={ move || show.viewing(BuilderTab::Player) }
        class:hidden={ move || !hide.viewing(BuilderTab::Player) }
      {
        { panels.panel(Side::Left, Look::Short, || "Animations".to_owned(), vec![rows], Vec::new()) }
      }
    }
  }

  /// The Shuttle tab's panel: its landing gear, up or down.
  fn gear_panel(state: &Rc<WorldGeneratorState>, app_state: &Rc<AppState>, panels: &Rc<Panels>) -> Element {
    let (get, set) = (state.clone(), state.clone());
    let gear = toggle("Landing gear", &[("Up", false), ("Down", true)], move || get.gear_down(), move |down| {
      set.gear_down.set_if_changed(down);
    });
    let rows = html! { div class="py-3" { { Self::choice("Gear", gear) } } };
    let (show, hide) = (app_state.clone(), app_state.clone());
    html! {
      div
        class="pointer-events-none fixed left-5 top-[72px] bottom-5 z-20 w-[280px] flex-col"
        class:flex={ move || show.viewing(BuilderTab::Shuttle) }
        class:hidden={ move || !hide.viewing(BuilderTab::Shuttle) }
      {
        { panels.panel(Side::Left, Look::Short, || "Shuttle".to_owned(), vec![rows], Vec::new()) }
      }
    }
  }

  /// What one of the panels has on `tab`, shown while it's open.
  fn tab(app_state: &Rc<AppState>, tab: BuilderTab, settings: Vec<Element>) -> Element {
    let (show, hide) = (app_state.clone(), app_state.clone());
    html! {
      div
        class="divide-y-2 divide-white/10"
        class:block={ move || show.tab() == tab }
        class:hidden={ move || hide.tab() != tab }
      {
        { settings }
      }
    }
  }

  /// Says under the top bar how the real Earth is coming along, till it's here.
  fn earth_notice(state: &Rc<WorldGeneratorState>) -> Element {
    let (show, hide, status) = (state.clone(), state.clone(), state.clone());
    html! {
      div
        role="status"
        class="pointer-events-none fixed inset-x-0 top-[104px] z-50 justify-center px-5"
        class:flex={ move || show.earth_status.with(Option::is_some) }
        class:hidden={ move || hide.earth_status.with(Option::is_none) }
      {
        p class="rounded-[var(--radius-ui)] border-2 border-white/10 bg-black/70 px-3.5 py-2 text-sm text-white frost-editor" {
          { move || match status.earth_status.cloned() {
            Some(Err(why)) => format!("Can't load the Earth's elevation: {why}. Trying again."),
            _ => "Loading Earth Elevation".to_owned(),
          } }
        }
      }
    }
  }

  /// Renders the on-screen color guide explaining plate interiors and tectonic
  /// seam colors while the globe shows its **Plates**.
  fn plates_color_guide() -> Element {
    let swatch = |swatch_class: &'static str, title: &'static str, hint: &'static str| -> Element {
      html! {
        div class="flex items-center gap-1.5 whitespace-nowrap" {
          span class={ swatch_class } {}
          span class="text-xs font-semibold text-white" { { title } }
          span class="text-xs text-white/70" { { hint } }
        }
      }
    };

    html! {
      div class="fixed left-1/2 top-[112px] z-20 flex max-w-[calc(100vw-600px)] -translate-x-1/2 flex-wrap items-center justify-center gap-x-4 gap-y-1.5 rounded-[var(--radius-ui)] border-2 border-white/10 bg-black/55 px-3.5 py-2 frost-editor" {
        { swatch("inline-block h-3 w-3 shrink-0 rounded-full border-2 border-white/40 bg-[#5f8a52]", "Green", "Continental crust") }
        { swatch("inline-block h-3 w-3 shrink-0 rounded-full border-2 border-white/40 bg-[#3a6290]", "Blue", "Oceanic crust (darker = deeper)") }
        { swatch("inline-block h-3 w-3 shrink-0 rounded-full border-2 border-white/40 bg-[#f4f4f5]", "White", "Convergent (mountains / subduction)") }
        { swatch("inline-block h-3 w-3 shrink-0 rounded-full border-2 border-white/40 bg-[#14b8a6]", "Teal", "Divergent (rifts / ridges)") }
        { swatch("inline-block h-3 w-3 shrink-0 rounded-full border-2 border-white/40 bg-[#ef4444]", "Red", "Transform (shear fault)") }
      }
    }
  }

  /// **Land**, **Water** and **Clouds**, each lit while it's there, to hide or show it.
  fn layer_buttons(state: &Rc<WorldGeneratorState>) -> Element {
    let layer = |name: &'static str, hidden: fn(&WorldGeneratorState) -> bool, toggle: fn(&WorldGeneratorState)| {
      let (now, state) = (state.clone(), state.clone());
      compact_button(
        move || name.to_owned(),
        "",
        move || if hidden(&now) { Tone::Off } else { Tone::On },
        || true,
        Some(Box::new(move |_| toggle(&state))),
      )
    };
    html! {
      div role="group" aria-label="Layers" class="flex gap-1.5 rounded-[var(--radius-ui)] border-2 border-white/15 bg-black/35 p-1 frost-editor" {
        { layer("Land", |s| s.hide_land(), |s| s.toggle_hide_land()) }
        { layer("Water", |s| s.hide_water_in_terrain(), |s| s.toggle_hide_water()) }
        { layer("Clouds", |s| s.hide_clouds(), |s| s.toggle_hide_clouds()) }
      }
    }
  }

  /// Which biome's grass to look at on the **Vegetation** tab: all of them, or one.
  fn plot_buttons(state: &Rc<WorldGeneratorState>) -> Element {
    let plot = |name: &'static str, plot: Option<usize>| {
      let (now, state) = (state.clone(), state.clone());
      compact_button(
        move || name.to_owned(),
        "",
        move || if now.plot() == plot { Tone::On } else { Tone::Off },
        || true,
        Some(Box::new(move |_| {
          state.plot.set_if_changed(plot);
        })),
      )
    };
    let plots: Vec<Element> = std::iter::once(("All", None))
      .chain(Biomes::CLIMATE_NAMES.iter().enumerate().map(|(i, name)| (*name, Some(i))))
      .map(|(name, i)| plot(name, i))
      .collect();
    html! {
      div role="group" aria-label="Biome to look at" class="flex gap-1.5 rounded-[var(--radius-ui)] border-2 border-white/15 bg-black/35 p-1 frost-editor" {
        { plots }
      }
    }
  }

  /// The key to the plates or a climate map, each showing while its view is up.
  fn view_keys(state: &Rc<WorldGeneratorState>, app_state: &Rc<AppState>) -> Element {
    let keys: Vec<Element> = [GroundView::Plates, GroundView::Temperature, GroundView::Rain, GroundView::Clouds]
      .into_iter()
      .map(|view| {
        let (show, hide) = ((state.clone(), app_state.clone()), (state.clone(), app_state.clone()));
        let key = if view == GroundView::Plates { Self::plates_color_guide() } else { Self::climate_map_key(view) };
        html! {
          div
            class:contents={ move || show.0.ground_view() == view && !show.1.tab().visits() }
            class:hidden={ move || hide.0.ground_view() != view || hide.1.tab().visits() }
          {
            { key }
          }
        }
      })
      .collect();
    html! { div class="contents" { { keys } } }
  }

  /// Key to the grass layer view, while it's on: a block of color for each
  /// look, none blended (`LAYER_COLORS` in `grass_cull.wgsl` as the screen
  /// shows them).
  fn grass_lod_key(state: &Rc<WorldGeneratorState>, app_state: &Rc<AppState>) -> Element {
    /// Each look, nearest first: where it ends (m), what it is, its color.
    const LAYERS: [(f64, &str, &str); 2] = [
      (50., "Full clumps", "#ff0000"),
      (500., "Simple clumps", "#0059ff"),
    ];
    // Hard stops: each block its own color, from edge to edge.
    let share = 100. / LAYERS.len() as f32;
    let stops: Vec<String> = LAYERS
      .iter()
      .enumerate()
      .map(|(i, (.., c))| format!("{c} {:.2}% {:.2}%", i as f32 * share, (i + 1) as f32 * share))
      .collect();
    let bar = format!("background: linear-gradient(to right, {})", stops.join(", "));
    // One under the top bar in the game, one under a climate map's key in the
    // World Builder: whichever is where it's showing.
    let key = |building: bool, place: &'static str| {
      let (show, hide) = ((state.clone(), app_state.clone()), (state.clone(), app_state.clone()));
      let class = format!("pointer-events-none fixed left-1/2 {place} z-20 w-[420px] -translate-x-1/2 flex-col gap-1 rounded-[var(--radius-ui)] border-2 border-white/10 bg-black/55 px-4 pb-2 pt-2 frost-editor");
      let names: Vec<Element> = LAYERS
        .iter()
        .enumerate()
        .map(|(i, &(end, look, _))| {
          let app = app_state.clone();
          // The level can end full clumps sooner, and all grass.
          let reach = move || {
            let grass = app.quality().grass;
            if !grass.on() || (i > 0 && LAYERS[i - 1].0 >= grass.reach) {
              return "none".to_owned();
            }
            format!("to {}", Units::now().length(end.min(if i == 0 { grass.full.min(grass.reach) } else { grass.reach })))
          };
          html! {
            span class="flex flex-1 flex-col items-center text-[10px] leading-tight text-white/80" {
              span { { look } }
              span class="text-white/55" { { move || reach() } }
            }
          }
        })
        .collect();
      let bar = bar.clone();
      html! {
        div
          class={ class }
          class:flex={ move || show.0.show_grass_lod() && show.1.generating() == building }
          class:hidden={ move || !hide.0.show_grass_lod() || hide.1.generating() != building }
        {
          span class="text-xs font-semibold text-white" { "Grass layers" }
          div class="h-2.5 rounded-full border-2 border-white/30" style={ bar } {}
          div class="flex" { { names } }
          span class="text-[10px] leading-snug text-white/70" {
            "By distance from the eye. Fewer clumps are drawn the farther off, wider to cover the ground, and they sink into it toward the end."
          }
        }
      }
    };
    let (game, builder) = (key(false, "top-[72px]"), key(true, "top-[200px]"));
    html! { div class="contents" { { game } { builder } } }
  }

  /// Key to a climate map: its colors from one end to the other, with values
  /// along them.
  fn climate_map_key(map: GroundView) -> Element {
    let (title, stops, label): (&str, &[(f32, u32)], fn(f32) -> String) = match map {
      GroundView::Temperature => ("Temperature", &GroundView::TEMPERATURE_STOPS, |t| {
        let units = Units::now();
        format!("{:.0} {}", units.temperature(t as f64), units.degrees())
      }),
      GroundView::Rain => ("Rain and snow a year", &GroundView::RAIN_STOPS, |r| Units::now().rain(r as f64)),
      _ => ("Usually cloudy", &GroundView::CLOUD_STOPS, |c| format!("{:.0} %", c * 100.)),
    };
    let (first, last) = (stops[0].0, stops[stops.len() - 1].0);
    let at = |x: f32| (x - first) / (last - first) * 100.;
    let gradient = stops.iter().map(|(x, c)| format!("#{c:06x} {:.1}%", at(*x))).collect::<Vec<_>>().join(", ");
    let ticks: Vec<Element> = stops
      .iter()
      .map(|&(x, _)| {
        let style = format!("left: {:.1}%", at(x));
        html! {
          span class="absolute -translate-x-1/2 whitespace-nowrap text-[10px] text-white/80" style={ style } { { move || label(x) } }
        }
      })
      .collect();
    let bar = format!("background: linear-gradient(to right, {gradient})");
    html! {
      div class={ format!("{HINT_LOOK} fixed left-1/2 top-[112px] z-20 -translate-x-1/2 flex w-[420px] flex-col gap-1.5 px-4 pb-5 pt-2") } {
        span class="text-xs font-semibold text-white" { { title } }
        div class="h-2.5 rounded-full border-2 border-white/30" style={ bar } {}
        div class="relative mx-0" {
          { ticks }
        }
      }
    }
  }

  /// Save-name form row at the top of the saves card: a text input prefilled with
  /// the default name (the current world's name, or a fresh one) plus confirm and
  /// cancel icon buttons. `Enter` saves and `Escape` cancels.
  fn save_form(state: &Rc<WorldGeneratorState>) -> Element {
    let Some(default_name) = state.save_draft() else {
      return html! { div {} };
    };
    let key_state = state.clone();
    let input_el = html! {
      input
        type="text"
        value={ default_name }
        placeholder="World name"
        aria-label="World name"
        spellcheck="false"
        class="min-w-0 flex-1 rounded-[var(--radius-ui)] border-2 border-white/15 bg-black/30 px-2 py-1 text-sm text-white focus:border-white/30 focus:outline-none"
      {}
    };
    let Ok(input) = input_el.clone().dyn_into::<HtmlInputElement>() else {
      return input_el;
    };
    {
      let input = input.clone();
      listen::<KeyboardEvent>(&input_el, "keydown", ListenerOptions::new(), move |e| {
        match e.key().as_str() {
          "Enter" => {
            key_state.save_named(&input.value());
          }
          "Escape" => key_state.cancel_save(),
          _ => {}
        }
      })
      .owned();
    }
    // Focus and select the default name once the row is attached to the DOM.
    {
      let input = input.clone();
      gloo_timers::callback::Timeout::new(0, move || {
        let _ = input.focus();
        input.select();
      })
      .forget();
    }

    let confirm_state = state.clone();
    let cancel_state = state.clone();
    let confirm_input = input;
    html! {
      div class="flex items-center gap-2 py-2" {
        { input_el }
        { icon_button(icons::CONFIRM, "Save", move |_| {
          confirm_state.save_named(&confirm_input.value());
        }) }
        { icon_button(icons::CANCEL, "Cancel", move |_| cancel_state.cancel_save()) }
      }
    }
  }

  /// Renders one saved world row in the saves card: `<name>` with a **Load**
  /// icon button and a **⋮** menu with **Delete**, which asks first. The current
  /// world is highlighted.
  fn save_row(name: &str, state: &Rc<WorldGeneratorState>) -> Element {
    let load_state = state.clone();
    let load_name = name.to_owned();
    let del_state = state.clone();
    let del_name = name.to_owned();
    let active_state = state.clone();
    let inactive_state = state.clone();
    let active_name = name.to_owned();
    let inactive_name = name.to_owned();
    let label = name.to_owned();

    html! {
      div class="flex items-center gap-2 py-2" {
        span
          class="flex-1 truncate text-sm"
          class:"font-semibold text-white"={ move || active_state.active_world().as_deref() == Some(active_name.as_str()) }
          class:"text-white/80"={ move || inactive_state.active_world().as_deref() != Some(inactive_name.as_str()) }
        {
          { label }
        }
        { icon_button(icons::LOAD, "Load", move |_| { load_state.load_world(&load_name); }) }
        { more_menu("More", vec![MenuItem {
          label: "Delete",
          danger: true,
          action: Box::new(move || {
            let (state, name) = (del_state.clone(), del_name.clone());
            confirm(Confirm {
              title: "Delete world".to_owned(),
              subject: name.clone(),
              message: "The saved world is gone for good. Games played on it keep their own copy.".to_owned(),
              confirm: "Delete",
              danger: true,
              on_confirm: Box::new(move || {
                state.delete_world(&name);
              }),
            });
          }),
        }]) }
      }
    }
  }

  /// One row per biome that goes by the shape of the land: its name, where it
  /// begins (elevation, or steepness for the cliff face) and its color.
  fn shape_biome_controls(state: &Rc<WorldGeneratorState>) -> Vec<Element> {
    const ELEVATION: &str = "Begins at this elevation (% of displacement strength, 0 = sea level)";
    let start = |min, hint, get: fn(&PlanetParams) -> f32, get_mut: fn(&mut PlanetParams) -> &mut f32| {
      Self::place_input(state, (min, if min < 0. { 100. } else { 90. }), hint, get, get_mut)
    };
    let row = |idx: usize, input: Element, unit: &str| {
      let name = Biomes::SHAPE_NAMES[idx];
      let color = Self::color_input(state, move |p| p.terrain.biomes.by_shape()[idx].finish.color, move |p, rgb| {
        p.terrain.biomes.by_shape_mut()[idx].finish.color = rgb;
      });
      html! {
        div class="mt-2 flex items-center gap-1.5 text-sm" {
          span class="flex-1 text-white/90" { { name } }
          { input }
          span class="w-3 text-white/50" { { unit } }
          { color }
        }
      }
    };
    let inland = html! {
      div class="mt-2 flex items-center gap-1.5 text-sm" {
        span class="flex-1 text-white/90" { "Inland" }
        {
          start(
            -100.,
            "The beach ends and the climate's biomes begin at this elevation (% of displacement strength)",
            |p| p.terrain.biomes.inland,
            |p| &mut p.terrain.biomes.inland,
          )
        }
        span class="mr-11 w-3 text-white/50" { "%" }
      }
    };
    vec![
      row(0, start(-100., ELEVATION, |p| p.terrain.biomes.ocean_deep.start, |p| &mut p.terrain.biomes.ocean_deep.start), "%"),
      row(1, start(-100., ELEVATION, |p| p.terrain.biomes.underwater.start, |p| &mut p.terrain.biomes.underwater.start), "%"),
      row(2, start(-100., ELEVATION, |p| p.terrain.biomes.shoreline.start, |p| &mut p.terrain.biomes.shoreline.start), "%"),
      inland,
      row(
        3,
        start(
          -100.,
          "Tundra above this elevation (% of displacement strength) is bare rock",
          |p| p.terrain.biomes.highland.start,
          |p| &mut p.terrain.biomes.highland.start,
        ),
        "%",
      ),
      row(
        4,
        start(
          0.,
          "Covers ground steeper than this, above the sea",
          |p| p.terrain.biomes.cliff_face.start,
          |p| &mut p.terrain.biomes.cliff_face.start,
        ),
        "°",
      ),
    ]
  }

  /// One row per biome that goes by climate: its name, the temperature and rain
  /// it's most at home in, and its color.
  fn climate_biome_controls(state: &Rc<WorldGeneratorState>) -> Vec<Element> {
    let heading = html! {
      div class="mt-2 flex items-center gap-1.5 text-xs text-white/50" {
        span class="flex-1" { "At home at" }
        span class="w-16" { { || Units::now().degrees() } }
        span class="w-16" { { || format!("{}/year", Units::now().rain_unit()) } }
        span class="w-11" {}
      }
    };
    let row = |(idx, name): (usize, &'static str)| {
      // A field in each of the units, of which the chosen one's shows.
      type Convert = fn(Units, f64) -> f64;
      let place = |class: &str, (min, max): (f64, f64), hint, get: fn(&ClimateBiome) -> f32, get_mut: fn(&mut ClimateBiome) -> &mut f32, (to, from): (Convert, Convert)| {
        let fields: Vec<Element> = Units::ALL
          .into_iter()
          .map(|(_, units)| {
            let field = Self::place_input_sized(
              state,
              class,
              (to(units, min).round() as f32, to(units, max).round() as f32),
              hint,
              // To a tenth, as much as fits: the digits after come from converting.
              move |p| ((to(units, get(p.terrain.biomes.by_climate()[idx]) as f64) * 10.).round() / 10.) as f32,
              move |p, v| *get_mut(p.terrain.biomes.by_climate_mut()[idx]) = from(units, v as f64).clamp(min, max) as f32,
            );
            let _ = field.class_list().remove_1("px-2");
            let _ = field.class_list().add_1("px-1.5");
            let shown = field.clone();
            create_effect(move || {
              let _ = shown.class_list().toggle_with_force("hidden", Units::now() != units);
            });
            field
          })
          .collect();
        html! { div class="contents" { { fields } } }
      };
      let temperature = place(
        "w-16",
        (-60., 60.),
        "Yearly mean temperature it's most at home in",
        |b| b.temperature,
        |b| &mut b.temperature,
        (Units::temperature, Units::celsius),
      );
      let rain = place(
        "w-16",
        (0., 5_000.),
        "Rain and snow it's most at home in",
        |b| b.precipitation,
        |b| &mut b.precipitation,
        (|units, mm| mm / units.rain_mm(), |units, rain| rain * units.rain_mm()),
      );
      let color = Self::color_input(state, move |p| p.terrain.biomes.by_climate()[idx].finish.color, move |p, rgb| {
        p.terrain.biomes.by_climate_mut()[idx].finish.color = rgb;
      });
      html! {
        div class="mt-2 flex items-center gap-1.5 text-sm" {
          span class="flex-1 text-white/90" { { name } }
          { temperature }
          { rain }
          { color }
        }
      }
    };
    std::iter::once(heading).chain(Biomes::CLIMATE_NAMES.into_iter().enumerate().map(row)).collect()
  }

  /// [`Self::place_input_sized`] at the usual width, for a setting that can be
  /// borrowed.
  fn place_input(
    state: &Rc<WorldGeneratorState>,
    range: (f32, f32),
    hint: &str,
    get: fn(&PlanetParams) -> f32,
    get_mut: fn(&mut PlanetParams) -> &mut f32,
  ) -> Element {
    Self::place_input_sized(state, "w-20", range, hint, get, move |p, v| *get_mut(p) = v)
  }

  /// A number field for where a biome is: no label, `hint` on hover.
  fn place_input_sized(
    state: &Rc<WorldGeneratorState>,
    width: &str,
    (min, max): (f32, f32),
    hint: &str,
    get: impl Fn(&PlanetParams) -> f32 + 'static,
    set: impl Fn(&mut PlanetParams, f32) + 'static,
  ) -> Element {
    let spec = NumberSpec { label: "", min: min as f64, max: max as f64, step: if max > 1_000. { 50. } else { 1. } };
    // Rounded: an f32 made into an f64 has digits nobody typed.
    let get = move |p: &PlanetParams| (get(p) as f64 * 1e3).round() / 1e3;
    let field = Self::number_input(state, spec, get, move |p, v| set(p, (v as f32).clamp(min, max)));
    field.set_class_name(&field.class_name().replace("w-24", width));
    let _ = field.set_attribute("title", hint);
    field
  }

  /// A color picker for an sRGB setting.
  fn color_input(
    state: &Rc<WorldGeneratorState>,
    get: impl Fn(&PlanetParams) -> [u8; 3] + 'static,
    set: impl Fn(&mut PlanetParams, [u8; 3]) + 'static,
  ) -> Element {
    let (on_set, on_sync) = (state.clone(), state.clone());
    html! {
      input
        type="color"
        prop:value={ move || rgb_to_hex(get(&on_sync.params())) }
        @input={ move |e: Event| {
          let Some(target) = e.target() else { return };
          let Ok(input) = target.dyn_into::<HtmlInputElement>() else { return };
          if let Some(rgb) = hex_to_rgb(&input.value()) {
            on_set.update(|p| set(p, rgb));
          }
        } }
      {}
    }
  }

  /// The settings of [`PlanetParams::climate`]: temperature, then rain, then how both
  /// vary from place to place.
  fn climate_controls(state: &Rc<WorldGeneratorState>) -> [Vec<Element>; 3] {
    let slider = |label, (min, max): (f64, f64), step, decimals, get, set| {
      Self::slider(state, SliderSpec { label, min, max, step, decimals, get, set })
    };
    // Metric underneath, whatever their label says.
    let shown = |label: &'static str, (min, max): (f64, f64), step, get: fn(&PlanetParams) -> f64, set: fn(&mut PlanetParams, f64), show: fn(f64) -> String| {
      let (on_label, on_get, on_set) = (state.clone(), state.clone(), state.clone());
      Self::range_row(
        NumberSpec { label, min, max, step },
        move || format!("{label}: {}", show(get(&on_label.params()))),
        move || get(&on_get.params()),
        move |v| on_set.update(|p| set(p, v)),
      )
    };
    let degrees: fn(f64) -> String = |t| format!("{:.0} {}", Units::now().temperature(t), Units::now().degrees());
    let apart: fn(f64) -> String = |t| format!("{:.0} {}", Units::now().warmer(t), Units::now().degrees());
    let give: fn(f64) -> String = |t| format!("±{:.1} {}", Units::now().warmer(t), Units::now().degrees());
    let depth: fn(f64) -> String = |r| Units::now().rain(r);
    let temperature = vec![
      slider("Sun Strength", (0.5, 1.5), 0.01, 2, |p| p.climate.sun_strength as f64, |p, v| p.climate.sun_strength = v as f32),
      slider("Axial Tilt °", (0., 90.), 0.5, 1, |p| p.climate.axial_tilt as f64, |p, v| p.climate.axial_tilt = v as f32),
      shown("Peaks Colder", (0., 100.), 1., |p| p.climate.peak_cooling as f64, |p, v| p.climate.peak_cooling = v as f32, apart),
      shown("Sea Freezes", (-40., 5.), 0.5, |p| p.climate.sea_freezes as f64, |p, v| p.climate.sea_freezes = v as f32, degrees),
    ];
    let rain = vec![
      shown("Equator", (0., 5_000.), 50., |p| p.climate.equator_rain as f64, |p, v| p.climate.equator_rain = v as f32, depth),
      shown("Desert Belts", (0., 2_000.), 10., |p| p.climate.desert_rain as f64, |p, v| p.climate.desert_rain = v as f32, depth),
      slider("Desert Latitude °", (5., 80.), 1., 0, |p| p.climate.desert_latitude as f64, |p, v| p.climate.desert_latitude = v as f32),
      slider("Recovers Within °", (1., 60.), 1., 0, |p| p.climate.recovery as f64, |p, v| p.climate.recovery = v as f32),
      shown("Beyond", (0., 3_000.), 50., |p| p.climate.temperate_rain as f64, |p, v| p.climate.temperate_rain = v as f32, depth),
    ];
    let mut variation = vec![
      shown(
        "Temperature",
        (0., 20.),
        0.5,
        |p| p.climate.temperature_variation as f64,
        |p, v| p.climate.temperature_variation = v as f32,
        give,
      ),
      shown("Rain", (0., 1_500.), 25., |p| p.climate.rain_variation as f64, |p, v| p.climate.rain_variation = v as f32, |r| format!("±{}", Units::now().rain(r))),
    ];
    variation.push(noise_group(
      "Variation Noise",
      Self::OPEN_SIMPLEX_FBM,
      Self::noise_controls(state, NoiseDomain::Planet, |p| &p.climate.variation, |p| &mut p.climate.variation),
    ));
    [temperature, rain, variation]
  }

  /// One range slider per biome (shape biomes then climate biomes), editing a
  /// scalar field of [`Finish`] (currently `roughness`).
  fn biome_pbr_sliders(
    state: &Rc<WorldGeneratorState>,
    min: f64,
    max: f64,
    get: fn(&Finish) -> f64,
    set: fn(&mut Finish, f64),
  ) -> Vec<Element> {
    let names = Biomes::SHAPE_NAMES.into_iter().chain(Biomes::CLIMATE_NAMES);
    let row = |(idx, label)| {
      Self::slider_field(
        state,
        NumberSpec {
          label,
          min,
          max,
          step: 0.02,
        },
        2,
        move |p| p.terrain.biomes.finishes().nth(idx).map_or(0., |(_, finish)| get(finish)),
        move |p, v| {
          if let Some(finish) = p.terrain.biomes.finishes_mut().nth(idx) {
            set(finish, v);
          }
        },
      )
    };
    names.enumerate().map(row).collect()
  }

  /// `Enabled: [Off] [On]` toggle row followed by `controls`, which are shown only
  /// while the feature (for example a normal map or albedo texture) is enabled.
  fn enable_toggle(
    state: &Rc<WorldGeneratorState>,
    aria_label: &'static str,
    get: fn(&PlanetParams) -> bool,
    set: fn(&mut PlanetParams, bool),
    controls: Vec<Element>,
  ) -> Vec<Element> {
    Self::mode_toggle(
      state,
      "Enabled",
      aria_label,
      ("Off", "On"),
      get,
      set,
      Vec::new(),
      controls,
    )
  }

  /// `label: [off] [on]` segmented toggle row followed by two control groups:
  /// `off_controls` shown while `get` is `false`, `on_controls` while it is `true`.
  #[allow(clippy::too_many_arguments)]
  fn mode_toggle(
    state: &Rc<WorldGeneratorState>,
    label: &'static str,
    aria_label: &'static str,
    (off_label, on_label): (&'static str, &'static str),
    get: fn(&PlanetParams) -> bool,
    set: fn(&mut PlanetParams, bool),
    off_controls: Vec<Element>,
    on_controls: Vec<Element>,
  ) -> Vec<Element> {
    let st_get = state.clone();
    let st_set = state.clone();
    let st_off_show = state.clone();
    let st_off_hide = state.clone();
    let st_on_show = state.clone();
    let st_on_hide = state.clone();
    let mut rows = vec![html! {
      div class="mt-2.5 flex items-center justify-between gap-2 text-sm" {
        span class="text-white/90" { { label } }
        { toggle(
          aria_label,
          &[(off_label, false), (on_label, true)],
          move || get(&st_get.params()),
          move |on| st_set.update(|p| set(p, on)),
        ) }
      }
    }];
    if !off_controls.is_empty() {
      rows.push(html! {
        div
          class="flex-col"
          class:flex={ move || !get(&st_off_show.params()) }
          class:hidden={ move || get(&st_off_hide.params()) }
        {
          { off_controls }
        }
      });
    }
    rows.push(html! {
      div
        class="flex-col"
        class:flex={ move || get(&st_on_show.params()) }
        class:hidden={ move || !get(&st_on_hide.params()) }
      {
        { on_controls }
      }
    });
    rows
  }

  /// Segmented `[Smooth] [Flat]` shading toggle row built with [`toggle`].
  fn shading_toggle(
    state: &Rc<WorldGeneratorState>,
    aria_label: &'static str,
    get: fn(&PlanetParams) -> bool,
    set: fn(&mut PlanetParams, bool),
  ) -> Element {
    let st_get = state.clone();
    let st_set = state.clone();
    html! {
      div class="mt-2.5 flex items-center justify-between gap-2 text-sm" {
        span class="text-white/90" { "Shading" }
        { toggle(
          aria_label,
          &[("Smooth", false), ("Flat", true)],
          move || get(&st_get.params()),
          move |flat| st_set.update(|p| set(p, flat)),
        ) }
      }
    }
  }

  /// Reusable [`NoiseParams`] control group (`Random Seed`, `Size`, `Details`,
  /// `Persistence`, `Lacunarity`) shared across wave, ridge, normal-map,
  /// climate-variation, biome-border, and albedo sections.
  fn noise_controls(
    state: &Rc<WorldGeneratorState>,
    domain: NoiseDomain,
    get: fn(&PlanetParams) -> &NoiseParams,
    get_mut: fn(&mut PlanetParams) -> &mut NoiseParams,
  ) -> Vec<Element> {
    let (size_range, size_label): ((f64, f64), Box<dyn Fn(&PlanetParams, f64) -> String>) =
      match domain {
        NoiseDomain::Planet => (
          (1.0, NoiseParams::MAX_PLANET_SIZE),
          Box::new(|_, size| Units::now().length(NoiseParams::planet_feature_m(size))),
        ),
        NoiseDomain::Bump => (
          (BumpParams::MIN_SIZE, NoiseParams::MAX_PLANET_SIZE),
          Box::new(|_, size| Units::now().length(NoiseParams::planet_feature_m(size))),
        ),
        NoiseDomain::Texture(tile_m) => (
          (1.0, Planet::NORMAL_MAP_SIZE as f64),
          Box::new(move |p, size| {
            Units::now().length(size / Planet::NORMAL_MAP_SIZE as f64 * tile_m(p))
          }),
        ),
      };
    vec![
      Self::seed_field(
        state,
        "Random Seed",
        move |p| get(p).seed as f64,
        move |p, v| get_mut(p).seed = v.round().max(0.) as u32,
      ),
      Self::size_slider(
        state,
        "Size",
        size_range,
        move |p| get(p).size,
        move |p, v| get_mut(p).size = v,
        size_label,
      ),
      Self::slider_field(
        state,
        NumberSpec {
          label: "Details",
          min: 1.,
          max: NoiseParams::MAX_DETAILS as f64,
          step: 1.,
        },
        0,
        move |p| get(p).details as f64,
        move |p, v| {
          get_mut(p).details = v.round().clamp(1., NoiseParams::MAX_DETAILS as f64) as usize
        },
      ),
      Self::slider_field(
        state,
        NumberSpec {
          label: "Persistence",
          min: 0.,
          max: 1.,
          step: 0.05,
        },
        2,
        move |p| get(p).persistence,
        move |p, v| get_mut(p).persistence = v.clamp(0., 1.),
      ),
      Self::slider_field(
        state,
        NumberSpec {
          label: "Lacunarity",
          min: NoiseParams::LACUNARITY_RANGE.0,
          max: NoiseParams::LACUNARITY_RANGE.1,
          step: 0.05,
        },
        2,
        move |p| get(p).lacunarity,
        move |p, v| {
          get_mut(p).lacunarity = v.clamp(NoiseParams::LACUNARITY_RANGE.0, NoiseParams::LACUNARITY_RANGE.1)
        },
      ),
    ]
  }

  /// Normal map controls: the shared noise group ([`Self::noise_controls`]:
  /// `Random Seed`, `Size`, `Details`, `Persistence`, `Lacunarity`) followed by
  /// `Strength` (bump depth relative to `Size`), like displacement.
  fn bump_controls(
    state: &Rc<WorldGeneratorState>,
    get: fn(&PlanetParams) -> &BumpParams,
    get_mut: fn(&mut PlanetParams) -> &mut BumpParams,
    get_noise: fn(&PlanetParams) -> &NoiseParams,
    get_noise_mut: fn(&mut PlanetParams) -> &mut NoiseParams,
  ) -> Vec<Element> {
    // Worked out per pixel in the PBR shader (`bump_height_gradient`).
    let mut controls = vec![noise_group(
      "Bump Noise",
      "Gradient fBm (Perlin) · per pixel",
      Self::noise_controls(state, NoiseDomain::Bump, get_noise, get_noise_mut),
    )];
    let max = BumpParams::MAX_STRENGTH as f64;
    controls.push(Self::slider_field(
      state,
      NumberSpec {
        label: "Strength",
        min: 0.,
        max,
        step: 0.01,
      },
      2,
      move |p| get(p).strength as f64,
      move |p, v| get_mut(p).strength = v.clamp(0., max) as f32,
    ));
    controls
  }

  /// Logarithmic range slider for a value in `min..=max`, labelled by `describe`
  /// (e.g. `Size: 12.3 km` or `Strength: 850 m`). Rounds to 3 significant digits
  /// so both fine detail and planet-scale features remain easy to dial in.
  fn size_slider(
    state: &Rc<WorldGeneratorState>,
    label: &'static str,
    (min, max): (f64, f64),
    get: impl Fn(&PlanetParams) -> f64 + 'static,
    set: impl Fn(&mut PlanetParams, f64) + 'static,
    describe: impl Fn(&PlanetParams, f64) -> String + 'static,
  ) -> Element {
    let get = Rc::new(get);
    let get_label = get.clone();
    let get_sync = get;
    let state_label = state.clone();
    let state_input = state.clone();
    let state_sync = state.clone();
    let (lo, hi) = (min.ln(), max.ln());
    let step = (hi - lo) / 500.0;

    html! {
      label class="mt-2.5 flex flex-col gap-1 text-sm" {
        span class="text-white/90" {
          { move || {
            let p = state_label.params();
            format!("{label}: {}", describe(&p, get_label(&p)))
          } }
        }
        input
          type="range"
          min={ lo }
          max={ hi }
          step={ step }
          prop:value={ move || format!("{}", get_sync(&state_sync.params()).clamp(min, max).ln()) }
          @input={ move |e: Event| {
            let Some(target) = e.target() else { return };
            let Ok(input) = target.dyn_into::<HtmlInputElement>() else { return };
            if let Ok(v) = input.value().parse::<f64>() {
              // Keep 3 significant digits so tiny (cm) and huge (km) values both round sensibly.
              let raw = v.exp();
              let unit = 10f64.powf(raw.log10().floor() - 2.0);
              let size = ((raw / unit).round() * unit).clamp(min, max);
              state_input.update(|p| set(p, size));
            }
          } }
        {}
      }
    }
  }

  /// A seed row: its number input plus a die button that rolls a new seed
  /// for this setting alone.
  fn seed_field(
    state: &Rc<WorldGeneratorState>,
    label: &'static str,
    get: impl Fn(&PlanetParams) -> f64 + 'static,
    set: impl Fn(&mut PlanetParams, f64) + 'static,
  ) -> Element {
    let set = Rc::new(set);
    let set_input = set.clone();
    let input_el = Self::number_input(
      state,
      NumberSpec {
        label,
        min: 0.,
        max: 999_999.,
        step: 1.,
      },
      get,
      move |p, v| set_input(p, v),
    );
    let roll_state = state.clone();
    let roll = icon_button(icons::DICE, &format!("Random {}", label.to_lowercase()), move |_| {
      let seed = roll_state.random_seed() as f64;
      roll_state.update(|p| set(p, seed));
    });
    html! {
      div class="mt-2.5 flex items-center justify-between gap-2 text-sm" {
        span class="text-white/90" { { format!("{label}:") } }
        div class="flex items-center gap-1.5" {
          { input_el }
          { roll }
        }
      }
    }
  }

  /// A reactive `<input type="number">` (as in [`Self::seed_field`]): edits
  /// write through `set`, and it follows `get` when params change elsewhere.
  fn number_input(
    state: &Rc<WorldGeneratorState>,
    spec: NumberSpec,
    get: impl Fn(&PlanetParams) -> f64 + 'static,
    set: impl Fn(&mut PlanetParams, f64) + 'static,
  ) -> Element {
    let state_input = state.clone();
    let state_sync = state.clone();

    let input_el = html! {
      input
        type="number"
        min={ spec.min }
        max={ spec.max }
        step={ spec.step }
        class="w-24 rounded-[var(--radius-ui)] border-2 border-white/15 bg-black/30 px-2 py-1 text-sm text-white focus:border-white/30 focus:outline-none"
        @input={ move |e: Event| {
          let Some(target) = e.target() else { return };
          let Ok(input) = target.dyn_into::<HtmlInputElement>() else { return };
          if let Ok(val) = input.value().parse::<f64>() {
            if val.is_finite() {
              state_input.update(|p| set(p, val));
            }
          }
        } }
      {}
    };

    if let Ok(input) = input_el.clone().dyn_into::<HtmlInputElement>() {
      create_effect(move || {
        let val = (get(&state_sync.params()) * 1e6).round() / 1e6;
        let matches = input
          .value()
          .parse::<f64>()
          .map(|cur| (cur - val).abs() <= 1e-6)
          .unwrap_or(false);
        if !matches {
          input.set_value(&format!("{val}"));
        }
      });
    }
    input_el
  }

  /// The **Vegetation** tab's settings, [`Vegetation`]: how the grass grows, and how thick
  /// in each biome. Under those, which of the plots of it to look at.
  fn vegetation_settings(state: &Rc<WorldGeneratorState>) -> [Vec<Element>; 2] {
    let slider = |label, (min, max): (f32, f32), step, decimals, get, set| {
      Self::slider(state, SliderSpec { label, min: min as f64, max: max as f64, step, decimals, get, set })
    };
    let blades = vec![
      slider("Height (× usual)", Vegetation::HEIGHT, 0.05, 2, |p| p.terrain.vegetation.height as f64, |p, v| p.terrain.vegetation.height = v as f32),
      slider("Unevenness", Vegetation::SHARE, 0.05, 2, |p| p.terrain.vegetation.uneven as f64, |p, v| p.terrain.vegetation.uneven = v as f32),
    ];
    let (label, get, set) = (state.clone(), state.clone(), state.clone());
    let bare = |state: &WorldGeneratorState| state.params.with(|p| p.terrain.vegetation.bare);
    let patches = vec![
      Self::range_row(
        NumberSpec { label: "Bare Patches", min: 0., max: 1., step: 0.01 },
        move || format!("Bare Patches: {:.0} %", bare(&label) * 100.),
        move || bare(&get) as f64,
        move |v| set.update(|p| p.terrain.vegetation.bare = v as f32),
      ),
      slider("Patch Size (m)", Vegetation::PATCH, 0.5, 1, |p| p.terrain.vegetation.patch_size as f64, |p, v| p.terrain.vegetation.patch_size = v as f32),
    ];
    let thickness: Vec<Element> = Biomes::CLIMATE_NAMES
      .iter()
      .enumerate()
      .map(|(i, name)| {
        let (label, get, set) = (state.clone(), state.clone(), state.clone());
        let of = move |state: &WorldGeneratorState| state.params.with(|p| p.terrain.vegetation.thickness[i]);
        Self::range_row(
          NumberSpec { label: name, min: 0., max: 1., step: 0.01 },
          move || format!("{name}: {:.0} %", of(&label) * 100.),
          move || of(&get) as f64,
          move |v| set.update(|p| p.terrain.vegetation.thickness[i] = v as f32),
        )
      })
      .collect();
    [
      vec![accordion("Blades", blades), accordion("Patches", patches)],
      vec![accordion("Thickness", thickness)],
    ]
  }

  /// The sun's and the moon's, and the air's: the settings of [`SkyParams`]. The time
  /// is the time under the camera, which is where the player lands.
  fn sky_settings(state: &Rc<WorldGeneratorState>) -> [Vec<Element>; 2] {
    let range = |label, (min, max): (f32, f32), step| NumberSpec { label, min: min as f64, max: max as f64, step };
    let (on_label, on_get, on_set) = (state.clone(), state.clone(), state.clone());
    let time = Self::range_row(
      range("Time of Day", (0., 24.), 0.05),
      move || format!("Time of Day: {}", format_time(on_label.view_time())),
      move || on_get.view_time() as f64,
      move |v| {
        let place = on_set.view_place.cloned().into();
        on_set.update_sky(|s| s.set_local_time(place, v as f32));
      },
    );
    let day = Self::sky_slider(
      state,
      range("Day Length", SkyParams::DAY_MINUTES, 1.),
      |s| if s.day_minutes > 0. { format!("{:.0} min", s.day_minutes) } else { "sun stands still".to_owned() },
      |s| s.day_minutes as f64,
      |s, v| s.day_minutes = v as f32,
    );
    let moon = Self::sky_slider(
      state,
      range("Moon", (0., SkyParams::MONTH), 0.01),
      |s| s.moon_phase().to_owned(),
      |s| s.moon_days as f64,
      |s, v| s.moon_days = v.min(SkyParams::MONTH as f64 - 0.01) as f32,
    );
    fn times(light: f32) -> String {
      format!("{light:.1} × usual")
    }
    let moonlight = Self::sky_slider(state, range("Moonlight", SkyParams::NIGHT, 0.1), |s| times(s.moonlight), |s| s.moonlight as f64, |s, v| s.moonlight = v as f32);
    let starlight = Self::sky_slider(state, range("Starlight", SkyParams::NIGHT, 0.1), |s| times(s.starlight), |s| s.starlight as f64, |s, v| s.starlight = v as f32);
    let amount = vec![
      Self::sky_slider(state, range("Height", SkyParams::HEIGHT, 50.), |s| Units::now().length(s.height as f64), |s| s.height as f64, |s, v| s.height = v as f32),
      Self::sky_slider(state, range("Air", SkyParams::DENSITY, 0.1), |s| format!("{:.1} × Earth", s.density), |s| s.density as f64, |s, v| s.density = v as f32),
    ];
    let color = vec![
      Self::sky_slider(state, range("Haze", SkyParams::HAZE, 0.1), |s| format!("{:.1} × clear day", s.haze), |s| s.haze as f64, |s, v| s.haze = v as f32),
      Self::sky_slider(state, range("Sunset Color", SkyParams::SUNSET, 0.05), |s| format!("{:.2} × Earth", s.sunset), |s| s.sunset as f64, |s, v| s.sunset = v as f32),
    ];
    [
      vec![accordion("Sun", vec![time, day]), accordion("Moon", vec![moon, moonlight]), accordion("Stars", vec![starlight])],
      vec![accordion("Air", amount), accordion("Air Color", color)],
    ]
  }

  /// The clouds' settings on the **Atmosphere** tab, for its left and right panel:
  /// coverage, density, altitude/thickness, weather noise, and wind. Regional
  /// cloudiness is driven by the climate.
  fn cloud_settings(state: &Rc<WorldGeneratorState>) -> [Vec<Element>; 2] {
    let range = |label, (min, max): (f32, f32), step| NumberSpec { label, min: min as f64, max: max as f64, step };
    let amount = vec![
      Self::sky_slider(state, range("Cover", CloudParams::COVER, 0.05), |s| format!("{:.2} × usual", s.clouds.cover), |s| s.clouds.cover as f64, |s, v| s.clouds.cover = v as f32),
      Self::sky_slider(state, range("Density", CloudParams::DENSITY, 0.05), |s| format!("{:.2} × real clouds", s.clouds.density), |s| s.clouds.density as f64, |s, v| s.clouds.density = v as f32),
    ];
    // The weather: gradient noise (`weather_pattern` in `clouds.wgsl`),
    // swirled, carried by the wind.
    let weather = noise_group("Weather", "Gradient fBm (Perlin), swirled · per texel", vec![
      Self::sky_slider(state, range("Weather Size", CloudParams::SIZE, 50.), |s| Units::now().length(s.clouds.size as f64), |s| s.clouds.size as f64, |s, v| s.clouds.size = v as f32),
      Self::sky_slider(
        state,
        range("Swirl", CloudParams::SWIRL, 0.05),
        |s| if s.clouds.swirl > 0. { format!("{:.2} × Earth", s.clouds.swirl) } else { "follows the climate".to_owned() },
        |s| s.clouds.swirl as f64,
        |s, v| s.clouds.swirl = v as f32,
      ),
    ]);
    let shape = vec![
      Self::sky_slider(state, range("Height", CloudParams::HEIGHT, 10.), |s| Units::now().length(s.clouds.height as f64), |s| s.clouds.height as f64, |s, v| s.clouds.height = v as f32),
      Self::sky_slider(state, range("Thickness", CloudParams::THICKNESS, 10.), |s| Units::now().length(s.clouds.thickness as f64), |s| s.clouds.thickness as f64, |s, v| s.clouds.thickness = v as f32),
      weather,
    ];
    let wind = vec![Self::sky_slider(
      state,
      range("Wind Speed", CloudParams::WIND, 0.5),
      |s| if s.clouds.wind > 0. { {
        let (wind, unit) = Units::now().speed(s.clouds.wind as f64);
        format!("{wind:.0} {unit}")
      } } else { "calm".to_owned() },
      |s| s.clouds.wind as f64,
      |s, v| s.clouds.wind = v as f32,
    )];
    [
      vec![accordion("Clouds", amount)],
      vec![accordion("Cloud Shape", shape), accordion("Wind", wind)],
    ]
  }

  /// One [`SkyParams`] slider, its value written by `show`.
  fn sky_slider(
    state: &Rc<WorldGeneratorState>,
    spec: NumberSpec,
    show: fn(&SkyParams) -> String,
    get: fn(&SkyParams) -> f64,
    set: fn(&mut SkyParams, f64),
  ) -> Element {
    let (label, on_label, on_get, on_set) = (spec.label, state.clone(), state.clone(), state.clone());
    Self::range_row(
      spec,
      move || format!("{label}: {}", show(&on_label.sky())),
      move || get(&on_get.sky()),
      move |v| on_set.update_sky(|s| set(s, v)),
    )
  }

  /// Builds one [`Self::range_row`] editing the [`PlanetParams`].
  fn slider_field(
    state: &Rc<WorldGeneratorState>,
    spec: NumberSpec,
    decimals: usize,
    get: impl Fn(&PlanetParams) -> f64 + 'static,
    set: impl Fn(&mut PlanetParams, f64) + 'static,
  ) -> Element {
    let get = Rc::new(get);
    let get_label = get.clone();
    let (on_label, on_get, on_set) = (state.clone(), state.clone(), state.clone());
    let set = Rc::new(set);
    let label = spec.label;
    Self::range_row(
      spec,
      move || format!("{label}: {:.prec$}", get_label(&on_label.params()), prec = decimals),
      move || get(&on_get.params()),
      move |v| on_set.update(|p| set(p, v)),
    )
  }

  /// Builds one reactive labeled native `<input type="range">` row styled by
  /// global cross-browser CSS in `src/tailwind.css`.
  fn range_row(
    spec: NumberSpec,
    label: impl Fn() -> String + 'static,
    get: impl Fn() -> f64 + 'static,
    set: impl Fn(f64) + 'static,
  ) -> Element {
    html! {
      label class="mt-2.5 flex flex-col gap-1 text-sm" {
        span class="text-white/90" {
          { move || label() }
        }
        input
          type="range"
          min={ spec.min }
          max={ spec.max }
          step={ spec.step }
          prop:value={ move || format!("{}", get()) }
          @input={ move |e: Event| {
            let Some(target) = e.target() else { return };
            let Ok(input) = target.dyn_into::<HtmlInputElement>() else { return };
            if let Ok(val) = input.value().parse::<f64>() {
              set(val);
            }
          } }
        {}
      }
    }
  }

  /// Builds one reactive labeled `<input type="color">` row editing an sRGB triple.
  fn color_field(
    state: &Rc<WorldGeneratorState>,
    label: &'static str,
    get: fn(&PlanetParams) -> [u8; 3],
    set: fn(&mut PlanetParams, [u8; 3]),
  ) -> Element {
    let state_input = state.clone();
    let state_sync = state.clone();
    html! {
      label class="mt-2.5 flex items-center gap-1.5 text-sm" {
        span class="flex-1 text-white/90" { { label } }
        input
          type="color"
          prop:value={ move || rgb_to_hex(get(&state_sync.params())) }
          @input={ move |e: Event| {
            let Some(target) = e.target() else { return };
            let Ok(input) = target.dyn_into::<HtmlInputElement>() else { return };
            if let Some(rgb) = hex_to_rgb(&input.value()) {
              state_input.update(|p| set(p, rgb));
            }
          } }
        {}
      }
    }
  }

  /// Builds one reactive labeled range `<input>` row from a [`SliderSpec`].
  fn slider(state: &Rc<WorldGeneratorState>, spec: SliderSpec) -> Element {
    Self::slider_field(
      state,
      NumberSpec {
        label: spec.label,
        min: spec.min,
        max: spec.max,
        step: spec.step,
      },
      spec.decimals,
      spec.get,
      spec.set,
    )
  }
}

/// How a [`NoiseParams::size`] maps onto the planet surface, which sets its slider
/// range and the real-world units it is labelled with.
#[derive(Clone, Copy)]
enum NoiseDomain {
  /// Evaluated directly on the planet sphere: sizes range from ~664 m (`size = 1`)
  /// to ~425 km ([`NoiseParams::MAX_PLANET_SIZE`]).
  Planet,
  /// Per-pixel normal-map bump on the planet surface: from ~7 cm
  /// ([`BumpParams::MIN_SIZE`]) to ~425 km ([`NoiseParams::MAX_PLANET_SIZE`]).
  Bump,
  /// Baked into a tileable texture repeating every `tile_m(params)` m on the
  /// surface: sizes stay within one tile.
  Texture(fn(&PlanetParams) -> f64),
}

/// Surface length (m) of one terrain albedo texture tile.
fn terrain_tile_m(p: &PlanetParams) -> f64 {
  Planet::RADIUS as f64 / p.terrain.uv_scale.max(1e-3) as f64
}

/// `hours` as a 24 hour clock, e.g. `18:05`.
fn format_time(hours: f32) -> String {
  let minutes = (hours * 60.).round() as i32 % (24 * 60);
  format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// Formats an sRGB `[r, g, b]` triple as a `#rrggbb` hex string for `<input type="color">`.
fn rgb_to_hex([r, g, b]: [u8; 3]) -> String {
  format!("#{r:02x}{g:02x}{b:02x}")
}

/// Parses a `#rrggbb` hex string from `<input type="color">` into sRGB `[r, g, b]`.
fn hex_to_rgb(s: &str) -> Option<[u8; 3]> {
  let hex = s.strip_prefix('#')?;
  if hex.len() != 6 {
    return None;
  }
  Some([
    u8::from_str_radix(&hex[0..2], 16).ok()?,
    u8::from_str_radix(&hex[2..4], 16).ok()?,
    u8::from_str_radix(&hex[4..6], 16).ok()?,
  ])
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn rgb_hex_roundtrips() {
    let rgb = [180, 140, 95];
    assert_eq!(rgb_to_hex(rgb), "#b48c5f");
    assert_eq!(hex_to_rgb("#b48c5f"), Some(rgb));
    assert_eq!(hex_to_rgb("invalid"), None);
  }

  #[test]
  fn world_saves_hold_water_and_land_together_and_launch_by_name() {
    let ctx = Context::new();
    let state = WorldGeneratorState::new(&ctx);
    let defaults = PlanetParams::default();
    assert_eq!(state.params(), defaults);
    assert!(!state.has_worlds());
    assert!(!state.take_launch_request());

    // One save stores both layers under one name.
    state.update(|p| {
      p.water.roughness = 0.25;
      p.terrain.tectonics.ridge.size = 32.0;
    });
    let name = state.save_named("Earth");
    assert_eq!(name, "Earth");
    assert_eq!(state.world_names(), vec!["Earth".to_owned()]);
    assert_eq!(state.active_world().as_deref(), Some("Earth"));

    // A seed die rolls a new seed each time; reset and loading restore both
    // layers.
    let (a, b) = (state.random_seed(), state.random_seed());
    assert!(a != b && a < 1000 && b < 1000);
    state.update(|p| p.water.displacement.seed = defaults.water.displacement.seed + 1);
    assert_ne!(state.params().water.displacement.seed, defaults.water.displacement.seed);
    assert_eq!(state.params().terrain.tectonics.ridge.size, 32.0);
    state.reset(BuilderTab::Terrain);
    state.reset(BuilderTab::Ocean);
    assert_eq!(state.params(), defaults);
    assert!(state.load_world("Earth"));
    assert_eq!(state.params().water.roughness, 0.25);
    assert_eq!(state.params().terrain.tectonics.ridge.size, 32.0);
    assert!(!state.load_world("Mars"));

    assert!(!state.show_occlusion());
    state.toggle_occlusion();
    assert!(state.show_occlusion());

    // Launching an unchanged world reuses it; a changed one is saved fresh.
    assert_eq!(state.last_world(), None);
    state.request_launch();
    assert!(state.take_launch_request());
    assert!(!state.take_launch_request());
    assert_eq!(state.last_world().as_deref(), Some("Earth"));
    assert_eq!(state.world_names().len(), 1);
    state.update(|p| p.water.alpha = 0.5);
    state.request_launch();
    assert_eq!(state.world_names().len(), 2, "edits launch as a new world");
    let fresh = state.last_world().unwrap();
    assert!(fresh.starts_with("world-"));
    assert_eq!(state.worlds()["Earth"].water.alpha, defaults.water.alpha, "Earth untouched");

    // A saved game launches its own copy of a world: as that world while it's
    // unchanged, else as a world with the same settings.
    let earth = state.worlds()["Earth"].clone();
    state.reset(BuilderTab::Terrain);
    state.reset(BuilderTab::Ocean);
    state.launch_planet(earth.clone(), "Earth");
    assert!(state.take_launch_request());
    assert_eq!(state.params().water.roughness, 0.25);
    assert_eq!(state.last_world().as_deref(), Some("Earth"));
    let earth_again = earth.clone();
    state.launch_planet(earth, "Mars");
    assert_eq!(state.last_world().as_deref(), Some("Earth"), "the world with its settings");
    assert_eq!(state.world_names().len(), 2, "nothing saved anew");

    // Editing a saved game's world opens it, without launching: as that
    // world while unchanged, else unsaved.
    assert!(state.take_launch_request());
    state.reset(BuilderTab::Terrain);
    state.reset(BuilderTab::Ocean);
    state.edit_planet(earth_again.clone(), "Earth");
    assert!(!state.take_launch_request(), "no launch");
    assert_eq!(state.params().water.roughness, 0.25);
    assert_eq!(state.active_world().as_deref(), Some("Earth"));
    let mut changed = earth_again;
    changed.water.alpha = 0.3;
    state.edit_planet(changed, "Earth");
    assert_eq!(state.active_world(), None, "not Earth any more: unsaved");
    assert_eq!(state.world_names().len(), 2, "nothing saved by itself");

    // Deleting forgets it as current and last launched.
    assert!(state.delete_world("Earth"));
    assert_eq!(state.active_world(), None);
    assert_eq!(state.last_world(), None);
    assert!(!state.delete_world("Earth"));
  }

  #[test]
  fn reset_keeps_to_its_own_tab() {
    let ctx = Context::new();
    let state = WorldGeneratorState::new(&ctx);
    let defaults = PlanetParams::default();
    let planet = |p: &mut PlanetParams| {
      p.terrain.displacement_amp *= 2.;
      p.terrain.roughness_layered = !p.terrain.roughness_layered;
      p.terrain.biomes.desert.finish.roughness = 0.123;
      p.terrain.earth.exaggeration = 5.;
    };
    let biomes = |p: &mut PlanetParams| {
      p.climate.axial_tilt += 10.;
      p.terrain.biomes.desert.finish.color = [1, 2, 3];
      p.terrain.biomes.highland.start += 5.;
      p.terrain.biomes.tundra.temperature += 5.;
      p.terrain.biomes.inland += 1.;
      p.terrain.drainage += 0.1;
      p.terrain.border_strength += 0.1;
      p.terrain.border_noise.seed += 1;
      p.terrain.band_transition += 1.;
      p.terrain.albedo_enabled = !p.terrain.albedo_enabled;
      p.terrain.albedo_noise.seed += 1;
      p.terrain.albedo_strength += 0.1;
    };
    let with = |changes: &[&dyn Fn(&mut PlanetParams)]| {
      let mut p = defaults.clone();
      changes.iter().for_each(|change| change(&mut p));
      p
    };
    let ocean = |p: &mut PlanetParams| p.water.alpha = 0.5;
    let grass = |p: &mut PlanetParams| p.terrain.vegetation.height = 0.5;
    let all = with(&[&planet, &biomes, &ocean, &grass]);
    for (tab, left) in [
      (BuilderTab::Terrain, with(&[&biomes, &ocean, &grass])),
      (BuilderTab::Ocean, with(&[&planet, &biomes, &grass])),
      (BuilderTab::Biomes, with(&[&planet, &ocean, &grass])),
      (BuilderTab::Vegetation, with(&[&planet, &biomes, &ocean])),
      (BuilderTab::Atmosphere, all.clone()),
      (BuilderTab::Moon, all.clone()),
      (BuilderTab::Shuttle, all.clone()),
      (BuilderTab::Vehicle, all.clone()),
      (BuilderTab::Player, all.clone()),
    ] {
      state.update(|p| *p = all.clone());
      state.update_sky(|s| {
        s.haze += 1.;
        s.clouds.cover = 0.5;
      });
      state.reset(tab);
      assert!(state.params() == left, "{tab:?}");
      let sky = state.sky();
      // The Atmosphere tab holds the clouds too.
      assert_eq!(sky == SkyParams::default(), tab == BuilderTab::Atmosphere, "{tab:?}");
      state.reset(BuilderTab::Atmosphere);
    }
  }

  #[test]
  fn a_games_time_and_air_are_its_own() {
    let state = WorldGeneratorState::new(&Context::new());
    state.update_sky(|s| s.sun_hours = 5.);
    let set = state.sky().time();
    // A saved game at night, played on for a while.
    let night = SkyTime { sun_hours: 12., moon_days: 20., westward: true };
    state.show_sky(Some(night), Some(4_000.));
    assert_eq!((state.sky().time(), state.sky().height), (night, 4_000.));
    state.move_sun(1., 1.);
    let left = state.sky();
    assert!(left.time() != night && left.clouds == SkyParams::default().clouds);
    // One from before saves had it, or the builder, gets the builder's.
    state.show_sky(None, None);
    assert_eq!((state.sky().time(), state.sky().height), (set, SkyParams::default().height));
    // Back to the first where it was left.
    state.show_sky(Some(left.time()), Some(left.height));
    assert_eq!(state.sky(), left);
  }

  #[test]
  fn named_saves_default_to_current_world_and_overwrite_it() {
    let ctx = Context::new();
    let state = WorldGeneratorState::new(&ctx);

    // With no current world, the form defaults to a fresh generated name.
    state.begin_save();
    let default_name = state.save_draft().expect("save form open");
    assert!(default_name.starts_with("world-"));
    state.cancel_save();
    assert!(state.save_draft().is_none());

    // A user-chosen (trimmed) name becomes the current world and closes the form.
    state.begin_save();
    state.update(|p| p.water.alpha = 0.5);
    assert_eq!(state.save_named("  Calm Sea  "), "Calm Sea");
    assert!(state.save_draft().is_none());

    // Saving again defaults to the current world's name and overwrites it in place.
    state.begin_save();
    assert_eq!(state.save_draft().unwrap(), "Calm Sea");
    state.update(|p| p.water.alpha = 0.8);
    state.save_named("Calm Sea");
    assert_eq!(state.worlds().len(), 1);
    assert_eq!(state.worlds()["Calm Sea"].water.alpha, 0.8);

    // A blank name falls back to the default (the current world).
    assert_eq!(state.save_named("   "), "Calm Sea");
    assert_eq!(state.worlds().len(), 1);
  }
}
