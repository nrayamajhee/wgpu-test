//! Composable `fluid` UI primitives styled with Tailwind v4 and the frosted-glass
//! design system in `src/tailwind.css`.
//!
//! Every component returns a `web_sys::Element` so it composes directly inside
//! `fluid_macro::html!` via `{ component(...) }`. Because Tailwind v4 scans
//! `.rs` files statically (`@source "./**/*.rs"`), all utility class names are
//! written out whole as string literals.

use std::rc::Rc;

use fluid_macro::html;
use web_sys::{Element, Event};

/// Frosted-glass action button with a static label.
///
/// Inherits the base `button` design-system styling from `src/tailwind.css`
/// and composes directly inside `html!` via `{ button("Save", move |_| ...) }`.
pub fn button(label: impl Into<String>, on_click: impl FnMut(Event) + 'static) -> Element {
  let label = label.into();
  html! {
    button type="button" @click={ on_click } {
      { label }
    }
  }
}

/// Frosted-glass action button whose label updates reactively whenever any
/// `fluid` signal read by `label` changes.
pub fn reactive_button(
  mut label: impl FnMut() -> String + 'static,
  on_click: impl FnMut(Event) + 'static,
) -> Element {
  html! {
    button type="button" @click={ on_click } {
      { move || label() }
    }
  }
}

/// Frosted-glass external link styled identically to [`button`] (via `.button`),
/// opening in a new tab with `rel="noopener"`.
pub fn link_button(label: impl Into<String>, href: &str) -> Element {
  let label = label.into();
  html! {
    a
      class="button"
      href={ href }
      target="_blank"
      rel="noopener"
    {
      { label }
    }
  }
}

/// Sleek two-option segmented toggle control (for example `[Smooth] [Flat]`).
///
/// Renders two side-by-side `<button type="button">` segments inside a dark
/// translucent pill container with `role="group"` and reactive `aria-pressed`
/// state. Clicking the left segment invokes `on_change(false)` and clicking
/// the right segment invokes `on_change(true)`; active styling reactively
/// follows any `fluid` signals read by `is_on` (including preset loads and
/// resets).
pub fn toggle(
  aria_label: &str,
  off_label: &str,
  on_label: &str,
  is_on: impl Fn() -> bool + 'static,
  on_change: impl Fn(bool) + 'static,
) -> Element {
  let is_on = Rc::new(is_on);
  let on_change = Rc::new(on_change);

  let off_active = is_on.clone();
  let off_inactive = is_on.clone();
  let off_pressed = is_on.clone();
  let set_off = on_change.clone();

  let on_active = is_on.clone();
  let on_inactive = is_on.clone();
  let on_pressed = is_on;
  let set_on = on_change;

  let off_text = off_label.to_owned();
  let on_text = on_label.to_owned();

  html! {
    div
      role="group"
      aria-label={ aria_label }
      class="grid grid-cols-2 gap-1 rounded-[var(--radius-ui)] border border-white/15 bg-black/25 p-0.5"
    {
      button
        type="button"
        class="rounded-[4px] border px-2.5 py-1.5 text-xs font-semibold leading-none backdrop-blur-none transition-colors active:translate-y-0"
        class:"border-white/25 bg-white/25 text-white shadow-sm hover:bg-white/30"={ move || !off_active() }
        class:"border-transparent bg-transparent text-white/65 hover:bg-white/10 hover:text-white/90"={ move || off_inactive() }
        aria-pressed={ move || if !off_pressed() { "true" } else { "false" } }
        @click={ move |_| set_off(false) }
      {
        { off_text }
      }
      button
        type="button"
        class="rounded-[4px] border px-2.5 py-1.5 text-xs font-semibold leading-none backdrop-blur-none transition-colors active:translate-y-0"
        class:"border-white/25 bg-white/25 text-white shadow-sm hover:bg-white/30"={ move || on_active() }
        class:"border-transparent bg-transparent text-white/65 hover:bg-white/10 hover:text-white/90"={ move || !on_inactive() }
        aria-pressed={ move || if on_pressed() { "true" } else { "false" } }
        @click={ move |_| set_on(true) }
      {
        { on_text }
      }
    }
  }
}

/// Collapsible frosted-glass `<details open>` card with a clickable `<summary>`
/// heading and composable child elements.
pub fn accordion(title: &str, children: Vec<Element>) -> Element {
  let title = title.to_owned();
  html! {
    details
      open={ true }
      class="pointer-events-auto rounded-[var(--radius-ui)] border-2 border-white/10 bg-white/20 p-2.5 backdrop-blur-[10px]"
    {
      summary class="cursor-pointer select-none text-sm font-semibold text-white" {
        { title }
      }
      { children }
    }
  }
}
