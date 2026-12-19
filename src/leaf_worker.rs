//! Web Worker that builds planet leaf patches off the main thread (see
//! `world/planet/jobs.rs`). It compiles the same modules as the app but only
//! runs the patch builder, so most of them are unused here.
#![allow(dead_code, unused_imports, unused_variables, unused_mut)]

mod game;
mod input;
mod lights;
mod renderer;
mod scene;
mod ui;
mod utils;
mod world;

fn main() {
  world::run_leaf_worker();
}
