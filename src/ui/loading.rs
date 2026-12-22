//! Loading status store ([`LoadingState`]), backdrop ([`Backdrop`]), and
//! full-viewport overlay ([`LoadingScreen`]).

use std::rc::Rc;

use fluid::{Context, Signal};
use fluid_macro::html;
use gloo_utils::window;
use js_sys::Promise;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::Element;

/// Reactive loading store shared between async loading flows (startup, world
/// launch, saved-game load) and [`LoadingScreen`].
///
/// Holds `Some(message)` while loading is in progress and `None` once loading
/// finishes. Updating the status notifies any reactive `fluid` effects
/// subscribed to [`LoadingState::is_loading`] or [`LoadingState::message`].
pub struct LoadingState {
  /// Current loading step label, or `None` once loading has completed.
  status: Rc<Signal<Option<String>>>,
  /// What covers the scene behind the status text.
  backdrop: Rc<Signal<Backdrop>>,
}

/// What [`LoadingScreen`] shows behind its status text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backdrop {
  /// Solid black (startup, before the skybox has loaded); blocks pointer events.
  Black,
  /// Transparent (`pointer-events-none`): the status text shows over the live
  /// scene while it builds or while launching a world.
  Clear,
}

impl LoadingState {
  /// Creates a new loading store initialized with `initial` status text.
  pub fn new(ctx: &Context, initial: impl Into<String>) -> Self {
    Self {
      status: ctx.create_signal(Some(initial.into())),
      backdrop: ctx.create_signal(Backdrop::Black),
    }
  }

  /// Updates the current loading step message.
  pub fn set_status(&self, message: impl Into<String>) {
    self.status.set(Some(message.into()));
  }

  /// Removes the backdrop so the scene shows behind the status text.
  pub fn reveal_scene(&self) {
    self.backdrop.set(Backdrop::Clear);
  }

  /// Marks loading complete (`status = None`), hiding [`LoadingScreen`]; later
  /// loads (launching a world) show over the scene.
  pub fn finish(&self) {
    self.status.set(None);
    self.backdrop.set(Backdrop::Clear);
  }

  /// What currently covers the scene.
  pub fn backdrop(&self) -> Backdrop {
    *self.backdrop.get()
  }

  /// Whether the application is still loading.
  pub fn is_loading(&self) -> bool {
    self.status.with(Option::is_some)
  }

  /// Current loading status message, if still loading.
  pub fn message(&self) -> Option<String> {
    self.status.cloned()
  }

  /// Updates the status message and yields one animation frame so the browser
  /// paints the updated text before synchronous CPU work begins.
  pub async fn step(&self, message: impl Into<String>) {
    self.set_status(message);
    yield_frame().await;
  }
}

/// Yields to the browser for one animation frame so pending DOM updates paint.
pub async fn yield_frame() {
  let promise = Promise::new(&mut |resolve, _| {
    let _ = window().request_animation_frame(resolve.unchecked_ref());
  });
  let _ = JsFuture::from(promise).await;
}

/// Full-viewport loading overlay: center-aligned status text driven by
/// [`LoadingState`] over its [`Backdrop`].
pub struct LoadingScreen;

impl LoadingScreen {
  /// Builds the loading overlay element owned by `ctx`; append it to the DOM
  /// before async startup begins.
  pub fn new(ctx: &Context, loading: &Rc<LoadingState>) -> Element {
    let show = loading.clone();
    let hide = loading.clone();
    let msg = loading.clone();
    let black = loading.clone();
    let covers = loading.clone();
    ctx.run(|| {
      html! {
        div
          class="fixed inset-0 z-50 place-items-center p-5"
          class:grid={ move || show.is_loading() }
          class:hidden={ move || !hide.is_loading() }
          class:pointer-events-none={ move || covers.backdrop() == Backdrop::Clear }
          class:bg-black={ move || black.backdrop() == Backdrop::Black }
        {
          div class="relative flex items-center gap-3" {
            // Spinner: a faint ring whose top and left edges are solid, rotating.
            div class="size-5 shrink-0 animate-spin rounded-full border-2 border-white/20 border-t-white border-l-white" {}
            p class="select-none text-lg font-medium leading-snug tracking-[0.01em] text-white [text-shadow:0_1px_8px_rgba(0,0,0,0.6)]" {
              #text{ |msg| msg.message().unwrap_or_default() }
            }
          }
        }
      }
    })
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn loading_state_tracks_status_and_completion() {
    let ctx = Context::new();
    let state = LoadingState::new(&ctx, "Loading Player");
    assert!(state.is_loading());
    assert_eq!(state.message().as_deref(), Some("Loading Player"));

    state.set_status("Loading Land");
    assert!(state.is_loading());
    assert_eq!(
      state.message().as_deref(),
      Some("Loading Land")
    );

    state.finish();
    assert!(!state.is_loading());
    assert_eq!(state.message(), None);
  }
}
