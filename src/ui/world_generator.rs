//! Startup World Generator store ([`WorldGeneratorState`]) and two-stage UI
//! ([`WorldGeneratorUI`]) for designing water and terrain procedural noise,
//! normal maps, albedo, and combined roughness on a live 3-subdivision preview.
//!
//! Flow: `Loading -> Water -> Terrain -> Game`.
//! Saved presets are stored in browser `localStorage` as JSON maps (`id -> config`)
//! under `world.water` and `world.terrain`.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;

use fluid::{add_event_and_forget, Context, Signal};
use fluid_macro::html;
use gloo_utils::window;
use serde::{de::DeserializeOwned, Serialize};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlCanvasElement, HtmlInputElement, MouseEvent, WheelEvent};

use crate::ui::{AppMode, AppState};
use crate::world::{NoiseParams, Planet, PlanetParams, TerrainParams, WaterParams};

/// `localStorage` key storing the map of saved [`WaterParams`] (`id -> config`).
#[cfg(target_arch = "wasm32")]
const WATER_STORAGE_KEY: &str = "world.water";

/// `localStorage` key storing the map of saved [`TerrainParams`] (`id -> config`).
#[cfg(target_arch = "wasm32")]
const TERRAIN_STORAGE_KEY: &str = "world.terrain";

/// Reads a JSON map (`id -> T`) from browser `localStorage`, returning an empty
/// map if the key is absent or invalid.
#[cfg(target_arch = "wasm32")]
fn read_save_map<T: DeserializeOwned>(key: &str) -> BTreeMap<String, T> {
  let Some(Ok(Some(storage))) = Some(window().local_storage()) else {
    return BTreeMap::new();
  };
  let Ok(Some(raw)) = storage.get_item(key) else {
    return BTreeMap::new();
  };
  serde_json::from_str(&raw).unwrap_or_default()
}

#[cfg(not(target_arch = "wasm32"))]
fn read_save_map<T: DeserializeOwned>(_key: &str) -> BTreeMap<String, T> {
  BTreeMap::new()
}

/// Persists a JSON map (`id -> T`) to browser `localStorage`.
#[cfg(target_arch = "wasm32")]
fn write_save_map<T: Serialize>(key: &str, map: &BTreeMap<String, T>) {
  let Ok(Some(storage)) = window().local_storage() else {
    return;
  };
  if let Ok(json) = serde_json::to_string(map) {
    let _ = storage.set_item(key, &json);
  }
}

#[cfg(not(target_arch = "wasm32"))]
fn write_save_map<T: Serialize>(_key: &str, _map: &BTreeMap<String, T>) {}

/// Generates a short unique preset identifier such as `water-3f9a1c0b` or `terrain-7e2b4d11`.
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

/// Reactive store holding the live [`PlanetParams`], per-layer `localStorage`
/// save maps (`world.water`, `world.terrain`), launch trigger, and canvas-only
/// orbit drag state for the World Generator preview.
pub struct WorldGeneratorState {
  params: Rc<Signal<PlanetParams>>,
  water_saves: Rc<Signal<BTreeMap<String, WaterParams>>>,
  terrain_saves: Rc<Signal<BTreeMap<String, TerrainParams>>>,
  hide_water_in_terrain: Rc<Signal<bool>>,
  launch_requested: Cell<bool>,
  seed_nonce: Cell<u32>,
  id_nonce: Cell<u32>,
  dragging: Rc<Cell<bool>>,
  drag_delta: Rc<Cell<(f32, f32)>>,
  wheel_delta: Rc<Cell<f32>>,
}

impl WorldGeneratorState {
  /// Creates the generator state initialized with [`PlanetParams::default`]
  /// and loads any existing `world.water` and `world.terrain` save maps from
  /// `localStorage`.
  pub fn new(ctx: &Context) -> Self {
    #[cfg(target_arch = "wasm32")]
    let (water_saves, terrain_saves) = (
      read_save_map::<WaterParams>(WATER_STORAGE_KEY),
      read_save_map::<TerrainParams>(TERRAIN_STORAGE_KEY),
    );
    #[cfg(not(target_arch = "wasm32"))]
    let (water_saves, terrain_saves) = (
      read_save_map::<WaterParams>("world.water"),
      read_save_map::<TerrainParams>("world.terrain"),
    );

    Self {
      params: ctx.create_signal(PlanetParams::default()),
      water_saves: ctx.create_signal(water_saves),
      terrain_saves: ctx.create_signal(terrain_saves),
      hide_water_in_terrain: ctx.create_signal(false),
      launch_requested: Cell::new(false),
      seed_nonce: Cell::new(1),
      id_nonce: Cell::new(0),
      dragging: Rc::new(Cell::new(false)),
      drag_delta: Rc::new(Cell::new((0., 0.))),
      wheel_delta: Rc::new(Cell::new(0.)),
    }
  }

  /// Registers canvas drag-to-orbit and wheel-to-zoom listeners for the
  /// 3-subdivision planet preview (ignoring events on the UI overlays).
  pub fn register_preview_controls(&self, canvas: &HtmlCanvasElement) {
    let dragging = self.dragging.clone();
    add_event_and_forget(canvas, "mousedown", move |_| {
      dragging.set(true);
    });

    let dragging = self.dragging.clone();
    let delta = self.drag_delta.clone();
    add_event_and_forget(&window(), "mousemove", move |e| {
      if !dragging.get() {
        return;
      }
      if let Ok(e) = e.dyn_into::<MouseEvent>() {
        let (dx, dy) = delta.get();
        delta.set((dx + e.movement_x() as f32, dy + e.movement_y() as f32));
      }
    });

    let dragging = self.dragging.clone();
    add_event_and_forget(&window(), "mouseup", move |_| {
      dragging.set(false);
    });

    let dragging = self.dragging.clone();
    add_event_and_forget(&window(), "blur", move |_| {
      dragging.set(false);
    });

    let wheel = self.wheel_delta.clone();
    add_event_and_forget(canvas, "wheel", move |e| {
      if let Ok(e) = e.dyn_into::<WheelEvent>() {
        wheel.set(wheel.get() + e.delta_y() as f32);
      }
    });
  }

  /// Drains accumulated preview `(dx, dy)` drag pixels and scroll wheel delta.
  pub fn take_preview_orbit(&self) -> ((f32, f32), f32) {
    let d = self.drag_delta.replace((0., 0.));
    let w = self.wheel_delta.replace(0.);
    (d, w)
  }

  /// Current [`PlanetParams`] snapshot (subscribes reactive `fluid` effects).
  pub fn params(&self) -> PlanetParams {
    self.params.get().clone()
  }

  /// Mutates [`PlanetParams`] in place and notifies reactive subscribers.
  pub fn update(&self, f: impl FnOnce(&mut PlanetParams)) {
    let mut next = self.params.get().clone();
    f(&mut next);
    self.params.set(next);
  }

  /// Saved water configurations (`id -> WaterParams`).
  pub fn water_saves(&self) -> BTreeMap<String, WaterParams> {
    self.water_saves.get().clone()
  }

  /// Saved terrain configurations (`id -> TerrainParams`).
  pub fn terrain_saves(&self) -> BTreeMap<String, TerrainParams> {
    self.terrain_saves.get().clone()
  }

  /// Saves the active layer's configuration under a new UUID key in
  /// `world.water` or `world.terrain` and returns the generated ID.
  pub fn save_for(&self, mode: AppMode) -> Option<String> {
    match mode {
      AppMode::Water => {
        let mut map = self.water_saves.get().clone();
        let id = generate_id("water", &map, &self.id_nonce);
        map.insert(id.clone(), self.params.get().water.clone());
        #[cfg(target_arch = "wasm32")]
        write_save_map(WATER_STORAGE_KEY, &map);
        #[cfg(not(target_arch = "wasm32"))]
        write_save_map("world.water", &map);
        self.water_saves.set(map);
        Some(id)
      }
      AppMode::Terrain => {
        let mut map = self.terrain_saves.get().clone();
        let id = generate_id("terrain", &map, &self.id_nonce);
        map.insert(id.clone(), self.params.get().terrain.clone());
        #[cfg(target_arch = "wasm32")]
        write_save_map(TERRAIN_STORAGE_KEY, &map);
        #[cfg(not(target_arch = "wasm32"))]
        write_save_map("world.terrain", &map);
        self.terrain_saves.set(map);
        Some(id)
      }
      AppMode::Game => None,
    }
  }

  /// Loads a saved water preset by `id` into `params.water`.
  pub fn load_water(&self, id: &str) -> bool {
    if let Some(cfg) = self.water_saves.get().get(id).cloned() {
      self.update(|p| p.water = cfg);
      true
    } else {
      false
    }
  }

  /// Deletes a saved water preset by `id` and persists `world.water`.
  pub fn delete_water(&self, id: &str) -> bool {
    let mut map = self.water_saves.get().clone();
    if map.remove(id).is_some() {
      #[cfg(target_arch = "wasm32")]
      write_save_map(WATER_STORAGE_KEY, &map);
      #[cfg(not(target_arch = "wasm32"))]
      write_save_map("world.water", &map);
      self.water_saves.set(map);
      true
    } else {
      false
    }
  }

  /// Loads a saved terrain preset by `id` into `params.terrain`.
  pub fn load_terrain(&self, id: &str) -> bool {
    if let Some(cfg) = self.terrain_saves.get().get(id).cloned() {
      self.update(|p| p.terrain = cfg);
      true
    } else {
      false
    }
  }

  /// Deletes a saved terrain preset by `id` and persists `world.terrain`.
  pub fn delete_terrain(&self, id: &str) -> bool {
    let mut map = self.terrain_saves.get().clone();
    if map.remove(id).is_some() {
      #[cfg(target_arch = "wasm32")]
      write_save_map(TERRAIN_STORAGE_KEY, &map);
      #[cfg(not(target_arch = "wasm32"))]
      write_save_map("world.terrain", &map);
      self.terrain_saves.set(map);
      true
    } else {
      false
    }
  }

  /// Rolls fresh deterministic-hash seeds for the active layer (`Water` or `Terrain`).
  pub fn randomize_for(&self, mode: AppMode) {
    let mut n = self.seed_nonce.get().wrapping_add(1);
    let mut next_seed = || {
      n = n.wrapping_mul(1664525).wrapping_add(1013904223);
      (n >> 16) % 999
    };
    match mode {
      AppMode::Water => {
        let seed = next_seed();
        let norm = next_seed();
        self.seed_nonce.set(n);
        self.update(|p| {
          p.water.displacement.seed = seed;
          p.water.normal.seed = norm;
        });
      }
      AppMode::Terrain => {
        let seed = next_seed();
        let albedo = next_seed();
        let norm = next_seed();
        self.seed_nonce.set(n);
        self.update(|p| {
          p.terrain.displacement.seed = seed;
          p.terrain.albedo_noise.seed = albedo;
          p.terrain.normal.seed = norm;
        });
      }
      AppMode::Game => {}
    }
  }

  /// Whether water is currently hidden while editing in [`AppMode::Terrain`].
  pub fn hide_water_in_terrain(&self) -> bool {
    *self.hide_water_in_terrain.get()
  }

  /// Toggles whether the water sphere is hidden in [`AppMode::Terrain`].
  pub fn toggle_hide_water(&self) {
    let cur = *self.hide_water_in_terrain.get();
    self.hide_water_in_terrain.set(!cur);
  }

  /// Restores default parameters for the active layer (`Water` or `Terrain`).
  pub fn reset_for(&self, mode: AppMode) {
    match mode {
      AppMode::Water => self.update(|p| p.water = WaterParams::default()),
      AppMode::Terrain => self.update(|p| p.terrain = TerrainParams::default()),
      AppMode::Game => {}
    }
  }

  /// Saves both the current water and terrain configs to `localStorage`
  /// (`world.water` and `world.terrain`, skipping exact duplicates) and marks
  /// that the user clicked **Launch** to transition into full gameplay.
  pub fn request_launch(&self) {
    let cur = self.params.get().clone();
    if !self.water_saves.get().values().any(|saved| saved == &cur.water) {
      self.save_for(AppMode::Water);
    }
    if !self
      .terrain_saves
      .get()
      .values()
      .any(|saved| saved == &cur.terrain)
    {
      self.save_for(AppMode::Terrain);
    }
    self.launch_requested.set(true);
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

/// Bounds and label for one inline `<input type="number">` row in [`WorldGeneratorUI`].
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
  /// (accordions below the top bar, saved preset list on bottom left, actions
  /// along the bottom bar). Append both elements to `document.body`.
  ///
  /// # Errors
  /// If DOM element creation fails.
  pub fn new(
    ctx: &Context,
    app_state: &Rc<AppState>,
    state: &Rc<WorldGeneratorState>,
    fps_element: &Element,
  ) -> Result<(Element, Element), JsValue> {
    // --- Top Panel (mode title on left, FPS counter on right) ---
    let title_app = app_state.clone();
    let top_bar = html! {
      header class="top-bar" {
        h1 class="top-title" {
          #{ |title_app| match title_app.mode() {
            AppMode::Water => "Water",
            AppMode::Terrain => "Terrain",
            AppMode::Game => "",
          } }
        }
        div class="top-fps" {}
      }
    };
    if let Some(fps_slot) = top_bar.query_selector(".top-fps")? {
      fps_slot.append_child(fps_element)?;
    }

    // --- Water Mode Accordions ---
    let mut water_disp_controls =
      Self::noise_controls(ctx, state, |p| &p.water.displacement, |p| &mut p.water.displacement)?;
    water_disp_controls.push(Self::slider(
      ctx,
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
    )?);
    water_disp_controls.push(Self::shading_toggle(
      ctx,
      state,
      "water-shading",
      |p| p.water.flat_shading,
      |p, flat| p.water.flat_shading = flat,
    )?);
    let water_disp = Self::section("Displacement", water_disp_controls)?;

    let mut water_normal_controls =
      Self::noise_controls(ctx, state, |p| &p.water.normal, |p| &mut p.water.normal)?;
    water_normal_controls.push(Self::slider(
      ctx,
      state,
      SliderSpec {
        label: "Strength",
        min: 0.,
        max: 1.5,
        step: 0.05,
        decimals: 2,
        get: |p| p.water.normal_scale as f64,
        set: |p, v| p.water.normal_scale = v.clamp(0., 1.5) as f32,
      },
    )?);
    let water_normal = Self::section("Normal", water_normal_controls)?;

    let water_material = Self::section(
      "Material",
      vec![
        Self::slider(
          ctx,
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
        )?,
        Self::slider(
          ctx,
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
        )?,
      ],
    )?;

    // --- Terrain Mode Accordions ---
    let mut terrain_disp_controls = Self::noise_controls(
      ctx,
      state,
      |p| &p.terrain.displacement,
      |p| &mut p.terrain.displacement,
    )?;
    terrain_disp_controls.push(Self::slider(
      ctx,
      state,
      SliderSpec {
        label: "Strength",
        min: 0.,
        max: 2000.,
        step: 10.,
        decimals: 0,
        get: |p| p.terrain.displacement_amp * Planet::RADIUS as f64,
        set: |p, v| p.terrain.displacement_amp = v.clamp(0., 2000.) / Planet::RADIUS as f64,
      },
    )?);
    terrain_disp_controls.push(Self::shading_toggle(
      ctx,
      state,
      "terrain-shading",
      |p| p.terrain.flat_shading,
      |p, flat| p.terrain.flat_shading = flat,
    )?);
    let terrain_disp = Self::section("Displacement", terrain_disp_controls)?;

    let mut terrain_normal_controls =
      Self::noise_controls(ctx, state, |p| &p.terrain.normal, |p| &mut p.terrain.normal)?;
    terrain_normal_controls.push(Self::slider(
      ctx,
      state,
      SliderSpec {
        label: "Strength",
        min: 0.,
        max: 2.,
        step: 0.05,
        decimals: 2,
        get: |p| p.terrain.normal_scale as f64,
        set: |p, v| p.terrain.normal_scale = v.clamp(0., 2.) as f32,
      },
    )?);
    let terrain_normal = Self::section("Normal", terrain_normal_controls)?;

    let mut terrain_albedo_noise_controls = Self::noise_controls(
      ctx,
      state,
      |p| &p.terrain.albedo_noise,
      |p| &mut p.terrain.albedo_noise,
    )?;
    terrain_albedo_noise_controls.push(Self::slider(
      ctx,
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
    )?);
    let terrain_albedo_noise = Self::section("Albedo Noise", terrain_albedo_noise_controls)?;

    let terrain_albedo = Self::section("Albedo", Self::terrain_palette_controls(ctx, state)?)?;

    let mut terrain_rough_controls = Self::biome_pbr_sliders(
      ctx,
      state,
      0.04,
      1.0,
      |s| s.roughness as f64,
      |s, v| s.roughness = v.clamp(0.04, 1.0) as f32,
    )?;
    terrain_rough_controls.push(Self::slider(
      ctx,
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
    )?);
    let terrain_roughness = Self::section("Roughness", terrain_rough_controls)?;

    let mut terrain_metallic_controls = Self::biome_pbr_sliders(
      ctx,
      state,
      0.0,
      1.0,
      |s| s.metallic as f64,
      |s, v| s.metallic = v.clamp(0.0, 1.0) as f32,
    )?;
    terrain_metallic_controls.push(Self::slider(
      ctx,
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
    )?);
    let terrain_metallic = Self::section("Metallic", terrain_metallic_controls)?;

    // --- Reactive bindings for overlay visibility, mode groups & bottom actions ---
    let overlay_app = app_state.clone();
    let wl_app = app_state.clone();
    let tl_app = app_state.clone();
    let wr_app = app_state.clone();
    let tr_app = app_state.clone();
    let back_vis_app = app_state.clone();
    let back_click_app = app_state.clone();
    let hide_water_vis_app = app_state.clone();
    let hide_water_label_state = state.clone();
    let hide_water_click_state = state.clone();
    let save_app = app_state.clone();
    let save_state = state.clone();
    let rand_app = app_state.clone();
    let rand_state = state.clone();
    let reset_app = app_state.clone();
    let reset_state = state.clone();
    let primary_label_app = app_state.clone();
    let primary_click_app = app_state.clone();
    let primary_click_state = state.clone();

    let ui = html! {
      div class=#{ |overlay_app| &format!("world-gen {}", if overlay_app.generating() { "shown" } else { "" }) } {
        div class="wg-col wg-left" {
          div class="wg-accordions" {
            div class=#{ |wl_app| if wl_app.mode() == AppMode::Water { "wg-group wg-water-left" } else { "wg-group wg-water-left hidden" } } {}
            div class=#{ |tl_app| if tl_app.mode() == AppMode::Terrain { "wg-group wg-terrain-left" } else { "wg-group wg-terrain-left hidden" } } {}
          }
          div class="wg-saves" {}
        }
        div class="wg-col wg-right" {
          div class="wg-accordions" {
            div class=#{ |wr_app| if wr_app.mode() == AppMode::Water { "wg-group wg-water-right" } else { "wg-group wg-water-right hidden" } } {}
            div class=#{ |tr_app| if tr_app.mode() == AppMode::Terrain { "wg-group wg-terrain-right" } else { "wg-group wg-terrain-right hidden" } } {}
          }
        }
        div class="wg-bottom" {
          div class="wg-bottom-left" {
            button @click={ move |_| { save_state.save_for(save_app.mode()); } } { "Save" }
            button
              class=#{ |back_vis_app| if back_vis_app.mode() == AppMode::Terrain { "" } else { "hidden" } }
              @click={ move |_| back_click_app.set_mode(AppMode::Water) }
            {
              "Back"
            }
          }
          div class="wg-bottom-center" {
            button @click={ move |_| rand_state.randomize_for(rand_app.mode()) } { "Randomize" }
            button @click={ move |_| reset_state.reset_for(reset_app.mode()) } { "Reset" }
            button
              class=#{ |hide_water_vis_app| if hide_water_vis_app.mode() == AppMode::Terrain { "" } else { "hidden" } }
              @click={ move |_| hide_water_click_state.toggle_hide_water() }
            {
              #{ |hide_water_label_state| if hide_water_label_state.hide_water_in_terrain() { "Show Water" } else { "Hide Water" } }
            }
          }
          div class="wg-bottom-right" {
            button
              @click={ move |_| match primary_click_app.mode() {
                AppMode::Water => primary_click_app.set_mode(AppMode::Terrain),
                AppMode::Terrain => primary_click_state.request_launch(),
                AppMode::Game => {}
              } }
            {
              #{ |primary_label_app| match primary_label_app.mode() {
                AppMode::Water => "Next",
                AppMode::Terrain => "Launch",
                AppMode::Game => "",
              } }
            }
          }
        }
      }
    };

    // Mount accordions into their mode containers.
    if let Some(slot) = ui.query_selector(".wg-water-left")? {
      slot.append_child(&water_disp)?;
      slot.append_child(&water_normal)?;
    }
    if let Some(slot) = ui.query_selector(".wg-water-right")? {
      slot.append_child(&water_material)?;
    }
    if let Some(slot) = ui.query_selector(".wg-terrain-left")? {
      slot.append_child(&terrain_disp)?;
      slot.append_child(&terrain_normal)?;
      slot.append_child(&terrain_albedo_noise)?;
    }
    if let Some(slot) = ui.query_selector(".wg-terrain-right")? {
      slot.append_child(&terrain_albedo)?;
      slot.append_child(&terrain_roughness)?;
      slot.append_child(&terrain_metallic)?;
    }

    // Reactively render the bottom-left saved presets list for the active mode.
    if let Some(saves_el) = ui.query_selector(".wg-saves")? {
      let saves_app = app_state.clone();
      let saves_state = state.clone();
      ctx.create_effect(move || {
        saves_el.set_inner_html("");
        let mode = saves_app.mode();
        let ids: Vec<String> = match mode {
          AppMode::Water => saves_state.water_saves().into_keys().collect(),
          AppMode::Terrain => saves_state.terrain_saves().into_keys().collect(),
          AppMode::Game => Vec::new(),
        };
        for id in ids {
          if let Ok(row) = Self::save_row(mode, &id, &saves_state) {
            let _ = saves_el.append_child(&row);
          }
        }
      });
    }

    Ok((top_bar, ui))
  }

  /// Renders one bottom-left saved preset row: `<id> | Load | Delete`.
  fn save_row(
    mode: AppMode,
    id: &str,
    state: &Rc<WorldGeneratorState>,
  ) -> Result<Element, JsValue> {
    let load_state = state.clone();
    let load_id = id.to_owned();
    let del_state = state.clone();
    let del_id = id.to_owned();

    let row = html! {
      div class="wg-save-row" {
        span class="wg-save-id" {}
        button @click={ move |_| match mode {
          AppMode::Water => { load_state.load_water(&load_id); }
          AppMode::Terrain => { load_state.load_terrain(&load_id); }
          AppMode::Game => {}
        } } { "Load" }
        button @click={ move |_| match mode {
          AppMode::Water => { del_state.delete_water(&del_id); }
          AppMode::Terrain => { del_state.delete_terrain(&del_id); }
          AppMode::Game => {}
        } } { "Delete" }
      }
    };
    if let Some(label) = row.query_selector(".wg-save-id")? {
      label.set_text_content(Some(id));
    }
    Ok(row)
  }

  /// Wraps a group of control rows in a raw HTML `<details open>` card.
  fn section(title: &str, controls: Vec<Element>) -> Result<Element, JsValue> {
    let details = html! {
      details {
        summary {}
      }
    };
    details.set_attribute("open", "")?;
    if let Some(summary) = details.query_selector("summary")? {
      summary.set_text_content(Some(title));
    }
    for control in controls {
      details.append_child(&control)?;
    }
    Ok(details)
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
  fn terrain_palette_controls(
    ctx: &Context,
    state: &Rc<WorldGeneratorState>,
  ) -> Result<Vec<Element>, JsValue> {
    let mut rows = Vec::with_capacity(Self::BIOME_LABELS.len());
    for (idx, title) in Self::BIOME_LABELS.into_iter().enumerate() {
      let st_alt = state.clone();
      let st_col = state.clone();
      let row = html! {
        div class="wg-palette-row" {
          span class="wg-palette-label" {}
          input
            class="wg-palette-alt"
            @input={ move |e: web_sys::Event| {
              let Some(target) = e.target() else { return };
              let Ok(input) = target.dyn_into::<HtmlInputElement>() else { return };
              if let Ok(val) = input.value().parse::<f32>() {
                if val.is_finite() {
                  st_alt.update(|p| p.terrain.palette[idx].altitude = val.clamp(-100., 100.));
                }
              }
            } }
          {}
          input
            class="wg-palette-color"
            @input={ move |e: web_sys::Event| {
              let Some(target) = e.target() else { return };
              let Ok(input) = target.dyn_into::<HtmlInputElement>() else { return };
              if let Some(rgb) = hex_to_rgb(&input.value()) {
                st_col.update(|p| p.terrain.palette[idx].color = rgb);
              }
            } }
          {}
        }
      };

      if let Some(el) = row.query_selector(".wg-palette-label")? {
        el.set_text_content(Some(title));
      }
      if let Some(el) = row.query_selector(".wg-palette-alt")? {
        if let Ok(alt) = el.dyn_into::<HtmlInputElement>() {
          alt.set_type("number");
          alt.set_min("-100");
          alt.set_max("100");
          alt.set_step("1");
          alt.set_title("Elevation (% of displacement strength: -100 to 100)");
          let st = state.clone();
          ctx.create_effect(move || {
            let val = ((st.params().terrain.palette[idx].altitude as f64) * 1e4).round() / 1e4;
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
      }
      if let Some(el) = row.query_selector(".wg-palette-color")? {
        if let Ok(picker) = el.dyn_into::<HtmlInputElement>() {
          picker.set_type("color");
          let st = state.clone();
          ctx.create_effect(move || {
            let hex = rgb_to_hex(st.params().terrain.palette[idx].color);
            if picker.value() != hex {
              picker.set_value(&hex);
            }
          });
        }
      }

      rows.push(row);
    }
    Ok(rows)
  }

  /// Six per-biome range sliders editing one PBR channel (`roughness` or
  /// `metallic`) on each [`BiomeStop`](crate::world::BiomeStop).
  fn biome_pbr_sliders(
    ctx: &Context,
    state: &Rc<WorldGeneratorState>,
    min: f64,
    max: f64,
    get: fn(&crate::world::BiomeStop) -> f64,
    set: fn(&mut crate::world::BiomeStop, f64),
  ) -> Result<Vec<Element>, JsValue> {
    let mut rows = Vec::with_capacity(Self::BIOME_LABELS.len());
    for (idx, label) in Self::BIOME_LABELS.into_iter().enumerate() {
      rows.push(Self::slider_field(
        ctx,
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
      )?);
    }
    Ok(rows)
  }

  /// Inline `Smooth | Flat` shading radio control for water or terrain.
  fn shading_toggle(
    ctx: &Context,
    state: &Rc<WorldGeneratorState>,
    group_name: &'static str,
    get: fn(&PlanetParams) -> bool,
    set: fn(&mut PlanetParams, bool),
  ) -> Result<Element, JsValue> {
    let st_smooth = state.clone();
    let st_flat = state.clone();
    let row = html! {
      div class="wg-radios" {
        span { "Shading:" }
        label {
          input
            class="wg-shade-smooth"
            @change={ move |_| st_smooth.update(|p| set(p, false)) }
          {}
          span { "Smooth" }
        }
        label {
          input
            class="wg-shade-flat"
            @change={ move |_| st_flat.update(|p| set(p, true)) }
          {}
          span { "Flat" }
        }
      }
    };

    if let Some(el) = row.query_selector(".wg-shade-smooth")? {
      if let Ok(radio) = el.dyn_into::<HtmlInputElement>() {
        radio.set_type("radio");
        radio.set_name(group_name);
        let st = state.clone();
        ctx.create_effect(move || {
          radio.set_checked(!get(&st.params()));
        });
      }
    }
    if let Some(el) = row.query_selector(".wg-shade-flat")? {
      if let Ok(radio) = el.dyn_into::<HtmlInputElement>() {
        radio.set_type("radio");
        radio.set_name(group_name);
        let st = state.clone();
        ctx.create_effect(move || {
          radio.set_checked(get(&st.params()));
        });
      }
    }
    Ok(row)
  }

  /// Reusable [`NoiseParams`] control group (`Random Seed`, `Size`, `Details`,
  /// `Persistence`) shared by displacement and normal-map accordions.
  fn noise_controls(
    ctx: &Context,
    state: &Rc<WorldGeneratorState>,
    get: fn(&PlanetParams) -> &NoiseParams,
    get_mut: fn(&mut PlanetParams) -> &mut NoiseParams,
  ) -> Result<Vec<Element>, JsValue> {
    Ok(vec![
      Self::number_field(
        ctx,
        state,
        NumberSpec {
          label: "Random Seed",
          min: 0.,
          max: 999_999.,
          step: 1.,
        },
        move |p| get(p).seed as f64,
        move |p, v| get_mut(p).seed = v.round().max(0.) as u32,
      )?,
      Self::slider_field(
        ctx,
        state,
        NumberSpec {
          label: "Size",
          min: 1.,
          max: 128.,
          step: 1.,
        },
        0,
        move |p| get(p).size,
        move |p, v| get_mut(p).size = v.clamp(1., 128.),
      )?,
      Self::slider_field(
        ctx,
        state,
        NumberSpec {
          label: "Details",
          min: 1.,
          max: 6.,
          step: 1.,
        },
        0,
        move |p| get(p).details as f64,
        move |p, v| get_mut(p).details = v.round().clamp(1., 6.) as usize,
      )?,
      Self::number_field(
        ctx,
        state,
        NumberSpec {
          label: "Persistence",
          min: 0.,
          max: 1.,
          step: 0.05,
        },
        move |p| get(p).persistence,
        move |p, v| get_mut(p).persistence = v.clamp(0., 1.),
      )?,
    ])
  }

  /// Builds one reactive inline labeled `<input type="number">` row using
  /// default browser styles.
  fn number_field(
    ctx: &Context,
    state: &Rc<WorldGeneratorState>,
    spec: NumberSpec,
    get: impl Fn(&PlanetParams) -> f64 + 'static,
    set: impl Fn(&mut PlanetParams, f64) + 'static,
  ) -> Result<Element, JsValue> {
    let state_input = state.clone();
    let state_sync = state.clone();

    let row = html! {
      label class="wg-field" {
        span {}
        input
          @input={ move |e: web_sys::Event| {
            let Some(target) = e.target() else { return };
            let Ok(input) = target.dyn_into::<HtmlInputElement>() else { return };
            if let Ok(val) = input.value().parse::<f64>() {
              if val.is_finite() {
                state_input.update(|p| set(p, val));
              }
            }
          } }
        {}
      }
    };

    if let Some(span) = row.query_selector("span")? {
      span.set_text_content(Some(&format!("{}:", spec.label)));
    }
    if let Some(input_el) = row.query_selector("input")? {
      if let Ok(input) = input_el.dyn_into::<HtmlInputElement>() {
        input.set_type("number");
        input.set_min(&spec.min.to_string());
        input.set_max(&spec.max.to_string());
        input.set_step(&spec.step.to_string());
        ctx.create_effect(move || {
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
    }

    Ok(row)
  }

  /// Builds one reactive labeled range `<input>` row from arbitrary getter/setter closures.
  fn slider_field(
    ctx: &Context,
    state: &Rc<WorldGeneratorState>,
    spec: NumberSpec,
    decimals: usize,
    get: impl Fn(&PlanetParams) -> f64 + 'static,
    set: impl Fn(&mut PlanetParams, f64) + 'static,
  ) -> Result<Element, JsValue> {
    let get = Rc::new(get);
    let get_label = get.clone();
    let get_sync = get;
    let state_label = state.clone();
    let state_input = state.clone();
    let state_sync = state.clone();
    let label = spec.label;

    let row = html! {
      label {
        span {
          #{ |state_label| format!("{label}: {:.prec$}", get_label(&state_label.params()), prec = decimals) }
        }
        input
          @input={ move |e: web_sys::Event| {
            let Some(target) = e.target() else { return };
            let Ok(input) = target.dyn_into::<HtmlInputElement>() else { return };
            if let Ok(val) = input.value().parse::<f64>() {
              state_input.update(|p| set(p, val));
            }
          } }
        {}
      }
    };

    if let Some(input_el) = row.query_selector("input")? {
      if let Ok(input) = input_el.dyn_into::<HtmlInputElement>() {
        input.set_type("range");
        input.set_min(&spec.min.to_string());
        input.set_max(&spec.max.to_string());
        input.set_step(&spec.step.to_string());
        ctx.create_effect(move || {
          let val = get_sync(&state_sync.params());
          input.set_value(&format!("{val}"));
        });
      }
    }

    Ok(row)
  }

  /// Builds one reactive labeled range `<input>` row using default browser styles.
  fn slider(
    ctx: &Context,
    state: &Rc<WorldGeneratorState>,
    spec: SliderSpec,
  ) -> Result<Element, JsValue> {
    let get = spec.get;
    let set = spec.set;
    let state_label = state.clone();
    let state_input = state.clone();
    let state_sync = state.clone();
    let decimals = spec.decimals;
    let label = spec.label;

    let row = html! {
      label {
        span {
          #{ |state_label| format!("{label}: {:.prec$}", get(&state_label.params()), prec = decimals) }
        }
        input
          @input={ move |e: web_sys::Event| {
            let Some(target) = e.target() else { return };
            let Ok(input) = target.dyn_into::<HtmlInputElement>() else { return };
            if let Ok(val) = input.value().parse::<f64>() {
              state_input.update(|p| set(p, val));
            }
          } }
        {}
      }
    };

    if let Some(input_el) = row.query_selector("input")? {
      if let Ok(input) = input_el.dyn_into::<HtmlInputElement>() {
        input.set_type("range");
        input.set_min(&spec.min.to_string());
        input.set_max(&spec.max.to_string());
        input.set_step(&spec.step.to_string());
        ctx.create_effect(move || {
          let val = get(&state_sync.params());
          input.set_value(&format!("{val}"));
        });
      }
    }

    Ok(row)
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
  fn world_generator_state_water_and_terrain_saves_randomize_reset_launch() {
    let ctx = Context::new();
    let state = WorldGeneratorState::new(&ctx);
    let defaults = PlanetParams::default();
    assert_eq!(state.params(), defaults);
    assert!(!state.take_launch_request());

    // Edit & save water preset independently of terrain.
    state.update(|p| p.water.roughness = 0.25);
    let water_id = state.save_for(AppMode::Water).expect("water save id");
    assert!(water_id.starts_with("water-"));
    assert_eq!(state.water_saves().len(), 1);
    assert!(state.terrain_saves().is_empty());

    // Randomize only water, leaving terrain untouched.
    state.randomize_for(AppMode::Water);
    assert_ne!(
      state.params().water.displacement.seed,
      defaults.water.displacement.seed
    );
    assert_eq!(state.params().terrain, defaults.terrain);

    // Reset water, then reload saved water preset.
    state.reset_for(AppMode::Water);
    assert_eq!(state.params().water, defaults.water);
    assert!(state.load_water(&water_id));
    assert_eq!(state.params().water.roughness, 0.25);
    assert!(state.delete_water(&water_id));
    assert!(state.water_saves().is_empty());

    // Edit & save terrain preset independently of water.
    state.update(|p| p.terrain.displacement.size = 32.0);
    let terrain_id = state.save_for(AppMode::Terrain).expect("terrain save id");
    assert!(terrain_id.starts_with("terrain-"));
    assert_eq!(state.terrain_saves().len(), 1);

    state.randomize_for(AppMode::Terrain);
    assert_ne!(
      state.params().terrain.displacement.seed,
      defaults.terrain.displacement.seed
    );

    state.reset_for(AppMode::Terrain);
    assert_eq!(state.params().terrain, defaults.terrain);
    assert_eq!(state.params().water.roughness, 0.25);

    assert!(state.load_terrain(&terrain_id));
    assert_eq!(state.params().terrain.displacement.size, 32.0);
    assert!(state.delete_terrain(&terrain_id));
    assert!(state.terrain_saves().is_empty());

    state.request_launch();
    assert!(state.take_launch_request());
    assert!(!state.take_launch_request());
    assert_eq!(state.water_saves().len(), 1);
    assert_eq!(state.terrain_saves().len(), 1);
    assert_eq!(
      state.water_saves().values().next().unwrap().roughness,
      0.25
    );
    assert_eq!(
      state.terrain_saves().values().next().unwrap().displacement.size,
      32.0
    );
  }
}
