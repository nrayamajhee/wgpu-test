//! Leaf patch geometry built on Web Workers.
//!
//! Sampling the terrain for a patch is the expensive part of refining the
//! quadtree, so it runs off the main thread: the `leaf-worker` binary (a Trunk
//! worker target) is started a few times, each worker keeps the samplers the
//! layers last sent it ([`SamplerSpec`]), builds [`LeafJob`]s and posts the
//! geometry back as transferred typed arrays. The main thread only turns that
//! geometry into GPU meshes and colliders.
//!
//! Messages are tagged with the layer's sampler tag, so results for a sampler
//! that has since been replaced are dropped. Off wasm (tests) there are no
//! workers and layers build inline.

#[cfg(not(target_arch = "wasm32"))]
use std::rc::Rc;

#[cfg(not(target_arch = "wasm32"))]
use super::{LeafData, LeafJob, SamplerSpec};

#[cfg(target_arch = "wasm32")]
pub use wasm::run_leaf_worker;
#[cfg(target_arch = "wasm32")]
pub(super) use wasm::LeafWorkers;

/// Without wasm there are no workers: layers build their patches inline.
#[cfg(not(target_arch = "wasm32"))]
pub(super) struct LeafWorkers;

#[cfg(not(target_arch = "wasm32"))]
impl LeafWorkers {
  pub(super) fn shared() -> Option<Rc<Self>> {
    None
  }
  pub(super) fn alive(&self) -> bool {
    false
  }
  pub(super) fn send_spec(&self, _slot: u8, _tag: u32, _spec: &SamplerSpec) {}
  pub(super) fn send_job(&self, _slot: u8, _tag: u32, _key: u64, _job: &LeafJob) {}
  pub(super) fn drain(&self) -> Vec<(u32, u64, Option<LeafData>)> {
    Vec::new()
  }
}

/// Entry point of the `leaf-worker` binary (nothing to do off wasm).
#[cfg(not(target_arch = "wasm32"))]
pub fn run_leaf_worker() {}

#[cfg(target_arch = "wasm32")]
mod wasm {
  use std::cell::{Cell, RefCell};
  use std::collections::HashSet;
  use std::rc::Rc;

  use js_sys::{Array, Float32Array, Object, Reflect, Uint32Array};
  use nalgebra::Point3;
  use wasm_bindgen::prelude::*;
  use wasm_bindgen::JsCast;
  use web_sys::{DedicatedWorkerGlobalScope, Event, MessageEvent, Worker};

  use super::super::{LeafData, LeafJob, Planet, SamplerSpec, TerrainSampler, WaterSampler};
  use crate::renderer::Geometry;

  /// Script Trunk generates to start the `leaf-worker` binary in a worker.
  const WORKER_URL: &str = "./leaf-worker_loader.js";
  /// Most workers started, whatever the core count.
  const MAX_WORKERS: usize = 6;

  type Results = Rc<RefCell<Vec<(u32, u64, Option<LeafData>)>>>;

  /// One worker and its bookkeeping.
  struct Slot {
    worker: Worker,
    /// Set once the worker's wasm is running; messages wait in `backlog` until then.
    ready: Cell<bool>,
    /// Set if the worker failed to start or crashed; it gets no more jobs.
    dead: Cell<bool>,
    backlog: RefCell<Vec<JsValue>>,
    /// `(tag, key)` of jobs sent and not yet answered.
    in_flight: RefCell<HashSet<(u32, u64)>>,
  }

  impl Slot {
    fn post(&self, msg: JsValue) {
      if self.ready.get() {
        let _ = self.worker.post_message(&msg);
      } else {
        self.backlog.borrow_mut().push(msg);
      }
    }
  }

  /// The pool of leaf workers shared by every planet layer.
  pub(in super::super) struct LeafWorkers {
    slots: Vec<Rc<Slot>>,
    results: Results,
    _handlers: Vec<Closure<dyn FnMut(MessageEvent)>>,
    _error_handlers: Vec<Closure<dyn FnMut(Event)>>,
  }

  thread_local! {
    static SHARED: RefCell<Option<Option<Rc<LeafWorkers>>>> = const { RefCell::new(None) };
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

    fn start() -> Option<Self> {
      // Leave a core for the main thread and one for the browser.
      let cores = web_sys::window()
        .map(|w| w.navigator().hardware_concurrency() as usize)
        .unwrap_or(4);
      let count = cores.saturating_sub(2).clamp(1, MAX_WORKERS);
      let results: Results = Rc::default();
      let (mut slots, mut handlers, mut error_handlers) = (Vec::new(), Vec::new(), Vec::new());
      for _ in 0..count {
        let Ok(worker) = Worker::new(WORKER_URL) else {
          continue;
        };
        let slot = Rc::new(Slot {
          worker,
          ready: Cell::new(false),
          dead: Cell::new(false),
          backlog: RefCell::default(),
          in_flight: RefCell::default(),
        });
        let (s, r) = (slot.clone(), results.clone());
        let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |e: MessageEvent| {
          let msg = e.data();
          let tag = get(&msg, "tag").as_f64().unwrap_or(0.) as u32;
          let key = get(&msg, "key").as_f64().unwrap_or(0.) as u64;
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
            _ => {}
          }
        });
        slot.worker.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
        // A worker that fails gives its unanswered jobs back (as dropped), so
        // they're requested again elsewhere or built inline.
        let (s, r) = (slot.clone(), results.clone());
        let on_error = Closure::<dyn FnMut(Event)>::new(move |_e: Event| {
          gloo_console::error!("leaf worker failed; building its patches elsewhere");
          s.dead.set(true);
          s.backlog.borrow_mut().clear();
          for (tag, key) in s.in_flight.take() {
            r.borrow_mut().push((tag, key, None));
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
        _handlers: handlers,
        _error_handlers: error_handlers,
      })
    }

    /// Whether any worker can take jobs.
    pub(in super::super) fn alive(&self) -> bool {
      self.slots.iter().any(|s| !s.dead.get())
    }

    /// Gives every worker the sampler for layer `slot`'s current `tag`.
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

    /// Sends a build to the least busy live worker.
    pub(in super::super) fn send_job(&self, slot: u8, tag: u32, key: u64, job: &LeafJob) {
      let Some(s) = self
        .slots
        .iter()
        .filter(|s| !s.dead.get())
        .min_by_key(|s| s.in_flight.borrow().len())
      else {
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
      set(&msg, "job", &json.as_str().into());
      s.in_flight.borrow_mut().insert((tag, key));
      s.post(msg.into());
    }

    /// Results received since the last call: `(tag, key, geometry)`, the
    /// geometry `None` for a dropped job.
    pub(in super::super) fn drain(&self) -> Vec<(u32, u64, Option<LeafData>)> {
      self.results.take()
    }
  }

  /// A layer's sampler, as a worker holds it.
  // Used by the worker binary only.
  #[allow(dead_code)]
  enum Sampler {
    Land(TerrainSampler),
    Water(WaterSampler),
  }

  /// Entry point of the `leaf-worker` binary: answers spec and job messages
  /// until the page closes.
  // Used by the worker binary only.
  #[allow(dead_code)]
  pub fn run_leaf_worker() {
    let scope: DedicatedWorkerGlobalScope = js_sys::global().unchecked_into();
    let samplers: RefCell<[Option<(u32, Sampler)>; 2]> = RefCell::new([None, None]);
    let out = scope.clone();
    let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |e: MessageEvent| {
      let msg = e.data();
      let slot = (get(&msg, "slot").as_f64().unwrap_or(0.) as usize).min(1);
      let tag = get(&msg, "tag").as_f64().unwrap_or(0.) as u32;
      match get(&msg, "kind").as_string().as_deref() {
        Some("spec") => {
          let json = get(&msg, "spec").as_string().unwrap_or_default();
          let Ok(spec) = serde_json::from_str::<SamplerSpec>(&json) else {
            return;
          };
          let sampler = match spec {
            SamplerSpec::Terrain { params, plates_debug } => {
              Sampler::Land(Planet::terrain_sampler(&params, plates_debug))
            }
            SamplerSpec::Water { params } => Sampler::Water(WaterSampler::from_params(&params)),
          };
          samplers.borrow_mut()[slot] = Some((tag, sampler));
        }
        Some("job") => {
          let key = get(&msg, "key").as_f64().unwrap_or(0.);
          let json = get(&msg, "job").as_string().unwrap_or_default();
          let job = serde_json::from_str::<LeafJob>(&json).ok();
          let data = match (&samplers.borrow()[slot], job) {
            (Some((current, sampler)), Some(job)) if *current == tag => Some(match sampler {
              Sampler::Land(s) => job.run(s),
              Sampler::Water(s) => job.run(s),
            }),
            _ => None,
          };
          let reply = Object::new();
          set(&reply, "tag", &(tag as f64).into());
          set(&reply, "key", &key.into());
          match data {
            Some(data) => {
              set(&reply, "kind", &"done".into());
              let transfer = encode(&reply, data);
              let _ = out.post_message_with_transfer(&reply, &transfer);
            }
            None => {
              set(&reply, "kind", &"dropped".into());
              let _ = out.post_message(&reply);
            }
          }
        }
        _ => {}
      }
    });
    scope.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
    on_message.forget();
    let ready = Object::new();
    set(&ready, "kind", &"ready".into());
    let _ = scope.post_message(&ready);
  }

  fn set(o: &Object, key: &str, value: &JsValue) {
    let _ = Reflect::set(o, &key.into(), value);
  }

  fn get(o: &JsValue, key: &str) -> JsValue {
    Reflect::get(o, &key.into()).unwrap_or(JsValue::UNDEFINED)
  }

  /// Writes `data` into `msg` as typed arrays; returns their buffers to transfer.
  // Used by the worker binary only.
  #[allow(dead_code)]
  fn encode(msg: &Object, data: LeafData) -> Array {
    let transfer = Array::new();
    let f32s = |name: &str, values: &[f32]| {
      let array = Float32Array::from(values);
      transfer.push(&array.buffer());
      set(msg, name, &array);
    };
    let g = &data.geometry;
    f32s("v", g.vertices.as_flattened());
    f32s("n", g.normals.as_flattened());
    f32s("t", g.tangents.as_flattened());
    f32s("c", data.colors.as_flattened());
    f32s("p", data.pbr.as_flattened());
    f32s("u", data.uvs.as_flattened());
    let cv: Vec<[f32; 3]> = data.collider_vertices.iter().map(|p| [p.x, p.y, p.z]).collect();
    f32s("cv", cv.as_flattened());
    let u32s = |name: &str, values: &[u32]| {
      let array = Uint32Array::from(values);
      transfer.push(&array.buffer());
      set(msg, name, &array);
    };
    u32s("i", &g.indices);
    u32s("ci", data.collider_indices.as_flattened());
    transfer
  }

  /// Reads the geometry [`encode`] wrote.
  fn decode(msg: &JsValue) -> LeafData {
    fn f32s<const N: usize>(msg: &JsValue, name: &str) -> Vec<[f32; N]> {
      let values = get(msg, name).unchecked_into::<Float32Array>().to_vec();
      values.chunks_exact(N).map(|c| c.try_into().expect("chunk of N")).collect()
    }
    fn u32s(msg: &JsValue, name: &str) -> Vec<u32> {
      get(msg, name).unchecked_into::<Uint32Array>().to_vec()
    }
    LeafData {
      geometry: Geometry {
        vertices: f32s(msg, "v"),
        normals: f32s(msg, "n"),
        tangents: f32s(msg, "t"),
        indices: u32s(msg, "i"),
      },
      colors: f32s(msg, "c"),
      pbr: f32s(msg, "p"),
      uvs: f32s(msg, "u"),
      collider_vertices: f32s::<3>(msg, "cv").into_iter().map(Point3::from).collect(),
      collider_indices: u32s(msg, "ci").chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
    }
  }
}
