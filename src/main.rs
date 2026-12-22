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
mod spawn;
mod ui;
mod utils;
mod world;

use game::motion::{Environment, Gravity};
use game::{FlightWatch, Player, Shuttle};
use input::{EventQueue, InputState};
use lights::Light;
use nalgebra::{Point3, UnitQuaternion, Vector3};
use renderer::{Atmosphere, Renderer, TargetFlight, Viewport, ViewportFlight};
use scene::Scene;
use ui::{
  yield_frame, AppMode, AppState, BuilderTab, FpsCounter, FrameSample, LoadingScreen, LoadingState, MainMenu,
  FlightPanel, PerfOverlay, SpawnPrompt, WorldGeneratorState, WorldGeneratorUI,
};
use world::{take_upload_stats, GroundView, LodParams, Moon, Planet, PlanetPreview, SkyParams, Underfoot};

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
    /// The look at the moon, until the camera is back at the planet.
    moon_visit: Option<MoonVisit>,
  },
  /// Full gameplay simulation with quadtree [`Planet`], shuttle, and player.
  Playing {
    planet: Planet,
    player: Player,
    accumulator: f64,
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
  /// The player orbits the planet, with the shuttle hovering at the centre of
  /// the screen, until confirming the spawn point.
  ChoosingSpawn,
  /// The shuttle is set down on the chosen spot with the player beside it,
  /// and the camera flies down to the gameplay camera behind the player; the
  /// game runs when it lands.
  Landing(ViewportFlight),
}

/// Farthest the World Builder zooms out, from the planet's centre (m).
const BUILDER_MAX_DISTANCE: f64 = (Planet::RADIUS as f64) * 2.5;
/// Length (s) of the camera move in to the spawn view.
const SPAWN_VIEW_SECONDS: f64 = 1.5;
/// Length (s) of the camera move from the spawn view down to the shuttle.
const ARRIVAL_SECONDS: f64 = 1.5;
/// Mutable scene, camera, and phase state shared between [`run_loop`] and the
/// async World Builder → Play transition task.
struct WorldRuntime {
  scene: Scene,
  viewport: Viewport,
  phase: WorldPhase,
}

/// Puts the planet's air, the sun and the moon where `sky` says, all turned
/// by `turn` with the planet ([`Planet::rotation`]).
fn apply_sky(sky: &SkyParams, turn: UnitQuaternion<f64>, viewport: &Viewport, scene: &mut Scene, renderer: &mut Renderer) {
  let frame = Planet::frame(turn);
  let (air, moon) = (sky.atmosphere(), frame * sky.moon_transform().cast());
  renderer.set_atmosphere(Atmosphere { turn: turn.cast(), moon: ((frame * air.moon.0.cast()).cast(), air.moon.1), ..air });
  scene.set_local_transform(Planet::SUN, frame * sky.sun_transform().cast());
  scene.set_local_transform(Moon::NODE, moon);
  if let Some(Light::Sun(light)) = scene.light_mut(Moon::NODE) {
    // The light comes from all over the sky's side of the moon, the moon's own
    // far side included: fade it out on the way there.
    let distance = (viewport.eye_position().coords - moon.isometry.translation.vector).norm();
    light.intensity = Moon::light(sky.moon_lit()) * (2. * distance / (Moon::DISTANCE as f64)).min(1.) as f32;
  }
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
  // Detail goes where the camera ends up; until loading is done it looks at
  // the planet from behind, against the sun.
  let focus = [viewport.eye_position().coords];
  let mut opening = OpeningShot::new(&viewport, &world_gen.sky());
  opening.advance(&mut viewport, 0.);
  let render = |scene: &mut Scene, renderer: &mut Renderer, viewport: &mut Viewport| {
    let size = app_state.size();
    renderer.fit(size);
    viewport.fit(size);
    scene.sync_transforms();
    let sky = world_gen.sky();
    apply_sky(&sky, UnitQuaternion::identity(), viewport, scene, renderer);
    renderer.set_clouds(sky.cloud_layer(), 0.);
    renderer.render(scene, viewport);
  };
  render(&mut scene, &mut renderer, &mut viewport);
  loading.reveal_scene();

  loading.step("Loading Water").await;
  let mut preview = PlanetPreview::new(&world_gen.params(), world_gen.lod());
  preview.preload_water(&mut scene, &renderer, &focus);
  render(&mut scene, &mut renderer, &mut viewport);

  loading.step("Loading Terrain").await;
  preview.preload_land(&mut scene, &renderer, &focus);
  render(&mut scene, &mut renderer, &mut viewport);
  yield_frame().await;

  // The usual clouds come from the climate, painted by the workers.
  loading.step("Loading Clouds").await;
  let started = fluid::now();
  while world_gen.sky().cloud_layer().is_some() && !renderer.clouds_ready() && fluid::now() - started < CLOUDS_WAIT_MS {
    preview.update(&mut scene, &renderer, &focus);
    render(&mut scene, &mut renderer, &mut viewport);
    yield_frame().await;
  }

  loading.step("Loading Moon").await;
  scene.add_group(Moon::new(&renderer).await?)?;
  render(&mut scene, &mut renderer, &mut viewport);

  loading.finish();
  let events = EventQueue::new();
  events.register();

  // Mount the top bar (breadcrumb + FPS), World Generator UI, and the main/pause menu.
  let fps_counter = FpsCounter::new(&ctx);
  let perf = PerfOverlay::new(&ctx);
  let (top_bar, world_gen_ui) =
    WorldGeneratorUI::new(&ctx, &app_state, &world_gen, fps_counter.element().clone());
  let main_menu = MainMenu::new(&ctx, &app_state, &world_gen);
  let spawn_prompt = SpawnPrompt::new(&ctx, &app_state);
  let flight_panel = FlightPanel::new(&ctx);
  // The opening shot: from behind the planet, round to the builder's view,
  // with the menu fading in toward the end.
  let fading = [&top_bar, &main_menu];
  for element in fading {
    element.set_attribute("style", "opacity: 0")?;
  }
  body().append_child(&top_bar)?;
  body().append_child(&world_gen_ui)?;
  body().append_child(&main_menu)?;
  body().append_child(&spawn_prompt)?;
  body().append_child(flight_panel.element())?;
  // Two frames, so the browser has drawn it see-through before it fades.
  yield_frame().await;
  yield_frame().await;
  for element in fading {
    // Just the turn at first; the menu fades in over the second half.
    let half = OpeningShot::LENGTH / 2.;
    element.set_attribute("style", &format!("opacity: 1; transition: opacity {half}s ease-in-out {half}s"))?;
  }
  let mut last = fluid::now();
  while !opening.done() {
    let now = fluid::now();
    let dt = ((now - last) / 1000.).clamp(0., 0.1) as f64;
    last = now;
    opening.advance(&mut viewport, dt);
    preview.update(&mut scene, &renderer, &[viewport.eye_position().coords]);
    renderer.pass_clouds(dt as f32);
    render(&mut scene, &mut renderer, &mut viewport);
    yield_frame().await;
  }
  for element in fading {
    element.remove_attribute("style")?;
  }

  let renderer = Rc::new(RefCell::new(renderer));
  let runtime = Rc::new(RefCell::new(WorldRuntime {
    scene,
    viewport,
    phase: WorldPhase::Builder {
      preview: Some(preview),
      launching: false,
      moon_visit: None,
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
    flight_panel,
  );
  Ok(())
}

/// Longest start-up waits (ms) for the usual clouds before going on without them.
const CLOUDS_WAIT_MS: f64 = 8000.;

/// The camera's first move: from the planet's night side, looking past it at
/// the sun, round to where the World Builder starts, at the same distance. The
/// menu fades in over its second half.
struct OpeningShot {
  /// Angles around and above the equator at the start and end.
  from: (f64, f64),
  to: (f64, f64),
  seconds: f64,
}

impl OpeningShot {
  /// How long it takes (s).
  const LENGTH: f64 = 2.;

  /// From behind the planet to `viewport`'s view, with the sun where `sky` puts it.
  fn new(viewport: &Viewport, sky: &SkyParams) -> Self {
    let (around, above) = viewport.angles();
    let (behind, sun_above) = viewport.angles_of(sky.toward_sun().cast());
    // The short way round.
    let turn = (around - behind + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
    Self {
      from: (around - turn, sun_above.clamp(-1.2, 1.2)),
      to: (around, above),
      seconds: 0.,
    }
  }

  /// Moves `viewport` on by `dt` seconds.
  fn advance(&mut self, viewport: &mut Viewport, dt: f64) {
    self.seconds += dt;
    let t = (self.seconds / Self::LENGTH).min(1.);
    // Eased in and out.
    let s = 0.5 - 0.5 * (std::f64::consts::PI * t).cos();
    let mix = |a: f64, b: f64| a + (b - a) * s;
    viewport.set_angles(mix(self.from.0, self.to.0), mix(self.from.1, self.to.1));
  }

  fn done(&self) -> bool {
    self.seconds >= Self::LENGTH
  }
}

/// Orbits the camera around the planet at World Builder distances, with the north
/// pole at the top and the south pole at the bottom.
fn configure_builder_camera(viewport: &mut Viewport) {
  /// How far north of the equator, and around from the noon sun, it starts.
  const START: (f64, f64) = (10., -35.);
  /// As far as a drag goes up or down: all the way to the poles. (Right above one
  /// there's no telling which way is up.)
  const POLES: f64 = 89.5;
  viewport.reset_orbit(Point3::from(Planet::center()));
  viewport.follow(Planet::center().into(), SkyParams::axis().into_inner().cast());
  let noon = viewport.angles_of(-nalgebra::Vector3::from(SkyParams::NOON).cast()).0;
  viewport.set_angles(noon + START.1.to_radians(), -START.0.to_radians());
  viewport.lock_axis(Some(POLES.to_radians()));
  // Raise the limit first: gameplay leaves `max_distance` at `RADIUS`, below the builder minimum.
  viewport.set_max_distance(BUILDER_MAX_DISTANCE);
  // As close as the spawn view's; the run loop sets it from the Strength
  // (`spawn::closest_view`).
  viewport.set_min_distance(Planet::RADIUS as f64 + spawn::CLOSEST_VIEW);
  viewport.set_distance((Planet::RADIUS as f64) * 2.55);
  viewport.set_surface(Planet::RADIUS as f64);
}

/// The World Builder's look at the moon: the camera flies there, orbits it, and
/// flies back to the view of the planet it left.
struct MoonVisit {
  /// The view to come back to.
  planet_view: Viewport,
  /// The flight there or back; `None` while orbiting the moon.
  flight: Option<TargetFlight>,
}

impl MoonVisit {
  /// Distance (m) from the moon's centre on arrival, and its limits.
  const DISTANCE: f64 = (Moon::RADIUS as f64) * 2.2;
  const MIN_DISTANCE: f64 = (Moon::RADIUS as f64) * 1.1;
  const MAX_DISTANCE: f64 = (Moon::RADIUS as f64) * 8.;

  /// Leaves `viewport`'s view of the planet for the moon.
  fn new(viewport: &Viewport, sky: &SkyParams) -> Self {
    let moon = Point3::from(sky.moon_transform().isometry.translation.vector);
    let (direction, north) = sky.moon_viewpoint();
    let mut moon_view = viewport.clone();
    moon_view.set_max_distance(Self::MAX_DISTANCE);
    moon_view.set_min_distance(Self::MIN_DISTANCE);
    moon_view.set_surface(Moon::RADIUS as f64);
    let (moon, direction, north) = (moon.cast::<f64>(), direction.cast::<f64>(), north.cast::<f64>());
    moon_view.set_look_at(moon + direction * Self::DISTANCE, moon, north);
    let flight = Some(TargetFlight::new(viewport.clone(), moon_view));
    Self { planet_view: viewport.clone(), flight }
  }

  /// Flies `viewport` on for `dt` seconds, to the moon or back. Returns whether
  /// it's still in flight.
  fn update(&mut self, viewport: &mut Viewport, to_moon: bool, dt: f64) -> bool {
    if self.flight.is_none() && !to_moon {
      self.flight = Some(TargetFlight::new(self.planet_view.clone(), viewport.clone()).at_end());
    }
    let Some(flight) = &mut self.flight else {
      return false;
    };
    flight.advance(dt, to_moon);
    if let Some(view) = flight.arrived() {
      *viewport = view.clone();
      self.flight = None;
      return false;
    }
    flight.apply(viewport);
    true
  }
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
  keep_view: bool,
) {
  // Where the camera looks at the planet from, to come back to the same view.
  let center = Point3::from(Planet::center());
  let (from, distance) = (viewport.eye_position() - center, (viewport.eye_position() - center).norm());
  let previous = std::mem::replace(
    phase,
    WorldPhase::Builder {
      preview: None,
      launching: false,
      moon_visit: None,
    },
  );
  if let WorldPhase::Playing { planet, .. } = previous {
    planet.remove_from_scene(scene);
  }
  let _ = scene.take_group(Shuttle::NODE);
  let _ = scene.take_group(Player::NODE);
  Planet::set_builder_ambient(scene, true);
  configure_builder_camera(viewport);
  if keep_view {
    // Not quite over a pole, as the builder's drags stop short of them.
    let (around, elevation) = viewport.angles_of(-from);
    viewport.set_angles(around, elevation.clamp(-89.5f64.to_radians(), 89.5f64.to_radians()));
    viewport.set_distance(distance);
  }
  *phase = WorldPhase::Builder {
    preview: Some({
      let focus = [viewport.eye_position().coords];
      let mut preview = PlanetPreview::new(params, lod);
      preview.preload_water(scene, renderer, &focus);
      preview.preload_land(scene, renderer, &focus);
      preview
    }),
    launching: false,
    moon_visit: None,
  };
}

/// Collects world-space positions that require high-detail terrain sectors
/// (camera, player and shuttle).
fn focus_points(scene: &Scene, viewport: &Viewport) -> Vec<Vector3<f64>> {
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

  let (player_group, gait, shuttle_group, feelers) = {
    let r = renderer.borrow();
    loading.step("Loading Player").await;
    let (player_group, gait) = Player::group(&r).await?;

    loading.step("Loading Shuttle").await;
    let (shuttle_group, feelers) = Shuttle::new(&r).await?;
    (player_group, gait, shuttle_group, feelers)
  };

  // The air that slows things is the air that's seen.
  let air = sky.atmosphere();
  let player = Player::new(
    Player::NODE,
    Gravity::new(Planet::center(), Planet::RADIUS as f64),
  )
  .with_environment(Environment::with_air(air.height as f64, air.scale_height() as f64))
  .with_gait(gait)
  .with_shuttle_start(player_group)
  .with_shuttle_feelers(feelers);
  let mut player = player;
  if let Some(mode) = FlightPanel::stored_mode() {
    player.flight_mut().mode = mode;
  }

  {
    let mut rt = runtime.borrow_mut();
    let WorldRuntime {
      scene,
      viewport,
      phase,
    } = &mut *rt;
    Planet::set_builder_ambient(scene, false);
    scene.add_group(shuttle_group)?;
    spawn::hover_below_camera(scene, viewport, &planet);
    // Move straight in to the spawn view above the shuttle.
    let end = spawn::spawn_view(viewport, &planet);
    let mut flight = ViewportFlight::new(
      viewport.clone(),
      end,
      Planet::center().into(),
      Planet::RADIUS as f64,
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
  flight_panel: FlightPanel,
) {
  /// Fixed simulation step (60 Hz), matching Rapier's default `IntegrationParameters::dt`.
  const FIXED_DT: f64 = 1. / 60.;
  /// Cap frame delta to prevent a spiral of death after tab switches or lag spikes.
  const MAX_FRAME_DT: f64 = 0.1;
  /// Hours per second that holding `[` or `]` turns the time back or forward.
  const SUN_TURN_SPEED: f64 = 1.5;
  /// Cap catch-up sub-steps per render frame.
  const MAX_STEPS_PER_FRAME: usize = 4;
  /// Frames drawn once everything has frozen, before drawing stops: about a
  /// second, for the clouds, which take in a tenth of each new frame, to
  /// settle.
  const PAUSED_FRAMES: u32 = 60;

  let mut input = InputState::default();
  // Clouds left out around the camera while a spawn point is chosen (m).
  let mut clear_around = 0f64;
  let mut last_time_ms = fluid::now();
  let mut underfoot = Underfoot::default();
  let mut flight_watch = FlightWatch::default();
  let mut last_frame_ms = frame_time_ms();
  // While paused: frames drawn since, and what was drawn last.
  let mut paused_frames = 0u32;
  let mut drawn = ((0, 0), (false, false, false));

  on_animation_frame(
    move |_| {
      let now_ms = fluid::now();
      // Motion goes by the frame's own time. This callback can start many
      // milliseconds into the frame; going by that would draw things too far
      // ahead in late frames, which looks like a hitch.
      let frame_ms = frame_time_ms();
      let frame_dt = ((frame_ms - last_frame_ms) / 1000.) as f64;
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
      // The eye, or where it was before it left for the moon.
      let mut planet_eye = rt.viewport.eye_position();
      let WorldRuntime {
        scene,
        viewport,
        phase,
      } = &mut *rt;

      // **Create** from a paused game, or **Back** while choosing where to
      // land: discard the running world and reopen the builder (from the
      // same view, when coming back from choosing).
      if matches!(phase, WorldPhase::Playing { .. }) && app_state.generating() {
        let choosing = matches!(phase, WorldPhase::Playing { launch: Some(LaunchStage::ToSpawnView(_) | LaunchStage::ChoosingSpawn), .. });
        return_to_builder(scene, viewport, phase, &r, &world_gen.params(), world_gen.lod(), choosing);
        app_state.discard_world();
      }

      // Paused, or behind the main menu, nothing on screen changes once the
      // detail has settled and the clouds are in: the frame stops here, and
      // the canvas keeps showing the last one. A resize or a debug view
      // switched on or off draws again.
      let halted = match &*phase {
        WorldPhase::Playing { launch: None, .. } => app_state.paused() || app_state.mode() != AppMode::Game,
        WorldPhase::Builder { preview: Some(_), launching: false, moon_visit: None } => app_state.mode() == AppMode::Menu,
        _ => false,
      };
      let views = (
        world_gen.show_wireframe(app_state.viewing(BuilderTab::Lod)),
        world_gen.show_occlusion(),
        world_gen.show_grass_lod(),
      );
      let queue = match &*phase {
        WorldPhase::Playing { planet, .. } => planet.build_queue(),
        WorldPhase::Builder { preview: Some(preview), .. } => preview.build_queue(),
        _ => (0, 0, 0),
      };
      let clouds_coming = world_gen.sky().cloud_layer().is_some() && !r.clouds_ready();
      // Builds still out with the workers. (Finished ones waiting in the cache
      // aren't: some are never wanted again, and the cache doesn't empty.)
      let settling = queue.0 > 0 || clouds_coming;
      if halted && !settling && paused_frames >= PAUSED_FRAMES && drawn == (size, views) {
        fps_counter.skip();
        return;
      }
      paused_frames = if halted { paused_frames.saturating_add(1) } else { 0 };
      drawn = (size, views);

      app_state.set_camera_away(matches!(phase, WorldPhase::Builder { moon_visit: Some(_), .. }));

      // Debug wireframe overlay (top bar), in any mode.
      let wireframe = world_gen.show_wireframe(app_state.viewing(BuilderTab::Lod));
      let occlusion = world_gen.show_occlusion();
      match phase {
        // While launching, the builder scene keeps rendering but stops updating.
        WorldPhase::Builder {
          launching: true, ..
        } => {}
        WorldPhase::Builder { preview, launching, moon_visit } => {
          let to_moon = app_state.viewing(BuilderTab::Moon);
          if to_moon && moon_visit.is_none() {
            *moon_visit = Some(MoonVisit::new(viewport, &world_gen.sky()));
          }
          let mut flying = false;
          if let Some(visit) = moon_visit {
            flying = visit.update(viewport, to_moon, frame_dt.clamp(0., MAX_FRAME_DT));
            if !flying && !to_moon {
              *moon_visit = None;
            }
          }
          // The camera steers itself in flight.
          let ((dx, dy), zoom) = world_gen.take_preview_orbit();
          if !flying && (dx != 0. || dy != 0.) {
            viewport.orbit_by(dx as f64, dy as f64);
          }
          if !flying && zoom != 0. {
            viewport.zoom_log(zoom as f64);
          }
          // As close as the spawn view: over the highest mountains the
          // Strength allows, as the shuttle hovers there.
          if let (false, None, Some(preview)) = (flying, moon_visit.as_ref(), preview.as_ref()) {
            viewport.keep_above(spawn::closest_view(preview.planet()));
          }
          // The planet keeps the detail of the view to come back to.
          if let Some(visit) = moon_visit {
            planet_eye = visit.planet_view.eye_position();
          } else {
            planet_eye = viewport.eye_position();
          }

          if let Some(preview) = preview.as_mut() {
            // The builder shows land and water together (water can be
            // hidden); behind the menu, the current world renders in full.
            let creating = app_state.mode() == AppMode::Create;
            // A climate map covers the sea too, so the water hides while it's up.
            let view = if app_state.generating() {
              world_gen.ground_view(app_state.viewing(BuilderTab::Lod))
            } else {
              GroundView::Biomes
            };
            let climate_map = matches!(view, GroundView::Temperature | GroundView::Rain | GroundView::Clouds);
            let show_water = !creating || !(world_gen.hide_water_in_terrain() || climate_map);
            preview.set_water_visible(scene, show_water);
            preview.set_terrain_visible(scene, !creating || !world_gen.hide_land());
            let params = world_gen.params();
            preview.sync(&params, view);
            preview.set_lod(world_gen.lod());
            // Land detail follows the orbit camera.
            let started = fluid::now();
            preview.update(scene, &r, &[planet_eye.coords]);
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
              // As in the builder; the shuttle comes along.
              let ((dx, dy), zoom) = world_gen.take_preview_orbit();
              if dx != 0. || dy != 0. {
                viewport.orbit_by(dx as f64, dy as f64);
                spawn::hover_below_camera(scene, viewport, planet);
              }
              if zoom != 0. {
                viewport.zoom_log(zoom as f64);
              }
              // As close as in the builder: the game's closest zoom on the
              // shuttle, over the highest mountains.
              viewport.keep_above(spawn::closest_view(planet));
              if app_state.take_spawn_confirm() {
                // Physics starts once the camera lands.
                let end = spawn::set_down(scene, viewport, planet, player);
                let flight = ViewportFlight::new(
                  viewport.clone(),
                  end,
                  Planet::center().into(),
                  Planet::RADIUS as f64,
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
          let camera_moved = input.mouse_delta() != (0, 0);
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
              .min(FIXED_DT * MAX_STEPS_PER_FRAME as f64);
            while *accumulator >= FIXED_DT {
              player.update(scene, viewport, &input, FIXED_DT);
              // Nothing on foot (or parked) falls through ground still loading.
              if !player.in_shuttle() {
                planet.hold_until_ground_loaded(scene, Player::NODE);
                planet.hold_until_ground_loaded(scene, Shuttle::NODE);
              }
              scene.physics();
              planet.rescue_underground(scene, Player::NODE, Player::HEIGHT / 2. + 0.1);
              planet.rescue_underground(scene, Shuttle::NODE, Shuttle::RIDE_HEIGHT + 1.);
              // Edge events (F, Space) should fire at most once per render frame.
              input.clear_edge_events();
              *accumulator -= FIXED_DT;
            }
            // The sun moves by itself, or with [ and ] held.
            let turn = input.is_held("BracketRight") as i32 - input.is_held("BracketLeft") as i32;
            world_gen.move_sun(frame_dt.clamp(0., MAX_FRAME_DT) as f32, turn as f32 * SUN_TURN_SPEED as f32);
            // Draw where things are now, between the last two steps.
            scene.sync_transforms_between((*accumulator / FIXED_DT) as f32);
            player.animate(scene, frame_dt.clamp(0., MAX_FRAME_DT));
            sample.sim_ms = fluid::now() - sim_started;
            spawn::follow(viewport, scene, player);
            player.steer_camera(scene, viewport, camera_moved, frame_dt.clamp(0., MAX_FRAME_DT));
            viewport.resolve_collision(scene, Some(player.active_node()));
          }
          // The throttle mode, from the panel's toggle or M, is remembered.
          let mode = player.flight().mode;
          if let Some(asked) = flight_panel.take_asked_mode() {
            player.flight_mut().mode = asked;
          }
          if player.flight().mode != mode {
            FlightPanel::store_mode(player.flight().mode);
          }
          // The pilot's instruments and the predicted path.
          let watch_started = fluid::now();
          let sea = Planet::RADIUS as f64;
          let ground = |dir: Vector3<f64>| planet.surface_radius(dir).max(sea);
          let watched = (!paused).then_some(frame_dt.clamp(0., MAX_FRAME_DT));
          let (reading, lines) =
            flight_watch.update(player, scene, planet.max_relief() as f64, ground, watched.unwrap_or(0.));
          flight_panel.show(reading.filter(|_| app_state.mode() == AppMode::Game));
          r.set_trajectory(lines);
          sample.sim_ms += fluid::now() - watch_started;
        }
      }

      // Instruments only while flying.
      if !matches!(&*phase, WorldPhase::Playing { launch: None, .. }) {
        flight_panel.show(None);
        r.set_trajectory(Default::default());
      }
      // Below the waves, the water is drawn from its underside.
      let underwater = matches!(&*phase, WorldPhase::Playing { planet, .. } if planet.is_underwater(viewport.eye_position()));
      r.set_transparent_back_faces(underwater);
      r.set_wireframe(wireframe);
      r.set_occlusion_view(occlusion);
      r.set_grass_lod_view(world_gen.show_grass_lod());
      // Playing: the planet's occluder and queue (set in the match arms above
      // for the builder and launch).
      if let WorldPhase::Playing { planet, .. } = &*phase {
        occluder = Some(planet.occluder());
        (sample.in_flight, sample.ready, sample.workers) = planet.build_queue();
      }
      r.set_occluder(occluder);
      // Shadows reach farther the higher the camera: 1.5 km on the ground, the
      // whole visible disc from orbit (where the nearest ground is far away).
      // Near the moon it's the height above that.
      let turn = match &*phase {
        WorldPhase::Playing { planet, .. } => planet.rotation(),
        WorldPhase::Builder { .. } => UnitQuaternion::identity(),
      };
      let sky = world_gen.sky();
      let eye = viewport.eye_position();
      let above_planet = (eye - Point3::from(Planet::center())).norm() - (Planet::RADIUS as f64);
      let moon = (Planet::frame(turn) * sky.moon_transform().cast()).isometry.translation.vector;
      let above_moon = (eye.coords - moon).norm() - (Moon::RADIUS as f64);
      let altitude = above_planet.min(above_moon).max(0.0);
      r.set_shadow_range(
        (0.6 * altitude - 100.0).clamp(0.1, 200_000.0) as f32,
        (1500.0 + 2.0 * altitude).min(400_000.0) as f32,
      );
      if matches!(&*phase, WorldPhase::Playing { .. }) {
        planet_eye = viewport.eye_position();
      }
      // Where that is on a planet that isn't turned: the sky is set for that.
      world_gen.set_view_place((Planet::frame(turn).inverse() * planet_eye).coords.cast());
      // The ground under whoever is being played shines back up at them.
      let nearby = match &*phase {
        WorldPhase::Playing { planet, player, .. } => {
          let at = scene.world_transform(player.active_node()).map(|t| t.isometry.translation.vector);
          let sun = (turn * sky.toward_sun().cast()).cast();
          at.and_then(|at| underfoot.update(planet, at, sun, frame_dt as f32))
        }
        WorldPhase::Builder { .. } => None,
      };
      r.set_nearby_ground(nearby);
      // Only worth it with something near: the player, or the ground itself.
      r.set_contact_shading(matches!(&*phase, WorldPhase::Playing { .. }) || altitude < 300.);
      apply_sky(&sky, turn, viewport, scene, &mut r);
      // Looking down on the planet from among the clouds, as when choosing where
      // to land or zoomed in on it, those between the camera and the ground are
      // left out.
      let looking_down = matches!(
        &*phase,
        WorldPhase::Builder { .. }
          | WorldPhase::Playing { launch: Some(LaunchStage::ToSpawnView(_) | LaunchStage::ChoosingSpawn), .. }
      );
      let low = sky.cloud_layer().is_some_and(|l| above_planet < l.top as f64 + 2_000.);
      let wanted = if looking_down && low { 1.3 * above_planet } else { 0. };
      let dt = frame_dt.clamp(0., MAX_FRAME_DT);
      clear_around += (wanted - clear_around) * (1. - (-dt / 0.5).exp());
      // The builder can hide them, as it can the water.
      // A climate map is shown without them.
      let in_lod = app_state.viewing(BuilderTab::Lod);
      let map_up = app_state.generating()
        && matches!(world_gen.ground_view(in_lod), GroundView::Temperature | GroundView::Rain | GroundView::Clouds);
      let hidden = app_state.mode() == AppMode::Create && (world_gen.hide_clouds(in_lod) || map_up);
      r.set_clouds(sky.cloud_layer().filter(|_| !hidden), clear_around as f32);
      // The wind stops with the game, and behind the main menu.
      if !halted {
        r.pass_clouds(dt as f32);
      }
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
