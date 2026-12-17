//! Startup loading store ([`LoadingState`]) and overlay ([`LoadingScreen`]).

use std::rc::Rc;

use fluid::{Context, Signal};
use fluid_macro::html;
use gloo_utils::window;
use js_sys::Promise;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::Element;

/// Reactive loading store shared between startup code and [`LoadingScreen`].
///
/// Holds `Some(message)` while startup is in progress and `None` once loading
/// finishes. Updating the status notifies any reactive `fluid` effects
/// subscribed to [`LoadingState::is_loading`] or [`LoadingState::message`].
pub struct LoadingState {
  /// Current loading step label, or `None` once startup has completed.
  status: Rc<Signal<Option<String>>>,
}

impl LoadingState {
  /// Creates a new loading store initialized with `initial` status text.
  pub fn new(ctx: &Context, initial: impl Into<String>) -> Self {
    Self {
      status: ctx.create_signal(Some(initial.into())),
    }
  }

  /// Updates the current loading step message.
  pub fn set_status(&self, message: impl Into<String>) {
    self.status.set(Some(message.into()));
  }

  /// Marks startup complete (`status = None`), hiding [`LoadingScreen`].
  pub fn finish(&self) {
    self.status.set(None);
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

/// Full-viewport startup loading overlay with a dark-mode blue-hour gradient
/// backdrop and center-aligned status text driven by [`LoadingState`].
pub struct LoadingScreen;

impl LoadingScreen {
  /// Builds the loading overlay element owned by `ctx`; append it to the DOM
  /// before async startup begins.
  pub fn new(ctx: &Context, loading: &Rc<LoadingState>) -> Element {
    let show = loading.clone();
    let hide = loading.clone();
    let msg = loading.clone();
    ctx.run(|| {
      html! {
        div
          class="loading-backdrop fixed inset-0 z-50 place-items-center p-5"
          class:grid={ move || show.is_loading() }
          class:hidden={ move || !hide.is_loading() }
        {
          p class="select-none text-center text-lg font-medium leading-snug tracking-[0.01em] text-white" {
            #text{ |msg| msg.message().unwrap_or_default() }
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
    let state = LoadingState::new(&ctx, "Loading player...");
    assert!(state.is_loading());
    assert_eq!(state.message().as_deref(), Some("Loading player..."));

    state.set_status("Generating planet land mesh...");
    assert!(state.is_loading());
    assert_eq!(
      state.message().as_deref(),
      Some("Generating planet land mesh...")
    );

    state.finish();
    assert!(!state.is_loading());
    assert_eq!(state.message(), None);
  }
}
