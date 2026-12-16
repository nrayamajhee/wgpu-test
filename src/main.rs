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
//! - [`input`] — [`EventQueue`] and [`InputState`] carrying scene input
//!   (see [Data flow](#data-flow)).
//! - [`lights`] — sun, point and ambient lights, attached to scene nodes.
//! - [`world`] — world environment builders ([`Planet`], [`Backdrop`](world::Backdrop)).
//! - [`game`] — [`Player`] capsule and [`Shuttle`].
//! - [`ui`] — DOM overlays ([`PauseMenu`]) and shared [`AppState`].
//! - [`utils`] — small helpers.
//!
//! ## Data flow
//!
//! ```text
//! browser events ──► EventQueue ──(drained per frame)──► InputState
//!                                                           │
//!   run_loop: Viewport::update, Player::update, physics ◄───┘ ──► render
//!
//! UI (fluid) / browser ──► AppState (paused, fullscreen, size)
//!                              │ read every frame
//!   run_loop: Renderer::fit, Viewport::fit, pause gating ◄──┘
//! ```
//!
//! [`async_main`] fully configures the renderer, viewport and scene first.
//! The UI only writes to [`AppState`] and never touches the renderer; the
//! frame loop owns the renderer, scene, viewport and input state.
//!
//! ## Frame loop
//!
//! See [`run_loop`]: apply queued events → apply [`AppState`] (resize the
//! renderer and camera) →
//! (if not paused) orbit/zoom, update the [`Player`], step physics, follow
//! the player → render.

// Content constructors like `Planet::new` intentionally return a `Group`.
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
use renderer::{Renderer, Viewport};
use scene::Scene;
use ui::{AppState, PauseMenu};
use world::Planet;

use fluid::{on_animation_frame, Context};
use gloo_console::log;
use gloo_utils::body;
use wasm_bindgen::prelude::*;

use std::rc::Rc;

/// Wasm entry point: spawns [`async_main`] on the browser event loop and logs any error.
fn main() {
  wasm_bindgen_futures::spawn_local(async move {
    async_main().await.unwrap_or_else(|err| {
      log!("Couldn't spawn async main", err);
    })
  })
}

/// Builds and configures everything, mounts the canvas and UI, then starts
/// [`run_loop`].
///
/// # Errors
/// Fails if WebGPU is unavailable, an asset fails to load, or DOM insertion fails.
async fn async_main() -> Result<(), JsValue> {
  // Configure
  let renderer = Renderer::new().await?;

  let mut viewport = Viewport::new(renderer.canvas());
  viewport.set_min_distance(0.5);
  viewport.set_max_distance(Planet::RADIUS);

  let mut scene = Scene::new();
  scene.add_group(Planet::new(&renderer).await?)?;
  scene.add_group(Player::group(&renderer).await?)?;
  scene.add_group(Shuttle::new(&renderer).await?)?;
  let player = Player::new(Player::NODE, Planet::CENTER.into());

  let events = EventQueue::new();
  events.register();

  // Mount UI
  let ctx = Context::new();
  let app_state = Rc::new(AppState::new(&ctx, renderer.canvas().clone()));
  let pause_menu = PauseMenu::new(&ctx, &app_state)?;
  body().append_child(renderer.canvas())?;
  body().append_child(&pause_menu)?;

  // Run
  run_loop(scene, player, viewport, events, renderer, app_state);
  Ok(())
}

/// Starts the per-frame loop, which owns the `renderer`, `scene`, `player`,
/// `viewport` and input.
///
/// Each frame: drain `events` into [`InputState`], apply [`AppState`] (the
/// renderer and camera resize when its size changed), and render. While not paused, also orbit/zoom the camera, update
/// the [`Player`], step physics and follow the player.
///
/// Input is applied even while paused, so keys released during the pause
/// aren't stuck down afterwards.
fn run_loop(
  mut scene: Scene,
  mut player: Player,
  mut viewport: Viewport,
  events: EventQueue,
  mut renderer: Renderer,
  app_state: Rc<AppState>,
) {
  let mut input = InputState::default();
  on_animation_frame(
    move |_| {
      input.apply(events.drain());
      let paused = app_state.paused();
      let size = app_state.size();
      renderer.fit(size);
      viewport.fit(size);
      viewport.update(&input, paused);
      if !paused {
        player.update(&mut scene, &viewport, &input);
        scene.physics();
        scene.sync_transforms();
        let active = player.active_node();
        if let Some(target) = scene.world_transform(active) {
          viewport.follow(target.isometry);
        }
        viewport.resolve_collision(&scene, Some(active));
      }
      renderer.render(&scene, &viewport);
    },
    None,
  );
}
