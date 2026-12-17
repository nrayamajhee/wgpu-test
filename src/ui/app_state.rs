//! UI-owned application state, applied to the renderer by the frame loop.

use std::rc::Rc;

use fluid::{listen, Context, ListenerOptions, Signal};
use gloo_utils::window;
use web_sys::{Event, HtmlCanvasElement, KeyboardEvent};

use crate::renderer::get_window_dimension;

/// Active application flow stage (`Loading -> Water -> Terrain -> Game`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AppMode {
  /// Designing ocean displacement, normal map, and material parameters.
  Water,
  /// Designing terrain displacement, normal map, albedo, and combined roughness.
  Terrain,
  /// Full-resolution geodesic quadtree planet gameplay (with PauseMenu).
  Game,
}

/// Reactive UI state: active [`AppMode`], pause, fullscreen and canvas size.
///
/// The UI layer and browser listeners **write** here; nothing in the UI
/// touches the renderer. The frame loop **reads** it every frame and applies
/// changes: the [`Renderer`](crate::renderer::Renderer) and
/// [`Viewport`](crate::renderer::Viewport) resize when [`size`](AppState::size)
/// changes, and simulation stops while [`paused`](AppState::paused).
/// Signals also drive the [`PauseMenu`](crate::ui::PauseMenu) and
/// [`WorldGeneratorUI`](crate::ui::WorldGeneratorUI) markup via fluid effects.
///
/// # Events handled
/// - `pointerlockchange`: paused = pointer not locked (Esc pauses).
/// - `keydown` (`KeyP`): toggles pause by requesting or exiting pointer lock (in [`AppMode::Game`]).
/// - `fullscreenchange`: syncs the fullscreen signal.
/// - `resize`: records the new window size.
pub struct AppState {
  /// Whether the document is fullscreen.
  fullscreen: Rc<Signal<bool>>,
  /// Whether the game is paused. Starts `true`.
  paused: Rc<Signal<bool>>,
  /// Current flow mode (`Water -> Terrain -> Game`). Starts in `Water`.
  mode: Rc<Signal<AppMode>>,
  /// Target canvas size in pixels (the window's inner size).
  size: Rc<Signal<(u32, u32)>>,
  /// Canvas to lock the pointer to on resume (a DOM element, not the renderer).
  canvas: HtmlCanvasElement,
}

impl AppState {
  /// Creates the signals in `context` and registers the window/document
  /// listeners owned by `context`. `canvas` is the element pointer lock targets.
  pub fn new(context: &Context, canvas: HtmlCanvasElement) -> Self {
    let window = window();
    let document = Rc::new(window.document().expect("should have a document"));
    let fullscreen = context.create_signal(document.fullscreen());
    let paused = context.create_signal(true);
    let mode = context.create_signal(AppMode::Water);
    let size = context.create_signal(get_window_dimension());

    context.run(|| {
      {
        let paused = paused.clone();
        let doc = document.clone();
        listen::<Event>(&document, "pointerlockchange", ListenerOptions::new(), move |_| {
          paused.set_if_changed(doc.pointer_lock_element().is_none());
        })
        .owned();
      }
      {
        let fullscreen = fullscreen.clone();
        let document = document.clone();
        listen::<Event>(&window, "fullscreenchange", ListenerOptions::new(), move |_| {
          fullscreen.set_if_changed(document.fullscreen());
        })
        .owned();
      }
      {
        let size = size.clone();
        listen::<Event>(&window, "resize", ListenerOptions::new(), move |_| {
          size.set_if_changed(get_window_dimension());
        })
        .owned();
      }
      {
        let paused = paused.clone();
        let mode = mode.clone();
        let document = document.clone();
        let canvas = canvas.clone();
        listen::<KeyboardEvent>(&window, "keydown", ListenerOptions::new(), move |e| {
          if mode.value() != AppMode::Game {
            return;
          }
          if !e.repeat() && e.code() == "KeyP" {
            if paused.value() {
              canvas.request_pointer_lock();
            } else {
              document.exit_pointer_lock();
            }
          }
        })
        .owned();
      }
    });

    Self {
      fullscreen,
      paused,
      mode,
      size,
      canvas,
    }
  }

  /// Whether the document is fullscreen.
  pub fn fullscreen(&self) -> bool {
    self.fullscreen.value()
  }

  /// Whether the game is paused.
  pub fn paused(&self) -> bool {
    self.paused.value()
  }

  /// Active flow stage (`Water`, `Terrain`, or `Game`).
  pub fn mode(&self) -> AppMode {
    self.mode.value()
  }

  /// Transitions to `mode`.
  pub fn set_mode(&self, mode: AppMode) {
    self.mode.set_if_changed(mode);
  }

  /// Whether the startup World Generator UI (`Water` or `Terrain`) is active.
  pub fn generating(&self) -> bool {
    self.mode() != AppMode::Game
  }

  /// Exits the World Generator UI and hands over to [`AppMode::Game`] / PauseMenu.
  pub fn finish_generating(&self) {
    self.mode.set_if_changed(AppMode::Game);
  }

  /// Target canvas size `(width, height)` in pixels.
  pub fn size(&self) -> (u32, u32) {
    self.size.value()
  }

  /// Requests pointer lock on the canvas. Must run inside a user gesture
  /// (click handler); once granted, `pointerlockchange` unpauses.
  pub fn resume(&self) {
    self.canvas.request_pointer_lock();
  }

  /// Enters or exits document fullscreen and updates the signal. Must run
  /// inside a user gesture. The resulting window `resize` updates
  /// [`size`](AppState::size).
  pub fn toggle_fullscreen(&self) {
    let document = window().document().expect("should have a document");
    if self.fullscreen() {
      document.exit_fullscreen();
      self.fullscreen.set_if_changed(false);
    } else {
      document
        .document_element()
        .expect("document should have document element")
        .request_fullscreen()
        .unwrap();
      self.fullscreen.set_if_changed(true);
    }
  }
}
