//! # wgpu-test
//!
//! A WebGPU + Rapier 3D sandbox compiled to WebAssembly.
//!
//! ## Modules
//!
//! - [`renderer`] — WebGPU rendering: [`Renderer`], [`Mesh`](renderer::Mesh),
//!   [`Geometry`](renderer::Geometry), [`Material`](renderer::Material),
//!   textures, glTF loading and the orbit camera ([`Viewport`]).
//! - [`scene`] — [`Scene`] node graph, [`Group`](scene::Group) builders and
//!   Rapier physics.
//! - [`input`] — [`EventQueue`] and [`InputState`] carrying scene input.
//! - [`lights`] — sun, point and ambient lights, attached to scene nodes.
//! - [`world`] — world environment builders ([`Planet`], [`PlanetPreview`],
//!   [`PlanetParams`](world::PlanetParams), [`Backdrop`](world::Backdrop)).
//! - [`game`] — [`Player`] capsule and [`Shuttle`].
//! - [`ui`] — DOM overlays ([`WorldGeneratorUI`], [`MainMenu`], [`LoadingScreen`],
//!   [`FpsCounter`]) and shared reactive stores.
//! - [`utils`] — small helpers.

// Content constructors like `Planet::new_environment` intentionally return a `Group`.
#![allow(clippy::new_ret_no_self)]

mod game;
mod input;
mod lights;
mod renderer;
mod scene;
mod ui;
mod utils;
mod world;

use game::{Player, Shuttle};
use input::{EventQueue, InputState};
use nalgebra::{Point3, Vector3};
use renderer::{Renderer, Viewport};
use scene::Scene;
use ui::{
  AppMode, AppState, FpsCounter, LoadingScreen, LoadingState, MainMenu, WorldGeneratorState,
  WorldGeneratorUI,
};
use world::{Planet, PlanetPreview};

use fluid::{on_animation_frame, Context};
use gloo_console::log;
use gloo_utils::body;
use wasm_bindgen::prelude::*;

use std::cell::RefCell;
use std::rc::Rc;

/// Active runtime phase owned by [`run_loop`].
enum WorldPhase {
  /// Main menu and World Builder (`Water` -> `Terrain`) rendered with fixed
  /// icospheres ([`PlanetPreview`]: `S=4` water, `S=6` land).
  Builder {
    preview: Option<PlanetPreview>,
    launching: bool,
  },
  /// Full gameplay simulation with quadtree [`Planet`], shuttle, and player.
  Playing {
    planet: Planet,
    player: Player,
    accumulator: f32,
  },
}

/// Mutable scene, camera, and phase state shared between [`run_loop`] and the
/// async World Builder → Play transition task.
struct WorldRuntime {
  scene: Scene,
  viewport: Viewport,
  phase: WorldPhase,
}

/// Wasm entry point: spawns [`async_main`] on the browser event loop and logs any error.
fn main() {
  wasm_bindgen_futures::spawn_local(async move {
    async_main().await.unwrap_or_else(|err| {
      log!("Couldn't spawn async main", err);
    })
  })
}

/// Builds the renderer, skybox, and icosphere [`PlanetPreview`] (starting with
/// only the water sphere visible behind the [`MainMenu`]), mounts the
/// breadcrumb, World Builder UI, and menu, then starts [`run_loop`].
///
/// # Errors
/// Fails if WebGPU is unavailable, an asset fails to load, or DOM insertion fails.
async fn async_main() -> Result<(), JsValue> {
  // Mount the loading screen immediately before any GPU or asset work.
  let ctx = Context::new();
  let loading = Rc::new(LoadingState::new(&ctx, "Initializing WebGPU renderer..."));
  let loading_screen = LoadingScreen::new(&ctx, &loading);
  body().append_child(&loading_screen)?;

  // Configure renderer & environment skybox/lights.
  loading.step("Initializing WebGPU renderer...").await;
  let renderer = Renderer::new().await?;

  let mut viewport = Viewport::new(renderer.canvas());
  configure_builder_camera(&mut viewport);

  let mut scene = Scene::new();
  loading.step("Loading planet skybox...").await;
  scene.add_group(Planet::new_environment(&renderer).await?)?;
  Planet::set_builder_ambient(&mut scene, true);

  let world_gen = Rc::new(WorldGeneratorState::new(&ctx));
  world_gen.register_preview_controls(renderer.canvas());

  loading.step("Building water sphere preview...").await;
  let preview = PlanetPreview::new(&mut scene, &renderer, &world_gen.params());

  let events = EventQueue::new();
  events.register();

  // Mount canvas, top bar (breadcrumb + FPS), World Generator UI, and the main/pause menu.
  let app_state = Rc::new(AppState::new(&ctx, renderer.canvas().clone()));
  let fps_counter = FpsCounter::new(&ctx);
  let (top_bar, world_gen_ui) =
    WorldGeneratorUI::new(&ctx, &app_state, &world_gen, fps_counter.element().clone());
  let main_menu = MainMenu::new(&ctx, &app_state, &world_gen);
  body().append_child(renderer.canvas())?;
  body().append_child(&top_bar)?;
  body().append_child(&world_gen_ui)?;
  body().append_child(&main_menu)?;
  loading.finish();

  let renderer = Rc::new(RefCell::new(renderer));
  let runtime = Rc::new(RefCell::new(WorldRuntime {
    scene,
    viewport,
    phase: WorldPhase::Builder {
      preview: Some(preview),
      launching: false,
    },
  }));

  run_loop(runtime, events, renderer, app_state, loading, world_gen, fps_counter);
  Ok(())
}

/// Orbits the camera around the planet at World Builder distances.
fn configure_builder_camera(viewport: &mut Viewport) {
  viewport.reset_orbit(Point3::from(Planet::CENTER));
  // Raise the limit first: gameplay leaves `max_distance` at `RADIUS`, below the builder minimum.
  viewport.set_max_distance(Planet::RADIUS * 3.0);
  viewport.set_min_distance(Planet::RADIUS * 1.18);
  viewport.set_distance(Planet::RADIUS * 2.55);
}

/// Tears down the gameplay world (quadtree planet, shuttle, and player) and
/// rebuilds the icosphere [`PlanetPreview`] from `params`, so **Create** from a paused
/// game reopens the World Builder on the current world for editing and relaunch.
fn return_to_builder(
  scene: &mut Scene,
  viewport: &mut Viewport,
  phase: &mut WorldPhase,
  renderer: &Renderer,
  params: &world::PlanetParams,
) {
  let previous = std::mem::replace(
    phase,
    WorldPhase::Builder {
      preview: None,
      launching: false,
    },
  );
  if let WorldPhase::Playing { planet, .. } = previous {
    planet.remove_from_scene(scene);
  }
  let _ = scene.take_group(Shuttle::NODE);
  let _ = scene.take_group(Player::NODE);
  Planet::set_builder_ambient(scene, true);
  configure_builder_camera(viewport);
  *phase = WorldPhase::Builder {
    preview: Some(PlanetPreview::new(scene, renderer, params)),
    launching: false,
  };
}

/// Collects world-space positions that require high-detail terrain sectors
/// (player, shuttle and camera).
fn focus_points(scene: &Scene, viewport: &Viewport) -> Vec<Vector3<f32>> {
  let mut pts = Vec::with_capacity(3);
  if let Some(t) = scene.world_transform(Player::NODE) {
    pts.push(t.isometry.translation.vector);
  }
  if let Some(t) = scene.world_transform(Shuttle::NODE) {
    pts.push(t.isometry.translation.vector);
  }
  pts.push(viewport.eye_position().coords);
  pts
}

/// Async transition from the World Builder preview into the full
/// gameplay quadtree [`Planet`], shuttle, and player simulation.
async fn launch_world(
  runtime: Rc<RefCell<WorldRuntime>>,
  renderer: Rc<RefCell<Renderer>>,
  app_state: Rc<AppState>,
  loading: Rc<LoadingState>,
) -> Result<(), JsValue> {
  loading.step("Preparing quadtree planet...").await;
  let mut planet = {
    let mut rt = runtime.borrow_mut();
    let WorldRuntime { scene, phase, .. } = &mut *rt;
    let WorldPhase::Builder { preview, .. } = phase else {
      return Ok(());
    };
    let Some(preview) = preview.take() else {
      return Ok(());
    };
    preview.into_planet(scene)
  };

  let (shuttle_group, player_group) = {
    let r = renderer.borrow();
    loading.step("Loading shuttle...").await;
    let shuttle_group = Shuttle::new(&r).await?;

    loading.step("Loading player...").await;
    let player_group = Player::group(&r).await?;
    (shuttle_group, player_group)
  };

  let player = Player::new(Player::NODE, Planet::CENTER.into()).with_shuttle_start(player_group);

  let initial_focus = {
    let mut rt = runtime.borrow_mut();
    let WorldRuntime {
      scene, viewport, ..
    } = &mut *rt;
    Planet::set_builder_ambient(scene, false);
    scene.add_group(shuttle_group)?;
    let spawn_r = planet.surface_radius(Vector3::y()).max(Planet::RADIUS) + Shuttle::RADIUS + 15.;
    let spawn_pos = Vector3::from(Planet::CENTER) + Vector3::y() * spawn_r;
    if let Some(body) = scene.get_body_mut(Shuttle::NODE) {
      body.set_translation(spawn_pos, true);
    }
    scene.sync_transforms();
    viewport.set_min_distance(0.5);
    viewport.set_max_distance(Planet::RADIUS);
    viewport.set_distance(Player::SHUTTLE_CAMERA_DISTANCE);
    viewport.set_collision_min_distance(Player::SHUTTLE_COLLISION_MIN_DISTANCE);
    if let Some(target) = scene.world_transform(player.camera_target_node()) {
      viewport.follow(target.isometry);
    }
    focus_points(scene, viewport)
  };

  loading.step("Generating planet land mesh...").await;
  {
    let r = renderer.borrow();
    let mut rt = runtime.borrow_mut();
    planet.preload_terrain(&mut rt.scene, &r, &initial_focus);
  }

  loading.step("Generating planet water mesh...").await;
  {
    let r = renderer.borrow();
    let mut rt = runtime.borrow_mut();
    planet.preload_water(&mut rt.scene, &r, &initial_focus);
    rt.phase = WorldPhase::Playing {
      planet,
      player,
      accumulator: 0.,
    };
  }

  app_state.finish_generating();
  loading.finish();
  Ok(())
}

/// Starts the per-frame animation loop driving either the icosphere World
/// Builder preview (`Water` -> `Terrain`) or the 60 Hz fixed-timestep gameplay
/// simulation.
fn run_loop(
  runtime: Rc<RefCell<WorldRuntime>>,
  events: EventQueue,
  renderer: Rc<RefCell<Renderer>>,
  app_state: Rc<AppState>,
  loading: Rc<LoadingState>,
  world_gen: Rc<WorldGeneratorState>,
  mut fps_counter: FpsCounter,
) {
  /// Fixed simulation step (60 Hz), matching Rapier's default `IntegrationParameters::dt`.
  const FIXED_DT: f32 = 1. / 60.;
  /// Cap frame delta to prevent a spiral of death after tab switches or lag spikes.
  const MAX_FRAME_DT: f32 = 0.1;
  /// Cap catch-up sub-steps per render frame.
  const MAX_STEPS_PER_FRAME: usize = 4;

  let mut input = InputState::default();
  let mut last_time_ms = fluid::now();

  on_animation_frame(
    move |_| {
      let now_ms = fluid::now();
      let frame_dt = ((now_ms - last_time_ms) / 1000.) as f32;
      last_time_ms = now_ms;

      input.apply(events.drain());
      let size = app_state.size();

      // Skip frame ticks while the async world launch holds renderer/runtime borrows.
      let Ok(mut r) = renderer.try_borrow_mut() else {
        return;
      };
      let Ok(mut rt) = runtime.try_borrow_mut() else {
        return;
      };

      r.fit(size);
      rt.viewport.fit(size);

      let mut trigger_launch = false;
      let WorldRuntime {
        scene,
        viewport,
        phase,
      } = &mut *rt;

      // **Create** from a paused game: discard the running world and reopen the builder.
      if matches!(phase, WorldPhase::Playing { .. }) && app_state.generating() {
        return_to_builder(scene, viewport, phase, &r, &world_gen.params());
        app_state.discard_world();
      }

      match phase {
        WorldPhase::Builder { preview, launching } => {
          if *launching {
            return;
          }

          let ((dx, dy), wheel) = world_gen.take_preview_orbit();
          if dx != 0. || dy != 0. {
            viewport.orbit_by(dx, dy);
          }
          if wheel != 0. {
            viewport.zoom_by(wheel);
          }

          if let Some(preview) = preview.as_mut() {
            let mode = app_state.mode();
            let show_water = mode != AppMode::Terrain || !world_gen.hide_water_in_terrain();
            let show_plates = mode == AppMode::Terrain && world_gen.show_plates_debug();
            // Behind the menu, a saved world renders in full (land and water).
            let show_land =
              mode == AppMode::Terrain || (mode == AppMode::Menu && world_gen.has_saved_world());
            preview.set_water_visible(scene, &r, show_water);
            preview.set_terrain_visible(scene, &r, show_land);
            let params = world_gen.params();
            preview.sync(scene, &r, &params, show_plates);
          }

          if world_gen.take_launch_request() {
            *launching = true;
            trigger_launch = true;
          }
        }
        WorldPhase::Playing {
          planet,
          player,
          accumulator,
        } => {
          // The menu (main or paused) halts simulation while the world stays rendered behind it.
          let paused = app_state.paused() || app_state.mode() != AppMode::Game;
          viewport.update(&input, paused);
          if paused {
            *accumulator = 0.;
          } else {
            let focus = focus_points(scene, viewport);
            planet.update(scene, &r, &focus);

            *accumulator = (*accumulator + frame_dt.clamp(0., MAX_FRAME_DT))
              .min(FIXED_DT * MAX_STEPS_PER_FRAME as f32);
            let mut stepped = false;
            while *accumulator >= FIXED_DT {
              player.update(scene, viewport, &input, FIXED_DT);
              scene.physics();
              planet.rescue_underground(scene, Player::NODE, 1.);
              planet.rescue_underground(scene, Shuttle::NODE, Shuttle::RADIUS + 1.);
              // Edge events (F, Space) should fire at most once per render frame.
              input.clear_edge_events();
              *accumulator -= FIXED_DT;
              stepped = true;
            }
            if stepped {
              scene.sync_transforms();
            }
            let active = player.active_node();
            if let Some(target) = scene.world_transform(player.camera_target_node()) {
              viewport.follow(target.isometry);
            }
            viewport.resolve_collision(scene, Some(active));
          }
        }
      }

      r.render(scene, viewport);
      fps_counter.tick();

      drop(rt);
      drop(r);

      if trigger_launch {
        let runtime = runtime.clone();
        let renderer = renderer.clone();
        let app_state = app_state.clone();
        let loading = loading.clone();
        wasm_bindgen_futures::spawn_local(async move {
          if let Err(err) = launch_world(runtime, renderer, app_state, loading).await {
            log!("Failed to launch world", err);
          }
        });
      }
    },
    None,
  );
}
