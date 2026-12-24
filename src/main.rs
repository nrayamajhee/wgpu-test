//! # Moksha
//!
//! A WebGPU + Rapier 3D space-time simulator compiled to WebAssembly. See the
//! book's *Architecture* chapter for an overview.
//!
//! ## Modules
//!
//! - [`renderer`] — WebGPU rendering: [`Renderer`], [`Mesh`](renderer::Mesh),
//!   [`Geometry`](renderer::Geometry), [`Material`](renderer::Material),
//!   textures, glTF loading and the orbit camera ([`Viewport`]).
//! - [`scene`] — [`Scene`] node graph, [`Group`] builders and
//!   Rapier physics.
//! - [`input`] — [`EventQueue`] and [`InputState`] carrying scene input.
//! - [`lights`] — sun and point lights, attached to scene nodes.
//! - [`world`] — world environment builders ([`Planet`], [`PlanetPreview`],
//!   [`PlanetParams`](world::PlanetParams), [`Moon`], [`SkyParams`],
//!   [`Backdrop`](world::Backdrop)).
//! - [`game`] — [`Player`], [`Shuttle`], flight simulation and saved games.
//! - [`spawn`] — spawn-point selection, planet-top placement and saved-game
//!   restoration.
//! - [`ui`] — DOM overlays ([`WorldGeneratorUI`], [`MainMenu`],
//!   [`FlightPanel`], [`LoadingScreen`], [`FpsCounter`], [`PerfOverlay`],
//!   [`ConfirmDialog`], [`SpawnPrompt`]) and shared reactive stores.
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

use game::{Airfield, Chase, Craft, Environment, FlightWatch, Gait, GameSave, Gravity, LandingGear, Marker, Motion, Paint, Player, Prompts, Settings, Shuttle, Unfit, Use, Vehicle};
use input::{EventQueue, InputState};
use lights::Light;
use nalgebra::{Isometry3, Point3, UnitQuaternion, Vector3};
use renderer::{Atmosphere, Graded, Quality, Renderer, TargetFlight, Viewport, ViewportFlight};
use scene::{Group, Scene};
use ui::{
  yield_frame, AppMode, AppState, BuilderTab, FpsCounter, FrameSample, LoadingScreen, LoadingState, MainMenu,
  ConfirmDialog, FlightPanel, GameSaves, PerfOverlay, SpawnPrompt, VehiclePanel, WorldGeneratorState, WorldGeneratorUI,
};
use world::{take_upload_stats, Garden, GroundView, LodParams, Moon, Planet, PlanetPreview, SkyParams, Underfoot};

use fluid::{on_animation_frame, Context};
use gloo_console::log;
use gloo_utils::body;
use wasm_bindgen::prelude::*;

use std::cell::RefCell;
use std::rc::Rc;

/// Active runtime phase owned by [`run_loop`].
enum WorldPhase {
  /// Main menu and World Builder ([`AppMode::Menu`] / [`AppMode::Create`]),
  /// showing the planet's land and water quadtrees in builder mode
  /// ([`PlanetPreview`]).
  Builder {
    /// Active planet preview (`None` while handing off to [`launch_world`]).
    preview: Option<PlanetPreview>,
    /// Whether [`launch_world`] is currently loading gameplay assets.
    launching: bool,
    /// Camera visit to the moon, shuttle or player, until it returns to the
    /// planet view.
    visit: Option<Visit>,
  },
  /// Full gameplay simulation with quadtree [`Planet`], shuttle, and player.
  Playing {
    /// Live gameplay planet.
    planet: Planet,
    /// Active player controller (on foot or piloting the shuttle).
    player: Player,
    /// The runway and hangar, if the shuttle starts from them.
    airfield: Airfield,
    /// Unconsumed simulation time (s) accumulated for the fixed 60 Hz step.
    accumulator: f64,
    /// Launch stage before simulation starts (`None` once playing).
    launch: Option<LaunchStage>,
  },
}

/// Launch stages between loading the player and shuttle and live gameplay.
enum LaunchStage {
  /// Camera moves straight in from the builder view to the spawn view: just
  /// above the shuttle (placed straight into the screen), looking down through
  /// it.
  ToSpawnView(ViewportFlight),
  /// Player orbits the planet with the shuttle hovering at screen centre until
  /// placing the runway, then picks where to start from.
  ChoosingSpawn,
  /// Shuttle and player are placed (on the ground, in orbit, or restored from
  /// a saved game), and the camera flies to the gameplay camera behind
  /// whichever is active; simulation starts once it arrives.
  Landing(ViewportFlight),
}

/// How long (ms) opening the page waits for the real Earth's elevation.
const EARTH_WAIT_MS: f64 = 15_000.;
/// Farthest the World Builder zooms out, from the planet's centre (m).
const BUILDER_MAX_DISTANCE: f64 = (Planet::RADIUS as f64) * 2.5;
/// Duration (s) of the camera flight into the spawn view.
const SPAWN_VIEW_SECONDS: f64 = 1.5;
/// Duration (s) of the camera flight into the gameplay camera ([`LaunchStage::Landing`]).
const ARRIVAL_SECONDS: f64 = 1.5;
/// Mutable scene, camera, and phase state shared between [`run_loop`] and the
/// async World Builder → Play transition task.
struct WorldRuntime {
  scene: Scene,
  viewport: Viewport,
  phase: WorldPhase,
}

/// How much brighter moonlight and starlight are in the World Builder than in the
/// game, to see the night side by: from orbit the eye stays set for daylight, where a
/// full moon then gives a quarter of the noon sun.
const BUILDER_NIGHT: f32 = 100.;

/// Puts the planet's air, sun, and moon where `sky` says, all rotated by
/// `turn` with the planet ([`Planet::rotation`]), and fades moonlight out as
/// the camera approaches the moon. Moonlight and starlight are both `night` times as
/// bright as set in `sky`.
fn apply_sky(sky: &SkyParams, night: f32, turn: UnitQuaternion<f64>, viewport: &Viewport, scene: &mut Scene, renderer: &mut Renderer) {
  let frame = Planet::frame(turn);
  let (air, moon) = (sky.atmosphere(), frame * sky.moon_transform().cast());
  renderer.set_atmosphere(Atmosphere { turn: turn.cast(), moon: ((frame * air.moon.0.cast()).cast(), air.moon.1), night: night * sky.starlight, ..air });
  scene.set_local_transform(Planet::SUN, frame * sky.sun_transform().cast());
  scene.set_local_transform(Moon::NODE, moon);
  if let Some(Light::Sun(light)) = scene.light_mut(Moon::NODE) {
    // The light comes from all over the sky's side of the moon, the moon's own
    // far side included: fade it out on the way there.
    let distance = (viewport.eye_position().coords - moon.isometry.translation.vector).norm();
    light.intensity = night * sky.moonlight * Moon::light(sky.moon_lit()) * (2. * distance / (Moon::DISTANCE as f64)).min(1.) as f32;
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

/// Initializes the app incrementally in view: from a black screen, sets up
/// WebGPU, loads the skybox, preloads the builder [`PlanetPreview`]'s water
/// and terrain, waits for the climate clouds (up to [`CLOUDS_WAIT_MS`]), loads
/// the [`Moon`], mounts the DOM overlays, plays the [`OpeningShot`] sweep as
/// the top bar and menu fade in, and starts [`run_loop`].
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
  let mut renderer = Renderer::new(Quality::default().antialiased).await?;
  let app_state = Rc::new(AppState::new(&ctx, renderer.canvas().clone()));

  let mut viewport = Viewport::new(renderer.canvas());
  configure_builder_camera(&mut viewport);

  let mut scene = Scene::new();
  loading.step("Loading Skybox").await;
  scene.add_group(Planet::new_environment(&renderer).await?)?;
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
    renderer.fit(size, &app_state.quality());
    viewport.fit(size);
    scene.sync_transforms();
    let sky = world_gen.sky();
    apply_sky(&sky, BUILDER_NIGHT, UnitQuaternion::identity(), viewport, scene, renderer);
    renderer.set_clouds(sky.cloud_layer(), 0.);
    renderer.render(scene, viewport);
  };
  render(&mut scene, &mut renderer, &mut viewport);
  loading.reveal_scene();

  // The land the real Earth's made of. Without a connection the page opens all the same.
  let started = fluid::now();
  while matches!(Planet::fetch_earth(&world_gen.params().terrain), Some(Ok(()))) && fluid::now() - started < EARTH_WAIT_MS {
    loading.step("Loading Earth Elevation").await;
  }

  loading.step("Loading Water").await;
  let mut preview = PlanetPreview::new(&world_gen.params(), app_state.quality().terrain.lod());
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
  let games = Rc::new(GameSaves::new(&ctx));
  let main_menu = MainMenu::new(&ctx, &app_state, &world_gen, &games, &loading);
  let dialog = ConfirmDialog::new(&ctx);
  let spawn_prompt = SpawnPrompt::new(&ctx, &app_state);
  let flight_panel = FlightPanel::new(&ctx, &app_state);
  let vehicle_panel = VehiclePanel::new(&ctx, &app_state);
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
  body().append_child(vehicle_panel.element())?;
  body().append_child(dialog.element())?;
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
      visit: None,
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
    vehicle_panel,
    games,
  );
  Ok(())
}

/// Longest start-up waits (ms) for the usual clouds before going on without them.
const CLOUDS_WAIT_MS: f64 = 8000.;

/// The camera's first move: from the planet's night side, looking past it at
/// the sun, round to where the World Builder starts, at the same distance. The
/// menu fades in over its second half.
struct OpeningShot {
  /// Starting `(azimuth, elevation)` orbit angles (rad) behind the planet.
  from: (f64, f64),
  /// Target `(azimuth, elevation)` orbit angles (rad) at the World Builder view.
  to: (f64, f64),
  /// Elapsed time along the sweep (s).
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
  /// Starting `(latitude, longitude_from_noon)` offset (degrees).
  const START: (f64, f64) = (10., -35.);
  /// Maximum drag elevation toward either pole (degrees): stops just short of
  /// 90° where azimuth becomes undefined.
  const POLES: f64 = 89.5;
  viewport.reset_orbit(Point3::from(Planet::center()));
  viewport.follow(Planet::center().into(), SkyParams::axis().into_inner().cast());
  let noon = viewport.angles_of(-nalgebra::Vector3::from(SkyParams::NOON).cast()).0;
  viewport.set_angles(noon + START.1.to_radians(), -START.0.to_radians());
  viewport.lock_axis(Some(POLES.to_radians()));
  // Raise the limit first: gameplay leaves `max_distance` at 15–180 m, well below the builder minimum.
  viewport.set_max_distance(BUILDER_MAX_DISTANCE);
  // As close as the spawn view's height; the run loop sets it from the
  // Strength (`spawn::builder_closest`).
  viewport.set_min_distance(Planet::RADIUS as f64 + spawn::VIEW_HEIGHT);
  viewport.set_distance((Planet::RADIUS as f64) * 2.55);
  viewport.set_surface(Planet::RADIUS as f64);
}

/// A look away from the planet in the World Builder, at the moon, the shuttle
/// or the player ([`Showcase`]), and the camera's flights between them and
/// back. Each change of tab is one flight, straight from where the camera is
/// to where it's going: between the moon and anything else a [`TargetFlight`]
/// (it turns to face where it's going, then crosses), and near the planet an
/// [`OrbitFlight`]: the planet view looks straight down through where the
/// shuttle hovers, so going down to it turns about it to the side as it
/// zooms in, the shuttle in the middle of the screen all the way.
struct Visit {
  /// The view to come back to.
  planet_view: Viewport,
  /// Where the shuttle, the car or the player hovers, below the planet
  /// view: the default spawn point. `None` without a planet.
  place: Option<Isometry3<f64>>,
  /// Where the camera is, or last was: the moon, the shuttle or the player;
  /// `None` at the planet view.
  at: Option<BuilderTab>,
  /// The flight under way: where it lands, the view there, and the flight.
  flight: Option<(Option<BuilderTab>, Viewport, Leg)>,
  /// Where the flight under way is meant to get to: where it lands, or past
  /// it, when it only goes by the planet view.
  aim: Option<BuilderTab>,
  /// What [`Self::shown`] last said.
  showing: Option<BuilderTab>,
  /// How much faster than on its own the flight under way plays: the two
  /// legs of a trip by the planet view go faster, to take about as long as
  /// one flight to the moon.
  pace: f64,
  /// Saved camera view at the moon.
  moon_view: Viewport,
  /// World-space centre of the moon.
  moon: Point3<f64>,
}

impl Visit {
  /// Arrival orbit distance from the moon's centre (m).
  const DISTANCE: f64 = (Moon::RADIUS as f64) * 2.2;
  /// Closest manual zoom distance from the moon's centre (m).
  const MIN_DISTANCE: f64 = (Moon::RADIUS as f64) * 1.1;
  /// Farthest manual zoom distance from the moon's centre (m).
  const MAX_DISTANCE: f64 = (Moon::RADIUS as f64) * 8.;

  /// Leaves `viewport`'s view of `planet` (if there is one).
  fn new(viewport: &Viewport, planet: Option<&Planet>, sky: &SkyParams) -> Self {
    let moon = Point3::from(sky.moon_transform().isometry.translation.vector);
    let (direction, north) = sky.moon_viewpoint();
    let mut moon_view = viewport.clone();
    moon_view.set_max_distance(Self::MAX_DISTANCE);
    moon_view.set_min_distance(Self::MIN_DISTANCE);
    moon_view.set_surface(Moon::RADIUS as f64);
    let (moon, direction, north) = (moon.cast::<f64>(), direction.cast::<f64>(), north.cast::<f64>());
    moon_view.set_look_at(moon + direction * Self::DISTANCE, moon, north);
    let place = planet.map(|planet| {
      let (at, turn) = spawn::hover_point(viewport, planet);
      Isometry3::from_parts(at.into(), turn)
    });
    Self { planet_view: viewport.clone(), place, at: None, flight: None, aim: None, showing: None, pace: 1., moon_view, moon }
  }

  /// On the way back to `planet_view` from `viewport`, which looks at `planet` from
  /// above where the shuttle hovers; with the `shuttle` there, or not.
  fn back(viewport: &Viewport, planet_view: &Viewport, planet: &Planet, sky: &SkyParams, shuttle: bool) -> Self {
    let mut visit = Self::new(planet_view, Some(planet), sky);
    visit.at = shuttle.then_some(BuilderTab::Shuttle);
    visit.flight = Some((None, planet_view.clone(), visit.orbit(viewport, true, planet_view, true)));
    visit
  }

  /// A flight from `start` to `view`, near the planet, each at the planet view or not.
  fn orbit(&self, start: &Viewport, from_planet_view: bool, view: &Viewport, to_planet_view: bool) -> Leg {
    let (from, to) = (self.pivot(start, from_planet_view), self.pivot(view, to_planet_view));
    let ratio = ((from - start.eye_position()).norm() / (to - view.eye_position()).norm().max(1e-3)).ln().abs();
    Leg::Orbit(OrbitFlight::new(start, from, view, to, 1.2 + 0.35 * ratio))
  }

  /// The view of `tab`. The shuttle (50 m off) and the car (8.5 m) are seen from behind,
  /// a little above (as the game's chase camera rests), or, once the camera's by one of
  /// them, from where it is, so going to the other only zooms. The player's in profile,
  /// level with the middle of the body, and the [`Garden`] from straight above. It orbits
  /// about the ground's up, as the chase camera does.
  fn model_view(&self, base: &Viewport, tab: BuilderTab) -> Option<Viewport> {
    /// How far above behind it looks from (rad).
    const ABOVE: f64 = std::f64::consts::PI * 15. / 180.;
    let place = self.place?;
    let (at, up) = (Point3::from(place.translation.vector), place.rotation * Vector3::y());
    let (distance, closest, farthest) = match tab {
      BuilderTab::Shuttle => (50., 25., 600.),
      BuilderTab::Vehicle => (8.5, 4., 60.),
      BuilderTab::Vegetation => (Garden::DISTANCE, 4., 100.),
      _ => (3.5, 1.5, 60.),
    };
    let craft = |tab| matches!(tab, BuilderTab::Shuttle | BuilderTab::Vehicle);
    // Behind: the nose points along −Z.
    let behind = |above: f64| place.rotation * Vector3::z() * above.cos() + up * above.sin();
    let toward_eye = match tab {
      BuilderTab::Player => place.rotation * Vector3::x(),
      BuilderTab::Vegetation => behind(Garden::ABOVE),
      _ if self.flight.is_none() && self.at.is_some_and(craft) => (base.eye_position() - base.target_position()).normalize(),
      _ => behind(ABOVE),
    };
    let mut view = base.clone();
    view.set_max_distance(farthest);
    view.set_min_distance(closest);
    view.set_surface(0.);
    view.lock_axis(Some(if tab == BuilderTab::Vegetation { Garden::ABOVE } else { Chase::LIMIT }));
    view.set_look_at(at + toward_eye * distance, at, up);
    Some(view)
  }

  /// The view of `to`: the planet view for `None`.
  fn view_of(&self, base: &Viewport, to: Option<BuilderTab>) -> Option<Viewport> {
    match to {
      None => Some(self.planet_view.clone()),
      Some(BuilderTab::Moon) => Some(self.moon_view.clone()),
      Some(tab) => self.model_view(base, tab),
    }
  }

  /// The point `view` turns about near the planet: what it looks at, but for
  /// the planet view, which looks at the planet's centre through the shuttle, and for
  /// one on its way from the moon, which looks at anything as if it was as far as that
  /// was: turning about a point in the ground, the camera would go through it too.
  fn pivot(&self, view: &Viewport, at_planet: bool) -> Point3<f64> {
    let (eye, target) = (view.eye_position(), view.target_position());
    let Some(place) = self.place else {
      return target;
    };
    if at_planet {
      return eye + view.forward() * (place.translation.vector - eye.coords).norm();
    }
    let (center, height) = (Point3::from(Planet::center()), (place.translation.vector - Planet::center()).norm());
    // Less than a millimetre under it is only rounding.
    if (target - center).norm() > height - 1e-3 {
      return target;
    }
    // Where its line of sight gets down to the shuttle's height.
    let ahead = (center - eye).dot(&view.forward());
    let aside = (center - eye).norm_squared() - ahead * ahead;
    let along = ahead - (height * height - aside).max(0.).sqrt();
    if along > 0. { eye + view.forward() * along } else { target }
  }

  /// The body the camera is by at `eye`: the moon's centre or the planet's,
  /// whichever's nearer.
  fn body(&self, eye: Point3<f64>) -> Point3<f64> {
    let planet = Point3::from(Planet::center());
    if (eye - self.moon).norm() < (eye - planet).norm() { self.moon } else { planet }
  }

  /// Plans the flight from `viewport` to `want`, any to any. Each view is by a
  /// body: the moon, or the planet (the planet view, the shuttle and the
  /// player). Between bodies, a [`TargetFlight`] about their centres: it
  /// turns to face where it's going, then crosses, and never comes closer to
  /// either centre than at its ends, so never through the planet. By the same
  /// body, an [`OrbitFlight`] about what's looked at. Between the moon and the
  /// shuttle or player it goes by the planet view: this plans the flight
  /// there, and [`Self::update`] goes on from it.
  fn plan(&self, viewport: &Viewport, want: Option<BuilderTab>) -> Option<(Option<BuilderTab>, Viewport, Leg)> {
    let resting = self.flight.is_none();
    let (from, to) = (self.body(viewport.eye_position()), if want == Some(BuilderTab::Moon) { self.moon } else { Planet::center().into() });
    let at_planet_view = resting && self.at.is_none();
    let by_planet_view = from != to && want.is_some() && !(want == Some(BuilderTab::Moon) && at_planet_view);
    if by_planet_view {
      return self.plan(viewport, None);
    }
    let view = self.view_of(viewport, want)?;
    // Always forward, from where the camera is: A to B plays the same
    // whichever A and B are, and turning back midway is a flight from there.
    let leg = if from != to {
      Leg::Target(TargetFlight::between(viewport.clone(), from, view.clone(), to))
    } else if want == Some(BuilderTab::Moon) {
      // Already by the moon.
      return None;
    } else {
      self.orbit(viewport, resting && self.at.is_none(), &view, want.is_none())
    };
    Some((want, view, leg))
  }

  /// How much faster each leg of a trip by the planet view plays.
  const BY_PLANET_VIEW: f64 = 1.4;

  /// Flies `viewport` on for `dt` seconds toward `want` (`None` for the
  /// planet view). Returns whether it's in flight.
  fn update(&mut self, viewport: &mut Viewport, want: Option<BuilderTab>, dt: f64) -> bool {
    let replan = match &self.flight {
      Some(_) => self.aim != want,
      None => self.at != want,
    };
    if replan {
      if let Some(plan) = self.plan(viewport, want) {
        self.pace = if plan.0 == want { 1. } else { Self::BY_PLANET_VIEW };
        self.flight = Some(plan);
      }
      self.aim = want;
    }
    let Some((to, view, leg)) = &mut self.flight else {
      return false;
    };
    leg.advance(dt * self.pace);
    leg.apply(viewport);
    if leg.done() {
      *viewport = view.clone();
      self.at = *to;
      self.flight = None;
      // Only by the planet view: straight on from it.
      if self.at != self.aim {
        self.flight = self.plan(viewport, self.aim);
        self.pace = Self::BY_PLANET_VIEW;
        return self.flight.is_some();
      }
      return false;
    }
    true
  }

  /// Whether the camera is back at the planet view, with nothing under way.
  fn home(&self) -> bool {
    self.at.is_none() && self.flight.is_none()
  }

  /// Whether the moon is where the camera is or is going: the planet's detail
  /// then follows the view to come back to.
  fn by_moon(&self) -> bool {
    self.at == Some(BuilderTab::Moon) || matches!(self.flight, Some((Some(BuilderTab::Moon), ..)))
  }

  /// Which of the shuttle, the car and the player shows with the camera at
  /// `eye`, one at a time: the one whose tab it's going to, or is at. They're all
  /// in the same place, and the camera by the car or the player is inside where
  /// the shuttle will be, so the shuttle takes over only once it's out of there.
  fn shown(&mut self, eye: Point3<f64>) -> Option<BuilderTab> {
    /// How far from the shuttle's centre the camera's clear of its hull (m).
    const CLEAR: f64 = Shuttle::LENGTH * 0.75;
    let model = |t: &BuilderTab| matches!(t, BuilderTab::Shuttle | BuilderTab::Vehicle | BuilderTab::Player | BuilderTab::Vegetation);
    let heading = self.flight.as_ref().and_then(|(to, ..)| *to);
    let next = heading.filter(model).or(self.at.filter(model));
    let inside = self.place.is_some_and(|p| (eye - Point3::from(p.translation.vector)).norm() < CLEAR);
    if !(next == Some(BuilderTab::Shuttle) && inside && self.showing.is_some()) {
      self.showing = next.filter(|_| self.place.is_some());
    }
    self.showing
  }

}

/// One flight of a [`Visit`].
enum Leg {
  /// Across, between bodies.
  Target(TargetFlight),
  /// A turn and zoom about what's looked at.
  Orbit(OrbitFlight),
}

impl Leg {
  fn advance(&mut self, dt: f64) {
    match self {
      Self::Target(flight) => flight.advance(dt, true),
      Self::Orbit(flight) => flight.elapsed = (flight.elapsed + dt).min(flight.duration),
    }
  }

  fn apply(&mut self, viewport: &mut Viewport) {
    match self {
      Self::Target(flight) => flight.apply(viewport),
      Self::Orbit(flight) => flight.apply(viewport),
    }
  }

  fn done(&self) -> bool {
    match self {
      Self::Target(flight) => flight.arrived().is_some(),
      Self::Orbit(flight) => flight.elapsed >= flight.duration,
    }
  }
}

/// A camera move that turns about what it looks at, as an orbit does: the
/// point looked at (the pivot) slides from one to the other, the camera turns
/// about it, and its distance changes evenly on a log scale, all eased over
/// the same time. What it turns about stays in the middle of the screen, unless the
/// camera would come closer to the planet than it is at both ends, as it might turning
/// back from a flight to the moon: then it goes round at that height.
struct OrbitFlight {
  /// Start `(pivot, rotation, distance)` with `+Z` facing the pivot and
  /// distance in metres.
  from: (Point3<f64>, UnitQuaternion<f64>, f64),
  /// Target `(pivot, rotation, distance)` with `+Z` facing the pivot and
  /// distance in metres.
  to: (Point3<f64>, UnitQuaternion<f64>, f64),
  /// Total flight duration (s).
  duration: f64,
  /// Elapsed time along the flight (s).
  elapsed: f64,
  /// How near (m) to the planet's centre it may come.
  nearest: f64,
}

impl OrbitFlight {
  /// From `start` looking at `start_pivot` to `end` looking at `end_pivot`,
  /// over `duration` seconds.
  fn new(start: &Viewport, start_pivot: Point3<f64>, end: &Viewport, end_pivot: Point3<f64>, duration: f64) -> Self {
    let pose = |v: &Viewport, pivot: Point3<f64>| {
      let toward = pivot - v.eye_position();
      (pivot, UnitQuaternion::face_towards(&toward, &v.up()), toward.norm().max(1e-3))
    };
    let nearest = [start, end].map(|v| (v.eye_position().coords - Planet::center()).norm());
    Self { from: pose(start, start_pivot), to: pose(end, end_pivot), duration, elapsed: 0., nearest: nearest[0].min(nearest[1]) }
  }

  /// Moves `viewport` to where the flight is now.
  fn apply(&self, viewport: &mut Viewport) {
    let t = (self.elapsed / self.duration.max(f64::EPSILON)).clamp(0., 1.);
    let s = t * t * t * (t * (t * 6. - 15.) + 10.);
    let ((p0, r0, d0), (p1, r1, d1)) = (self.from, self.to);
    let turn = r0.slerp(&r1, s);
    let pivot = p0 + (p1 - p0) * s;
    let distance = d0 * (d1 / d0).powf(s);
    // Its limits mustn't hold it back on the way.
    viewport.set_max_distance(f64::INFINITY);
    viewport.set_min_distance(0.);
    let forward = turn * Vector3::z();
    let out = pivot.coords - forward * distance - Planet::center();
    let eye = Point3::from(Planet::center() + out * (self.nearest / out.norm().max(1.)).max(1.));
    viewport.set_look_at(eye, eye + forward * distance, turn * Vector3::y());
  }
}

/// Where the camera is round what it follows: its angles
/// ([`Viewport::angles`]), and how far (m) it's zoomed out.
#[derive(Clone, Copy, Default)]
struct Orbit {
  angles: (f64, f64),
  distance: f64,
}

impl Orbit {
  fn of(viewport: &Viewport) -> Self {
    Self { angles: viewport.angles(), distance: viewport.distance() }
  }
}

/// The camera going over from one thing it follows to another nearby.
struct Glide {
  /// What it looked at, and from where round it.
  from: (Point3<f64>, Orbit),
  /// Where round `craft` (or the player on foot) it ends up.
  to: Orbit,
  craft: Option<Craft>,
  /// Time since it began (s).
  elapsed: f64,
}

impl Glide {
  /// How long it takes (s).
  const SECONDS: f64 = 0.7;
  /// Least distance (m) to customize the car from: all of it, with room round it.
  const CAR_DISTANCE: f64 = 12.;

  /// From `from`, how `viewport` looks now, to `to` round `craft` (or the player on
  /// foot).
  fn start(viewport: &mut Viewport, craft: Option<Craft>, from: Orbit, to: Orbit) -> Self {
    let from = (viewport.target_position(), from);
    // Between the two, neither's zoom limits hold.
    viewport.set_min_distance(0.);
    viewport.set_max_distance(f64::INFINITY);
    Self { from, to, craft, elapsed: 0. }
  }

  /// Holds `viewport`, already looking at where it's going, back to where it is
  /// `dt` (s) on. Returns whether it's still going.
  fn update(&mut self, viewport: &mut Viewport, dt: f64) -> bool {
    self.elapsed += dt;
    let t = (self.elapsed / Self::SECONDS).min(1.);
    let done = t * t * (3. - 2. * t);
    let (at, up) = (viewport.target_position(), viewport.up_axis());
    let (start, from) = self.from;
    viewport.follow((start + (at - start) * done).coords, up);
    // The short way round.
    let turn = (self.to.angles.0 - from.angles.0 + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
    let rise = self.to.angles.1 - from.angles.1;
    viewport.set_angles(from.angles.0 + turn * done, from.angles.1 + rise * done);
    if t < 1. {
      viewport.set_distance(from.distance + (self.to.distance - from.distance) * done);
      return true;
    }
    Player::fit_camera_to(viewport, self.craft);
    if self.to.distance > 0. {
      viewport.set_distance(self.to.distance);
    }
    false
  }
}

/// The shuttle, the car and the player as their World Builder tabs show them,
/// one at a time in the same place: each loaded the first time, then
/// put in the scene still (the builder runs no physics) and taken out again,
/// kept for next time.
#[derive(Default)]
struct Showcase {
  /// Loaded, and not in the scene.
  shelf: Vec<(BuilderTab, Group)>,
  /// Loads finished since last frame.
  arrived: Rc<RefCell<Vec<(BuilderTab, Group)>>>,
  /// The player's animation, once loaded.
  gait: Rc<RefCell<Option<Gait>>>,
  /// The shuttle's landing gear, once loaded.
  gear: Rc<RefCell<Option<LandingGear>>>,
  /// Asked for (loading, or loaded).
  asked: Vec<BuilderTab>,
  /// The one in the scene.
  shown: Option<BuilderTab>,
}

impl Showcase {
  fn node(tab: BuilderTab) -> &'static str {
    match tab {
      BuilderTab::Shuttle => Shuttle::NODE,
      BuilderTab::Vehicle => Vehicle::NODE,
      BuilderTab::Vegetation => Garden::NODE,
      _ => Player::NODE,
    }
  }

  /// Whether `tab`'s has been loaded.
  fn has(&self, tab: BuilderTab) -> bool {
    self.shelf.iter().any(|(on, _)| *on == tab)
  }

  /// Paints the car in `paint`, if it's shown.
  fn paint(&self, scene: &mut Scene, paint: Paint) {
    Vehicle::paint_model(scene, paint);
  }

  /// Plays the player's animation of `motion` on by `dt` (s), if it's shown.
  fn animate(&mut self, scene: &mut Scene, motion: Motion, dt: f32) {
    if let (true, Some(gait)) = (self.shown == Some(BuilderTab::Player), self.gait.borrow_mut().as_mut()) {
      gait.show(motion, dt);
      Player::pose(scene, gait);
    }
  }

  /// Swings the shuttle's landing gear on by `dt` (s), out if `down`, else in, if
  /// it's shown.
  fn swing_gear(&mut self, scene: &mut Scene, down: bool, dt: f64) {
    if let (true, Some(gear)) = (self.shown == Some(BuilderTab::Shuttle), self.gear.borrow_mut().as_mut()) {
      gear.step(down, None, dt);
      gear.animate(scene, dt);
    }
  }

  /// Has `tab`'s model in `scene` at `place` in place of the last one, or none.
  /// If it still has to load, the last one stays until it's there.
  fn update(&mut self, scene: &mut Scene, renderer: &Rc<RefCell<Renderer>>, place: Option<Isometry3<f64>>, tab: Option<BuilderTab>) {
    self.shelf.append(&mut self.arrived.borrow_mut());
    let wanted = place.zip(tab);
    if self.shown == wanted.map(|(_, tab)| tab) {
      return;
    }
    let ready = wanted.and_then(|(_, tab)| self.shelf.iter().position(|(t, _)| *t == tab));
    if wanted.is_none() || ready.is_some() {
      if let Some((last, group)) = self.shown.take().and_then(|last| Some((last, scene.take_group(Self::node(last))?))) {
        self.shelf.push((last, group));
      }
    }
    if let Some((place, tab)) = wanted {
      if let Some(i) = ready {
        let (_, group) = self.shelf.swap_remove(i);
        if let Err(err) = scene.add_group(group) {
          log!("Couldn't show", Self::node(tab), err);
          return;
        }
        if let Some(body) = scene.get_body_mut(Self::node(tab)) {
          body.set_position(place, false);
          body.set_linvel(Vector3::zeros(), false);
          body.set_angvel(Vector3::zeros(), false);
        }
        scene.sync_transforms();
        self.shown = Some(tab);
      } else if !self.asked.contains(&tab) {
        self.asked.push(tab);
        let (renderer, arrived) = (renderer.clone(), self.arrived.clone());
        let (player_gait, shuttle_gear) = (self.gait.clone(), self.gear.clone());
        wasm_bindgen_futures::spawn_local(async move {
          let renderer = renderer.borrow();
          let loaded = match tab {
            BuilderTab::Shuttle => Shuttle::new(&renderer).await.map(|(group, _, gear, _)| {
              *shuttle_gear.borrow_mut() = gear;
              group
            }),
            BuilderTab::Vehicle => Vehicle::group(&renderer).await,
            BuilderTab::Vegetation => Garden::group(&renderer).await,
            _ => Player::group(&renderer).await.map(|(group, gait)| {
              *player_gait.borrow_mut() = gait;
              group
            }),
          };
          drop(renderer);
          match loaded {
            Ok(group) => arrived.borrow_mut().push((tab, group)),
            Err(err) => log!("Couldn't load", Showcase::node(tab), err),
          }
        });
      }
    }
  }
}

/// Tears down the gameplay world (quadtree planet, shuttle, car, and player) and
/// rebuilds the builder [`PlanetPreview`] from `params` and `lod`.
///
/// Called when returning from gameplay or spawn choice via **Create**,
/// **Back**, **Load**, or **Main Menu**. With a `distance` (m), backing out of spawn
/// choice, the camera flies from its view out to there, turning about where the shuttle
/// hovered, as it does from the **Shuttle** tab (with the shuttle there, `shuttle`, if
/// it's loaded).
fn return_to_builder(
  scene: &mut Scene,
  viewport: &mut Viewport,
  phase: &mut WorldPhase,
  renderer: &Renderer,
  params: &world::PlanetParams,
  sky: &SkyParams,
  lod: LodParams,
  distance: Option<f64>,
  shuttle: bool,
) {
  // Where the camera looks at the planet from, to come back to the same view.
  let center = Point3::from(Planet::center());
  let (start, from) = (viewport.clone(), viewport.eye_position() - center);
  let previous = std::mem::replace(
    phase,
    WorldPhase::Builder {
      preview: None,
      launching: false,
      visit: None,
    },
  );
  if let WorldPhase::Playing { planet, .. } = previous {
    planet.remove_from_scene(scene);
  }
  let _ = scene.take_group(Shuttle::NODE);
  let _ = scene.take_group(Airfield::NODE);
  let _ = scene.take_group(Vehicle::NODE);
  let _ = scene.take_group(Player::NODE);
  configure_builder_camera(viewport);
  if let Some(distance) = distance {
    // Not quite over a pole, as the builder's drags stop short of them.
    let (around, elevation) = viewport.angles_of(-from);
    viewport.set_angles(around, elevation.clamp(-89.5f64.to_radians(), 89.5f64.to_radians()));
    viewport.set_distance(distance);
  }
  let mut preview = PlanetPreview::new(params, lod);
  let visit = distance.map(|_| Visit::back(&start, viewport, preview.planet(), sky, shuttle));
  if visit.is_some() {
    *viewport = start;
  }
  let focus = [viewport.eye_position().coords];
  preview.preload_water(scene, renderer, &focus);
  preview.preload_land(scene, renderer, &focus);
  *phase = WorldPhase::Builder { preview: Some(preview), launching: false, visit };
}

/// Collects world-space positions that require high-detail terrain sectors
/// (camera, player, shuttle and car).
fn focus_points(scene: &Scene, viewport: &Viewport) -> Vec<Vector3<f64>> {
  let mut pts = Vec::with_capacity(4);
  pts.push(viewport.eye_position().coords);
  let nodes = [Player::NODE, Shuttle::NODE, Vehicle::NODE];
  pts.extend(nodes.iter().filter_map(|node| scene.world_transform(node)).map(|t| t.isometry.translation.vector));
  pts
}

/// Marks the page as shown to someone driving or flying, or not: `tailwind.css` then
/// blurs only if the **Flight & Car Panels** are to.
fn show_piloting(on: bool) {
  if let Some(page) = web_sys::window().and_then(|w| w.document()).and_then(|d| d.document_element()) {
    let _ = page.class_list().toggle_with_force("piloting", on);
  }
}

/// The air that slows things: that of `sky`, which is what's seen.
fn environment_in(sky: &SkyParams) -> Environment {
  let air = sky.atmosphere();
  Environment::with_air(air.height as f64, air.scale_height() as f64)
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

  let (player_group, gait, shuttle_group, feelers, gear, surfaces, vehicle, airfield) = {
    let r = renderer.borrow();
    loading.step("Loading Player").await;
    let (player_group, gait) = Player::group(&r).await?;

    loading.step("Loading Shuttle").await;
    let (shuttle_group, feelers, gear, surfaces) = Shuttle::new(&r).await?;

    // The game goes on without the car if its model isn't there.
    loading.step("Loading Vehicle").await;
    let vehicle = Vehicle::group(&r).await.inspect_err(|err| log!("Couldn't load the car", err)).ok();
    let airfield = Airfield::load(&r).await?;
    (player_group, gait, shuttle_group, feelers, gear, surfaces, vehicle, airfield)
  };

  let player = Player::new(
    Player::NODE,
    Gravity::new(Planet::center(), Planet::RADIUS as f64),
  )
  .with_environment(environment_in(&sky))
  .with_gait(gait)
  .with_shuttle_start(player_group)
  .with_shuttle_feelers(feelers)
  .with_landing_gear(gear)
  .with_control_surfaces(surfaces)
  .with_vehicle(Vehicle::new(vehicle));

  {
    let mut rt = runtime.borrow_mut();
    let WorldRuntime {
      scene,
      viewport,
      phase,
    } = &mut *rt;
    scene.add_group(shuttle_group)?;
    spawn::hover_below_camera(scene, viewport, &planet, 0.);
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
      airfield,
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
/// Builder / main-menu preview or the 60 Hz fixed-timestep gameplay simulation.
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
  vehicle_panel: VehiclePanel,
  games: Rc<GameSaves>,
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
  /// Speed (m/s) a body moves at before its shadow needs drawing afresh each
  /// frame: under it, a frame-old shadow is off by under a centimetre.
  const MOVING: f64 = 0.5;

  let mut input = InputState::default();
  // Clouds left out around the camera while a spawn point is chosen (m).
  let mut clear_around = 0f64;
  // Where the airfield's planned for where the shuttle is now, or why it can't be, and
  // whether the land's been levelled for it.
  let mut planned: Option<Result<Isometry3<f64>, Unfit>> = None;
  let mut laid = false;
  // What was known of the land when it was planned ([`Planet::ground_version`]).
  let mut planned_on = None;
  // How far (rad) the shuttle's been turned while choosing where to land, and how far
  // out the World Builder's camera was before, to go back there.
  let mut spawn_turn = 0.;
  let mut planet_distance = 0.;
  // Whether the page is marked so (`show_piloting`).
  let mut piloting = false;
  let mut last_time_ms = fluid::now();
  let mut underfoot = Underfoot::default();
  let mut flight_watch = FlightWatch::default();
  let mut prompts = Prompts::default();
  let mut last_frame_ms = frame_time_ms();
  // While paused: frames drawn since, and what was drawn last.
  let mut paused_frames = 0u32;
  let mut drawn = ((0, 0), (false, false, false, false));
  let mut showcase = Showcase::default();
  let mut garden = Garden::default();
  let mut signs = Vec::new();
  // Looking at the car in the game, and the camera on its way there or back.
  let mut looking = false;
  // Where the camera was round the player before.
  let mut before_looking = Orbit::default();
  let mut glide: Option<Glide> = None;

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

      let quality = app_state.quality();
      r.fit(size, &quality);
      r.set_antialiased(quality.antialiased);
      rt.viewport.fit(size);
      // In the game the camera looks through the chosen lens; the World
      // Builder and the menu's backdrop through the wide one that frames the
      // whole planet.
      let in_game = app_state.mode() == AppMode::Game && app_state.world_ready();
      let aspect = size.0.max(1) as f64 / size.1.max(1) as f64;
      rt.viewport.set_fov(if in_game { Viewport::lens_fov(app_state.lens(), aspect) } else { Viewport::WIDE_FOV });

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
      // same view, when coming back from choosing). **Load** from a paused
      // game does too, and the builder launches the saved game's world.
      // **Main Menu** from a paused game does too, behind the menu.
      let loading_game = world_gen.launch_pending();
      let leaving = app_state.take_leave_request();
      if matches!(phase, WorldPhase::Playing { .. }) && (app_state.generating() || loading_game || leaving) {
        let choosing = !loading_game
          && !leaving
          && matches!(phase, WorldPhase::Playing { launch: Some(LaunchStage::ToSpawnView(_) | LaunchStage::ChoosingSpawn), .. });
        return_to_builder(scene, viewport, phase, &r, &world_gen.params(), &world_gen.sky(), app_state.quality().terrain.lod(), choosing.then_some(planet_distance), showcase.has(BuilderTab::Shuttle));
        world_gen.show_sky(None, None);
        app_state.discard_world();
        // A new scene: draw it (the paused game's frames don't count toward
        // halting), without the game's instruments.
        paused_frames = 0;
        flight_panel.show(None);
        vehicle_panel.show(None);
        if std::mem::take(&mut piloting) {
          show_piloting(false);
        }
        r.set_trajectory(Default::default());
      }

      // **Save** from the paused game (before a halted frame stops).
      if games.take_save_request() {
        if let WorldPhase::Playing { planet, player, airfield, launch: None, .. } = &*phase {
          let world = world_gen.last_world().or_else(|| world_gen.active_world()).unwrap_or_default();
          let saved_at = js_sys::Date::now();
          let game = GameSave::capture(scene, player, &world, &world_gen.params(), Planet::center(), planet.rotation(), saved_at)
            .map(|game| game.with_airfield(airfield, Planet::center()));
          if let Some(game) = game {
            let settings = Settings {
              lens: app_state.lens(),
              quality: app_state.quality(),
              units: app_state.units(),
              throttle_mode: player.flight().mode,
              path: flight_panel.shows_path(),
              marker: flight_panel.marker(),
              orbit_note: flight_panel.coach().note_open(),
              orbit_guide: flight_panel.coach().guiding(),
            };
            games.store(game.seen_from(viewport).with_settings(settings).under(&world_gen.sky()));
          }
        }
      }

      // Paused, or behind the main menu, nothing on screen changes once the
      // detail has settled and the clouds are in: the frame stops here, and
      // the canvas keeps showing the last one. A resize or a debug view
      // switched on or off draws again; with the Settings page open it keeps
      // drawing, to show what they change.
      let halted = !app_state.settings_open() && match &*phase {
        WorldPhase::Playing { launch: None, .. } => app_state.paused() || app_state.mode() != AppMode::Game,
        // A launch asked for from the menu (Load) is taken further down.
        WorldPhase::Builder { preview: Some(_), launching: false, visit: None } => {
          app_state.mode() == AppMode::Menu && !world_gen.launch_pending()
        }
        _ => false,
      };
      let views = (
        world_gen.show_wireframe(),
        world_gen.show_occlusion(),
        world_gen.show_grass_lod(),
        world_gen.show_collision(),
      );
      let queue = match &*phase {
        WorldPhase::Playing { planet, .. } => planet.build_queue(),
        WorldPhase::Builder { preview: Some(preview), .. } => preview.build_queue(),
        _ => (0, 0, 0),
      };
      let clouds_coming = quality.clouds.on() && world_gen.sky().cloud_layer().is_some() && !r.clouds_ready();
      // Builds still out with the workers. (Finished ones waiting in the cache
      // aren't: some are never wanted again, and the cache doesn't empty.)
      let settling = queue.0 > 0 || clouds_coming;
      if halted && !settling && paused_frames >= PAUSED_FRAMES && drawn == (size, views) {
        fps_counter.skip();
        return;
      }
      paused_frames = if halted { paused_frames.saturating_add(1) } else { 0 };
      drawn = (size, views);

      app_state.set_camera_away(matches!(phase, WorldPhase::Builder { visit: Some(_), .. }));

      // Debug wireframe overlay (top bar), in any mode.
      let wireframe = world_gen.show_wireframe();
      let occlusion = world_gen.show_occlusion();
      match phase {
        // While launching, the builder scene keeps rendering but stops updating.
        WorldPhase::Builder {
          launching: true, ..
        } => {}
        WorldPhase::Builder { preview, launching, visit } => {
          // The tab looked at away from the planet, if any: one flight
          // from wherever the camera is to there.
          let away = Some(app_state.tab()).filter(|tab| tab.visits() && app_state.generating());
          if away.is_some() && visit.is_none() {
            *visit = Some(Visit::new(viewport, preview.as_ref().map(|p| p.planet()), &world_gen.sky()));
          }
          let mut flying = false;
          signs.clear();
          if let Some(there) = visit.as_mut() {
            flying = there.update(viewport, away, frame_dt.clamp(0., MAX_FRAME_DT));
            if there.home() && away.is_none() {
              *visit = None;
            }
          }
          let shown = visit.as_mut().and_then(|v| v.shown(viewport.eye_position()));
          showcase.update(scene, &renderer, visit.as_ref().and_then(|v| v.place), shown);
          showcase.paint(scene, world_gen.paint());
          showcase.animate(scene, world_gen.motion(), frame_dt.clamp(0., MAX_FRAME_DT) as f32);
          showcase.swing_gear(scene, world_gen.gear_down(), frame_dt.clamp(0., MAX_FRAME_DT));
          // The grass plots, and the camera going from one to another.
          let garden_place = visit.as_ref().and_then(|v| v.place).filter(|_| showcase.shown == Some(BuilderTab::Vegetation));
          let turn = preview.as_ref().map_or(UnitQuaternion::identity(), |p| p.planet().rotation());
          garden.update(scene, &r, garden_place, turn, &world_gen.params().terrain, world_gen.plot());
          if let (Some(place), Some(BuilderTab::Vegetation)) = (garden_place, away) {
            if !flying {
              garden.look(viewport, place, world_gen.plot(), frame_dt.clamp(0., MAX_FRAME_DT));
            }
            signs = garden.signs(viewport, place, |m| app_state.units().away(m));
          }
          // The camera steers itself in flight.
          let ((dx, dy), zoom) = world_gen.take_preview_orbit();
          if !flying && (dx != 0. || dy != 0.) {
            viewport.orbit_by(dx as f64, dy as f64);
          }
          if !flying && zoom != 0. {
            viewport.zoom_log(zoom as f64);
          }
          // No closer than the spawn view: its height over the shuttle,
          // which hovers over the highest mountains the Strength allows. So
          // launching, or going to the shuttle or the player, never zooms out.
          if let (false, None, Some(preview)) = (flying, visit.as_ref(), preview.as_ref()) {
            viewport.keep_above(spawn::builder_closest(preview.planet()));
          }
          // The planet keeps the detail of the view to come back to, from
          // the moon; by the shuttle or player, it's detailed around them.
          planet_eye = match visit {
            Some(there) if there.by_moon() => there.planet_view.eye_position(),
            _ => viewport.eye_position(),
          };

          if let Some(preview) = preview.as_mut() {
            // The builder shows land and water together (water can be
            // hidden); behind the menu, the current world renders in full.
            let creating = app_state.mode() == AppMode::Create;
            // A climate map covers the sea too, so the water hides while it's up.
            let view = if app_state.generating() {
              world_gen.ground_view()
            } else {
              GroundView::Biomes
            };
            let climate_map = matches!(view, GroundView::Temperature | GroundView::Rain | GroundView::Clouds);
            let show_water = !creating || !(world_gen.hide_water_in_terrain() || climate_map);
            preview.set_water_visible(scene, show_water);
            preview.set_terrain_visible(scene, !creating || !world_gen.hide_land());
            let params = world_gen.params();
            preview.sync(&params, view);
            preview.set_lod(app_state.quality().terrain.lod());
            preview.set_grass_reach(app_state.quality().grass_reach());
            // Land detail follows the orbit camera.
            let started = fluid::now();
            preview.update(scene, &r, &[planet_eye.coords]);
            sample.lod_ms = fluid::now() - started;
            occluder = Some(preview.occluder());
            (sample.in_flight, sample.ready, sample.workers) = preview.build_queue();
          }

          // The real Earth has to be here to launch into: a launch waits for it, unless
          // it can't be had.
          let earth = preview.as_ref().and_then(|_| Planet::fetch_earth(&world_gen.params().terrain));
          if matches!(earth, Some(Err(_))) && world_gen.take_launch_request() {
            games.take_restore();
          }
          let waiting = earth.is_some();
          world_gen.show_earth_status(earth);
          if !waiting && world_gen.take_launch_request() {
            // From the World Builder, a new game; else a saved one, put back.
            if !games.restoring() {
              games.new_game();
            }
            // The game brings its own shuttle and player, and spawns below the
            // planet view.
            showcase.update(scene, &renderer, None, None);
            if let Some(there) = visit.take() {
              *viewport = there.planet_view;
            }
            *launching = true;
            (planned, planned_on, laid, spawn_turn) = (None, None, false, 0.);
            planet_distance = viewport.distance();
            trigger_launch = true;
          }
        }
        // Launching: the simulation waits; detail follows the camera.
        WorldPhase::Playing {
          planet,
          player,
          airfield,
          launch: launch @ Some(_),
          ..
        } => {
          let mut next = None;
          let mut restored = false;
          match launch.as_mut() {
            Some(LaunchStage::ToSpawnView(flight)) => {
              if games.restoring_to().is_some_and(|dir| !planet.ground_known(planet.rotation() * dir, spawn::AIRFIELD_REACH)) {
                // Its land's still to come.
              } else if let Some(save) = games.take_restore() {
                // A saved game: straight down to where it was.
                let end = spawn::restore(scene, viewport, planet, player, airfield, &save);
                world_gen.show_sky(save.sky_time(), Some(save.air_height(world_gen.air_set())));
                *player.environment_mut() = environment_in(&world_gen.sky());
                if let Some(settings) = save.settings {
                  app_state.set_lens(settings.lens);
                  app_state.set_quality(settings.quality.offered());
                  app_state.set_units(settings.units);
                  player.flight_mut().mode = settings.throttle_mode;
                  flight_panel.show_path(settings.path);
                  flight_panel.show_marker(settings.marker);
                  flight_panel.coach().set(settings.orbit_note, settings.orbit_guide);
                }
                let flight = ViewportFlight::new(
                  viewport.clone(),
                  end,
                  Planet::center().into(),
                  Planet::RADIUS as f64,
                  ARRIVAL_SECONDS,
                );
                next = Some(Some(LaunchStage::Landing(flight)));
                restored = true;
              } else {
                flight.advance(frame_dt.clamp(0., MAX_FRAME_DT));
                flight.apply(viewport);
                if spawn::land_changed(scene, planet, &mut planned_on) {
                  planned = None;
                }
                let site = *planned.get_or_insert_with(|| spawn::plan_airfield(scene, planet, airfield, spawn_turn != 0.));
                app_state.block_spawn(site.err());
                if flight.done() {
                  next = Some(Some(LaunchStage::ChoosingSpawn));
                }
              }
            }
            Some(LaunchStage::ChoosingSpawn) => {
              // As in the builder; the shuttle comes along, till the runway's placed.
              let ((dx, dy), zoom) = world_gen.take_preview_orbit();
              let turning = input.is_held("KeyR");
              if (dx != 0. || dy != 0. || turning) && !app_state.runway_placed() {
                viewport.orbit_by(dx as f64, dy as f64);
                if turning {
                  let way = if input.shift() { -1. } else { 1. };
                  spawn_turn += way * spawn::TURN_RATE * frame_dt.clamp(0., MAX_FRAME_DT);
                }
                spawn::hover_below_camera(scene, viewport, planet, spawn_turn);
                planned = None;
              }
              // Taken up again to be moved, or the land turns out otherwise.
              if spawn::land_changed(scene, planet, &mut planned_on) || laid && !app_state.runway_placed() {
                (planned, laid) = (None, false);
              }
              let site = *planned.get_or_insert_with(|| spawn::plan_airfield(scene, planet, airfield, spawn_turn != 0.));
              app_state.block_spawn(site.err());
              if let (Ok(at), true, false) = (site, app_state.runway_placed(), laid) {
                spawn::lay_airfield(scene, planet, airfield, at);
                laid = true;
              }
              if zoom != 0. {
                viewport.zoom_log(zoom as f64);
              }
              // As close as in the builder: the game's closest zoom on the
              // shuttle, over the highest mountains.
              viewport.keep_above(spawn::closest_view(planet));
              let confirmed = app_state.take_spawn_confirm();
              if confirmed && app_state.spawn_blocked().is_some() {
                // Dragged off good land just as it was confirmed.
                app_state.begin_spawn_choice();
              } else if confirmed {
                // Physics starts once the camera lands.
                let end = spawn::set_down(scene, viewport, planet, player, airfield, app_state.spawn_place());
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
          planet.set_lod(app_state.quality().terrain.lod());
          planet.set_grass_reach(app_state.quality().grass_reach());
          planet.update(scene, &r, &focus);
          sample.lod_ms = fluid::now() - started;
          occluder = Some(planet.occluder());
          (sample.in_flight, sample.ready, sample.workers) = planet.build_queue();
          if let Some(stage) = next {
            match launch.take() {
              Some(LaunchStage::ToSpawnView(flight)) if !restored => {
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
          airfield,
          accumulator,
          launch: None,
        } => {
          // The builder's controls are for looking at the car, too.
          let ((dx, dy), zoom) = world_gen.take_preview_orbit();
          // The menu (main or paused) halts simulation while the world stays rendered behind it.
          let paused = app_state.paused() || app_state.mode() != AppMode::Game;
          if !paused && !looking && glide.is_none() && player.scroll_view(viewport, input.wheel()) {
            input.take_wheel();
          }
          viewport.update(&input, paused || looking);
          if looking && !paused {
            viewport.orbit_by(dx as f64, dy as f64);
            viewport.zoom_log(zoom as f64);
          }
          // Cmd or Ctrl + scroll changes the lens, as the Settings' Field of View does.
          if !paused && !looking && input.lens() != 0. {
            app_state.zoom_lens(input.lens() as f64);
          }
          let camera_moved = input.mouse_delta() != (0, 0);
          // Detail keeps settling while paused: otherwise pausing right after
          // landing freezes the spawn view's wide patch of fine triangles.
          let focus = focus_points(scene, viewport);
          let started = fluid::now();
          planet.set_lod(app_state.quality().terrain.lod());
          planet.set_grass_reach(app_state.quality().grass_reach());
          planet.update(scene, &r, &focus);
          sample.lod_ms = fluid::now() - started;
          if paused {
            *accumulator = 0.;
          } else {
            let sim_started = fluid::now();

            *accumulator = (*accumulator + frame_dt.clamp(0., MAX_FRAME_DT))
              .min(FIXED_DT * MAX_STEPS_PER_FRAME as f64);
            input.keep_for_steps(*accumulator >= FIXED_DT);
            while *accumulator >= FIXED_DT {
              // L draws the predicted path, or stops.
              if input.just_pressed("KeyL") {
                flight_panel.toggle_path();
              }
              // M goes through the ways to point the airfield out.
              if player.in_shuttle() && input.just_pressed("KeyM") {
                flight_panel.show_marker(flight_panel.marker().next());
              }
              // N opens the note on reaching orbit, B the guide there.
              if player.in_shuttle() && input.just_pressed("KeyN") {
                flight_panel.coach().toggle_note();
              }
              if player.in_shuttle() && input.just_pressed("KeyB") {
                flight_panel.coach().toggle_guide();
              }
              // G customizes the car if that's what's looked at, or goes back.
              if input.just_pressed("KeyG") && (app_state.car_view() || player.aimed() == Some(Craft::Vehicle) && !player.overturned(scene)) {
                app_state.set_car_view(!app_state.car_view());
              }
              // The keys do nothing meanwhile.
              let keys = if app_state.car_view() { &InputState::default() } else { &input };
              player.set_by_door(airfield.door_offered(scene, player.active_node()).map(|_| airfield.door_open()));
              if keys.just_pressed("KeyE") && player.usable(scene) == Some(Use::Door) {
                airfield.set_door(!airfield.door_open());
              }
              player.update(scene, viewport, keys, FIXED_DT);
              airfield.work_door(scene, FIXED_DT);
              if let Some(shuttle) = scene.get_body(Shuttle::NODE) {
                player.flight_mut().pumps = airfield.serves(*shuttle.translation());
              }
              // Nothing on foot (or parked) falls through ground still loading.
              if !player.in_shuttle() {
                planet.hold_until_ground_loaded(scene, Player::NODE);
                planet.hold_until_ground_loaded(scene, Shuttle::NODE);
              }
              planet.hold_until_ground_loaded(scene, Vehicle::NODE);
              scene.physics();
              planet.rescue_underground(scene, Player::NODE, Player::HEIGHT / 2. + 0.1);
              planet.rescue_underground(scene, Shuttle::NODE, Shuttle::RIDE_HEIGHT + 1.);
              planet.rescue_underground(scene, Vehicle::NODE, Vehicle::HEIGHT + 0.5);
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
            let (node, craft) = if app_state.car_view() {
              (Vehicle::NODE, Some(Craft::Vehicle))
            } else {
              (player.camera_target_node(), player.riding())
            };
            if app_state.car_view() != looking {
              looking = !looking;
              // Out to all of the car, never in; and back to just as it was.
              let mut from = Orbit::of(viewport);
              let to = if looking {
                if player.first_person() {
                  from.distance = 0.;
                }
                before_looking = from;
                Orbit { distance: from.distance.max(Glide::CAR_DISTANCE), ..from }
              } else {
                before_looking
              };
              glide = Some(Glide::start(viewport, craft, from, to));
            }
            spawn::follow_node(viewport, scene, node);
            // Back into the player's eyes, if that's where it was.
            if let Some(eye) = player.eye(scene, viewport).filter(|_| glide.is_some() && !looking) {
              viewport.follow(eye.coords, viewport.up_axis());
            }
            if glide.as_mut().is_some_and(|glide| !glide.update(viewport, frame_dt.clamp(0., MAX_FRAME_DT))) {
              glide = None;
            }
            player.steer_camera(scene, viewport, camera_moved || looking, frame_dt.clamp(0., MAX_FRAME_DT));
            if looking {
              // The player, beside the car, doesn't get in the way of it.
              viewport.resolve_collision(scene, &[Vehicle::NODE, Player::NODE], None);
            } else if glide.is_some() {
              viewport.resolve_collision(scene, &[Player::NODE], Some(Vehicle::NODE));
            } else {
              player.place_camera(scene, viewport, frame_dt.clamp(0., MAX_FRAME_DT));
            }
            player.show_body(scene, viewport);
            player.paint_vehicle(scene, world_gen.paint());
          }
          let offer = app_state.mode() == AppMode::Game && !app_state.car_view() && !looking && glide.is_none();
          let door = airfield.door_offered(scene, player.active_node()).map(|at| (at, airfield.door_open()));
          let mut signs = prompts.update(player, scene, viewport, offer, door, frame_dt.clamp(0., MAX_FRAME_DT));
          if app_state.mode() == AppMode::Game && player.in_shuttle() && flight_panel.marker() != Marker::Off {
            signs.extend(airfield.signs(viewport, app_state.units()));
          }
          r.set_signs(signs);
          // The throttle mode, from the panel's toggle (T switches it too).
          if let Some(asked) = flight_panel.take_asked_mode() {
            player.flight_mut().mode = asked;
          }
          // The attitude hold mode, from the panel's control (H cycles it).
          if let Some(asked) = flight_panel.take_asked_attitude() {
            player.flight_mut().set_attitude(asked);
          }
          if let Some(on) = flight_panel.take_asked_lights() {
            player.flight_mut().lights = on;
          }
          // The pilot's instruments and the predicted path.
          let watch_started = fluid::now();
          let sea = Planet::RADIUS as f64;
          let ground = |dir: Vector3<f64>| planet.surface_radius(dir).max(sea);
          let watched = (!paused).then_some(frame_dt.clamp(0., MAX_FRAME_DT));
          let (reading, lines) =
            flight_watch.update(player, scene, planet.rotation() * Vector3::y(), planet.max_relief() as f64, ground, watched.unwrap_or(0.));
          if let Some(dt) = watched {
            flight_panel.coach().update(reading.as_ref(), dt);
          }
          flight_panel.show(reading.filter(|_| app_state.mode() == AppMode::Game));
          if let Some(setup) = vehicle_panel.take_asked() {
            player.set_up_vehicle(setup);
          }
          vehicle_panel.show(player.drive(scene, planet.rotation() * Vector3::y()));
          let now = !paused && player.riding().is_some();
          if std::mem::replace(&mut piloting, now) != now {
            show_piloting(now);
          }
          let mut lines = if flight_panel.shows_path() { lines } else { Default::default() };
          if app_state.mode() == AppMode::Game && player.in_shuttle() {
            if let Some(pose) = player.shuttle_pose(scene) {
              let guide = airfield.guide(planet, flight_panel.marker(), player.surroundings().1.top, &pose, viewport.eye_position().coords);
              lines.lines.extend(guide.lines);
              lines.arrows.extend(guide.arrows);
            }
          }
          r.set_trajectory(lines);
          sample.sim_ms += fluid::now() - watch_started;
        }
      }

      // Instruments only while flying.
      if !matches!(&*phase, WorldPhase::Playing { launch: None, .. }) {
        flight_panel.show(None);
        vehicle_panel.show(None);
        flight_panel.coach().update(None, 0.);
        r.set_trajectory(Default::default());
        r.set_signs(std::mem::take(&mut signs));
      }
      r.set_underwater(match &*phase {
        WorldPhase::Playing { planet, .. } => planet.sea_around(viewport.eye_position(), fluid::now() / 1000.),
        _ => None,
      });
      r.set_wireframe(wireframe);
      r.set_occlusion_view(occlusion);
      r.set_collision_view(world_gen.show_collision(), Player::legs(scene));
      r.set_grass_lod_view(world_gen.show_grass_lod());
      // Playing: the planet's occluder and queue (set in the match arms above
      // for the builder and launch).
      if let WorldPhase::Playing { planet, .. } = &*phase {
        occluder = Some(planet.occluder());
        (sample.in_flight, sample.ready, sample.workers) = planet.build_queue();
      }
      r.set_occluder(occluder);
      // Shadows reach farther the higher the camera: 1.5 km at most on the ground, the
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
        (quality.shadows.distance + 2.0 * altitude).min(400_000.0) as f32,
      );
      // The shuttle, the car and the player, while they move: their shadows can't
      // come from a map kept from last frame.
      let moving = [(Shuttle::NODE, Shuttle::LENGTH * 0.55), (Vehicle::NODE, Vehicle::REACH * 1.2), (Player::NODE, 1.5)]
        .into_iter()
        .filter_map(|(node, radius)| {
          let body = scene.get_body(node)?;
          (body.linvel().norm() > MOVING || body.angvel().norm() > 0.05).then(|| (*body.translation(), radius as f32))
        })
        .collect();
      r.set_moving_casters(moving);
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
      r.set_room(match &*phase {
        WorldPhase::Playing { airfield, .. } => airfield.room(),
        WorldPhase::Builder { .. } => None,
      });
      // Only worth it with something near: the player, or the ground itself.
      r.set_contact_shading(
        quality.occlusion && (matches!(&*phase, WorldPhase::Playing { .. }) || altitude < 300.),
      );
      r.set_grass_quality(quality.grass);
      r.set_shadow_quality(quality.shadows);
      let night = if matches!(&*phase, WorldPhase::Builder { .. }) { BUILDER_NIGHT } else { 1. };
      apply_sky(&sky, night, turn, viewport, scene, &mut r);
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
      let map_up = app_state.generating()
        && matches!(world_gen.ground_view(), GroundView::Temperature | GroundView::Rain | GroundView::Clouds);
      let hidden = app_state.mode() == AppMode::Create && (world_gen.hide_clouds() || map_up);
      let clouds = sky.cloud_layer().filter(|_| quality.clouds.on() && !hidden);
      r.set_clouds(clouds, clear_around as f32);
      r.set_cloud_quality(quality.clouds);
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

#[cfg(test)]
mod tests {
  use super::*;

  /// A visit over a planet of radius 6400 at the origin, the planet view
  /// 2000 m above the spot, the moon far off at `moon`.
  fn visit(moon: Point3<f64>) -> (Visit, Viewport) {
    let mut planet_view = Viewport::for_tests();
    planet_view.set_look_at(Point3::new(0., 6400. + 2000., 0.), Point3::origin(), Vector3::z());
    let mut moon_view = Viewport::for_tests();
    moon_view.set_look_at(moon + Vector3::new(0., 0., 3000.), moon, Vector3::y());
    let place = Some(Isometry3::from_parts(Vector3::new(0., 6450., 0.).into(), UnitQuaternion::face_towards(&-Vector3::z(), &Vector3::y())));
    (Visit { planet_view: planet_view.clone(), place, at: None, flight: None, aim: None, showing: None, pace: 1., moon_view, moon }, planet_view)
  }

  /// Flies `visit` toward `want` until it lands (or 30 s), returning the seconds taken.
  fn fly(visit: &mut Visit, view: &mut Viewport, want: Option<BuilderTab>) -> f64 {
    let mut seconds = 0.;
    while seconds < 30. {
      seconds += 0.05;
      if !visit.update(view, want, 0.05) && visit.at == want {
        break;
      }
    }
    seconds
  }

  #[test]
  fn each_tab_change_is_one_flight_and_lands_there() {
    // The moon above the spot's horizon, and below it.
    for moon in [Point3::new(0., 300_000., 50_000.), Point3::new(0., -300_000., 50_000.)] {
    let (mut visit, mut view) = visit(moon);
    for want in [Some(BuilderTab::Shuttle), Some(BuilderTab::Player), Some(BuilderTab::Vehicle), Some(BuilderTab::Vegetation), Some(BuilderTab::Moon), Some(BuilderTab::Shuttle), None, Some(BuilderTab::Moon), None] {
      let seconds = fly(&mut visit, &mut view, want);
      assert!(seconds < 29., "{want:?} never lands");
      assert_eq!(visit.at, want);
      let looked_at = match want {
        Some(BuilderTab::Moon) => moon,
        None => Point3::origin(),
        _ => Point3::new(0., 6450., 0.),
      };
      let off = view.forward().angle(&(looked_at - view.eye_position()));
      assert!(off < 0.01, "{want:?}: looks {off} rad off");
      // The craft from behind, a little above, the player level, and the grass from the top.
      let down = view.forward().angle(&-Vector3::y()).to_degrees();
      let expected = match want {
        Some(BuilderTab::Shuttle | BuilderTab::Vehicle) => 70.0..80.,
        Some(BuilderTab::Player) => 89.0..91.,
        Some(BuilderTab::Vegetation) => 0.0..2.,
        _ => 0.0..180.,
      };
      assert!(expected.contains(&down), "{want:?}: {down}° from straight down");
    }
    }
  }

  #[test]
  fn the_moon_and_the_shuttle_or_player_go_by_the_planet_view_without_stopping() {
    for moon in [Point3::new(0., 300_000., 50_000.), Point3::new(0., -300_000., 50_000.)] {
      let (mut visit, mut view) = visit(moon);
      let planet_eye = view.eye_position();
      for (start, want) in [(Some(BuilderTab::Shuttle), Some(BuilderTab::Moon)), (Some(BuilderTab::Moon), Some(BuilderTab::Player))] {
        fly(&mut visit, &mut view, start);
        let (mut by, mut seconds) = (false, 0.);
        while visit.update(&mut view, want, 0.05) {
          by |= (view.eye_position() - planet_eye).norm() < 1.;
          seconds += 0.05;
          assert!(seconds < 29., "{want:?} never lands");
        }
        assert!(by, "{start:?} to {want:?} doesn't go by the planet view");
        assert_eq!(visit.at, want);
      }
    }
  }

  #[test]
  fn changing_tabs_midway_still_lands() {
    for moon in [Point3::new(0., 300_000., 50_000.), Point3::new(0., -300_000., 50_000.)] {
      let (mut midway, mut view) = visit(moon);
      // Partway to each, then on to the next.
      for (want, after) in [(Some(BuilderTab::Moon), 2.), (Some(BuilderTab::Shuttle), 1.), (None, 0.5), (Some(BuilderTab::Player), 0.7), (Some(BuilderTab::Moon), 3.)] {
        let mut seconds = 0.;
        while seconds < after {
          midway.update(&mut view, want, 0.05);
          seconds += 0.05;
        }
      }
      for want in [Some(BuilderTab::Shuttle), None] {
        assert!(fly(&mut midway, &mut view, want) < 29., "{want:?} never lands");
        assert_eq!(midway.at, want);
      }
      // Whenever it's changed, and between whichever, it never goes under the ground.
      let tabs = [None, Some(BuilderTab::Moon), Some(BuilderTab::Shuttle), Some(BuilderTab::Player)];
      for (start, first, then) in (0..64).map(|i| (tabs[i / 16], tabs[i / 4 % 4], tabs[i % 4])) {
        for after in (1..30).map(|i| i as f64 * 0.3) {
          let (mut visit, mut view) = visit(moon);
          fly(&mut visit, &mut view, start);
          let mut seconds = 0.;
          while seconds < 20. {
            visit.update(&mut view, if seconds < after { first } else { then }, 0.05);
            seconds += 0.05;
            let height = view.eye_position().coords.norm() - 6400.;
            assert!(height > 45., "{height} m up, {seconds} s from {start:?} to {first:?}, then after {after} s to {then:?}");
          }
        }
      }
    }
  }

  #[test]
  fn one_model_shows_at_a_time_and_never_the_shuttle_from_inside() {
    let (mut visit, mut view) = visit(Point3::new(0., 300_000., 50_000.));
    let away = |view: &Viewport| (view.eye_position() - Point3::new(0., 6450., 0.)).norm();
    let (shuttle, car, player) = (Some(BuilderTab::Shuttle), Some(BuilderTab::Vehicle), Some(BuilderTab::Player));
    assert_eq!(visit.shown(view.eye_position()), None);
    for (from, to) in [(None, shuttle), (shuttle, player), (player, car), (car, shuttle), (shuttle, car), (car, player), (player, shuttle)] {
      let mut going = true;
      while going {
        going = visit.update(&mut view, to, 0.05);
        // The shuttle, too, as soon as there's room for it.
        let expected = if to == shuttle && going && away(&view) < Shuttle::LENGTH * 0.75 { from } else { to };
        assert_eq!(visit.shown(view.eye_position()), expected, "{from:?} to {to:?}, {} m away", away(&view));
      }
    }
    // Turning back to the shuttle midway to the player.
    while away(&view) > 15. {
      visit.update(&mut view, player, 0.05);
      assert_eq!(visit.shown(view.eye_position()), player);
    }
    while visit.update(&mut view, shuttle, 0.05) {
      let shown = visit.shown(view.eye_position());
      assert_eq!(shown, if away(&view) < Shuttle::LENGTH * 0.75 { player } else { shuttle });
    }
    // Back to the planet it stays, then goes.
    visit.update(&mut view, None, 0.05);
    assert_eq!(visit.shown(view.eye_position()), shuttle);
    fly(&mut visit, &mut view, None);
    assert_eq!(visit.shown(view.eye_position()), None);
  }

  #[test]
  fn an_orbit_flight_turns_about_its_pivot() {
    // From straight above the shuttle, 180 m off, round behind it, 35 m off.
    let mut start = Viewport::for_tests();
    start.set_look_at(Point3::new(0., 180., 0.), Point3::origin(), Vector3::z());
    let mut end = start.clone();
    let head = Point3::new(0., 0.8, 0.);
    end.set_look_at(head + Vector3::new(0., 0.31, 0.95).normalize() * 35., head, Vector3::y());
    let mut flight = OrbitFlight::new(&start, Point3::origin(), &end, head, 1.5);
    let mut view = start.clone();
    for step in 1..=15 {
      flight.elapsed = 0.1 * step as f64;
      flight.apply(&mut view);
      // What it turns about stays where it looks, all the way.
      let pivot = view.target_position();
      assert!(pivot.y >= -1e-9 && pivot.y <= 0.8 + 1e-9, "pivot {pivot:?}");
      let distance = (view.eye_position() - pivot).norm();
      assert!((35. - 1e-6..=180. + 1e-6).contains(&distance), "distance {distance}");
    }
    assert!((view.eye_position() - end.eye_position()).norm() < 1e-6, "arrives");
    // Halfway in time, halfway on a log scale.
    flight.elapsed = 0.75;
    flight.apply(&mut view);
    let distance = (view.eye_position() - view.target_position()).norm();
    assert!((distance - (180f64 * 35.).sqrt()).abs() < 1e-6, "{distance}");
  }
}
