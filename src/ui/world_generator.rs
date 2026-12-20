//! Startup World Generator store ([`WorldGeneratorState`]) and two-stage UI
//! ([`WorldGeneratorUI`]) for designing water and terrain procedural noise,
//! tectonic plates, normal maps, albedo, and combined roughness on the live
//! [`PlanetPreview`](crate::world::PlanetPreview) (`S=4` water, `S=6` land).
//!
//! Flow: `Menu -> Create (Water -> Land) -> Game`.
//! Worlds are saved whole (water and land together) under a name, in browser
//! `localStorage` as one JSON map (`name -> PlanetParams`) under `world.saves`.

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

use crate::ui::{
  accordion, breadcrumb, button, card_stack, icon_button, icons, section, toggle,
  toggle_icon_button, two_state_button,
  AppState,
};
use crate::world::{LodOutlook, LodParams, BumpParams, NoiseParams, Planet, PlanetParams, SkyParams, TerrainParams, WaterParams};

/// `localStorage` key storing the map of saved worlds (`name -> PlanetParams`).
const WORLDS_STORAGE_KEY: &str = "world.saves";

/// `localStorage` key storing the name of the last launched world.
const LAST_WORLD_NAME_STORAGE_KEY: &str = "world.last_name";

/// Legacy `localStorage` key holding the full [`PlanetParams`] of the last
/// launched world, from before worlds were saved by name.
const LEGACY_LAST_WORLD_STORAGE_KEY: &str = "world.last";

/// Name given to the world migrated from [`LEGACY_LAST_WORLD_STORAGE_KEY`].
const LEGACY_WORLD_NAME: &str = "Last World";

/// `localStorage` key for the level of detail settings, shared by every world.
const LOD_STORAGE_KEY: &str = "world.lod";

/// `localStorage` key for the air and sun settings, shared by every world.
const SKY_STORAGE_KEY: &str = "world.sky";

/// Reads one JSON value from browser `localStorage`, or `None` if absent or invalid.
#[cfg(target_arch = "wasm32")]
fn read_json<T: DeserializeOwned>(key: &str) -> Option<T> {
  let storage = window().local_storage().ok()??;
  let raw = storage.get_item(key).ok()??;
  serde_json::from_str(&raw).ok()
}

#[cfg(not(target_arch = "wasm32"))]
fn read_json<T: DeserializeOwned>(_key: &str) -> Option<T> {
  None
}

/// Persists one JSON value to browser `localStorage`.
#[cfg(target_arch = "wasm32")]
fn write_json<T: Serialize>(key: &str, value: &T) {
  let Ok(Some(storage)) = window().local_storage() else {
    return;
  };
  if let Ok(json) = serde_json::to_string(value) {
    let _ = storage.set_item(key, &json);
  }
}

#[cfg(not(target_arch = "wasm32"))]
fn write_json<T: Serialize>(_key: &str, _value: &T) {}

/// Generates a short unique world name such as `world-3f9a1c0b`.
#[cfg(target_arch = "wasm32")]
fn generate_id<T>(prefix: &str, existing: &BTreeMap<String, T>, _nonce: &Cell<u32>) -> String {
  loop {
    let n = (js_sys::Math::random() * (u32::MAX as f64)) as u32;
    let id = format!("{prefix}-{n:08x}");
    if !existing.contains_key(&id) {
      return id;
    }
  }
}

#[cfg(not(target_arch = "wasm32"))]
fn generate_id<T>(prefix: &str, existing: &BTreeMap<String, T>, nonce: &Cell<u32>) -> String {
  loop {
    let n = nonce.get().wrapping_add(1);
    nonce.set(n);
    let id = format!("{prefix}-{n:08x}");
    if !existing.contains_key(&id) {
      return id;
    }
  }
}

/// Reactive store holding the live [`PlanetParams`], the named saved worlds
/// (`world.saves`), preview display toggles, launch trigger, and canvas-only
/// orbit drag state for the World Generator preview.
pub struct WorldGeneratorState {
  ctx: Context,
  params: Rc<Signal<PlanetParams>>,
  /// How terrain detail is spread: one setting for every world and view.
  lod: Rc<Signal<LodParams>>,
  /// The air, and where the sun stands.
  sky: Rc<Signal<SkyParams>>,
  /// Where the camera is (world), whose local time the Atmosphere card shows.
  view_place: Rc<Signal<[f32; 3]>>,
  /// Saved worlds (`name -> PlanetParams`, water and land together).
  worlds: Rc<Signal<BTreeMap<String, PlanetParams>>>,
  /// Name of the world last loaded or saved (the "current world").
  active_world: Rc<Signal<Option<String>>>,
  /// Open save form's default world name, if the form is open.
  save_draft: Rc<Signal<Option<String>>>,
  /// Name of the last launched world, whose settings the menu backdrop shows.
  last_world: Rc<Signal<Option<String>>>,
  hide_water_in_terrain: Rc<Signal<bool>>,
  show_plates_debug: Rc<Signal<bool>>,
  show_wireframe: Rc<Signal<bool>>,
  launch_requested: Cell<bool>,
  seed_nonce: Cell<u32>,
  id_nonce: Cell<u32>,
  /// Pointers (mouse button or touch) held down on the canvas: id and last position.
  pointers: Rc<RefCell<Vec<(i32, (f32, f32))>>>,
  /// Accumulated orbit drag in pixels.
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
    let last_name = last_name.filter(|name| worlds.contains_key(name));
    let initial = last_name.as_ref().and_then(|name| worlds.get(name).cloned());

    Self {
      ctx: ctx.clone(),
      // Start from the last launched world when there is one, so the menu backdrop
      // and the World Builder both show its full water and land configuration.
      params: ctx.create_signal(initial.unwrap_or_default()),
      lod: ctx.create_signal(read_json::<LodParams>(LOD_STORAGE_KEY).unwrap_or_default().clamped()),
      sky: ctx.create_signal(read_json::<SkyParams>(SKY_STORAGE_KEY).unwrap_or_default().clamped()),
      view_place: ctx.create_signal([0., 0., 1.]),
      worlds: ctx.create_signal(worlds),
      active_world: ctx.create_signal(last_name.clone()),
      save_draft: ctx.create_signal(None),
      last_world: ctx.create_signal(last_name),
      hide_water_in_terrain: ctx.create_signal(false),
      show_plates_debug: ctx.create_signal(false),
      show_wireframe: ctx.create_signal(false),
      launch_requested: Cell::new(false),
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

  /// Current level of detail settings (subscribes reactive `fluid` effects).
  pub fn lod(&self) -> LodParams {
    self.lod.cloned()
  }

  /// Changes the level of detail settings and remembers them.
  pub fn update_lod(&self, f: impl FnOnce(&mut LodParams)) {
    let mut lod = self.lod.cloned();
    f(&mut lod);
    let lod = lod.clamped();
    write_json(LOD_STORAGE_KEY, &lod);
    self.lod.set(lod);
  }

  /// Current air and sun settings (subscribes reactive `fluid` effects).
  pub fn sky(&self) -> SkyParams {
    self.sky.cloned()
  }

  /// Changes the air and sun settings and remembers them.
  pub fn update_sky(&self, f: impl FnOnce(&mut SkyParams)) {
    let mut sky = self.sky.cloned();
    f(&mut sky);
    let sky = sky.clamped();
    write_json(SKY_STORAGE_KEY, &sky);
    self.sky.set(sky);
  }

  /// Moves the sun on by `dt` seconds of play, plus `hours_per_second` more.
  /// Not remembered: it would write to storage every frame.
  pub fn move_sun(&self, dt: f32, hours_per_second: f32) {
    let mut sky = self.sky.cloned();
    sky.advance(dt);
    sky.sun_hours = (sky.sun_hours + hours_per_second * dt).rem_euclid(24.);
    if sky != self.sky.cloned() {
      self.sky.set(sky);
    }
  }

  /// Local solar time (hours) under the camera.
  fn view_time(&self) -> f32 {
    self.sky().local_time(self.view_place.cloned().into())
  }

  /// Tells the Atmosphere card where the camera is.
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

  fn fresh_save_name(&self) -> String {
    self.worlds.with(|w| generate_id("world", w, &self.id_nonce))
  }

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

  /// Loads the saved world `name` (water and land) into the builder.
  pub fn load_world(&self, name: &str) -> bool {
    let Some(world) = self.worlds.with(|w| w.get(name).cloned()) else {
      return false;
    };
    self.update(|p| *p = world);
    self.active_world.set(Some(name.to_owned()));
    true
  }

  /// Deletes the saved world `name`.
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

  /// A fresh seed in `0..1000` for one seed field's die button: each roll
  /// differs from the last.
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

  /// Whether the tectonic plates debug overlay is on in the World Builder.
  pub fn show_plates_debug(&self) -> bool {
    self.show_plates_debug.value()
  }

  /// Toggles the tectonic plates debug overlay.
  pub fn toggle_plates_debug(&self) {
    self.show_plates_debug.update(|shown| *shown = !*shown);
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

  /// Restores every land and water setting to its default.
  pub fn reset(&self) {
    self.update(|p| {
      p.water = WaterParams::default();
      p.terrain = TerrainParams::default();
    });
  }

  /// Requests a launch into full gameplay with the current settings, saving
  /// them first: as the current world when it is unchanged, else as a new
  /// world under a fresh name (never silently overwriting a named world).
  /// Remembers it as the last launched world.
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

  /// Loads the saved world `name` and launches it, skipping the World Builder.
  /// Returns `false` if no such world is saved.
  pub fn launch_world(&self, name: &str) -> bool {
    if !self.load_world(name) {
      return false;
    }
    self.request_launch();
    true
  }

  /// Consumes and returns any pending launch request.
  pub fn take_launch_request(&self) -> bool {
    self.launch_requested.replace(false)
  }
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

/// Two-stage startup World Generator UI (`Water` -> `Terrain`) and shared top bar
/// hosting the stage title and [`FpsCounter`](crate::ui::FpsCounter).
pub struct WorldGeneratorUI;

impl WorldGeneratorUI {
  /// Builds the top bar (title left, FPS right) and the World Generator overlay
  /// (one scrollable section panel per side below the top bar, saved preset list
  /// on bottom left, actions along the bottom bar), all owned by `ctx`. Append both elements to
  /// `document.body`.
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
      let wire_state = state.clone();
      let on_wire = state.clone();
      let wireframe_button = toggle_icon_button(
        icons::WIREFRAME,
        icons::WIREFRAME_ON,
        "Wireframe",
        move || wire_state.show_wireframe(),
        move |_| on_wire.toggle_wireframe(),
      );
      let launching = app_state.clone();
      let launching_wire = app_state.clone();
      let top_bar = html! {
        header class="pointer-events-none fixed inset-x-0 top-0 z-30 flex h-16 items-center justify-between px-5" {
          { breadcrumb(app_state) }
          div class="ml-auto flex items-center gap-3" {
            { fps_element }
            // Buttons appear last: hidden while a world launches.
            span class="pointer-events-auto" class:hidden={ move || launching_wire.launching() } { { wireframe_button } }
            span class="pointer-events-auto" class:hidden={ move || launching.launching() } { { fullscreen_button } }
          }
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
      water_disp_controls.extend(Self::noise_controls(
        state,
        NoiseDomain::Planet,
        |p| &p.water.displacement,
        |p| &mut p.water.displacement,
      ));
      water_disp_controls.push(Self::shading_toggle(
        state,
        "Water shading mode",
        |p| p.water.flat_shading,
        |p, flat| p.water.flat_shading = flat,
      ));
      let water_disp = section("Displacement", water_disp_controls);

      let water_normal_controls = Self::bump_controls(
        state,
        |p| &p.water.bump,
        |p| &mut p.water.bump,
        |p| &p.water.bump.noise,
        |p| &mut p.water.bump.noise,
      );
      let water_normal = section(
        "Normal",
        Self::enable_toggle(
          state,
          "Water normal map",
          |p| p.water.normal_enabled,
          |p, on| p.water.normal_enabled = on,
          water_normal_controls,
        ),
      );

      let water_material = section(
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
      let terrain_boundaries = section(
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
              label: "Plates",
              min: 4.,
              max: 48.,
              step: 1.,
              decimals: 0,
              get: |p| p.terrain.tectonics.plate_count as f64,
              set: |p, v| p.terrain.tectonics.plate_count = v.round().clamp(4., 48.) as usize,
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

      // Tier 2: ridged noise inside the boundary mask (bumps and holes).
      let terrain_ridge_controls = Self::noise_controls(
        state,
        NoiseDomain::Planet,
        |p| &p.terrain.tectonics.ridge,
        |p| &mut p.terrain.tectonics.ridge,
      );
      let terrain_ridges = section("Boundary Noise", terrain_ridge_controls);

      // Erosion filter: branching gullies carved into the boundary relief.
      // Strength first, then the gully noise and shaping.
      let mut terrain_erosion_controls = vec![
        Self::slider(
          state,
          SliderSpec {
            label: "Strength",
            min: 0.0,
            max: 1.0,
            step: 0.05,
            decimals: 2,
            get: |p| p.terrain.tectonics.erosion.strength as f64,
            set: |p, v| p.terrain.tectonics.erosion.strength = v.clamp(0.0, 1.0) as f32,
          },
        ),
      ];
      terrain_erosion_controls.extend(Self::noise_controls(
        state,
        NoiseDomain::Planet,
        |p| &p.terrain.tectonics.erosion.noise,
        |p| &mut p.terrain.tectonics.erosion.noise,
      ));
      terrain_erosion_controls.extend([
        Self::slider(
          state,
          SliderSpec {
            label: "Detail",
            min: 0.5,
            max: 3.0,
            step: 0.1,
            decimals: 1,
            get: |p| p.terrain.tectonics.erosion.detail as f64,
            set: |p, v| p.terrain.tectonics.erosion.detail = v.clamp(0.5, 3.0) as f32,
          },
        ),
        Self::slider(
          state,
          SliderSpec {
            label: "Ridge Rounding",
            min: 0.0,
            max: 1.0,
            step: 0.05,
            decimals: 2,
            get: |p| p.terrain.tectonics.erosion.ridge_rounding as f64,
            set: |p, v| p.terrain.tectonics.erosion.ridge_rounding = v.clamp(0.0, 1.0) as f32,
          },
        ),
        Self::slider(
          state,
          SliderSpec {
            label: "Crease Rounding",
            min: 0.0,
            max: 1.0,
            step: 0.05,
            decimals: 2,
            get: |p| p.terrain.tectonics.erosion.crease_rounding as f64,
            set: |p, v| p.terrain.tectonics.erosion.crease_rounding = v.clamp(0.0, 1.0) as f32,
          },
        ),
      ]);
      let terrain_erosion = section(
        "Erosion",
        Self::enable_toggle(
          state,
          "Terrain erosion",
          |p| p.terrain.tectonics.erosion.enabled,
          |p, on| p.terrain.tectonics.erosion.enabled = on,
          terrain_erosion_controls,
        ),
      );

      // First on the left: the overall relief, then how tall mountains and
      // deep rifts get within it.
      let terrain_disp = section(
        "Displacement",
        vec![
          Self::size_slider(
            state,
            "Strength",
            (10.0, 5000.0),
            |p| p.terrain.displacement_amp * Planet::RADIUS as f64,
            |p, v| p.terrain.displacement_amp = v / Planet::RADIUS as f64,
            |_, m| format_distance(m),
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

      let terrain_normal_controls = Self::bump_controls(
        state,
        |p| &p.terrain.bump,
        |p| &mut p.terrain.bump,
        |p| &p.terrain.bump.noise,
        |p| &mut p.terrain.bump.noise,
      );
      let terrain_normal = section(
        "Normal",
        Self::enable_toggle(
          state,
          "Terrain normal map",
          |p| p.terrain.normal_enabled,
          |p, on| p.terrain.normal_enabled = on,
          terrain_normal_controls,
        ),
      );

      let mut terrain_albedo_noise_controls = Self::noise_controls(
        state,
        NoiseDomain::Texture(terrain_tile_m),
        |p| &p.terrain.albedo_noise,
        |p| &mut p.terrain.albedo_noise,
      );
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
      let terrain_albedo_noise = section(
        "Albedo Texture",
        Self::enable_toggle(
          state,
          "Terrain albedo texture",
          |p| p.terrain.albedo_enabled,
          |p, on| p.terrain.albedo_enabled = on,
          terrain_albedo_noise_controls,
        ),
      );

      let terrain_albedo = section("Albedo", Self::terrain_palette_controls(state));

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
      let terrain_roughness = section(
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

      let mut terrain_metallic_layered = Self::biome_pbr_sliders(
        state,
        0.0,
        1.0,
        |s| s.metallic as f64,
        |s, v| s.metallic = v.clamp(0.0, 1.0) as f32,
      );
      terrain_metallic_layered.push(Self::slider(
        state,
        SliderSpec {
          label: "Blend",
          min: 0.0,
          max: 1.0,
          step: 0.02,
          decimals: 2,
          get: |p| p.terrain.metallic_blend as f64,
          set: |p, v| p.terrain.metallic_blend = v.clamp(0.0, 1.0) as f32,
        },
      ));
      let terrain_metallic = section(
        "Metallic",
        Self::mode_toggle(
          state,
          "Mode",
          "Terrain metallic mode",
          ("Single", "Layered"),
          |p| p.terrain.metallic_layered,
          |p, layered| p.terrain.metallic_layered = layered,
          vec![Self::slider(
            state,
            SliderSpec {
              label: "Metallic",
              min: 0.0,
              max: 1.0,
              step: 0.02,
              decimals: 2,
              get: |p| p.terrain.metallic as f64,
              set: |p, v| p.terrain.metallic = v.clamp(0.0, 1.0) as f32,
            },
          )],
          terrain_metallic_layered,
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
      let reset_state = state.clone();
      let water_bar_state = state.clone();
      let plates_bar_state = state.clone();
      let legend_state = state.clone();
      let primary_click_state = state.clone();

      let ui = html! {
        div
          class="pointer-events-none fixed inset-0 z-20"
          class:block={ move || overlay_show.generating() }
          class:hidden={ move || !overlay_hide.generating() }
        {
          if |legend_state| legend_state.show_plates_debug() {
            { Self::plates_color_guide() }
          }
          // Land and water each get their own card, land above water, on
          // both sides: shape on the left, surface on the right.
          // Cards show in full; each side's stack scrolls as one.
          div class="fixed left-5 top-[72px] bottom-[72px] flex w-[280px] flex-col gap-2.5" {
            { card_stack(vec![
              accordion("Land", vec![terrain_disp, terrain_boundaries, terrain_ridges, terrain_erosion]),
              accordion("Water", vec![water_disp]),
            ]) }
            div class="min-h-0 flex-1" {}
            // Saved presets (and the save-name form) share one scrollable card.
            div
              class="panel-scroll pointer-events-auto max-h-[240px] shrink-0 flex-col divide-y divide-white/10 overflow-y-auto rounded-[var(--radius-ui)] border-2 border-white/10 bg-black/35 px-3 backdrop-blur-[10px]"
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
          }
          div class="fixed right-5 top-[72px] bottom-[72px] flex w-[280px] flex-col gap-2.5" {
            { card_stack(vec![
              Self::lod_card(state),
              Self::sky_card(state),
              accordion(
                "Land",
                vec![terrain_albedo, terrain_albedo_noise, terrain_normal, terrain_roughness, terrain_metallic],
              ),
              accordion("Water", vec![water_normal, water_material]),
            ]) }
          }
          div class="fixed inset-x-5 bottom-5 grid grid-cols-[1fr_auto_1fr] items-center gap-2.5 [&_button]:pointer-events-auto" {
            div class="flex justify-start gap-2.5" {
              { button("Save", move |_| save_state.begin_save()) }
            }
            div class="flex justify-center gap-2.5" {
              { button("Reset", move |_| reset_state.reset()) }
              {
                let label_state = water_bar_state.clone();
                let click_state = water_bar_state.clone();
                two_state_button(
                  "Hide Water",
                  "Show Water",
                  move || label_state.hide_water_in_terrain(),
                  move |_| click_state.toggle_hide_water(),
                )
              }
              {
                let label_state = plates_bar_state.clone();
                let click_state = plates_bar_state.clone();
                two_state_button(
                  "Show Plates",
                  "Hide Plates",
                  move || label_state.show_plates_debug(),
                  move |_| click_state.toggle_plates_debug(),
                )
              }
            }
            div class="flex justify-end gap-2.5" {
              { button("Launch", move |_| primary_click_state.request_launch()) }
            }
          }
        }
      };

      (top_bar, ui)
    })
  }

  /// Renders the on-screen color guide explaining plate interiors and tectonic
  /// seam colors whenever the **Show Plates** debug overlay is on.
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
      div class="fixed left-1/2 top-[72px] z-20 flex max-w-[calc(100vw-600px)] -translate-x-1/2 flex-wrap items-center justify-center gap-x-4 gap-y-1.5 rounded-[var(--radius-ui)] border-2 border-white/10 bg-black/55 px-3.5 py-2 backdrop-blur-[10px]" {
        { swatch("inline-block h-3 w-3 shrink-0 rounded-full border border-white/40 bg-[#5f8a52]", "Green", "Continental crust") }
        { swatch("inline-block h-3 w-3 shrink-0 rounded-full border border-white/40 bg-[#3a6290]", "Blue", "Oceanic crust") }
        { swatch("inline-block h-3 w-3 shrink-0 rounded-full border border-white/40 bg-[#f4f4f5]", "White", "Convergent (mountains / subduction)") }
        { swatch("inline-block h-3 w-3 shrink-0 rounded-full border border-white/40 bg-[#14b8a6]", "Teal", "Divergent (rifts / ridges)") }
        { swatch("inline-block h-3 w-3 shrink-0 rounded-full border border-white/40 bg-[#ef4444]", "Red", "Transform (shear fault)") }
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
        class="min-w-0 flex-1 rounded-[var(--radius-ui)] border border-white/15 bg-black/30 px-2 py-1 text-sm text-white focus:border-white/30 focus:outline-none"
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

  /// Renders one saved world row in the saves card: `<name>` with **Load** and
  /// **Delete** icon buttons (labelled by hover popups). The current world is
  /// highlighted.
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
        { icon_button(icons::DELETE, "Delete", move |_| { del_state.delete_world(&del_name); }) }
      }
    }
  }

  /// Display names for the 6 elevation-band biome stops.
  const BIOME_LABELS: [&'static str; 6] = [
    "Ocean Deep",
    "Underwater",
    "Shoreline",
    "Green",
    "Highland",
    "Snowcap",
  ];

  /// Six elevation-band biome palette rows (`Label`, altitude `<input type="number">`,
  /// and `<input type="color">`).
  fn terrain_palette_controls(state: &Rc<WorldGeneratorState>) -> Vec<Element> {
    let mut rows = Vec::with_capacity(Self::BIOME_LABELS.len());
    for (idx, title) in Self::BIOME_LABELS.into_iter().enumerate() {
      let st_alt = state.clone();
      let st_alt_sync = state.clone();
      let st_col = state.clone();
      let st_col_sync = state.clone();

      let alt_input = html! {
        input
          type="number"
          min="-100"
          max="100"
          step="1"
          title="Elevation (% of displacement strength: -100 to 100)"
          class="w-20 rounded-[var(--radius-ui)] border border-white/15 bg-black/30 px-2 py-1 text-sm text-white focus:border-white/30 focus:outline-none"
          @input={ move |e: Event| {
            let Some(target) = e.target() else { return };
            let Ok(input) = target.dyn_into::<HtmlInputElement>() else { return };
            if let Ok(val) = input.value().parse::<f32>() {
              if val.is_finite() {
                st_alt.update(|p| p.terrain.palette[idx].altitude = val.clamp(-100., 100.));
              }
            }
          } }
        {}
      };
      if let Ok(alt) = alt_input.clone().dyn_into::<HtmlInputElement>() {
        create_effect(move || {
          let val = ((st_alt_sync.params().terrain.palette[idx].altitude as f64) * 1e4).round()
            / 1e4;
          let matches = alt
            .value()
            .parse::<f64>()
            .map(|cur| (cur - val).abs() <= 1e-4)
            .unwrap_or(false);
          if !matches {
            alt.set_value(&format!("{val}"));
          }
        });
      }

      let row = html! {
        div class="mt-2 flex items-center gap-1.5 text-sm" {
          span class="flex-1 text-white/90" { { title } }
          { alt_input }
          input
            type="color"
            prop:value={ move || rgb_to_hex(st_col_sync.params().terrain.palette[idx].color) }
            @input={ move |e: Event| {
              let Some(target) = e.target() else { return };
              let Ok(input) = target.dyn_into::<HtmlInputElement>() else { return };
              if let Some(rgb) = hex_to_rgb(&input.value()) {
                st_col.update(|p| p.terrain.palette[idx].color = rgb);
              }
            } }
          {}
        }
      };

      rows.push(row);
    }
    rows
  }

  /// Six per-biome range sliders editing one PBR channel (`roughness` or
  /// `metallic`) on each [`BiomeStop`](crate::world::BiomeStop).
  fn biome_pbr_sliders(
    state: &Rc<WorldGeneratorState>,
    min: f64,
    max: f64,
    get: fn(&crate::world::BiomeStop) -> f64,
    set: fn(&mut crate::world::BiomeStop, f64),
  ) -> Vec<Element> {
    let mut rows = Vec::with_capacity(Self::BIOME_LABELS.len());
    for (idx, label) in Self::BIOME_LABELS.into_iter().enumerate() {
      rows.push(Self::slider_field(
        state,
        NumberSpec {
          label,
          min,
          max,
          step: 0.02,
        },
        2,
        move |p| get(&p.terrain.palette[idx]),
        move |p, v| set(&mut p.terrain.palette[idx], v),
      ));
    }
    rows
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
          off_label,
          on_label,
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
          "Smooth",
          "Flat",
          move || get(&st_get.params()),
          move |flat| st_set.update(|p| set(p, flat)),
        ) }
      }
    }
  }

  /// Reusable [`NoiseParams`] control group (`Random Seed`, `Size`, `Details`,
  /// `Persistence`, `Lacunarity`) shared by the boundary ridge, displacement, normal-map, and albedo sections.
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
          Box::new(|_, size| format_distance(NoiseParams::planet_feature_m(size))),
        ),
        NoiseDomain::Bump => (
          (BumpParams::MIN_SIZE, NoiseParams::MAX_PLANET_SIZE),
          Box::new(|_, size| format_distance(NoiseParams::planet_feature_m(size))),
        ),
        NoiseDomain::Texture(tile_m) => (
          (1.0, Planet::NORMAL_MAP_SIZE as f64),
          Box::new(move |p, size| {
            format_distance(size / Planet::NORMAL_MAP_SIZE as f64 * tile_m(p))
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
    let mut controls = Self::noise_controls(state, NoiseDomain::Bump, get_noise, get_noise_mut);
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
  /// (e.g. `Size: 12.3 km` or `Scale: 94 (≈ 213 m)`). The log scale keeps both
  /// fine detail and planet-scale features easy to dial in.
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
        class="w-24 rounded-[var(--radius-ui)] border border-white/15 bg-black/30 px-2 py-1 text-sm text-white focus:border-white/30 focus:outline-none"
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

  /// The **Level of Detail** card: the settings of [`LodParams`], and what they
  /// come to at a few heights.
  fn lod_card(state: &Rc<WorldGeneratorState>) -> Element {
    let range = |label, (min, max): (f32, f32), step| NumberSpec { label, min: min as f64, max: max as f64, step };
    let (coarse, fine) = LodParams::FINEST;
    let spread = vec![
      Self::lod_slider(state, range("Detail", LodParams::DETAIL, 0.1), |l| format!("{:.1}", l.detail), |l| l.detail as f64, |l, v| l.detail = v as f32),
      Self::lod_slider(state, range("Sharp Area", LodParams::SHARP_AREA, 0.1), |l| format!("{:.1} × height", l.sharp_area), |l| l.sharp_area as f64, |l, v| l.sharp_area = v as f32),
      Self::lod_slider(state, range("Falloff", LodParams::FALLOFF, 0.05), |l| format!("{:.2}", l.falloff), |l| l.falloff as f64, |l, v| l.falloff = v as f32),
      Self::lod_slider(
        state,
        range("Subdivisions", (coarse as f32, fine as f32), 1.),
        |l| format!("{} ({})", l.finest as usize + Planet::LEAF_SUBDIVISIONS, format_distance(Planet::triangle_at(l.finest) as f64)),
        |l| l.finest as f64,
        |l, v| l.finest = v.round() as u8,
      ),
    ];
    let row = |name: &'static str, height: f32| {
      let cell = |show: fn([LodOutlook; 2]) -> String| {
        let state = state.clone();
        html! {
          span class="text-right tabular-nums" {
            { move || {
              let reliefs = state.params.with(|p| [p.terrain.displacement_amp, p.water.displacement_amp]);
              show(reliefs.map(|amp| state.lod().outlook(height, (amp * Planet::RADIUS as f64) as f32)))
            } }
          }
        }
      };
      html! {
        div class="contents" {
          span { { name } }
          { cell(|[land, _]| format_distance(land.nearest as f64)) }
          { cell(|[land, _]| format_distance(land.horizon as f64)) }
          // Land and water together.
          { cell(|layers| {
            let max = Planet::MAX_PATCHES as u32;
            let total: u32 = layers.iter().map(|l| l.patches.min(max)).sum();
            let full = if layers.iter().any(|l| l.patches > max) { " max" } else { "" };
            format!("~{total}{full}")
          }) }
        }
      }
    };
    let outlook = html! {
      div class="mt-2.5 grid grid-cols-[1fr_auto_auto_auto] gap-x-3 gap-y-1 text-xs text-white/90" {
        span class="text-white/60" { "From" }
        span class="text-right text-white/60" { "Below" }
        span class="text-right text-white/60" { "Horizon" }
        span class="text-right text-white/60" { "Patches" }
        { vec![row("On foot", 6.), row("100 m up", 100.), row("1 km up", 1_000.), row("10 km up", 10_000.)] }
      }
    };
    let reset_state = state.clone();
    let reset = html! {
      div class="mt-2.5 flex" {
        { button("Reset Detail", move |_| reset_state.update_lod(|l| *l = LodParams::default())) }
      }
    };
    accordion("Level of Detail", vec![section("Spread", spread), section("Triangle Size", vec![outlook, reset])])
  }

  /// The **Atmosphere** card: the settings of [`SkyParams`]. The time is the
  /// time under the camera, which is where the player lands.
  fn sky_card(state: &Rc<WorldGeneratorState>) -> Element {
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
    let air = vec![
      Self::sky_slider(state, range("Height", SkyParams::HEIGHT, 50.), |s| format_distance(s.height as f64), |s| s.height as f64, |s, v| s.height = v as f32),
      Self::sky_slider(state, range("Air", SkyParams::DENSITY, 0.1), |s| format!("{:.1} × Earth", s.density), |s| s.density as f64, |s, v| s.density = v as f32),
      Self::sky_slider(state, range("Haze", SkyParams::HAZE, 0.1), |s| format!("{:.1} × clear day", s.haze), |s| s.haze as f64, |s, v| s.haze = v as f32),
      Self::sky_slider(state, range("Sunset Color", SkyParams::SUNSET, 0.05), |s| format!("{:.2} × Earth", s.sunset), |s| s.sunset as f64, |s, v| s.sunset = v as f32),
    ];
    let reset_state = state.clone();
    let reset = html! {
      div class="mt-2.5 flex" {
        { button("Reset Atmosphere", move |_| reset_state.update_sky(|s| *s = SkyParams::default())) }
      }
    };
    accordion("Atmosphere", vec![section("Sun", vec![time, day]), section("Air", air), section("Defaults", vec![reset])])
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

  /// One [`LodParams`] slider, its value written by `show`.
  fn lod_slider(
    state: &Rc<WorldGeneratorState>,
    spec: NumberSpec,
    show: fn(&LodParams) -> String,
    get: fn(&LodParams) -> f64,
    set: fn(&mut LodParams, f64),
  ) -> Element {
    let (label, on_label, on_get, on_set) = (spec.label, state.clone(), state.clone(), state.clone());
    Self::range_row(
      spec,
      move || format!("{label}: {}", show(&on_label.lod())),
      move || get(&on_get.lod()),
      move |v| on_set.update_lod(|l| set(l, v)),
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
  /// Evaluated directly on the planet sphere: sizes reach planet scale (~67 km).
  Planet,
  /// Per-pixel normal map bump on the planet surface: from ~10 cm to planet scale.
  Bump,
  /// Baked into a tileable texture repeating every `tile_m(params)` metres on the
  /// surface: sizes stay within one tile.
  Texture(fn(&PlanetParams) -> f64),
}

/// Surface length in metres of one terrain normal/albedo texture tile.
fn terrain_tile_m(p: &PlanetParams) -> f64 {
  Planet::RADIUS as f64 / p.terrain.uv_scale.max(1e-3) as f64
}

/// `hours` as a 24 hour clock, e.g. `18:05`.
fn format_time(hours: f32) -> String {
  let minutes = (hours * 60.).round() as i32 % (24 * 60);
  format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// Formats a surface distance in metres as `4.5 cm`, `3.2 m`, `850 m` or `12.3 km`.
fn format_distance(m: f64) -> String {
  if m >= 1000.0 {
    format!("{:.1} km", m / 1000.0)
  } else if m >= 10.0 {
    format!("{:.0} m", m)
  } else if m >= 1.0 {
    format!("{:.1} m", m)
  } else {
    format!("{:.1} cm", m * 100.0)
  }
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
    state.reset();
    assert_eq!(state.params(), defaults);
    assert!(state.load_world("Earth"));
    assert_eq!(state.params().water.roughness, 0.25);
    assert_eq!(state.params().terrain.tectonics.ridge.size, 32.0);
    assert!(!state.load_world("Mars"));

    assert!(!state.show_plates_debug());
    state.toggle_plates_debug();
    assert!(state.show_plates_debug());
    assert!(!state.show_wireframe());
    state.toggle_wireframe();
    assert!(state.show_wireframe());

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

    // The menu launches a world by name.
    state.reset();
    assert!(state.launch_world("Earth"));
    assert!(state.take_launch_request());
    assert_eq!(state.params().water.roughness, 0.25);
    assert!(!state.launch_world("Mars"));

    // Deleting forgets it as current and last launched.
    assert!(state.delete_world("Earth"));
    assert_eq!(state.active_world(), None);
    assert_eq!(state.last_world(), None);
    assert!(!state.delete_world("Earth"));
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
