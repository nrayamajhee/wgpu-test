//! Performance overlay: where each frame's main-thread time goes, toggled
//! with the backtick key (`` ` ``). See the book's *Performance* chapter.

use std::cell::Cell;
use std::rc::Rc;

use fluid::{Context, Signal};
use fluid_macro::html;
use gloo_utils::{document, window};
use wasm_bindgen::prelude::*;
use web_sys::{Element, KeyboardEvent};

use crate::world::worker_memory;

/// One frame's measurements (milliseconds and counts).
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameSample {
  /// Time since the previous frame started (ms).
  pub interval_ms: f64,
  /// Main-thread time spent inside this frame's callback (ms).
  pub main_ms: f64,
  /// Planet detail update time: applying worker results, uploading patches,
  /// and refining (ms).
  pub lod_ms: f64,
  /// Patches uploaded (meshes and colliders built) this frame.
  pub uploads: u32,
  /// Time spent uploading patches this frame (ms).
  pub upload_ms: f64,
  /// Player, shuttle, flight watch, and physics simulation time (ms).
  pub sim_ms: f64,
  /// Time spent recording and submitting GPU work (ms).
  pub render_ms: f64,
  /// Total meshes in the scene.
  pub meshes: u32,
  /// Meshes drawn in the main pass.
  pub drawn: u32,
  /// Meshes skipped by frustum or planet occlusion culling.
  pub culled: u32,
  /// Draw calls submitted to the shadow cascades.
  pub shadow_draws: u32,
  /// Per-mesh uniform buffers rewritten this frame.
  pub uniform_writes: u32,
  /// Patch builds currently in flight on leaf workers.
  pub in_flight: u32,
  /// Completed worker patch builds waiting in the cache.
  pub ready: u32,
  /// Leaf workers running.
  pub workers: u32,
}

/// Memory (bytes) in use, as far as the page can tell: not what's on the GPU,
/// nor the browser's own.
#[derive(Clone, Copy, Debug, Default)]
struct Memory {
  /// The game's wasm memory. It never shrinks, so it's the most used so far.
  game: f64,
  /// The leaf workers' wasm memories together.
  workers: f64,
  /// The page's JavaScript heap, which only Chromium browsers tell.
  page: Option<f64>,
}

impl Memory {
  fn now() -> Self {
    let get = |of: &JsValue, key: &str| js_sys::Reflect::get(of, &key.into()).ok();
    let game = wasm_bindgen::memory();
    Self {
      game: get(&game, "buffer").and_then(|buffer| get(&buffer, "byteLength")).and_then(|size| size.as_f64()).unwrap_or(0.),
      workers: worker_memory(),
      page: get(&window(), "performance")
        .and_then(|performance| get(&performance, "memory"))
        .and_then(|memory| get(&memory, "usedJSHeapSize"))
        .and_then(|used| used.as_f64()),
    }
  }

  fn report(&self) -> String {
    let mb = |bytes: f64| bytes / 1048576.;
    let total = self.game + self.workers + self.page.unwrap_or(0.);
    let page = self.page.map(|page| format!(" · page {:.0}", mb(page))).unwrap_or_default();
    format!("memory {:.0} MB · game {:.0} · workers {:.0}{page}", mb(total), mb(self.game), mb(self.workers))
  }
}

/// The overlay: a text panel, hidden until the backtick key toggles it.
pub struct PerfOverlay {
  /// Mounted `<pre>` element, kept alive for the overlay's lifetime.
  _root: Element,
  /// Formatted metrics text rendered inside the `<pre>`.
  text: Rc<Signal<String>>,
  /// Whether the overlay is currently visible.
  shown: Rc<Cell<bool>>,
  /// Samples collected since the text last refreshed.
  window: Vec<FrameSample>,
  /// Timestamp (ms) of the last text refresh.
  last_refresh_ms: f64,
  /// Window `keydown` listener for toggling visibility with `` ` ``.
  _on_key: Closure<dyn FnMut(KeyboardEvent)>,
}

impl PerfOverlay {
  /// How often the text refreshes (ms): readable, and averaged over this window.
  const REFRESH_MS: f64 = 250.;

  /// Builds the overlay and mounts it on the page.
  pub fn new(ctx: &Context) -> Self {
    let text = ctx.create_signal(String::new());
    let shown_text = text.clone();
    let root = ctx.run(|| {
      html! {
        // A fixed width, so changing numbers never resize it: the longest line
        // is 56 characters with 5-digit mesh counts, plus the padding.
        pre class="pointer-events-none fixed right-5 top-[72px] z-50 hidden w-[calc(57ch+24px)] max-w-[calc(100vw-40px)] select-none whitespace-pre-wrap break-words rounded-[8px] bg-black/60 p-3 font-mono text-[12px] leading-[1.45] tabular-nums text-white frost-menu" {
          #text{ |shown_text| shown_text.cloned() }
        }
      }
    });
    if let Some(body) = document().body() {
      let _ = body.append_child(&root);
    }
    let shown = Rc::new(Cell::new(false));
    let (toggle_root, toggle_shown) = (root.clone(), shown.clone());
    let on_key = Closure::<dyn FnMut(KeyboardEvent)>::new(move |e: KeyboardEvent| {
      if e.code() != "Backquote" || e.repeat() {
        return;
      }
      let on = !toggle_shown.get();
      toggle_shown.set(on);
      let _ = toggle_root.class_list().toggle_with_force("hidden", !on);
    });
    let _ = window().add_event_listener_with_callback("keydown", on_key.as_ref().unchecked_ref());
    Self {
      _root: root,
      text,
      shown,
      window: Vec::new(),
      last_refresh_ms: 0.,
      _on_key: on_key,
    }
  }

  /// Records a frame; refreshes the text a few times a second while shown.
  pub fn record(&mut self, sample: FrameSample, now_ms: f64) {
    if !self.shown.get() {
      self.window.clear();
      return;
    }
    self.window.push(sample);
    if now_ms - self.last_refresh_ms < Self::REFRESH_MS {
      return;
    }
    self.last_refresh_ms = now_ms;
    self.text.set(format!("{}\n{}", Self::report(&self.window), Memory::now().report()));
    self.window.clear();
  }

  /// Means over `samples` (worst frame interval too), as the overlay's text.
  fn report(samples: &[FrameSample]) -> String {
    let n = samples.len().max(1) as f64;
    let mean = |f: fn(&FrameSample) -> f64| samples.iter().map(f).sum::<f64>() / n;
    let worst = samples.iter().map(|s| s.interval_ms).fold(0., f64::max);
    let last = samples.last().copied().unwrap_or_default();
    let interval = mean(|s| s.interval_ms);
    format!(
      "frame  {:5.1} ms ({:.0} fps, worst {:.1})\n\
       main   {:5.1} ms\n\
       · lod     {:5.2}  uploads {:.1}/frame, {:.2} ms\n\
       · sim     {:5.2}\n\
       · render  {:5.2}\n\
       draws  {} of {} meshes ({} culled) · shadow {}\n\
       uniform writes {:.1}/frame\n\
       workers {} · building {} · ready {}",
      interval,
      1000. / interval.max(0.001),
      worst,
      mean(|s| s.main_ms),
      mean(|s| s.lod_ms),
      mean(|s| s.uploads as f64),
      mean(|s| s.upload_ms),
      mean(|s| s.sim_ms),
      mean(|s| s.render_ms),
      last.drawn,
      last.meshes,
      last.culled,
      last.shadow_draws,
      mean(|s| s.uniform_writes as f64),
      last.workers,
      last.in_flight,
      last.ready,
    )
  }

}
