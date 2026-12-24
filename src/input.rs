//! Scene input: browser events → [`EventQueue`] → [`InputState`].
//!
//! Listeners only record [`Event`]s. The frame loop drains the queue once
//! per frame and folds the events into [`InputState`] in order, which scene
//! objects then read. Ordering is preserved, so a key pressed and released
//! within one frame still shows up as [`just_pressed`](InputState::just_pressed).
//!
//! UI concerns (pause, fullscreen, resize) stay in
//! [`AppState`](crate::ui::AppState) and don't go through here.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

/// A scene-relevant browser event.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
  /// Key went down, by `KeyboardEvent.code` (auto-repeats are not recorded).
  KeyDown(String),
  /// Key went up, by `KeyboardEvent.code`.
  KeyUp(String),
  /// Relative mouse movement in pixels (`movementX`, `movementY`).
  MouseMove(i32, i32),
  /// Wheel scroll; positive = scroll down / zoom out.
  Wheel(f32),
  /// Wheel scroll with Cmd or Ctrl; positive = scroll down / wider lens.
  Lens(f32),
  /// Window lost focus; every held key is released.
  Blur,
}

/// Events recorded since the last frame. Cloning shares the same queue.
#[derive(Clone, Default)]
pub struct EventQueue {
  /// Pending events, oldest first.
  events: Rc<RefCell<Vec<Event>>>,
}

impl EventQueue {
  /// Creates an empty queue with no listeners.
  pub fn new() -> Self {
    Self::default()
  }

  /// Records an event.
  pub fn push(&self, event: Event) {
    self.events.borrow_mut().push(event);
  }

  /// Removes and returns all pending events, oldest first.
  pub fn drain(&self) -> Vec<Event> {
    std::mem::take(&mut *self.events.borrow_mut())
  }

  /// Installs window listeners that feed this queue: `keydown` (ignoring
  /// auto-repeats), `keyup`, `blur`, `mousemove` (only while pointer lock is
  /// active), and `wheel` (falling back to `deltaX` on Shift+scroll for
  /// macOS; with Cmd or Ctrl it's [`Event::Lens`]). Call once.
  pub fn register(&self) {
    use fluid::{add_event_and_forget, listen as listen_with, ListenerOptions};
    use gloo_utils::window;
    use wasm_bindgen::JsCast;
    use web_sys::{KeyboardEvent, MouseEvent, WheelEvent};

    let listen = |name: &str, to_event: fn(web_sys::Event) -> Option<Event>| {
      let queue = self.clone();
      add_event_and_forget(&window(), name, move |e| {
        if let Some(event) = to_event(e) {
          queue.push(event);
        }
      });
    };
    listen("keydown", |e| {
      let e = e.dyn_into::<KeyboardEvent>().ok()?;
      (!e.repeat()).then(|| Event::KeyDown(e.code()))
    });
    listen("keyup", |e| {
      Some(Event::KeyUp(e.dyn_into::<KeyboardEvent>().ok()?.code()))
    });
    listen("blur", |_| Some(Event::Blur));
    // Only with the pointer captured: playing without it (resumed by Escape),
    // moving to click the world mustn't swing the camera.
    listen("mousemove", |e| {
      gloo_utils::document().pointer_lock_element()?;
      let e = e.dyn_into::<MouseEvent>().ok()?;
      Some(Event::MouseMove(e.movement_x(), e.movement_y()))
    });
    let queue = self.clone();
    // Not passive, so Ctrl or Cmd + scroll doesn't zoom the page too. The
    // modifier is the event's own: a touchpad pinch arrives as Ctrl + scroll
    // with no key down.
    let options = ListenerOptions::new().passive(false);
    std::mem::forget(listen_with::<WheelEvent>(&window(), "wheel", options, move |e| {
      // With Shift, macOS turns a mouse wheel's scroll sideways.
      let delta = if e.shift_key() && e.delta_y() == 0. { e.delta_x() } else { e.delta_y() } as f32;
      queue.push(if e.ctrl_key() || e.meta_key() {
        e.prevent_default();
        Event::Lens(delta)
      } else {
        Event::Wheel(delta)
      });
    }));
  }
}

/// Input as of the current frame, built by [`InputState::apply`].
///
/// Per-frame fields (`pressed`, `released`, `mouse_delta`, `wheel`, `lens`) are
/// reset at the start of each `apply`; `held` persists across frames.
#[derive(Default, Debug)]
pub struct InputState {
  /// Keys currently down.
  held: HashSet<String>,
  /// Keys that went down this frame (even if already released again).
  pressed: HashSet<String>,
  /// Keys pressed in frames no simulation step has followed yet.
  waiting: HashSet<String>,
  /// Keys that went up this frame.
  released: HashSet<String>,
  /// Summed mouse movement this frame, in pixels.
  mouse_delta: (i32, i32),
  /// Summed wheel scroll this frame.
  wheel: f32,
  /// Summed Cmd or Ctrl + wheel scroll this frame.
  lens: f32,
}

impl InputState {
  /// Clears per-frame edge events (`pressed`, `released`, `mouse_delta`,
  /// `wheel`, `lens`) while keeping `held` keys intact. Used between fixed-timestep
  /// physics sub-steps within the same render frame so edge triggers like jump
  /// or board/exit fire at most once per frame.
  pub fn clear_edge_events(&mut self) {
    self.pressed.clear();
    self.released.clear();
    self.mouse_delta = (0, 0);
    self.wheel = 0.;
    self.lens = 0.;
  }

  /// Call each frame before the simulation's steps, with whether there are any:
  /// what was pressed in frames without one counts in the next that has. A
  /// screen faster than the simulation would lose every other press otherwise.
  pub fn keep_for_steps(&mut self, stepping: bool) {
    if stepping {
      self.pressed.extend(self.waiting.drain());
    } else {
      self.waiting.extend(self.pressed.iter().cloned());
    }
  }

  /// Starts a new frame by clearing edge events, then folds `events` in order.
  /// [`Event::Blur`] drains all currently held keys into `released`.
  pub fn apply(&mut self, events: impl IntoIterator<Item = Event>) {
    self.clear_edge_events();
    for event in events {
      match event {
        Event::KeyDown(code) => {
          self.held.insert(code.clone());
          self.pressed.insert(code);
        }
        Event::KeyUp(code) => {
          self.held.remove(&code);
          self.released.insert(code);
        }
        Event::MouseMove(dx, dy) => {
          self.mouse_delta.0 += dx;
          self.mouse_delta.1 += dy;
        }
        Event::Wheel(delta) => self.wheel += delta,
        Event::Lens(delta) => self.lens += delta,
        Event::Blur => self.released.extend(self.held.drain()),
      }
    }
  }

  /// Whether key `code` is down at the end of this frame.
  pub fn is_held(&self, code: &str) -> bool {
    self.held.contains(code)
  }

  /// Whether key `code` went down during this frame.
  pub fn just_pressed(&self, code: &str) -> bool {
    self.pressed.contains(code)
  }

  /// Whether key `code` went up during this frame.
  pub fn just_released(&self, code: &str) -> bool {
    self.released.contains(code)
  }

  /// Whether key `code` should count as active this frame: held, or tapped
  /// (pressed and released) within it.
  pub fn is_active(&self, code: &str) -> bool {
    self.is_held(code) || self.just_pressed(code)
  }

  /// Whether either Shift key is held.
  pub fn shift(&self) -> bool {
    self.is_held("ShiftLeft") || self.is_held("ShiftRight")
  }

  /// Summed mouse movement this frame, in pixels.
  pub fn mouse_delta(&self) -> (i32, i32) {
    self.mouse_delta
  }

  /// Summed wheel scroll this frame; positive = zoom out.
  pub fn wheel(&self) -> f32 {
    self.wheel
  }

  /// The same, leaving none for anything else.
  pub fn take_wheel(&mut self) -> f32 {
    std::mem::take(&mut self.wheel)
  }

  /// Summed Cmd or Ctrl + wheel scroll this frame; positive = wider lens.
  pub fn lens(&self) -> f32 {
    self.lens
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn key(code: &str) -> String {
    code.to_owned()
  }

  #[test]
  fn tap_within_one_frame_is_seen() {
    let mut input = InputState::default();
    input.apply([Event::KeyDown(key("KeyA")), Event::KeyUp(key("KeyA"))]);
    assert!(!input.is_held("KeyA"));
    assert!(input.just_pressed("KeyA"));
    assert!(input.is_active("KeyA"));
    input.apply([]);
    assert!(!input.is_active("KeyA"));
  }

  #[test]
  fn a_press_waits_for_the_next_step_and_counts_once() {
    let mut input = InputState::default();
    input.apply([Event::KeyDown(key("KeyA"))]);
    input.keep_for_steps(false);
    input.apply([Event::KeyUp(key("KeyA"))]);
    assert!(!input.just_pressed("KeyA"), "once a frame to everything else");
    input.keep_for_steps(true);
    assert!(input.just_pressed("KeyA"));
    input.clear_edge_events();
    input.apply([]);
    input.keep_for_steps(true);
    assert!(!input.just_pressed("KeyA"));
  }

  #[test]
  fn held_persists_and_blur_releases() {
    let mut input = InputState::default();
    input.apply([Event::KeyDown(key("ShiftLeft"))]);
    input.apply([]);
    assert!(input.shift());
    assert!(!input.just_pressed("ShiftLeft"));
    input.apply([Event::Blur]);
    assert!(!input.shift());
    assert!(input.just_released("ShiftLeft"));
  }

  #[test]
  fn mouse_and_wheel_sum_per_frame() {
    let mut input = InputState::default();
    input.apply([Event::MouseMove(1, 2), Event::MouseMove(3, -1), Event::Wheel(5.), Event::Lens(2.), Event::Lens(1.)]);
    assert_eq!(input.mouse_delta(), (4, 1));
    assert_eq!((input.wheel(), input.lens()), (5., 3.), "the lens doesn't zoom the camera");
    input.apply([]);
    assert_eq!(input.mouse_delta(), (0, 0));
    assert_eq!((input.wheel(), input.lens()), (0., 0.));
  }
}
