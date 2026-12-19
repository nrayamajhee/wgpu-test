//! Composable `fluid` UI primitives styled with Tailwind v4 and the frosted-glass
//! design system in `src/tailwind.css`.
//!
//! Every component returns a `web_sys::Element` so it composes directly inside
//! `fluid_macro::html!` via `{ component(...) }`. Because Tailwind v4 scans
//! `.rs` files statically (`@source "./**/*.rs"`), all utility class names are
//! written out whole as string literals.

use std::cell::RefCell;
use std::rc::Rc;

use fluid::{listen, ListenerOptions};
use fluid_macro::html;
use gloo_utils::{body, document};
use web_sys::{Element, Event};

/// Inline SVG icon markup (24×24 stroke icons drawn in `currentColor`).
pub mod icons {
  /// Folder-open icon used for **Load**.
  pub const LOAD: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" aria-hidden="true"><path d="M3 7.5V6a2 2 0 0 1 2-2h4l2 2h6a2 2 0 0 1 2 2v1.5"/><path d="M3 9.5h18l-2 8.5a2 2 0 0 1-2 1.5H6a2 2 0 0 1-2-1.5z"/></svg>"#;
  /// Trash-can icon used for **Delete**.
  pub const DELETE: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" aria-hidden="true"><path d="M4 7h16"/><path d="M9 7V4.5h6V7"/><path d="M6 7l1 12a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-12"/><path d="M10 11v6M14 11v6"/></svg>"#;
  /// Check-mark icon used to confirm.
  pub const CONFIRM: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" aria-hidden="true"><path d="M5 12.5l4.5 4.5L19 7.5"/></svg>"#;
  /// Outward-corners icon used to enter fullscreen.
  pub const FULLSCREEN: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" aria-hidden="true"><path d="M4 9V4h5M15 4h5v5M20 15v5h-5M9 20H4v-5"/></svg>"#;
  /// Inward-corners icon used to exit fullscreen.
  pub const EXIT_FULLSCREEN: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" aria-hidden="true"><path d="M9 4v5H4M20 9h-5V4M15 20v-5h5M4 15h5v5"/></svg>"#;
  /// Cross icon used to cancel.
  pub const CANCEL: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" aria-hidden="true"><path d="M6 6l12 12M18 6L6 18"/></svg>"#;
}

thread_local! {
  /// Shared floating popup element appended to `document.body` on first use.
  static POPUP: RefCell<Option<Element>> = const { RefCell::new(None) };
}

/// Returns the shared body-level popup element, creating it on first use.
fn popup_element() -> Option<Element> {
  POPUP.with(|cell| {
    if let Some(el) = cell.borrow().as_ref() {
      return Some(el.clone());
    }
    let el = document().create_element("div").ok()?;
    el.set_class_name(
      "pointer-events-none fixed z-[60] hidden -translate-x-1/2 -translate-y-full whitespace-nowrap rounded-[var(--radius-ui)] border border-white/15 bg-black/80 px-2 py-1 text-xs font-semibold text-white shadow-lg backdrop-blur-[10px]",
    );
    let _ = el.set_attribute("role", "tooltip");
    body().append_child(&el).ok()?;
    *cell.borrow_mut() = Some(el.clone());
    Some(el)
  })
}

/// Shows the shared popup with `text`, centered just above `target`.
fn show_popup(target: &Element, text: &str) {
  let Some(el) = popup_element() else { return };
  let rect = target.get_bounding_client_rect();
  el.set_text_content(Some(text));
  let _ = el.set_attribute(
    "style",
    &format!(
      "left: {}px; top: {}px;",
      rect.left() + rect.width() * 0.5,
      rect.top() - 6.0
    ),
  );
  let _ = el.class_list().remove_1("hidden");
}

/// Hides the shared popup.
fn hide_popup() {
  POPUP.with(|cell| {
    if let Some(el) = cell.borrow().as_ref() {
      let _ = el.class_list().add_1("hidden");
    }
  });
}

/// Attaches a floating text popup (tooltip) to `target`: shown above it on hover
/// or keyboard focus, hidden on leave, blur, or click.
///
/// The popup lives on `document.body` with fixed positioning, so scrolling
/// panels and frosted (`backdrop-filter`) ancestors never clip it. Listeners are
/// owned by the current `fluid` owner and drop with the component.
pub fn popup(target: &Element, text: &str) {
  for name in ["mouseenter", "focus"] {
    let anchor = target.clone();
    let text = text.to_owned();
    listen::<Event>(target, name, ListenerOptions::new(), move |_| {
      show_popup(&anchor, &text)
    })
    .owned();
  }
  for name in ["mouseleave", "blur", "click"] {
    listen::<Event>(target, name, ListenerOptions::new(), |_| hide_popup()).owned();
  }
}

/// Square icon-only frosted button rendering inline SVG `icon` markup (see
/// [`icons`]), labelled by `label` for assistive tech and in a hover [`popup`].
pub fn icon_button(icon: &str, label: &str, on_click: impl FnMut(Event) + 'static) -> Element {
  let aria = label.to_owned();
  let el = html! {
    button
      type="button"
      aria-label={ aria }
      class="grid h-8 w-8 shrink-0 place-items-center p-0"
      @click={ on_click }
    {}
  };
  el.set_inner_html(icon);
  popup(&el, label);
  el
}

/// Square icon-only frosted button that shows `on_icon` while `is_on()` is true
/// and `off_icon` otherwise (see [`icons`]), labelled by `label` for assistive
/// tech and in a hover [`popup`].
pub fn toggle_icon_button(
  off_icon: &str,
  on_icon: &str,
  label: &str,
  is_on: impl Fn() -> bool + 'static,
  on_click: impl FnMut(Event) + 'static,
) -> Element {
  let is_on = Rc::new(is_on);
  let (show_on, hide_on, show_off, hide_off) =
    (is_on.clone(), is_on.clone(), is_on.clone(), is_on);
  let on = html! {
    span class:contents={ move || show_on() } class:hidden={ move || !hide_on() } {}
  };
  on.set_inner_html(on_icon);
  let off = html! {
    span class:contents={ move || !show_off() } class:hidden={ move || hide_off() } {}
  };
  off.set_inner_html(off_icon);
  let aria = label.to_owned();
  let el = html! {
    button
      type="button"
      aria-label={ aria }
      class="grid h-8 w-8 shrink-0 place-items-center p-0"
      @click={ on_click }
    {
      { off }
      { on }
    }
  };
  popup(&el, label);
  el
}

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

/// Frosted-glass side panel grouping several [`section`]s in one card, scrolling
/// vertically (styled `.panel-scroll` scrollbar in `src/tailwind.css`) once its
/// content outgrows the available height. Shown only while `is_visible()` is `true`.
pub fn panel(is_visible: impl Fn() -> bool + 'static, children: Vec<Element>) -> Element {
  let is_visible = Rc::new(is_visible);
  let show = is_visible.clone();
  let hide = is_visible;
  html! {
    div
      class="panel-scroll pointer-events-auto min-h-0 flex-col divide-y divide-white/10 overflow-y-auto rounded-[var(--radius-ui)] border-2 border-white/10 bg-white/20 px-3 backdrop-blur-[10px]"
      class:flex={ move || show() }
      class:hidden={ move || !hide() }
    {
      { children }
    }
  }
}

/// Non-collapsible titled group of controls inside a [`panel`], headed by a
/// static label and separated from neighboring sections by a divider.
pub fn section(title: &str, children: Vec<Element>) -> Element {
  let title = title.to_owned();
  html! {
    div class="py-3" {
      h2 class="select-none text-xs font-semibold uppercase tracking-wider text-white/60" {
        { title }
      }
      { children }
    }
  }
}
