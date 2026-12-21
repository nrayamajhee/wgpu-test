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
use gloo_utils::{body, document, window};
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
  /// A die: rolls a random value.
  pub const DICE: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" aria-hidden="true"><rect x="4" y="4" width="16" height="16" rx="3"/><circle cx="9" cy="9" r="0.6" fill="currentColor"/><circle cx="15" cy="15" r="0.6" fill="currentColor"/><circle cx="15" cy="9" r="0.6" fill="currentColor"/><circle cx="9" cy="15" r="0.6" fill="currentColor"/><circle cx="12" cy="12" r="0.6" fill="currentColor"/></svg>"#;
  /// A triangle mesh: wireframe view off (outline only).
  pub const WIREFRAME: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linejoin="round" class="h-4 w-4" aria-hidden="true"><path d="M12 3.5L21 19.5H3z"/><path d="M7.5 11.5h9M12 19.5L7.5 11.5M12 19.5l4.5-8"/></svg>"#;
  /// A ball on the ground: ambient occlusion view off.
  pub const OCCLUSION: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" class="h-4 w-4" aria-hidden="true"><circle cx="12" cy="10.5" r="7"/><path d="M3 20.5h18"/></svg>"#;
  /// The same ball, shaded toward the ground: ambient occlusion view on.
  /// Grass level of detail view: three blades, off and filled.
  pub const GRASS_LOD: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" aria-hidden="true"><path d="M6 20.5c0-6 -1.5-9 -3-12c3 2 4.5 6 5 12M12 20.5c0-7 0-11 0-16c1.5 4 1.5 10 1 16M18 20.5c0-6 1.5-9 3-12c-3 2-4.5 6-5 12"/><path d="M3 20.5h18"/></svg>"#;
  pub const GRASS_LOD_ON: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" aria-hidden="true"><path d="M6 20.5c0-6 -1.5-9 -3-12c3 2 4.5 6 5 12z" fill="currentColor" fill-opacity="0.6"/><path d="M12 20.5c0-7 0-11 0-16c1.5 4 1.5 10 1 16z" fill="currentColor" fill-opacity="0.6"/><path d="M18 20.5c0-6 1.5-9 3-12c-3 2-4.5 6-5 12z" fill="currentColor" fill-opacity="0.6"/><path d="M3 20.5h18"/></svg>"#;
  pub const OCCLUSION_ON: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" class="h-4 w-4" aria-hidden="true"><circle cx="12" cy="10.5" r="7"/><path d="M5 10.5a7 7 0 0 0 14 0z" fill="currentColor" fill-opacity="0.6" stroke="none"/><path d="M3 20.5h18"/></svg>"#;
  /// The same mesh, filled: wireframe view on.
  pub const WIREFRAME_ON: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linejoin="round" class="h-4 w-4" aria-hidden="true"><path d="M12 3.5L21 19.5H3z" fill="currentColor" fill-opacity="0.35"/><path d="M7.5 11.5h9M12 19.5L7.5 11.5M12 19.5l4.5-8"/></svg>"#;
  /// Downward chevron (an open accordion; turned to point right when closed).
  pub const CHEVRON: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" aria-hidden="true"><path d="M6 9l6 6 6-6"/></svg>"#;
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
      "pointer-events-none fixed z-[60] hidden whitespace-nowrap rounded-[var(--radius-ui)] border border-white/15 bg-black/80 px-2 py-1 text-xs font-semibold text-white shadow-lg backdrop-blur-[10px]",
    );
    let _ = el.set_attribute("role", "tooltip");
    body().append_child(&el).ok()?;
    *cell.borrow_mut() = Some(el.clone());
    Some(el)
  })
}

/// Where (left, top) a popup of `size` goes for the box `[left, top, width,
/// height]` in a window of `window`: centered above it, or below it if there's no
/// room, and never past the window's edges.
fn popup_place([left, top, width, height]: [f64; 4], size: (f64, f64), window: (f64, f64)) -> (f64, f64) {
  /// Distance (px) from the box, and at least this much from the window's edges.
  const GAP: f64 = 6.;
  let x = (left + (width - size.0) / 2.).min(window.0 - size.0 - GAP).max(GAP);
  let above = top - GAP - size.1;
  let y = if above >= GAP { above } else { top + height + GAP };
  (x, y)
}

/// Shows the shared popup with `text` by `target` (see [`popup_place`]). Its size
/// depends on the text, so it's measured once shown, before the browser paints it.
fn show_popup(target: &Element, text: &str) {
  let Some(el) = popup_element() else { return };
  let rect = target.get_bounding_client_rect();
  el.set_text_content(Some(text));
  // At the corner, where the window's edge can't squeeze it.
  let _ = el.set_attribute("style", "left: 0; top: 0;");
  let _ = el.class_list().remove_1("hidden");
  let own = el.get_bounding_client_rect();
  let side = |side: Result<wasm_bindgen::JsValue, _>| side.ok().and_then(|s| s.as_f64()).unwrap_or(f64::MAX);
  let screen = (side(window().inner_width()), side(window().inner_height()));
  let (x, y) = popup_place([rect.left(), rect.top(), rect.width(), rect.height()], (own.width(), own.height()), screen);
  let _ = el.set_attribute("style", &format!("left: {x}px; top: {y}px;"));
}

/// Hides the shared popup.
fn hide_popup() {
  POPUP.with(|cell| {
    if let Some(el) = cell.borrow().as_ref() {
      let _ = el.class_list().add_1("hidden");
    }
  });
}

/// Attaches a floating text popup (tooltip) to `target`: shown above it (below, at
/// the top of the window) on hover or keyboard focus, hidden on leave, blur, press, or click.
///
/// Register it before `target`'s own click action (see [`icon_button`]): an
/// action that removes `target` (deleting a save row) also drops its later
/// listeners, and a removed element never gets `mouseleave` or `blur`, so a
/// hide registered after the action would never run and the popup would stay.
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
  for name in ["mouseleave", "blur", "pointerdown", "click"] {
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
    {}
  };
  el.set_inner_html(icon);
  // Popup first: its hide-on-click must run before an action that removes the button.
  popup(&el, label);
  listen::<Event>(&el, "click", ListenerOptions::new(), on_click).owned();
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
    {
      { off }
      { on }
    }
  };
  // Popup first: its hide-on-click must run before the action.
  popup(&el, label);
  listen::<Event>(&el, "click", ListenerOptions::new(), on_click).owned();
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

/// Segmented toggle control (for example `[Smooth] [Flat]`): one button per
/// `(label, value)` of `options`, side by side and equally wide, of which one is
/// pressed.
///
/// Clicking a segment invokes `on_change` with its value. The pressed one is
/// that of `selected`, and follows any `fluid` signals it reads (including preset
/// loads and resets).
pub fn toggle<T: Copy + PartialEq + 'static>(
  aria_label: &str,
  options: &[(&str, T)],
  selected: impl Fn() -> T + 'static,
  on_change: impl Fn(T) + 'static,
) -> Element {
  let selected = Rc::new(selected);
  let on_change = Rc::new(on_change);
  let segments: Vec<Element> = options
    .iter()
    .map(|&(label, value)| {
      let selected = selected.clone();
      let on_change = on_change.clone();
      segment(html! { span { { label } } }, move || selected() == value, move |_| on_change(value))
    })
    .collect();
  toggle_group(aria_label, segments)
}

/// A switch for one of [`toggle_buttons`]: labelled `off_label`, or
/// `on_label` and pressed while `is_on()`.
pub struct ToggleButton {
  pub off_label: &'static str,
  pub on_label: &'static str,
  pub is_on: Rc<dyn Fn() -> bool>,
  pub on_click: Box<dyn FnMut(Event)>,
}

/// Buttons that each switch something on and off, framed as one [`toggle`]
/// group. Both labels share one grid cell, the other one invisible, so a
/// button keeps the wider label's width when it switches.
pub fn toggle_buttons(aria_label: &str, buttons: Vec<ToggleButton>) -> Element {
  let segments: Vec<Element> = buttons
    .into_iter()
    .map(|b| {
      let (show_on, show_off, pressed) = (b.is_on.clone(), b.is_on.clone(), b.is_on);
      let label = html! {
        span class="grid" {
          span class="[grid-area:1/1]" class:invisible={ move || show_off() } { { b.off_label } }
          span class="[grid-area:1/1]" class:invisible={ move || !show_on() } { { b.on_label } }
        }
      };
      segment(label, move || pressed(), b.on_click)
    })
    .collect();
  toggle_group(aria_label, segments)
}

/// The frame of a [`toggle`]: its segments side by side, equally wide.
fn toggle_group(aria_label: &str, segments: Vec<Element>) -> Element {
  html! {
    div
      role="group"
      aria-label={ aria_label }
      class="grid auto-cols-fr grid-flow-col gap-1 rounded-[var(--radius-ui)] border border-white/15 bg-black/25 p-0.5"
    {
      { segments }
    }
  }
}

/// One button of a [`toggle`], lit and `aria-pressed` while `is_on()`.
fn segment(label: Element, is_on: impl Fn() -> bool + 'static, on_click: impl FnMut(Event) + 'static) -> Element {
  let is_on = Rc::new(is_on);
  let (active, inactive, pressed) = (is_on.clone(), is_on.clone(), is_on);
  html! {
    button
      type="button"
      class="rounded-[4px] border px-2.5 py-1.5 text-xs font-semibold leading-none backdrop-blur-none transition-colors active:translate-y-0"
      class:"border-white/25 bg-white/25 text-white shadow-sm hover:bg-white/30"={ move || active() }
      class:"border-transparent bg-transparent text-white/65 hover:bg-white/10 hover:text-white/90"={ move || !inactive() }
      aria-pressed={ move || if pressed() { "true" } else { "false" } }
      @click={ on_click }
    {
      { label }
    }
  }
}

/// Collapsible frosted-glass card: a native `<details open>` whose
/// `<summary>` heading (`title` and a chevron) folds its [`section`]s away.
/// Always at its full height: put cards in a [`card_stack`] to scroll them
/// together.
pub fn accordion(title: &str, children: Vec<Element>) -> Element {
  let title = title.to_owned();
  let chevron = html! {
    span class="grid place-items-center text-white/60 transition-transform -rotate-90 group-open:rotate-0" {}
  };
  chevron.set_inner_html(icons::CHEVRON);
  html! {
    details
      open={ true }
      class="group pointer-events-auto shrink-0 divide-y divide-white/10 rounded-[var(--radius-ui)] border-2 border-white/10 bg-black/35 px-3 backdrop-blur-[10px]"
    {
      summary class="flex cursor-pointer list-none select-none items-center justify-between py-3 text-sm font-bold tracking-wide text-white [&::-webkit-details-marker]:hidden" {
        span { { title } }
        { chevron }
      }
      { children }
    }
  }
}

/// Invisible column holding [`accordion`] cards at full height, scrolling them
/// together (styled `.panel-scroll` scrollbar in `src/tailwind.css`) once they
/// outgrow the space. As tall as its cards, so the space below stays free for
/// dragging the globe.
pub fn card_stack(cards: Vec<Element>) -> Element {
  html! {
    div class="panel-scroll pointer-events-auto flex min-h-0 flex-col gap-2.5 overflow-y-auto" {
      { cards }
    }
  }
}

/// Collapsible group of one noise's settings (seed, size, details,
/// persistence, lacunarity and what shapes it) inside a [`section`]: a native
/// `<details>`, closed at first, headed by what the noise makes (`title`) and
/// what kind of noise it is (`kind`, e.g. `fBm · OpenSimplex`).
pub fn noise_group(title: &str, kind: &str, children: Vec<Element>) -> Element {
  let (title, kind) = (title.to_owned(), kind.to_owned());
  let chevron = html! {
    span class="grid shrink-0 place-items-center text-white/50 transition-transform -rotate-90 group-open/noise:rotate-0" {}
  };
  chevron.set_inner_html(icons::CHEVRON);
  html! {
    details class="group/noise mt-2 rounded-[6px] border border-white/10 bg-white/5 px-2" {
      summary class="flex cursor-pointer list-none select-none items-center justify-between gap-2 py-1.5 [&::-webkit-details-marker]:hidden" {
        span class="flex min-w-0 flex-col" {
          span class="text-xs font-semibold text-white/85" { { title } }
          span class="text-[10px] leading-tight text-white/50" { { kind } }
        }
        { chevron }
      }
      div class="pb-2" {
        { children }
      }
    }
  }
}

/// Non-collapsible titled group of controls inside an [`accordion`], headed by a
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

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn popups_stay_on_screen() {
    let window = (1000., 600.);
    let size = (120., 24.);
    let button = |x: f64, y: f64| [x, y, 32., 32.];
    // Centered above, where there's room.
    assert_eq!(popup_place(button(500., 300.), size, window), (456., 270.));
    // Below at the top, and pushed in at the sides.
    assert_eq!(popup_place(button(500., 16.), size, window), (456., 54.));
    assert_eq!(popup_place(button(960., 16.), size, window).0, 1000. - 120. - 6.);
    assert_eq!(popup_place(button(2., 300.), size, window).0, 6.);
  }
}
