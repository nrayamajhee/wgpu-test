//! Web Worker binary that runs heavy planet generation off the main thread:
//! leaf patch geometry, grass tile scatter, ground color and usual-clouds maps,
//! and the World Builder's albedo texture (see `src/world/planet/jobs.rs`).
//!
//! It compiles the app's modules except `spawn` and only invokes
//! [`world::run_leaf_worker`], so most items are unused in this target.
#![allow(dead_code, unused_imports, unused_variables, unused_mut)]

mod game;
mod input;
mod lights;
mod renderer;
mod scene;
mod ui;
mod utils;
mod world;

/// Starts the worker's message loop.
fn main() {
  world::run_leaf_worker();
}
