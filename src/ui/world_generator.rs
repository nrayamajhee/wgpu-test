//! Startup World Generator store ([`WorldGeneratorState`]) and two-stage UI
//! ([`WorldGeneratorUI`]) for designing water and terrain procedural noise,
//! tectonic plates, normal maps, albedo, and combined roughness on a live
//! 3-subdivision preview.
//!
//! Flow: `Loading -> Water -> Terrain -> Game`.
//! Saved presets are stored in browser `localStorage` as JSON maps (`id -> config`)
//! under `world.water` and `world.terrain`.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;

use fluid::{create_effect, listen, Context, ListenerOptions, Signal};
use fluid_macro::html;
use gloo_utils::window;
use serde::{de::DeserializeOwned, Serialize};
use wasm_bindgen::JsCast;
use web_sys::{Element, Event, HtmlCanvasElement, HtmlInputElement, MouseEvent, WheelEvent};

use crate::ui::{accordion, button, reactive_button, toggle, AppMode, AppState};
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
/// save maps (`world.water`, `world.terrain`), preview display toggles, launch
/// trigger, and canvas-only orbit drag state for the World Generator preview.
pub struct WorldGeneratorState {
  ctx: Context,
  params: Rc<Signal<PlanetParams>>,
  water_saves: Rc<Signal<BTreeMap<String, WaterParams>>>,
  terrain_saves: Rc<Signal<BTreeMap<String, TerrainParams>>>,
  hide_water_in_terrain: Rc<Signal<bool>>,
  show_plates_debug: Rc<Signal<bool>>,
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
      ctx: ctx.clone(),
      params: ctx.create_signal(PlanetParams::default()),
      water_saves: ctx.create_signal(water_saves),
      terrain_saves: ctx.create_signal(terrain_saves),
      hide_water_in_terrain: ctx.create_signal(false),
      show_plates_debug: ctx.create_signal(false),
      launch_requested: Cell::new(false),
      seed_nonce: Cell::new(1),
      id_nonce: Cell::new(0),
      dragging: Rc::new(Cell::new(false)),
      drag_delta: Rc::new(Cell::new((0., 0.))),
      wheel_delta: Rc::new(Cell::new(0.)),
    }
  }

  /// Registers canvas drag-to-orbit and wheel-to-zoom listeners owned by the
  /// UI [`Context`] (ignoring events on the UI overlays).
  pub fn register_preview_controls(&self, canvas: &HtmlCanvasElement) {
    self.ctx.run(|| {
      let dragging = self.dragging.clone();
      listen::<Event>(canvas, "mousedown", ListenerOptions::new(), move |_| {
        dragging.set(true);
      })
      .owned();

      let dragging = self.dragging.clone();
      let delta = self.drag_delta.clone();
      listen::<MouseEvent>(&window(), "mousemove", ListenerOptions::new(), move |e| {
        if !dragging.get() {
          return;
        }
        let (dx, dy) = delta.get();
        delta.set((dx + e.movement_x() as f32, dy + e.movement_y() as f32));
      })
      .owned();

      let dragging = self.dragging.clone();
      listen::<Event>(&window(), "mouseup", ListenerOptions::new(), move |_| {
        dragging.set(false);
      })
      .owned();

      let dragging = self.dragging.clone();
      listen::<Event>(&window(), "blur", ListenerOptions::new(), move |_| {
        dragging.set(false);
      })
      .owned();

      let wheel = self.wheel_delta.clone();
      listen::<WheelEvent>(canvas, "wheel", ListenerOptions::new(), move |e| {
        wheel.set(wheel.get() + e.delta_y() as f32);
      })
      .owned();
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
    self.params.cloned()
  }

  /// Mutates [`PlanetParams`] in place and notifies reactive subscribers.
  pub fn update(&self, f: impl FnOnce(&mut PlanetParams)) {
    self.params.update(f);
  }

  /// Saved water configurations (`id -> WaterParams`).
  pub fn water_saves(&self) -> BTreeMap<String, WaterParams> {
    self.water_saves.cloned()
  }

  /// Saved terrain configurations (`id -> TerrainParams`).
  pub fn terrain_saves(&self) -> BTreeMap<String, TerrainParams> {
    self.terrain_saves.cloned()
  }

  /// Saves the active layer's configuration under a new unique key in
  /// `world.water` or `world.terrain` and returns the generated ID.
  pub fn save_for(&self, mode: AppMode) -> Option<String> {
    match mode {
      AppMode::Water => {
        let mut map = self.water_saves.cloned();
        let id = generate_id("water", &map, &self.id_nonce);
        map.insert(id.clone(), self.params.with(|p| p.water.clone()));
        #[cfg(target_arch = "wasm32")]
        write_save_map(WATER_STORAGE_KEY, &map);
        #[cfg(not(target_arch = "wasm32"))]
        write_save_map("world.water", &map);
        self.water_saves.set(map);
        Some(id)
      }
      AppMode::Terrain => {
        let mut map = self.terrain_saves.cloned();
        let id = generate_id("terrain", &map, &self.id_nonce);
        map.insert(id.clone(), self.params.with(|p| p.terrain.clone()));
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
    if let Some(cfg) = self.water_saves.with(|m| m.get(id).cloned()) {
      self.update(|p| p.water = cfg);
      true
    } else {
      false
    }
  }

  /// Deletes a saved water preset by `id` and persists `world.water`.
  pub fn delete_water(&self, id: &str) -> bool {
    let mut map = self.water_saves.cloned();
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
    if let Some(cfg) = self.terrain_saves.with(|m| m.get(id).cloned()) {
      self.update(|p| p.terrain = cfg);
      true
    } else {
      false
    }
  }

  /// Deletes a saved terrain preset by `id` and persists `world.terrain`.
  pub fn delete_terrain(&self, id: &str) -> bool {
    let mut map = self.terrain_saves.cloned();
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
        let plate_seed = next_seed();
        let seed = next_seed();
        let albedo = next_seed();
        let norm = next_seed();
        self.seed_nonce.set(n);
        self.update(|p| {
          p.terrain.tectonics.seed = plate_seed;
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
    self.hide_water_in_terrain.value()
  }

  /// Toggles whether the water sphere is hidden in [`AppMode::Terrain`].
  pub fn toggle_hide_water(&self) {
    self.hide_water_in_terrain.update(|hidden| *hidden = !*hidden);
  }

  /// Whether the tectonic plates debug overlay is enabled in [`AppMode::Terrain`].
  pub fn show_plates_debug(&self) -> bool {
    self.show_plates_debug.value()
  }

  /// Toggles the tectonic plates debug overlay in [`AppMode::Terrain`].
  pub fn toggle_plates_debug(&self) {
    self.show_plates_debug.update(|shown| *shown = !*shown);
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
    let cur = self.params.cloned();
    if !self
      .water_saves
      .with(|saves| saves.values().any(|saved| saved == &cur.water))
    {
      self.save_for(AppMode::Water);
    }
    if !self
      .terrain_saves
      .with(|saves| saves.values().any(|saved| saved == &cur.terrain))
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
  /// (accordions below the top bar, saved preset list on bottom left, actions
  /// along the bottom bar), all owned by `ctx`. Append both elements to
  /// `document.body`.
  pub fn new(
    ctx: &Context,
    app_state: &Rc<AppState>,
    state: &Rc<WorldGeneratorState>,
    fps_element: Element,
  ) -> (Element, Element) {
    ctx.run(|| {
      // --- Top Panel (mode title on left, FPS counter on right) ---
      let title_app = app_state.clone();
      let top_bar = html! {
        header class="pointer-events-none fixed inset-x-0 top-0 z-30 flex h-16 items-center justify-between px-5" {
          h1 class="select-none text-3xl font-bold tracking-tight text-white" {
            #text{ |title_app| match title_app.mode() {
              AppMode::Water => "Water",
              AppMode::Terrain => "Terrain",
              AppMode::Game => "",
            } }
          }
          div { { fps_element } }
        }
      };

      // --- Water Mode Accordions ---
      let mut water_disp_controls =
        Self::noise_controls(state, |p| &p.water.displacement, |p| &mut p.water.displacement);
      water_disp_controls.push(Self::slider(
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
      ));
      water_disp_controls.push(Self::shading_toggle(
        state,
        "Water shading mode",
        |p| p.water.flat_shading,
        |p, flat| p.water.flat_shading = flat,
      ));
      let water_disp = accordion("Displacement", water_disp_controls);

      let mut water_normal_controls =
        Self::noise_controls(state, |p| &p.water.normal, |p| &mut p.water.normal);
      water_normal_controls.push(Self::slider(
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
      ));
      let water_normal = accordion("Normal", water_normal_controls);

      let water_material = accordion(
        "Material",
        vec![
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

      // --- Terrain Mode Accordions ---
      let terrain_tectonics = accordion(
        "Tectonics",
        vec![
          Self::number_field(
            state,
            NumberSpec {
              label: "Plate Seed",
              min: 0.,
              max: 999_999.,
              step: 1.,
            },
            |p| p.terrain.tectonics.seed as f64,
            |p, v| p.terrain.tectonics.seed = v.round().max(0.) as u32,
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
          Self::slider(
            state,
            SliderSpec {
              label: "Boundary Warp",
              min: 0.0,
              max: 0.5,
              step: 0.01,
              decimals: 2,
              get: |p| p.terrain.tectonics.warp_strength as f64,
              set: |p, v| p.terrain.tectonics.warp_strength = v.clamp(0.0, 0.5) as f32,
            },
          ),
          Self::slider(
            state,
            SliderSpec {
              label: "Warp Size",
              min: 4.0,
              max: 64.0,
              step: 1.0,
              decimals: 0,
              get: |p| p.terrain.tectonics.warp_size,
              set: |p, v| p.terrain.tectonics.warp_size = v.clamp(4.0, 64.0),
            },
          ),
          Self::slider(
            state,
            SliderSpec {
              label: "Boundary Width",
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
              label: "Mountain Height",
              min: 0.0,
              max: 1.2,
              step: 0.05,
              decimals: 2,
              get: |p| p.terrain.tectonics.mountain_height as f64,
              set: |p, v| p.terrain.tectonics.mountain_height = v.clamp(0.0, 1.2) as f32,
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
          Self::slider(
            state,
            SliderSpec {
              label: "Flatness",
              min: 0.0,
              max: 1.0,
              step: 0.02,
              decimals: 2,
              get: |p| p.terrain.tectonics.flatness as f64,
              set: |p, v| p.terrain.tectonics.flatness = v.clamp(0.0, 1.0) as f32,
            },
          ),
          Self::slider(
            state,
            SliderSpec {
              label: "Interior Noise",
              min: 0.0,
              max: 1.0,
              step: 0.02,
              decimals: 2,
              get: |p| p.terrain.tectonics.interior_amp as f64,
              set: |p, v| p.terrain.tectonics.interior_amp = v.clamp(0.0, 1.0) as f32,
            },
          ),
        ],
      );

      let mut terrain_disp_controls = Self::noise_controls(
        state,
        |p| &p.terrain.displacement,
        |p| &mut p.terrain.displacement,
      );
      terrain_disp_controls.push(Self::slider(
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
      ));
      terrain_disp_controls.push(Self::shading_toggle(
        state,
        "Terrain shading mode",
        |p| p.terrain.flat_shading,
        |p, flat| p.terrain.flat_shading = flat,
      ));
      let terrain_disp = accordion("Displacement", terrain_disp_controls);

      let mut terrain_normal_controls =
        Self::noise_controls(state, |p| &p.terrain.normal, |p| &mut p.terrain.normal);
      terrain_normal_controls.push(Self::slider(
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
      ));
      let terrain_normal = accordion("Normal", terrain_normal_controls);

      let mut terrain_albedo_noise_controls = Self::noise_controls(
        state,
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
      let terrain_albedo_noise = accordion("Albedo Noise", terrain_albedo_noise_controls);

      let terrain_albedo = accordion("Albedo", Self::terrain_palette_controls(state));

      let mut terrain_rough_controls = Self::biome_pbr_sliders(
        state,
        0.04,
        1.0,
        |s| s.roughness as f64,
        |s, v| s.roughness = v.clamp(0.04, 1.0) as f32,
      );
      terrain_rough_controls.push(Self::slider(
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
      let terrain_roughness = accordion("Roughness", terrain_rough_controls);

      let mut terrain_metallic_controls = Self::biome_pbr_sliders(
        state,
        0.0,
        1.0,
        |s| s.metallic as f64,
        |s, v| s.metallic = v.clamp(0.0, 1.0) as f32,
      );
      terrain_metallic_controls.push(Self::slider(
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
      let terrain_metallic = accordion("Metallic", terrain_metallic_controls);

      // --- Reactive bindings for overlay visibility, mode groups, saves & bottom actions ---
      let overlay_show = app_state.clone();
      let overlay_hide = app_state.clone();
      let wl_show = app_state.clone();
      let wl_hide = app_state.clone();
      let tl_show = app_state.clone();
      let tl_hide = app_state.clone();
      let wr_show = app_state.clone();
      let wr_hide = app_state.clone();
      let tr_show = app_state.clone();
      let tr_hide = app_state.clone();
      let saves_app = app_state.clone();
      let saves_state = state.clone();
      let save_row_state = state.clone();

      let save_app = app_state.clone();
      let save_state = state.clone();
      let back_app = app_state.clone();
      let rand_app = app_state.clone();
      let rand_state = state.clone();
      let reset_app = app_state.clone();
      let reset_state = state.clone();
      let terrain_bar_app = app_state.clone();
      let terrain_bar_state = state.clone();
      let legend_app = app_state.clone();
      let legend_state = state.clone();
      let primary_label_app = app_state.clone();
      let primary_click_app = app_state.clone();
      let primary_click_state = state.clone();

      let ui = html! {
        div
          class="pointer-events-none fixed inset-0 z-20"
          class:block={ move || overlay_show.generating() }
          class:hidden={ move || !overlay_hide.generating() }
        {
          if |legend_app, legend_state| legend_app.mode() == AppMode::Terrain && legend_state.show_plates_debug() {
            { Self::plates_color_guide() }
          }
          div class="fixed left-5 top-[72px] bottom-[72px] flex w-[280px] flex-col justify-between gap-2.5" {
            div class="flex flex-col gap-2.5 overflow-y-auto" {
              div
                class="flex-col gap-2.5 overflow-y-auto"
                class:flex={ move || wl_show.mode() == AppMode::Water }
                class:hidden={ move || wl_hide.mode() != AppMode::Water }
              {
                { water_disp }
                { water_normal }
              }
              div
                class="flex-col gap-2.5 overflow-y-auto"
                class:flex={ move || tl_show.mode() == AppMode::Terrain }
                class:hidden={ move || tl_hide.mode() != AppMode::Terrain }
              {
                { terrain_tectonics }
                { terrain_disp }
                { terrain_normal }
              }
            }
            div class="flex max-h-[220px] flex-col gap-2 overflow-y-auto" {
              for |saves_app, saves_state, save_row_state| (mode, id) in {
                let mode = saves_app.mode();
                let ids: Vec<String> = match mode {
                  AppMode::Water => saves_state.water_saves().into_keys().collect(),
                  AppMode::Terrain => saves_state.terrain_saves().into_keys().collect(),
                  AppMode::Game => Vec::new(),
                };
                ids.into_iter().map(move |id| (mode, id))
              }, key = (*mode, id.clone()) {
                { Self::save_row(mode, &id, &save_row_state) }
              }
            }
          }
          div class="fixed right-5 top-[72px] bottom-[72px] flex w-[280px] flex-col justify-between gap-2.5" {
            div class="flex flex-col gap-2.5 overflow-y-auto" {
              div
                class="flex-col gap-2.5 overflow-y-auto"
                class:flex={ move || wr_show.mode() == AppMode::Water }
                class:hidden={ move || wr_hide.mode() != AppMode::Water }
              {
                { water_material }
              }
              div
                class="flex-col gap-2.5 overflow-y-auto"
                class:flex={ move || tr_show.mode() == AppMode::Terrain }
                class:hidden={ move || tr_hide.mode() != AppMode::Terrain }
              {
                { terrain_albedo }
                { terrain_albedo_noise }
                { terrain_roughness }
                { terrain_metallic }
              }
            }
          }
          div class="fixed inset-x-5 bottom-5 grid grid-cols-[1fr_auto_1fr] items-center gap-2.5 [&_button]:pointer-events-auto" {
            div class="flex justify-start gap-2.5" {
              { button("Save", move |_| { save_state.save_for(save_app.mode()); }) }
              if |back_app| back_app.mode() == AppMode::Terrain {
                { button("Back", move |_| back_app.set_mode(AppMode::Water)) }
              }
            }
            div class="flex justify-center gap-2.5" {
              { button("Randomize", move |_| rand_state.randomize_for(rand_app.mode())) }
              { button("Reset", move |_| reset_state.reset_for(reset_app.mode())) }
              if |terrain_bar_app, terrain_bar_state| terrain_bar_app.mode() == AppMode::Terrain {
                {
                  let label_state = terrain_bar_state.clone();
                  let click_state = terrain_bar_state.clone();
                  reactive_button(
                    move || {
                      if label_state.hide_water_in_terrain() {
                        "Show Water".to_owned()
                      } else {
                        "Hide Water".to_owned()
                      }
                    },
                    move |_| click_state.toggle_hide_water(),
                  )
                }
                {
                  let label_state = terrain_bar_state.clone();
                  let click_state = terrain_bar_state.clone();
                  reactive_button(
                    move || {
                      if label_state.show_plates_debug() {
                        "Plates: On".to_owned()
                      } else {
                        "Plates: Off".to_owned()
                      }
                    },
                    move |_| click_state.toggle_plates_debug(),
                  )
                }
              }
            }
            div class="flex justify-end gap-2.5" {
              { reactive_button(
                move || match primary_label_app.mode() {
                  AppMode::Water => "Next".to_owned(),
                  AppMode::Terrain => "Launch".to_owned(),
                  AppMode::Game => String::new(),
                },
                move |_| match primary_click_app.mode() {
                  AppMode::Water => primary_click_app.set_mode(AppMode::Terrain),
                  AppMode::Terrain => primary_click_state.request_launch(),
                  AppMode::Game => {}
                },
              ) }
            }
          }
        }
      };

      (top_bar, ui)
    })
  }

  /// Renders the on-screen color guide explaining plate interiors and tectonic
  /// seam colors whenever the Terrain **Plates: On** debug overlay is active.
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
        { swatch("inline-block h-3 w-3 shrink-0 rounded-full border border-white/40 bg-[#688656]", "Green/Tan", "Continental crust") }
        { swatch("inline-block h-3 w-3 shrink-0 rounded-full border border-white/40 bg-[#346080]", "Blue/Teal", "Oceanic crust") }
        { swatch("inline-block h-3 w-3 shrink-0 rounded-full border border-white/40 bg-[#f43f3e]", "Red", "Convergent (mountains / subduction)") }
        { swatch("inline-block h-3 w-3 shrink-0 rounded-full border border-white/40 bg-[#22d3ee]", "Cyan", "Divergent (rifts / ridges)") }
        { swatch("inline-block h-3 w-3 shrink-0 rounded-full border border-white/40 bg-[#facc15]", "Yellow", "Transform (shear fault)") }
      }
    }
  }

  /// Renders one bottom-left saved preset row: `<id> | Load | Delete`.
  fn save_row(mode: AppMode, id: &str, state: &Rc<WorldGeneratorState>) -> Element {
    let load_state = state.clone();
    let load_id = id.to_owned();
    let del_state = state.clone();
    let del_id = id.to_owned();
    let label = id.to_owned();

    html! {
      div class="pointer-events-auto flex items-center gap-2 rounded-[var(--radius-ui)] border-2 border-white/10 bg-white/20 p-2.5 backdrop-blur-[10px]" {
        span class="flex-1 truncate text-sm text-white" { { label } }
        { button("Load", move |_| match mode {
          AppMode::Water => { load_state.load_water(&load_id); }
          AppMode::Terrain => { load_state.load_terrain(&load_id); }
          AppMode::Game => {}
        }) }
        { button("Delete", move |_| match mode {
          AppMode::Water => { del_state.delete_water(&del_id); }
          AppMode::Terrain => { del_state.delete_terrain(&del_id); }
          AppMode::Game => {}
        }) }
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
          class="w-16 rounded-[var(--radius-ui)] border border-white/15 bg-black/30 px-2 py-1 text-sm text-white focus:border-white/30 focus:outline-none"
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
  /// `Persistence`) shared by displacement and normal-map accordions.
  fn noise_controls(
    state: &Rc<WorldGeneratorState>,
    get: fn(&PlanetParams) -> &NoiseParams,
    get_mut: fn(&mut PlanetParams) -> &mut NoiseParams,
  ) -> Vec<Element> {
    vec![
      Self::number_field(
        state,
        NumberSpec {
          label: "Random Seed",
          min: 0.,
          max: 999_999.,
          step: 1.,
        },
        move |p| get(p).seed as f64,
        move |p, v| get_mut(p).seed = v.round().max(0.) as u32,
      ),
      Self::slider_field(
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
      ),
      Self::slider_field(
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
      ),
      Self::number_field(
        state,
        NumberSpec {
          label: "Persistence",
          min: 0.,
          max: 1.,
          step: 0.05,
        },
        move |p| get(p).persistence,
        move |p, v| get_mut(p).persistence = v.clamp(0., 1.),
      ),
    ]
  }

  /// Builds one reactive inline labeled `<input type="number">` row.
  fn number_field(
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

    html! {
      label class="mt-2.5 flex items-center justify-between gap-2 text-sm" {
        span class="text-white/90" { { format!("{}:", spec.label) } }
        { input_el }
      }
    }
  }

  /// Builds one reactive labeled native `<input type="range">` row styled by
  /// global cross-browser CSS in `src/tailwind.css`.
  fn slider_field(
    state: &Rc<WorldGeneratorState>,
    spec: NumberSpec,
    decimals: usize,
    get: impl Fn(&PlanetParams) -> f64 + 'static,
    set: impl Fn(&mut PlanetParams, f64) + 'static,
  ) -> Element {
    let get = Rc::new(get);
    let get_label = get.clone();
    let get_sync = get;
    let state_label = state.clone();
    let state_input = state.clone();
    let state_sync = state.clone();
    let label = spec.label;

    html! {
      label class="mt-2.5 flex flex-col gap-1 text-sm" {
        span class="text-white/90" {
          { move || format!("{label}: {:.prec$}", get_label(&state_label.params()), prec = decimals) }
        }
        input
          type="range"
          min={ spec.min }
          max={ spec.max }
          step={ spec.step }
          prop:value={ move || format!("{}", get_sync(&state_sync.params())) }
          @input={ move |e: Event| {
            let Some(target) = e.target() else { return };
            let Ok(input) = target.dyn_into::<HtmlInputElement>() else { return };
            if let Ok(val) = input.value().parse::<f64>() {
              state_input.update(|p| set(p, val));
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
      state.params().terrain.tectonics.seed,
      defaults.terrain.tectonics.seed
    );
    assert_ne!(
      state.params().terrain.displacement.seed,
      defaults.terrain.displacement.seed
    );

    assert!(!state.show_plates_debug());
    state.toggle_plates_debug();
    assert!(state.show_plates_debug());
    state.toggle_plates_debug();
    assert!(!state.show_plates_debug());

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
