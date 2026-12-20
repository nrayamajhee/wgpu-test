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

use game::motion::{Environment, Gravity};
use game::{Player, Shuttle};
use input::{EventQueue, InputState};
use nalgebra::{Point3, UnitQuaternion, Vector3};
use renderer::{Renderer, Viewport, ViewportFlight};
use scene::Scene;
use ui::{
  yield_frame, AppMode, AppState, FpsCounter, FrameSample, LoadingScreen, LoadingState, MainMenu,
  PerfOverlay, SpawnPrompt, WorldGeneratorState, WorldGeneratorUI,
};
use world::{take_upload_stats, LodParams, Planet, PlanetPreview, SkyParams};

use fluid::{on_animation_frame, Context};
use gloo_console::log;
use gloo_utils::body;
use wasm_bindgen::prelude::*;

use std::cell::RefCell;
use std::rc::Rc;

/// Active runtime phase owned by [`run_loop`].
enum WorldPhase {
  /// Main menu and World Builder (`Water` -> `Terrain`), showing the planet's
  /// land and water quadtrees in builder mode ([`PlanetPreview`]).
  Builder {
    preview: Option<PlanetPreview>,
    launching: bool,
  },
  /// Full gameplay simulation with quadtree [`Planet`], shuttle, and player.
  Playing {
    planet: Planet,
    player: Player,
    accumulator: f32,
    /// Launch stage before the simulation starts (`None` once playing).
    launch: Option<LaunchStage>,
  },
}

/// Launch stages between loading the player and shuttle and gameplay.
enum LaunchStage {
  /// The camera moves straight in from the builder view to the spawn view: a
  /// little above the shuttle (placed straight into the screen), looking down
  /// through it.
  ToSpawnView(ViewportFlight),
  /// The camera holds the spawn view, the shuttle at the centre of the screen,
  /// while the player turns the planet under it like a trackball, until
  /// confirming the spawn point.
  ChoosingSpawn,
  /// The shuttle is set down on the chosen spot with the player beside it,
  /// and the camera flies down to the gameplay camera behind the player; the
  /// game runs when it lands.
  Landing(ViewportFlight),
}

/// Height (m) of the spawn view above the shuttle: farther out than the
/// gameplay camera so the ground turning
/// below stays in view.
const SPAWN_VIEW_HEIGHT: f32 = 200.0;
/// Closest the spawn view zooms to the shuttle (m).
const SPAWN_VIEW_MIN_HEIGHT: f32 = 40.0;
/// Farthest the World Builder zooms out, from the planet's centre (m).
const BUILDER_MAX_DISTANCE: f32 = Planet::RADIUS * 2.0;
/// Farthest the spawn view zooms out, from the planet's centre (m): half the
/// builder's greatest height above sea level, so the ground is twice as close.
const SPAWN_VIEW_MAX_DISTANCE: f32 = Planet::RADIUS * 1.3;
/// Length (s) of the camera move in to the spawn view.
const SPAWN_VIEW_SECONDS: f32 = 1.5;
/// Length (s) of the camera move from the spawn view down to the shuttle.
const ARRIVAL_SECONDS: f32 = 1.5;
/// Gap (m) between the shuttle and the highest possible terrain while choosing
/// the spawn point.
const SPAWN_CLEARANCE: f32 = 5.0;

/// Places the shuttle upright and at rest straight into the screen: on the
/// line from the camera to the planet's centre (the centre of the view), clear
/// of the highest possible terrain (the planet's Strength).
fn place_shuttle_below_camera(scene: &mut Scene, viewport: &Viewport, planet: &Planet) {
  let center = Vector3::from(Planet::CENTER);
  let up = (viewport.eye_position().coords - center).normalize();
  let radius = Planet::RADIUS + planet.max_relief() + Shuttle::RADIUS + SPAWN_CLEARANCE;
  if let Some(body) = scene.get_body_mut(Shuttle::NODE) {
    let upright = UnitQuaternion::rotation_between(&Vector3::y(), &up)
      .unwrap_or_else(|| UnitQuaternion::from_axis_angle(&Vector3::x_axis(), std::f32::consts::PI));
    body.set_translation(center + up * radius, true);
    body.set_rotation(upright, true);
    body.set_linvel(Vector3::zeros(), true);
    body.set_angvel(Vector3::zeros(), true);
  }
  scene.sync_transforms();
}

/// Trackball: turns the planet so the surface beneath the shuttle follows a
/// screen drag of `(dx, dy)` pixels, as if grabbing the ground and sliding it.
fn drag_planet(planet: &mut Planet, scene: &mut Scene, viewport: &Viewport, (dx, dy): (f32, f32)) {
  let center = Vector3::from(Planet::CENTER);
  let Some(shuttle) = scene.world_transform(Shuttle::NODE) else {
    return;
  };
  let below = (shuttle.isometry.translation.vector - center).normalize();
  // Drag direction in the world (screen y points down).
  let drag = viewport.right() * dx - viewport.up() * dy;
  let Some(axis) = nalgebra::Unit::try_new(below.cross(&drag), 1e-6) else {
    return;
  };
  // Move the ground by as many metres as the cursor covers at its distance.
  let ground = center + below * planet.surface_radius(below);
  let metres =
    drag.norm() * viewport.metres_per_pixel((viewport.eye_position().coords - ground).norm());
  planet.rotate(
    scene,
    UnitQuaternion::from_axis_angle(&axis, metres / Planet::RADIUS),
  );
}

/// The spawn view: [`SPAWN_VIEW_HEIGHT`] straight above the shuttle, looking
/// down through it at the planet's centre, so the shuttle stays at the centre
/// of the screen; the screen's up direction is kept. Zoom ranges from
/// [`SPAWN_VIEW_MIN_HEIGHT`] above the shuttle out to [`SPAWN_VIEW_MAX_DISTANCE`].
fn spawn_view(viewport: &Viewport, scene: &Scene) -> Viewport {
  let center = Point3::from(Planet::CENTER);
  let shuttle = scene
    .world_transform(Shuttle::NODE)
    .map(|t| Point3::from(t.isometry.translation.vector))
    .unwrap_or(center + Vector3::y() * Planet::RADIUS);
  let (dir, shuttle_r) = ((shuttle - center).normalize(), (shuttle - center).norm());
  let up = viewport.up() - dir * viewport.up().dot(&dir);
  let up = up
    .try_normalize(1e-3)
    .unwrap_or_else(|| dir.cross(&Vector3::x()).normalize());
  let mut view = viewport.clone();
  view.set_min_distance(shuttle_r + SPAWN_VIEW_MIN_HEIGHT);
  view.set_max_distance(SPAWN_VIEW_MAX_DISTANCE);
  view.set_look_at(center + dir * (shuttle_r + SPAWN_VIEW_HEIGHT), center, up);
  view
}

/// The gameplay camera behind `player`'s camera target (their head, or the
/// shuttle when piloting), at that target's distance, with gameplay zoom limits: the end of the launch camera flight.
fn gameplay_camera(viewport: &Viewport, scene: &Scene, player: &Player) -> Viewport {
  let mut camera = viewport.clone();
  player.fit_camera(&mut camera);
  if let Some(target) = scene.world_transform(player.camera_target_node()) {
    camera.follow(target.isometry);
  }
  camera.reset_view_angle();
  camera
}

/// Mutable scene, camera, and phase state shared between [`run_loop`] and the
/// async World Builder → Play transition task.
struct WorldRuntime {
  scene: Scene,
  viewport: Viewport,
  phase: WorldPhase,
}

/// Puts the planet's air and the sun where `sky` says.
fn apply_sky(sky: &SkyParams, scene: &mut Scene, renderer: &mut Renderer) {
  renderer.set_atmosphere(sky.atmosphere());
  scene.set_local_transform(Planet::SUN, sky.sun_transform());
}

/// Wasm entry point: spawns [`async_main`] on the browser event loop and logs any error.
fn main() {
  wasm_bindgen_futures::spawn_local(async move {
    async_main().await.unwrap_or_else(|err| {
      log!("Couldn't spawn async main", err);
    })
  })
}

/// Starts up in view: from a black screen, loads and shows the skybox, then the
/// builder [`PlanetPreview`]'s water, then its land, then mounts the
/// breadcrumb, World Builder UI, and menu and starts [`run_loop`].
///
/// # Errors
/// Fails if WebGPU is unavailable, an asset fails to load, or DOM insertion fails.
async fn async_main() -> Result<(), JsValue> {
  // Mount the loading screen immediately before any GPU or asset work.
  let ctx = Context::new();
  let loading = Rc::new(LoadingState::new(&ctx, "Initializing WebGPU Renderer"));
  let loading_screen = LoadingScreen::new(&ctx, &loading);
  body().append_child(&loading_screen)?;

  // Start on black, then show each piece as soon as it's ready: skybox, water,
  // land (the last launched world, or defaults), and finally the menu.
  loading.step("Initializing WebGPU Renderer").await;
  let mut renderer = Renderer::new().await?;
  let app_state = Rc::new(AppState::new(&ctx, renderer.canvas().clone()));

  let mut viewport = Viewport::new(renderer.canvas());
  configure_builder_camera(&mut viewport);

  let mut scene = Scene::new();
  loading.step("Loading Skybox").await;
  scene.add_group(Planet::new_environment(&renderer).await?)?;
  Planet::set_builder_ambient(&mut scene, true);
  body().append_child(renderer.canvas())?;

  let world_gen = Rc::new(WorldGeneratorState::new(&ctx));
  world_gen.register_preview_controls(renderer.canvas());
  let focus = [viewport.eye_position().coords];
  let render = |scene: &mut Scene, renderer: &mut Renderer, viewport: &mut Viewport| {
    let size = app_state.size();
    renderer.fit(size);
    viewport.fit(size);
    scene.sync_transforms();
    apply_sky(&world_gen.sky(), scene, renderer);
    renderer.render(scene, viewport);
  };
  render(&mut scene, &mut renderer, &mut viewport);
  loading.reveal_scene();

  loading.step("Loading Water").await;
  let mut preview = PlanetPreview::new(&world_gen.params(), world_gen.lod());
  preview.preload_water(&mut scene, &renderer, &focus);
  render(&mut scene, &mut renderer, &mut viewport);

  loading.step("Loading Land").await;
  preview.preload_land(&mut scene, &renderer, &focus);
  render(&mut scene, &mut renderer, &mut viewport);
  yield_frame().await;

  let events = EventQueue::new();
  events.register();

  // Mount the top bar (breadcrumb + FPS), World Generator UI, and the main/pause menu.
  let fps_counter = FpsCounter::new(&ctx);
  let perf = PerfOverlay::new(&ctx);
  let (top_bar, world_gen_ui) =
    WorldGeneratorUI::new(&ctx, &app_state, &world_gen, fps_counter.element().clone());
  let main_menu = MainMenu::new(&ctx, &app_state, &world_gen);
  let spawn_prompt = SpawnPrompt::new(&ctx, &app_state);
  body().append_child(&top_bar)?;
  body().append_child(&world_gen_ui)?;
  body().append_child(&main_menu)?;
  body().append_child(&spawn_prompt)?;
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

  run_loop(
    runtime,
    events,
    renderer,
    app_state,
    loading,
    world_gen,
    fps_counter,
    perf,
  );
  Ok(())
}

/// Orbits the camera around the planet at World Builder distances.
fn configure_builder_camera(viewport: &mut Viewport) {
  viewport.reset_orbit(Point3::from(Planet::CENTER));
  // Raise the limit first: gameplay leaves `max_distance` at `RADIUS`, below the builder minimum.
  viewport.set_max_distance(BUILDER_MAX_DISTANCE);
  // Low enough (500 m up) to show erosion gullies on the mountains.
  viewport.set_min_distance(Planet::RADIUS * 1.05);
  viewport.set_distance(Planet::RADIUS * 2.55);
}

/// Tears down the gameplay world (quadtree planet, shuttle, and player) and
/// rebuilds the builder [`PlanetPreview`] from `params`, so **Create** from a paused
/// game reopens the World Builder on the current world for editing and relaunch.
fn return_to_builder(
  scene: &mut Scene,
  viewport: &mut Viewport,
  phase: &mut WorldPhase,
  renderer: &Renderer,
  params: &world::PlanetParams,
  lod: LodParams,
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
    preview: Some({
      let focus = [viewport.eye_position().coords];
      let mut preview = PlanetPreview::new(params, lod);
      preview.preload_water(scene, renderer, &focus);
      preview.preload_land(scene, renderer, &focus);
      preview
    }),
    launching: false,
  };
}

/// Collects world-space positions that require high-detail terrain sectors
/// (camera, player and shuttle).
fn focus_points(scene: &Scene, viewport: &Viewport) -> Vec<Vector3<f32>> {
  let mut pts = Vec::with_capacity(3);
  pts.push(viewport.eye_position().coords);
  if let Some(t) = scene.world_transform(Player::NODE) {
    pts.push(t.isometry.translation.vector);
  }
  if let Some(t) = scene.world_transform(Shuttle::NODE) {
    pts.push(t.isometry.translation.vector);
  }
  pts
}

/// Async transition from the World Builder into gameplay: loads the player
/// and shuttle, puts the shuttle straight into the screen above the planet, and
/// moves the camera in to the spawn view ([`LaunchStage`]).
async fn launch_world(
  runtime: Rc<RefCell<WorldRuntime>>,
  renderer: Rc<RefCell<Renderer>>,
  app_state: Rc<AppState>,
  loading: Rc<LoadingState>,
  sky: SkyParams,
) -> Result<(), JsValue> {
  // Hide the builder UI, the menu and the top bar buttons until the camera
  // lands; the scene stays visible behind the loading text.
  app_state.begin_launch();

  let planet = {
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

  let (player_group, gait, shuttle_group) = {
    let r = renderer.borrow();
    loading.step("Loading Player").await;
    let (player_group, gait) = Player::group(&r).await?;

    loading.step("Loading Shuttle").await;
    let shuttle_group = Shuttle::new(&r).await?;
    (player_group, gait, shuttle_group)
  };

  // The air that slows things is the air that's seen.
  let air = sky.atmosphere();
  let player = Player::new(
    Player::NODE,
    Gravity::new(Planet::CENTER.into(), Planet::RADIUS),
  )
  .with_environment(Environment::with_air(air.height, air.scale_height()))
  .with_gait(gait)
  .with_shuttle_start(player_group);

  {
    let mut rt = runtime.borrow_mut();
    let WorldRuntime {
      scene,
      viewport,
      phase,
    } = &mut *rt;
    Planet::set_builder_ambient(scene, false);
    scene.add_group(shuttle_group)?;
    place_shuttle_below_camera(scene, viewport, &planet);
    // Move straight in to the spawn view above the shuttle.
    let end = spawn_view(viewport, scene);
    let mut flight = ViewportFlight::new(
      viewport.clone(),
      end,
      Planet::CENTER.into(),
      Planet::RADIUS,
      SPAWN_VIEW_SECONDS,
    );
    flight.apply(viewport);
    *phase = WorldPhase::Playing {
      planet,
      player,
      accumulator: 0.,
      launch: Some(LaunchStage::ToSpawnView(flight)),
    };
  }

  loading.finish();
  Ok(())
}

/// When the browser began the current frame (ms): the same for the whole frame,
/// and evenly spaced from one to the next.
fn frame_time_ms() -> f64 {
  gloo_utils::document().timeline().current_time().unwrap_or_else(fluid::now)
}

/// Starts the per-frame animation loop driving either the quadtree World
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
  mut perf: PerfOverlay,
) {
  /// Fixed simulation step (60 Hz), matching Rapier's default `IntegrationParameters::dt`.
  const FIXED_DT: f32 = 1. / 60.;
  /// Cap frame delta to prevent a spiral of death after tab switches or lag spikes.
  const MAX_FRAME_DT: f32 = 0.1;
  /// Hours per second that holding `[` or `]` turns the time back or forward.
  const SUN_TURN_SPEED: f32 = 1.5;
  /// Cap catch-up sub-steps per render frame.
  const MAX_STEPS_PER_FRAME: usize = 4;

  let mut input = InputState::default();
  let mut last_time_ms = fluid::now();
  let mut last_frame_ms = frame_time_ms();

  on_animation_frame(
    move |_| {
      let now_ms = fluid::now();
      // Motion goes by the frame's own time. This callback can start many
      // milliseconds into the frame; going by that would draw things too far
      // ahead in late frames, which looks like a hitch.
      let frame_ms = frame_time_ms();
      let frame_dt = ((frame_ms - last_frame_ms) / 1000.) as f32;
      last_frame_ms = frame_ms;
      let mut sample = FrameSample {
        interval_ms: now_ms - last_time_ms,
        ..Default::default()
      };
      last_time_ms = now_ms;
      // What the camera can't see past (the planet), and the patch build
      // queue, from whichever planet is showing.
      let mut occluder = None;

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
        return_to_builder(scene, viewport, phase, &r, &world_gen.params(), world_gen.lod());
        app_state.discard_world();
      }

      // Debug wireframe overlay (top bar), in any mode.
      let wireframe = world_gen.show_wireframe();
      match phase {
        // While launching, the builder scene keeps rendering but stops updating.
        WorldPhase::Builder {
          launching: true, ..
        } => {}
        WorldPhase::Builder { preview, launching } => {
          let ((dx, dy), zoom) = world_gen.take_preview_orbit();
          if dx != 0. || dy != 0. {
            viewport.orbit_by(dx, dy);
          }
          if zoom != 0. {
            viewport.zoom_log(zoom);
          }

          if let Some(preview) = preview.as_mut() {
            // The builder shows land and water together (water can be
            // hidden); behind the menu, the current world renders in full.
            let creating = app_state.mode() == AppMode::Create;
            let show_water = !creating || !world_gen.hide_water_in_terrain();
            let show_plates = creating && world_gen.show_plates_debug();
            preview.set_water_visible(scene, show_water);
            preview.set_terrain_visible(scene, true);
            let params = world_gen.params();
            preview.sync(&params, show_plates);
            preview.set_lod(world_gen.lod());
            // Land detail follows the orbit camera.
            let started = fluid::now();
            preview.update(scene, &r, &[viewport.eye_position().coords]);
            sample.lod_ms = fluid::now() - started;
            occluder = Some(preview.occluder());
            (sample.in_flight, sample.ready, sample.workers) = preview.build_queue();
          }

          if world_gen.take_launch_request() {
            *launching = true;
            trigger_launch = true;
          }
        }
        // Launching: the simulation waits; detail follows the camera.
        WorldPhase::Playing {
          planet,
          player,
          launch: launch @ Some(_),
          ..
        } => {
          let mut next = None;
          match launch.as_mut() {
            Some(LaunchStage::ToSpawnView(flight)) => {
              flight.advance(frame_dt.clamp(0., MAX_FRAME_DT));
              flight.apply(viewport);
              if flight.done() {
                next = Some(Some(LaunchStage::ChoosingSpawn));
              }
            }
            Some(LaunchStage::ChoosingSpawn) => {
              // Drag or scroll turns the planet; Cmd/Ctrl + scroll or pinch zooms.
              let (drag, zoom) = world_gen.take_preview_orbit();
              if drag != (0., 0.) {
                drag_planet(planet, scene, viewport, drag);
              }
              if zoom != 0. {
                viewport.zoom_log(zoom);
              }
              if app_state.take_spawn_confirm() {
                // The planet's orientation is final: move its colliders to it.
                scene.sync_static_colliders();
                // Set the shuttle down on the chosen spot and the player on
                // foot beside it; physics starts once the camera lands.
                player.spawn_beside_shuttle(scene, |dir| planet.surface_radius(dir));
                let end = gameplay_camera(viewport, scene, player);
                let flight = ViewportFlight::new(
                  viewport.clone(),
                  end,
                  Planet::CENTER.into(),
                  Planet::RADIUS,
                  ARRIVAL_SECONDS,
                );
                next = Some(Some(LaunchStage::Landing(flight)));
              }
            }
            Some(LaunchStage::Landing(flight)) => {
              flight.advance(frame_dt.clamp(0., MAX_FRAME_DT));
              flight.apply(viewport);
              if flight.done() {
                next = Some(None);
              }
            }
            None => {}
          }
          // Once the player is set down, detail fills in around them too, so
          // it's there before the camera lands.
          let mut focus = vec![viewport.eye_position().coords];
          if matches!(launch, Some(LaunchStage::Landing(_))) {
            focus = focus_points(scene, viewport);
          }
          let started = fluid::now();
          planet.update(scene, &r, &focus);
          sample.lod_ms = fluid::now() - started;
          occluder = Some(planet.occluder());
          (sample.in_flight, sample.ready, sample.workers) = planet.build_queue();
          if let Some(stage) = next {
            match launch.take() {
              Some(LaunchStage::ToSpawnView(flight)) => {
                *viewport = flight.into_end();
                app_state.begin_spawn_choice();
              }
              Some(LaunchStage::Landing(flight)) => {
                *viewport = flight.into_end();
                app_state.end_launch();
              }
              _ => {}
            }
            *launch = stage;
          }
        }
        WorldPhase::Playing {
          planet,
          player,
          accumulator,
          launch: None,
        } => {
          // Builder drag/scroll input isn't used in gameplay: discard it.
          let _ = world_gen.take_preview_orbit();
          // The menu (main or paused) halts simulation while the world stays rendered behind it.
          let paused = app_state.paused() || app_state.mode() != AppMode::Game;
          viewport.update(&input, paused);
          // Detail keeps settling while paused: otherwise pausing right after
          // landing freezes the spawn view's wide patch of fine triangles.
          let focus = focus_points(scene, viewport);
          let started = fluid::now();
          planet.update(scene, &r, &focus);
          sample.lod_ms = fluid::now() - started;
          if paused {
            *accumulator = 0.;
          } else {
            let sim_started = fluid::now();

            *accumulator = (*accumulator + frame_dt.clamp(0., MAX_FRAME_DT))
              .min(FIXED_DT * MAX_STEPS_PER_FRAME as f32);
            while *accumulator >= FIXED_DT {
              player.update(scene, viewport, &input, FIXED_DT);
              // Nothing on foot (or parked) falls through ground still loading.
              if !player.in_shuttle() {
                planet.hold_until_ground_loaded(scene, Player::NODE);
                planet.hold_until_ground_loaded(scene, Shuttle::NODE);
              }
              scene.physics();
              planet.rescue_underground(scene, Player::NODE, Player::HEIGHT / 2. + 0.1);
              planet.rescue_underground(scene, Shuttle::NODE, Shuttle::RADIUS + 1.);
              // Edge events (F, Space) should fire at most once per render frame.
              input.clear_edge_events();
              *accumulator -= FIXED_DT;
            }
            // The sun moves by itself, or with [ and ] held.
            let turn = input.is_held("BracketRight") as i32 - input.is_held("BracketLeft") as i32;
            world_gen.move_sun(frame_dt.clamp(0., MAX_FRAME_DT), turn as f32 * SUN_TURN_SPEED);
            // Draw where things are now, between the last two steps.
            scene.sync_transforms_between(*accumulator / FIXED_DT);
            player.animate(scene, frame_dt.clamp(0., MAX_FRAME_DT));
            sample.sim_ms = fluid::now() - sim_started;
            let active = player.active_node();
            if let Some(target) = scene.world_transform(player.camera_target_node()) {
              viewport.follow(target.isometry);
            }
            viewport.resolve_collision(scene, Some(active));
          }
        }
      }

      // Below the waves, the water is drawn from its underside.
      let underwater = matches!(&*phase, WorldPhase::Playing { planet, .. } if planet.is_underwater(viewport.eye_position()));
      r.set_transparent_back_faces(underwater);
      r.set_wireframe(wireframe);
      // Playing: the planet's occluder and queue (set in the match arms above
      // for the builder and launch).
      if let WorldPhase::Playing { planet, .. } = &*phase {
        occluder = Some(planet.occluder());
        (sample.in_flight, sample.ready, sample.workers) = planet.build_queue();
      }
      r.set_occluder(occluder);
      // Shadows reach farther the higher the camera: 1.5 km on the ground, the
      // whole visible disc from orbit (where the nearest ground is far away).
      let eye_radius = (viewport.eye_position() - Point3::from(Planet::CENTER)).norm();
      let altitude = (eye_radius - Planet::RADIUS).max(0.0);
      r.set_shadow_range(
        (0.6 * altitude - 100.0).max(0.1),
        (1500.0 + 2.0 * altitude).min(40_000.0),
      );
      world_gen.set_view_place(viewport.eye_position().coords);
      apply_sky(&world_gen.sky(), scene, &mut r);
      r.render(scene, viewport);
      fps_counter.tick();
      let stats = r.stats();
      (sample.uploads, sample.upload_ms) = take_upload_stats();
      sample.render_ms = stats.encode_ms;
      sample.meshes = stats.meshes;
      sample.drawn = stats.drawn;
      sample.culled = stats.culled;
      sample.shadow_draws = stats.shadow_draws;
      sample.uniform_writes = stats.uniform_writes;
      sample.main_ms = fluid::now() - now_ms;
      perf.record(sample, fluid::now());

      drop(rt);
      drop(r);

      if trigger_launch {
        let runtime = runtime.clone();
        let renderer = renderer.clone();
        let app_state = app_state.clone();
        let loading = loading.clone();
        let sky = world_gen.sky();
        wasm_bindgen_futures::spawn_local(async move {
          if let Err(err) = launch_world(runtime, renderer, app_state.clone(), loading, sky).await {
            app_state.end_launch();
            log!("Failed to launch world", err);
          }
        });
      }
    },
    None,
  );
}
