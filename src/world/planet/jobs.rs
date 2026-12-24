//! Off-thread planet generation on Web Workers: leaf patch geometry, grass tile
//! scatter, planet color and usual-clouds maps, and the World Builder's albedo
//! noise texture.
//!
//! Sampling the terrain is the expensive part of refining the quadtree, so it
//! runs off the main thread: the `leaf-worker` binary (a Trunk worker target)
//! is started once per spare core. Each worker holds the latest samplers per
//! layer slot (`0` = land, `1` = water) sent via [`super::SamplerSpec`], runs:
//!
//! - [`super::LeafJob`] builds, posting back GPU-ready [`super::PackedLeaf`]
//!   typed arrays,
//! - [`super::grass::GrassJob`] scatters, posting back [`super::grass::GrassTile`]
//!   buffers,
//! - [`super::color_map`] strips and usual-clouds maps, and
//! - [`super::albedo_pixels`] textures for the World Builder.
//!
//! **Scheduling.** The main thread sends the nearest wanted leaf and grass
//! builds first, keeping at most [`PER_WORKER`] combined leaf/grass builds in
//! flight per worker. Each worker queues all tasks and runs the lowest-priority
//! value next, one per JS task via a `MessageChannel`, so a `cancel` (leaf
//! builds only) or a new `spec` is seen between tasks: albedo and usual-clouds
//! jobs run first (`-∞`), then leaf/grass jobs by distance, then color-map
//! strips (`+∞`).
//!
//! **The real Earth's tiles.** Workers fetch and decode them for the main thread
//! (`fetch`), which keeps them and gives each worker copies of those its builds take
//! (`tile`) just before them, and takes them away again (`forget`). It chooses who
//! builds what with that in mind, and knows what each has. The coarsest level goes to
//! every worker for good.
//!
//! Messages are tagged with the layer's sampler tag, so results for a replaced
//! sampler are dropped. Off wasm (tests) there are no workers and layers build
//! inline.

#[cfg(not(target_arch = "wasm32"))]
use std::rc::Rc;

#[cfg(not(target_arch = "wasm32"))]
use super::{
  grass::{GrassJob, GrassTile},
  LeafJob, NoiseParams, PackedLeaf, SamplerSpec, TileId,
};

#[cfg(target_arch = "wasm32")]
pub use wasm::run_leaf_worker;
#[cfg(target_arch = "wasm32")]
pub use wasm::worker_memory;
#[cfg(target_arch = "wasm32")]
pub(super) use wasm::LeafWorkers;

/// Most leaf and grass builds in flight per worker: deep enough that a worker
/// never idles between frames (a frame is ~16 ms, a build under 1 ms), short
/// enough that newly wanted nearer patches don't wait long behind old ones.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
const PER_WORKER: usize = 8;

/// Stub worker pool off wasm32; layers build their patches inline.
#[cfg(not(target_arch = "wasm32"))]
pub(super) struct LeafWorkers;

#[cfg(not(target_arch = "wasm32"))]
impl LeafWorkers {
  /// Always returns `None` off wasm32 (no Web Workers).
  pub(super) fn shared() -> Option<Rc<Self>> {
    None
  }
  /// Always returns `false` off wasm32.
  pub(super) fn alive(&self) -> bool {
    false
  }
  /// Always returns `0` off wasm32.
  pub(super) fn count(&self) -> usize {
    0
  }
  /// Always returns `0` off wasm32.
  pub(super) fn free_capacity(&self) -> usize {
    0
  }
  /// No-op off wasm32.
  pub(super) fn send_spec(&self, _slot: u8, _tag: u32, _spec: &SamplerSpec) {}
  /// No-op off wasm32.
  pub(super) fn send_job(&self, _slot: u8, _tag: u32, _key: u64, _priority: f32, _job: &LeafJob, _needs: &[TileId]) {}
  /// No-op off wasm32.
  pub(super) fn share_coarsest(&self) {}
  /// No-op off wasm32.
  pub(super) fn cancel(&self, _slot: u8, _tag: u32, _key: u64) {}
  /// No-op off wasm32.
  pub(super) fn send_albedo(&self, _id: u32, _size: u32, _noise: &NoiseParams, _strength: f32) {}
  /// Always returns `None` off wasm32.
  pub(super) fn take_albedo(&self, _id: u32) -> Option<Vec<u8>> {
    None
  }
  /// No-op off wasm32.
  pub(super) fn send_colors(&self, _tag: u32, _strip: u32) {}
  /// Always returns an empty list off wasm32.
  pub(super) fn take_colors(&self) -> Vec<(u32, u32, Vec<u8>)> {
    Vec::new()
  }
  /// Always returns an empty list off wasm32.
  pub(super) fn drain(&self) -> Vec<(u32, u64, Option<PackedLeaf>)> {
    Vec::new()
  }
  /// No-op off wasm32.
  pub(super) fn send_grass(&self, _tag: u32, _key: u64, _priority: f32, _job: &GrassJob, _needs: &[TileId]) {}
  /// Always returns an empty list off wasm32.
  pub(super) fn drain_grass(&self) -> Vec<(u32, u64, Option<GrassTile>)> {
    Vec::new()
  }
}

/// Entry point of the `leaf-worker` binary (no-op off wasm32).
#[cfg(not(target_arch = "wasm32"))]
pub fn run_leaf_worker() {}

/// Always returns `0.` off wasm32.
#[cfg(not(target_arch = "wasm32"))]
pub fn worker_memory() -> f64 {
  0.
}

/// Web Worker pool and worker-side runtime (wasm32 only).
#[cfg(target_arch = "wasm32")]
mod wasm {
  use std::cell::{Cell, RefCell};
  use std::collections::{HashMap, HashSet};
  use std::rc::Rc;

  use js_sys::{Array, Float32Array, Float64Array, Object, Reflect, Uint16Array, Uint32Array, Uint8Array};
  use wasm_bindgen::prelude::*;
  use wasm_bindgen::JsCast;
  use web_sys::{DedicatedWorkerGlobalScope, Event, MessageChannel, MessageEvent, MessagePort, Worker};

  use super::super::earth::Tiles;
  use super::super::earth_tiles::{fetch_tile, Arrival};
  use super::super::earth_waters::Waters;
  use super::super::{
    albedo_pixels, color_map,
    grass::{self, GrassJob, GrassTile},
    LeafCollider, LeafJob, NoiseParams, PackedLeaf, Planet, SamplerSpec, TerrainSampler, TileId, WaterSampler,
  };
  use super::PER_WORKER;
  use crate::renderer::{Floats, Indices};

  /// Script Trunk generates to start the `leaf-worker` binary in a worker,
  /// unless index.html names a hashed copy (see [`worker_url`]).
  const WORKER_URL: &str = "./leaf-worker_loader.js";
  /// Most workers started, whatever the core count.
  const MAX_WORKERS: usize = 10;

  /// Completed or dropped leaf patch builds: `(tag, key, Some(patch) | None)`.
  type Results = Rc<RefCell<Vec<(u32, u64, Option<PackedLeaf>)>>>;

  /// Painted color-map strips or usual-clouds maps: `(tag, strip, rgba_pixels)`.
  type Strips = Rc<RefCell<Vec<(u32, u32, Vec<u8>)>>>;

  /// Completed or dropped grass tile scatters: `(tag, key_with_bit, Some(tile) | None)`.
  type GrassResults = Rc<RefCell<Vec<(u32, u64, Option<GrassTile>)>>>;

  /// Tiles of the real Earth that came of [`LeafWorkers::send_fetch`], or didn't.
  type Fetched = Rc<RefCell<Vec<(TileId, Arrival)>>>;

  /// One worker and its bookkeeping.
  struct Slot {
    /// Underlying Web Worker handle.
    worker: Worker,
    /// Set once the worker's wasm is running; messages wait in [`Self::backlog`] until then.
    ready: Cell<bool>,
    /// Set if the worker failed to start or crashed; it gets no more jobs.
    dead: Cell<bool>,
    /// Messages queued before the worker signals `"ready"`.
    backlog: RefCell<Vec<JsValue>>,
    /// `(tag, key)` of leaf and grass jobs sent and not yet answered or cancelled, and
    /// the tiles they take.
    in_flight: RefCell<HashMap<(u32, u64), Vec<TileId>>>,
    /// Tiles it has, and when each was last needed.
    tiles: RefCell<HashMap<TileId, u64>>,
    /// Tiles it's fetching.
    fetching: RefCell<HashSet<TileId>>,
    /// Size (bytes) of its wasm memory, as of its last reply.
    memory: Cell<f64>,
  }

  impl Slot {
    /// Posts `msg` immediately if the worker is ready, or buffers it in [`Self::backlog`].
    fn post(&self, msg: JsValue) {
      if self.ready.get() {
        let _ = self.worker.post_message(&msg);
      } else {
        self.backlog.borrow_mut().push(msg);
      }
    }

    /// Tiles above the coarsest level it's to hold: enough for the builds it has at
    /// once, which are close together. Half a megabyte each.
    const ROOM: usize = 8;

    /// Sends it those of `needs` it doesn't have, and the coarsest level at first. Those
    /// needed longest ago make room, unless a build it still has takes them.
    fn give(&self, needs: &[TileId], tiles: &Tiles) {
      let about = |kind: &str, id: TileId| {
        let msg = Object::new();
        set(&msg, "kind", &kind.into());
        set(&msg, "id", &id.key().into());
        msg
      };
      let mut held = self.tiles.borrow_mut();
      let mut coarsest = Vec::new();
      if held.is_empty() {
        let Some(waters) = Waters::shared(tiles) else { return };
        let msg = Object::new();
        set(&msg, "kind", &"waters".into());
        set(&msg, "cells", &Uint8Array::from(waters.cells()));
        self.post(msg.into());
        coarsest.extend(TileId::coarsest());
      }
      let now = held.values().max().map_or(1, |last| last + 1);
      for &id in coarsest.iter().chain(needs) {
        if held.contains_key(&id) {
          held.insert(id, now);
        } else if let Some(samples) = tiles.get(id) {
          let msg = about("tile", id);
          set(&msg, "samples", &Uint16Array::from(&samples[..]));
          self.post(msg.into());
          held.insert(id, now);
        }
      }
      let mut finer: Vec<_> = held.iter().filter(|(id, _)| id.level > 0).map(|(id, last)| (*last, *id)).collect();
      if finer.len() > Self::ROOM {
        finer.sort();
        let spare = finer.len() - Self::ROOM;
        let busy = self.in_flight.borrow();
        let unused = |id: &TileId| !needs.contains(id) && !busy.values().any(|taken| taken.contains(id));
        for (_, id) in finer.into_iter().filter(|(_, id)| unused(id)).take(spare) {
          held.remove(&id);
          self.post(about("forget", id).into());
        }
      }
    }
  }

  /// The pool of leaf workers shared by every planet layer.
  pub(in super::super) struct LeafWorkers {
    /// All spawned workers, including any later marked dead.
    slots: Vec<Rc<Slot>>,
    /// Completed or dropped leaf patch builds awaiting [`Self::drain`].
    results: Results,
    /// Finished albedo maps by request id.
    albedo: Rc<RefCell<HashMap<u32, Vec<u8>>>>,
    /// Painted strips of the color map and usual-clouds maps: `(tag, strip, pixels)`.
    colors: Strips,
    /// Scattered grass tiles: `(tag, key, tile)`, the tile `None` if dropped.
    grass: GrassResults,
    /// Tiles fetched: see [`Self::take_tiles`].
    fetched: Fetched,
    /// Retained JS message closures keeping worker callbacks alive.
    _handlers: Vec<Closure<dyn FnMut(MessageEvent)>>,
    /// Retained JS error closures keeping worker callbacks alive.
    _error_handlers: Vec<Closure<dyn FnMut(Event)>>,
  }

  thread_local! {
    /// Process-wide worker pool, initialized lazily on first [`LeafWorkers::shared`] call.
    static SHARED: RefCell<Option<Option<Rc<LeafWorkers>>>> = const { RefCell::new(None) };
  }

  /// The worker's loader: the hashed one `scripts/hash-worker.nu` names in
  /// `<meta name="leaf-worker">`, or else Trunk's. Trunk doesn't hash a
  /// worker's files, so a browser could pair a stale cached glue script with a
  /// new wasm, and the worker would fail to link.
  fn worker_url() -> String {
    web_sys::window()
      .and_then(|w| w.document())
      .and_then(|d| d.query_selector("meta[name=leaf-worker]").ok().flatten())
      .and_then(|meta| meta.get_attribute("content"))
      .unwrap_or_else(|| WORKER_URL.to_owned())
  }

  /// Size (bytes) of this thread's own wasm memory. It only ever grows.
  fn wasm_memory() -> f64 {
    const PAGE: f64 = 65_536.;
    core::arch::wasm32::memory_size(0) as f64 * PAGE
  }

  /// Size (bytes) of all the workers' wasm memories, each as of its last reply.
  pub fn worker_memory() -> f64 {
    SHARED.with(|shared| match &*shared.borrow() {
      Some(Some(workers)) => workers.live().map(|slot| slot.memory.get()).sum(),
      _ => 0.,
    })
  }

  impl LeafWorkers {
    /// The pool, started on first use; `None` if no worker could be created.
    pub(in super::super) fn shared() -> Option<Rc<Self>> {
      SHARED.with(|shared| {
        shared
          .borrow_mut()
          .get_or_insert_with(|| Self::start().map(Rc::new))
          .clone()
      })
    }

    /// Spawns up to [`MAX_WORKERS`] workers based on `hardwareConcurrency`,
    /// reserving 1–2 cores for the main thread and browser.
    fn start() -> Option<Self> {
      // Leave a core for the main thread, and on smaller machines one for the
      // browser (compositor, GPU process) too.
      let cores = web_sys::window()
        .map(|w| w.navigator().hardware_concurrency() as usize)
        .unwrap_or(4);
      let spare = if cores > 8 { 1 } else { 2 };
      let count = cores.saturating_sub(spare).clamp(1, MAX_WORKERS);
      let results: Results = Rc::default();
      let albedo: Rc<RefCell<HashMap<u32, Vec<u8>>>> = Rc::default();
      let colors: Strips = Rc::default();
      let grass: GrassResults = Rc::default();
      let fetched: Fetched = Rc::default();
      let (mut slots, mut handlers, mut error_handlers) = (Vec::new(), Vec::new(), Vec::new());
      let url = worker_url();
      for _ in 0..count {
        let Ok(worker) = Worker::new(&url) else {
          continue;
        };
        let slot = Rc::new(Slot {
          worker,
          ready: Cell::new(false),
          dead: Cell::new(false),
          backlog: RefCell::default(),
          in_flight: RefCell::default(),
          tiles: RefCell::default(),
          fetching: RefCell::default(),
          memory: Cell::default(),
        });
        let (s, r, a, c, g) = (slot.clone(), results.clone(), albedo.clone(), colors.clone(), grass.clone());
        let f = fetched.clone();
        let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |e: MessageEvent| {
          let msg = e.data();
          let tag = get(&msg, "tag").as_f64().unwrap_or(0.) as u32;
          let key = get(&msg, "key").as_f64().unwrap_or(0.) as u64;
          if let Some(memory) = get(&msg, "memory").as_f64() {
            s.memory.set(memory);
          }
          match get(&msg, "kind").as_string().as_deref() {
            Some("ready") => {
              s.ready.set(true);
              for msg in s.backlog.take() {
                let _ = s.worker.post_message(&msg);
              }
            }
            Some("done") => {
              s.in_flight.borrow_mut().remove(&(tag, key));
              r.borrow_mut().push((tag, key, Some(decode(&msg))));
            }
            Some("dropped") => {
              s.in_flight.borrow_mut().remove(&(tag, key));
              r.borrow_mut().push((tag, key, None));
            }
            Some("albedo") => {
              let id = get(&msg, "id").as_f64().unwrap_or(0.) as u32;
              let pixels = get(&msg, "pixels").unchecked_into::<Uint8Array>().to_vec();
              a.borrow_mut().insert(id, pixels);
            }
            Some("colors") => {
              let pixels = get(&msg, "pixels").unchecked_into::<Uint8Array>().to_vec();
              c.borrow_mut().push((tag, key as u32, pixels));
            }
            Some("grass") => {
              s.in_flight.borrow_mut().remove(&(tag, key));
              let origin = get(&msg, "o").unchecked_into::<Float64Array>().to_vec();
              let tile = GrassTile {
                instances: Floats::Js(get(&msg, "g").unchecked_into::<Float32Array>()),
                origin: [origin[0], origin[1], origin[2]],
                // The key's depth says how thin it was scattered.
                share: GrassJob::share(((key >> 5) & 15) as u8),
              };
              g.borrow_mut().push((tag, key, Some(tile)));
            }
            Some("grass-dropped") => {
              s.in_flight.borrow_mut().remove(&(tag, key));
              g.borrow_mut().push((tag, key, None));
            }
            Some("fetched") => {
              let id = TileId::from_key(get(&msg, "id").as_f64().unwrap_or(0.) as u32);
              if s.fetching.borrow_mut().remove(&id) {
                let arrival = match get(&msg, "error").as_string() {
                  Some(error) => Arrival::Failed(error),
                  None => Arrival::Tile(get(&msg, "samples").unchecked_into::<Uint16Array>().to_vec().into()),
                };
                f.borrow_mut().push((id, arrival));
              }
            }
            _ => {}
          }
        });
        slot.worker.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
        // A worker that fails gives its unanswered jobs back (as dropped), so
        // they're requested again elsewhere or built inline.
        let (s, r, g, f) = (slot.clone(), results.clone(), grass.clone(), fetched.clone());
        let on_error = Closure::<dyn FnMut(Event)>::new(move |_e: Event| {
          gloo_console::error!("leaf worker failed; building its patches elsewhere");
          s.dead.set(true);
          s.backlog.borrow_mut().clear();
          f.borrow_mut().extend(s.fetching.take().into_iter().map(|id| (id, Arrival::Dropped)));
          for ((tag, key), _) in s.in_flight.take() {
            if key & grass::KEY_BIT != 0 {
              g.borrow_mut().push((tag, key, None));
            } else {
              r.borrow_mut().push((tag, key, None));
            }
          }
        });
        slot.worker.set_onerror(Some(on_error.as_ref().unchecked_ref()));
        slots.push(slot);
        handlers.push(on_message);
        error_handlers.push(on_error);
      }
      (!slots.is_empty()).then_some(Self {
        slots,
        results,
        albedo,
        colors,
        grass,
        fetched,
        _handlers: handlers,
        _error_handlers: error_handlers,
      })
    }

    /// Iterates over workers that have not failed.
    fn live(&self) -> impl Iterator<Item = &Rc<Slot>> {
      self.slots.iter().filter(|s| !s.dead.get())
    }

    /// The live worker with the fewest builds in flight.
    fn least_busy(&self) -> Option<&Rc<Slot>> {
      self.least_busy_with(&[])
    }

    /// The live worker to build something with the tiles `needs`: copying one costs about
    /// as much as waiting for a few builds.
    fn least_busy_with(&self, needs: &[TileId]) -> Option<&Rc<Slot>> {
      const COPY: usize = 3;
      self.live().min_by_key(|s| {
        let (held, builds) = (s.tiles.borrow(), s.in_flight.borrow().len());
        let full = !needs.is_empty() && builds >= PER_WORKER;
        (full, builds + COPY * needs.iter().filter(|id| !held.contains_key(id)).count())
      })
    }

    /// Gives every worker the real Earth's coarsest level, if it hasn't got it: whatever
    /// it builds of it takes that.
    pub(in super::super) fn share_coarsest(&self) {
      for slot in self.live().filter(|slot| slot.tiles.borrow().is_empty()) {
        slot.give(&[], &Tiles::shared());
      }
    }

    /// Has a worker fetch tile `id`, `length` bytes of the file at `url` from `start` on.
    /// [`Self::take_tiles`] has it then.
    pub(in super::super) fn send_fetch(&self, id: TileId, url: &str, start: u64, length: u32) {
      let Some(s) = self.live().min_by_key(|s| s.fetching.borrow().len()) else {
        self.fetched.borrow_mut().push((id, Arrival::Dropped));
        return;
      };
      let msg = Object::new();
      set(&msg, "kind", &"fetch".into());
      set(&msg, "id", &id.key().into());
      set(&msg, "url", &url.into());
      set(&msg, "start", &(start as f64).into());
      set(&msg, "length", &length.into());
      s.fetching.borrow_mut().insert(id);
      s.post(msg.into());
    }

    /// Tiles on their way.
    pub(in super::super) fn fetching(&self) -> usize {
      self.live().map(|s| s.fetching.borrow().len()).sum()
    }

    /// Tiles fetched since the last call.
    pub(in super::super) fn take_tiles(&self) -> Vec<(TileId, Arrival)> {
      self.fetched.take()
    }

    /// Whether any worker can take jobs.
    pub(in super::super) fn alive(&self) -> bool {
      self.live().next().is_some()
    }

    /// Workers that can take jobs.
    pub(in super::super) fn count(&self) -> usize {
      self.live().count()
    }

    /// Combined leaf/grass builds the workers can take now ([`PER_WORKER`]
    /// each, less those in flight).
    pub(in super::super) fn free_capacity(&self) -> usize {
      self.live().map(|s| PER_WORKER.saturating_sub(s.in_flight.borrow().len())).sum()
    }

    /// Gives every worker the sampler for layer `slot` (`0` = land, `1` = water)
    /// and its current `tag`.
    pub(in super::super) fn send_spec(&self, slot: u8, tag: u32, spec: &SamplerSpec) {
      let Ok(json) = serde_json::to_string(spec) else {
        return;
      };
      for s in &self.slots {
        let msg = Object::new();
        set(&msg, "kind", &"spec".into());
        set(&msg, "slot", &(slot as f64).into());
        set(&msg, "tag", &(tag as f64).into());
        set(&msg, "spec", &json.as_str().into());
        s.post(msg.into());
      }
    }

    /// Sends a leaf patch build for layer `slot` (`0` = land, `1` = water) to
    /// the least busy live worker, with the tiles it `needs`; lower `priority` builds
    /// first. Queues a dropped (`None`) result immediately if no worker is alive.
    #[allow(clippy::too_many_arguments)]
    pub(in super::super) fn send_job(&self, slot: u8, tag: u32, key: u64, priority: f32, job: &LeafJob, needs: &[TileId]) {
      let Some(s) = self.least_busy_with(needs) else {
        self.results.borrow_mut().push((tag, key, None));
        return;
      };
      let Ok(json) = serde_json::to_string(job) else {
        return;
      };
      let msg = Object::new();
      set(&msg, "kind", &"job".into());
      set(&msg, "slot", &(slot as f64).into());
      set(&msg, "tag", &(tag as f64).into());
      set(&msg, "key", &(key as f64).into());
      set(&msg, "priority", &(priority as f64).into());
      set(&msg, "job", &json.as_str().into());
      if !needs.is_empty() {
        s.give(needs, &Tiles::shared());
      }
      s.in_flight.borrow_mut().insert((tag, key), needs.to_vec());
      s.post(msg.into());
    }

    /// Withdraws a build sent with [`Self::send_job`]: the worker skips it if
    /// it hasn't started it yet.
    pub(in super::super) fn cancel(&self, slot: u8, tag: u32, key: u64) {
      for s in &self.slots {
        if s.in_flight.borrow_mut().remove(&(tag, key)).is_some() {
          let msg = Object::new();
          set(&msg, "kind", &"cancel".into());
          set(&msg, "slot", &(slot as f64).into());
          set(&msg, "tag", &(tag as f64).into());
          set(&msg, "key", &(key as f64).into());
          s.post(msg.into());
        }
      }
    }

    /// Asks a worker for a `size`² albedo map (request `id`); see [`Self::take_albedo`].
    pub(in super::super) fn send_albedo(&self, id: u32, size: u32, noise: &NoiseParams, strength: f32) {
      let (Some(s), Ok(json)) = (self.least_busy(), serde_json::to_string(noise)) else {
        return;
      };
      // Older maps are superseded.
      self.albedo.borrow_mut().clear();
      let msg = Object::new();
      set(&msg, "kind", &"albedo".into());
      set(&msg, "id", &(id as f64).into());
      set(&msg, "size", &(size as f64).into());
      set(&msg, "strength", &(strength as f64).into());
      set(&msg, "noise", &json.as_str().into());
      s.post(msg.into());
    }

    /// Albedo map request `id`'s RGBA pixels, once a worker has posted them.
    pub(in super::super) fn take_albedo(&self, id: u32) -> Option<Vec<u8>> {
      self.albedo.borrow_mut().remove(&id)
    }

    /// Asks for strip `strip` of the color map of water layer `tag`, or for its
    /// usual clouds ([`color_map::CLOUDS`]).
    pub(in super::super) fn send_colors(&self, tag: u32, strip: u32) {
      let live: Vec<_> = self.live().collect();
      if live.is_empty() {
        return;
      }
      let msg = Object::new();
      set(&msg, "kind", &"colors".into());
      set(&msg, "tag", &(tag as f64).into());
      set(&msg, "key", &(strip as f64).into());
      live[strip as usize % live.len()].post(msg.into());
    }

    /// Strips painted since the last call: `(tag, strip, pixels)`.
    pub(in super::super) fn take_colors(&self) -> Vec<(u32, u32, Vec<u8>)> {
      self.colors.take()
    }

    /// Results received since the last call: `(tag, key, patch)`, the patch
    /// `None` for a dropped job.
    pub(in super::super) fn drain(&self) -> Vec<(u32, u64, Option<PackedLeaf>)> {
      self.results.take()
    }

    /// Sends a grass tile to scatter on the land of `tag` to the least busy
    /// live worker, with the tiles it `needs`; `key` has [`grass::KEY_BIT`] set and lower `priority` builds
    /// first. Queues a dropped (`None`) result immediately if no worker is alive.
    pub(in super::super) fn send_grass(&self, tag: u32, key: u64, priority: f32, job: &GrassJob, needs: &[TileId]) {
      let Some(s) = self.least_busy_with(needs) else {
        self.grass.borrow_mut().push((tag, key, None));
        return;
      };
      let Ok(json) = serde_json::to_string(job) else {
        return;
      };
      let msg = Object::new();
      set(&msg, "kind", &"grass".into());
      set(&msg, "tag", &(tag as f64).into());
      set(&msg, "key", &(key as f64).into());
      set(&msg, "priority", &(priority as f64).into());
      set(&msg, "job", &json.as_str().into());
      if !needs.is_empty() {
        s.give(needs, &Tiles::shared());
      }
      s.in_flight.borrow_mut().insert((tag, key), needs.to_vec());
      s.post(msg.into());
    }

    /// Grass tiles received since the last call: `(tag, key, tile)`, the tile
    /// `None` for a dropped job.
    pub(in super::super) fn drain_grass(&self) -> Vec<(u32, u64, Option<GrassTile>)> {
      self.grass.take()
    }
  }

  /// A layer's sampler, as a worker holds it (`0` = land, `1` = water).
  // Used by the worker binary only.
  #[allow(dead_code)]
  enum Sampler {
    /// Terrain sampler for slot 0.
    Land(TerrainSampler),
    /// Water (and embedded land) sampler for slot 1.
    Water(WaterSampler),
  }

  /// Work queued in a worker.
  #[allow(dead_code)]
  enum Task {
    /// Quadtree leaf patch geometry build.
    Leaf { slot: usize, tag: u32, key: f64, priority: f32, job: LeafJob },
    /// Grass tile scatter on the land sampler (slot 0).
    Grass { tag: u32, key: f64, priority: f32, job: GrassJob },
    /// Tileable `size × size` RGBA albedo noise map for the World Builder.
    Albedo { id: f64, size: u32, noise: NoiseParams, strength: f32 },
    /// Strip of the ground color map, or usual-clouds map when `strip == color_map::CLOUDS`.
    Colors { tag: u32, strip: u32 },
  }

  impl Task {
    /// Scheduling priority (lower runs first): albedo maps and the usual-clouds
    /// map (`-∞`), then leaf patches and grass tiles by distance, then
    /// color-map strips (`+∞`).
    #[allow(dead_code)]
    fn priority(&self) -> f32 {
      match self {
        Self::Leaf { priority, .. } | Self::Grass { priority, .. } => *priority,
        Self::Albedo { .. } => f32::NEG_INFINITY,
        // The clouds are quick, and wait for nothing.
        Self::Colors { strip, .. } if *strip == color_map::CLOUDS => f32::NEG_INFINITY,
        Self::Colors { .. } => f32::INFINITY,
      }
    }
  }

  /// A worker's state: samplers, queue, and the port it wakes itself with.
  #[allow(dead_code)]
  struct WorkerState {
    /// Worker global scope used to post replies back to the main thread.
    out: DedicatedWorkerGlobalScope,
    /// Active `(tag, sampler)` per layer slot (`0` = land, `1` = water).
    samplers: RefCell<[Option<(u32, Sampler)>; 2]>,
    /// Pending tasks, drained in [`Task::priority`] order.
    queue: RefCell<Vec<Task>>,
    /// Posting here runs [`WorkerState::run_next`] as a new task.
    wake: MessagePort,
    /// Whether a [`Self::run_next`] wakeup is already queued on [`Self::wake`].
    scheduled: Cell<bool>,
  }

  #[allow(dead_code)]
  impl WorkerState {
    /// Runs the next task soon, after any messages already waiting (so a
    /// cancel or new spec is seen first).
    fn schedule(&self) {
      if !self.scheduled.replace(true) {
        let _ = self.wake.post_message(&JsValue::NULL);
      }
    }

    /// Runs the highest-priority queued task, then schedules the next.
    fn run_next(&self) {
      self.scheduled.set(false);
      let task = {
        let mut queue = self.queue.borrow_mut();
        let next = (0..queue.len()).min_by(|&a, &b| queue[a].priority().total_cmp(&queue[b].priority()));
        next.map(|i| queue.swap_remove(i))
      };
      match task {
        Some(Task::Leaf { slot, tag, key, job, .. }) => {
          let data = match &self.samplers.borrow()[slot] {
            Some((current, sampler)) if *current == tag => Some(match sampler {
              Sampler::Land(s) => job.build(s),
              Sampler::Water(s) => job.build(s),
            }),
            _ => None,
          };
          match data {
            Some(data) => {
              let reply = reply("done", tag, key);
              let transfer = encode(&reply, data);
              let _ = self.out.post_message_with_transfer(&reply, &transfer);
            }
            None => {
              let _ = self.out.post_message(&reply("dropped", tag, key));
            }
          }
        }
        Some(Task::Grass { tag, key, job, .. }) => match &self.samplers.borrow()[0] {
          Some((current, Sampler::Land(land))) if *current == tag => {
            let tile = grass::scatter(&job, land);
            let reply = reply("grass", tag, key);
            let transfer = Array::new();
            if let Floats::Rust(v) = &tile.instances {
              let array = Float32Array::from(&v[..]);
              transfer.push(&array.buffer());
              set(&reply, "g", &array);
            }
            set(&reply, "o", &Float64Array::from(&tile.origin[..]));
            let _ = self.out.post_message_with_transfer(&reply, &transfer);
          }
          _ => {
            let _ = self.out.post_message(&reply("grass-dropped", tag, key));
          }
        },
        Some(Task::Albedo { id, size, noise, strength }) => {
          let pixels = Uint8Array::from(&albedo_pixels(size, &noise, strength)[..]);
          let msg = Object::new();
          set(&msg, "kind", &"albedo".into());
          set(&msg, "id", &id.into());
          set(&msg, "pixels", &pixels);
          let _ = self.out.post_message_with_transfer(&msg, &Array::of1(&pixels.buffer()));
        }
        Some(Task::Colors { tag, strip }) => {
          // A map of a world that has changed since isn't wanted.
          if let Some((current, Sampler::Water(water))) = &self.samplers.borrow()[1] {
            if *current == tag {
              let pixels = if strip == color_map::CLOUDS {
                color_map::paint_clouds(water)
              } else {
                color_map::paint(water, strip)
              };
              let pixels = Uint8Array::from(&pixels[..]);
              let reply = reply("colors", tag, strip as f64);
              set(&reply, "pixels", &pixels);
              let _ = self.out.post_message_with_transfer(&reply, &Array::of1(&pixels.buffer()));
            }
          }
        }
        None => return,
      }
      if !self.queue.borrow().is_empty() {
        self.schedule();
      }
    }

    /// Handles an incoming main-thread message (`spec`, `job`, `grass`,
    /// `cancel`, `colors`, `albedo`, or one about tiles).
    fn on_message(&self, msg: &JsValue) {
      let slot = (get(msg, "slot").as_f64().unwrap_or(0.) as usize).min(1);
      let tag = get(msg, "tag").as_f64().unwrap_or(0.) as u32;
      match get(msg, "kind").as_string().as_deref() {
        Some("spec") => {
          let json = get(msg, "spec").as_string().unwrap_or_default();
          let Ok(spec) = serde_json::from_str::<SamplerSpec>(&json) else {
            return;
          };
          let sampler = match spec {
            SamplerSpec::Terrain { params, climate, view, grading } => {
              let mut land = Planet::terrain_sampler(&params, &climate, view);
              land.grading = grading;
              Sampler::Land(land)
            }
            SamplerSpec::Water { params, land, climate } => {
              Sampler::Water(WaterSampler::from_params(&params, &land).in_climate(&climate))
            }
          };
          self.samplers.borrow_mut()[slot] = Some((tag, sampler));
          // Queued builds for this layer's old sampler are dropped now.
          let mut dropped = Vec::new();
          self.queue.borrow_mut().retain(|task| match task {
            Task::Leaf { slot: s, tag: t, key, .. } if *s == slot && *t != tag => {
              dropped.push(("dropped", *t, *key));
              false
            }
            Task::Grass { tag: t, key, .. } if slot == 0 && *t != tag => {
              dropped.push(("grass-dropped", *t, *key));
              false
            }
            _ => true,
          });
          for (kind, t, key) in dropped {
            let _ = self.out.post_message(&reply(kind, t, key));
          }
        }
        Some("job") => {
          let json = get(msg, "job").as_string().unwrap_or_default();
          let key = get(msg, "key").as_f64().unwrap_or(0.);
          let priority = get(msg, "priority").as_f64().unwrap_or(0.) as f32;
          match serde_json::from_str::<LeafJob>(&json) {
            Ok(job) => {
              self.queue.borrow_mut().push(Task::Leaf { slot, tag, key, priority, job });
              self.schedule();
            }
            Err(_) => {
              let _ = self.out.post_message(&reply("dropped", tag, key));
            }
          }
        }
        Some("grass") => {
          let json = get(msg, "job").as_string().unwrap_or_default();
          let key = get(msg, "key").as_f64().unwrap_or(0.);
          let priority = get(msg, "priority").as_f64().unwrap_or(0.) as f32;
          match serde_json::from_str::<GrassJob>(&json) {
            Ok(job) => {
              self.queue.borrow_mut().push(Task::Grass { tag, key, priority, job });
              self.schedule();
            }
            Err(_) => {
              let _ = self.out.post_message(&reply("grass-dropped", tag, key));
            }
          }
        }
        Some("waters") => Waters::keep(get(msg, "cells").unchecked_into::<Uint8Array>().to_vec()),
        Some("tile") => {
          let samples = get(msg, "samples").unchecked_into::<Uint16Array>().to_vec();
          Tiles::shared().insert(tile_of(msg), samples.into());
        }
        Some("forget") => Tiles::shared().remove(tile_of(msg)),
        Some("fetch") => {
          let (id, url) = (tile_of(msg), get(msg, "url").as_string().unwrap_or_default());
          let [start, length] = ["start", "length"].map(|key| get(msg, key).as_f64().unwrap_or(0.));
          let out = self.out.clone();
          // While it's on its way, builds go on.
          wasm_bindgen_futures::spawn_local(async move {
            let tile = fetch_tile(&url, start as u64, length as u32).await;
            let reply = reply("fetched", 0, 0.);
            set(&reply, "id", &id.key().into());
            let transfer = Array::new();
            match tile {
              Ok(samples) => {
                let samples = Uint16Array::from(&samples[..]);
                transfer.push(&samples.buffer());
                set(&reply, "samples", &samples);
              }
              Err(error) => set(&reply, "error", &error.into()),
            }
            let _ = out.post_message_with_transfer(&reply, &transfer);
          });
        }
        Some("cancel") => {
          let key = get(msg, "key").as_f64().unwrap_or(0.);
          self
            .queue
            .borrow_mut()
            .retain(|task| !matches!(task, Task::Leaf { tag: t, key: k, .. } if *t == tag && *k == key));
        }
        Some("colors") => {
          let strip = get(msg, "key").as_f64().unwrap_or(0.) as u32;
          self.queue.borrow_mut().push(Task::Colors { tag, strip });
          self.schedule();
        }
        Some("albedo") => {
          let json = get(msg, "noise").as_string().unwrap_or_default();
          if let Ok(noise) = serde_json::from_str::<NoiseParams>(&json) {
            self.queue.borrow_mut().push(Task::Albedo {
              id: get(msg, "id").as_f64().unwrap_or(0.),
              size: get(msg, "size").as_f64().unwrap_or(0.) as u32,
              noise,
              strength: get(msg, "strength").as_f64().unwrap_or(0.) as f32,
            });
            self.schedule();
          }
        }
        _ => {}
      }
    }
  }

  /// Entry point of the `leaf-worker` binary: signals `"ready"` and handles
  /// `spec`, `job`, `grass`, `cancel`, `colors`, and `albedo` messages until
  /// the page closes.
  // Used by the worker binary only.
  #[allow(dead_code)]
  pub fn run_leaf_worker() {
    let scope: DedicatedWorkerGlobalScope = js_sys::global().unchecked_into();
    let Ok(channel) = MessageChannel::new() else {
      return;
    };
    let state = Rc::new(WorkerState {
      out: scope.clone(),
      samplers: RefCell::new([None, None]),
      queue: RefCell::default(),
      wake: channel.port2(),
      scheduled: Cell::new(false),
    });
    let runner = state.clone();
    let run_next = Closure::<dyn FnMut(MessageEvent)>::new(move |_e: MessageEvent| runner.run_next());
    channel.port1().set_onmessage(Some(run_next.as_ref().unchecked_ref()));
    run_next.forget();
    let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |e: MessageEvent| state.on_message(&e.data()));
    scope.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
    on_message.forget();
    let ready = Object::new();
    set(&ready, "kind", &"ready".into());
    let _ = scope.post_message(&ready);
  }

  /// The tile of the real Earth that `msg` is about.
  #[allow(dead_code)]
  fn tile_of(msg: &JsValue) -> TileId {
    TileId::from_key(get(msg, "id").as_f64().unwrap_or(0.) as u32)
  }

  /// Sets property `key` on JS object `o`.
  fn set(o: &Object, key: &str, value: &JsValue) {
    let _ = Reflect::set(o, &key.into(), value);
  }

  /// Reads property `key` from JS value `o`, returning `undefined` on error.
  fn get(o: &JsValue, key: &str) -> JsValue {
    Reflect::get(o, &key.into()).unwrap_or(JsValue::UNDEFINED)
  }

  /// A reply about build `key` of `tag`.
  #[allow(dead_code)]
  fn reply(kind: &str, tag: u32, key: f64) -> Object {
    let msg = Object::new();
    set(&msg, "kind", &kind.into());
    set(&msg, "tag", &(tag as f64).into());
    set(&msg, "key", &key.into());
    set(&msg, "memory", &wasm_memory().into());
    msg
  }

  /// Writes `data` into `msg` as typed arrays; returns their buffers to transfer.
  // Used by the worker binary only.
  #[allow(dead_code)]
  fn encode(msg: &Object, data: PackedLeaf) -> Array {
    let transfer = Array::new();
    let f32s = |name: &str, values: &[f32]| {
      let array = Float32Array::from(values);
      transfer.push(&array.buffer());
      set(msg, name, &array);
    };
    let u32s = |name: &str, values: &[u32]| {
      let array = Uint32Array::from(values);
      transfer.push(&array.buffer());
      set(msg, name, &array);
    };
    if let Floats::Rust(v) = &data.vertices {
      f32s("v", v);
    }
    if let Indices::Rust(i) = &data.indices {
      u32s("i", i);
    }
    let (c, r) = data.bounds;
    f32s("b", &[c[0], c[1], c[2], r]);
    set(msg, "o", &Float64Array::from(&data.origin[..]));
    if let LeafCollider::Rust(v, i) = &data.collider {
      let flat: Vec<f32> = v.iter().flat_map(|p| [p.x, p.y, p.z]).collect();
      f32s("cv", &flat);
      u32s("ci", i.as_flattened());
    }
    if !data.short_of.is_empty() {
      u32s("short", &data.short_of.iter().map(|id| id.key()).collect::<Vec<_>>());
    }
    transfer
  }

  /// Reads the patch [`encode`] wrote, leaving its arrays in JS.
  fn decode(msg: &JsValue) -> PackedLeaf {
    let f32s = |name| get(msg, name).unchecked_into::<Float32Array>();
    let u32s = |name| get(msg, name).unchecked_into::<Uint32Array>();
    let b = f32s("b").to_vec();
    let o = get(msg, "o").unchecked_into::<Float64Array>().to_vec();
    PackedLeaf {
      vertices: Floats::Js(f32s("v")),
      indices: Indices::Js(u32s("i")),
      bounds: ([b[0], b[1], b[2]], b[3]),
      collider: LeafCollider::Js(f32s("cv"), u32s("ci")),
      origin: [o[0], o[1], o[2]],
      short_of: get(msg, "short")
        .dyn_into::<Uint32Array>()
        .map_or_else(|_| Vec::new(), |keys| keys.to_vec().into_iter().map(TileId::from_key).collect()),
    }
  }
}
