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

/// Inline SVG icon markup (24×24 icons drawn in `currentColor`).
pub mod icons {
  /// Folder-open icon used for **Load**.
  pub const LOAD: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" aria-hidden="true"><path d="M3 7.5V6a2 2 0 0 1 2-2h4l2 2h6a2 2 0 0 1 2 2v1.5"/><path d="M3 9.5h18l-2 8.5a2 2 0 0 1-2 1.5H6a2 2 0 0 1-2-1.5z"/></svg>"#;
  /// Check-mark icon used to confirm.
  pub const CONFIRM: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" aria-hidden="true"><path d="M5 12.5l4.5 4.5L19 7.5"/></svg>"#;
  /// Outward-corners icon used to enter fullscreen.
  pub const FULLSCREEN: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" aria-hidden="true"><path d="M4 9V4h5M15 4h5v5M20 15v5h-5M9 20H4v-5"/></svg>"#;
  /// Inward-corners icon used to exit fullscreen.
  pub const EXIT_FULLSCREEN: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" aria-hidden="true"><path d="M9 4v5H4M20 9h-5V4M15 20v-5h5M4 15h5v5"/></svg>"#;
  /// Die icon used to roll a random seed.
  pub const DICE: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" aria-hidden="true"><rect x="4" y="4" width="16" height="16" rx="3"/><circle cx="9" cy="9" r="0.6" fill="currentColor"/><circle cx="15" cy="15" r="0.6" fill="currentColor"/><circle cx="15" cy="9" r="0.6" fill="currentColor"/><circle cx="9" cy="15" r="0.6" fill="currentColor"/><circle cx="12" cy="12" r="0.6" fill="currentColor"/></svg>"#;
  /// Triangle-mesh outline icon for wireframe view off.
  pub const WIREFRAME: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linejoin="round" class="h-4 w-4" aria-hidden="true"><path d="M12 3.5L21 19.5H3z"/><path d="M7.5 11.5h9M12 19.5L7.5 11.5M12 19.5l4.5-8"/></svg>"#;
  /// Ball-on-ground outline icon for ambient occlusion view off.
  pub const OCCLUSION: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" class="h-4 w-4" aria-hidden="true"><circle cx="12" cy="10.5" r="7"/><path d="M3 20.5h18"/></svg>"#;
  /// Three grass blades (outline) for grass level-of-detail view off.
  pub const GRASS_LOD: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" aria-hidden="true"><path d="M6 20.5c0-6 -1.5-9 -3-12c3 2 4.5 6 5 12M12 20.5c0-7 0-11 0-16c1.5 4 1.5 10 1 16M18 20.5c0-6 1.5-9 3-12c-3 2-4.5 6-5 12"/><path d="M3 20.5h18"/></svg>"#;
  /// Three grass blades (filled) for grass level-of-detail view on.
  pub const GRASS_LOD_ON: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" aria-hidden="true"><path d="M6 20.5c0-6 -1.5-9 -3-12c3 2 4.5 6 5 12z" fill="currentColor" fill-opacity="0.6"/><path d="M12 20.5c0-7 0-11 0-16c1.5 4 1.5 10 1 16z" fill="currentColor" fill-opacity="0.6"/><path d="M18 20.5c0-6 1.5-9 3-12c-3 2-4.5 6-5 12z" fill="currentColor" fill-opacity="0.6"/><path d="M3 20.5h18"/></svg>"#;
  /// Box outline for the collision view off.
  pub const COLLISION: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" aria-hidden="true"><path d="M12 3l8 4.5v9L12 21l-8-4.5v-9z"/><path d="M4 7.5L12 12l8-4.5M12 12v9"/></svg>"#;
  /// Filled box for the collision view on.
  pub const COLLISION_ON: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" aria-hidden="true"><path d="M12 3l8 4.5v9L12 21l-8-4.5v-9z" fill="currentColor" fill-opacity="0.35"/><path d="M4 7.5L12 12l8-4.5M12 12v9"/></svg>"#;
  /// Ball shaded toward the ground for ambient occlusion view on.
  pub const OCCLUSION_ON: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" class="h-4 w-4" aria-hidden="true"><circle cx="12" cy="10.5" r="7"/><path d="M5 10.5a7 7 0 0 0 14 0z" fill="currentColor" fill-opacity="0.6" stroke="none"/><path d="M3 20.5h18"/></svg>"#;
  /// Filled triangle-mesh icon for wireframe view on.
  pub const WIREFRAME_ON: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linejoin="round" class="h-4 w-4" aria-hidden="true"><path d="M12 3.5L21 19.5H3z" fill="currentColor" fill-opacity="0.35"/><path d="M7.5 11.5h9M12 19.5L7.5 11.5M12 19.5l4.5-8"/></svg>"#;
  /// Downward chevron (open accordion; rotated `-90°` to point right when closed).
  pub const CHEVRON: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" aria-hidden="true"><path d="M6 9l6 6 6-6"/></svg>"#;
  /// Floppy-disk icon used for **Save**.
  pub const SAVE: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" aria-hidden="true"><path d="M5 4h11l4 4v11a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1z"/><path d="M8 4v5h7V4"/><path d="M8 20v-6h8v6"/></svg>"#;
  /// Vertical three-dot icon used for a **More** action menu.
  pub const MORE: &str = r#"<svg viewBox="0 0 24 24" fill="currentColor" stroke="none" class="h-4 w-4" aria-hidden="true"><circle cx="12" cy="5.5" r="1.8"/><circle cx="12" cy="12" r="1.8"/><circle cx="12" cy="18.5" r="1.8"/></svg>"#;
  /// Cross icon used to cancel.
  pub const CANCEL: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round" class="h-4 w-4" aria-hidden="true"><path d="M6 6l12 12M18 6L6 18"/></svg>"#;
}

thread_local! {
  /// Shared floating popup element appended to `document.body` on first use.
  static POPUP: RefCell<Option<Element>> = const { RefCell::new(None) };
  /// The [`more_menu`] popover open now, if any: closing it takes it off the page.
  static OPEN_MENU: RefCell<Option<Element>> = const { RefCell::new(None) };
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

/// Visual tone of a [`compact_button`] or [`compact_toggle`] segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
  /// Unlit (or dimly lit when selected in a [`compact_toggle`]): a switch or mode that is off.
  Off,
  /// Lit blue: an active switch or mode.
  On,
  /// Lit red: a warning state.
  Warn,
}

/// The compact variant of a button: a small, tight chip for dense panels
/// (the shuttle's switches), its `label()` beside the `key` it's on, lit by
/// `tone()`, shown while `shown()`. With `on_click` it's a button that takes
/// clicks; without, an indicator the pointer passes through. All are the
/// same height.
pub fn compact_button(
  label: impl Fn() -> String + 'static,
  key: &str,
  tone: impl Fn() -> Tone + 'static,
  shown: impl Fn() -> bool + 'static,
  on_click: Option<Box<dyn FnMut(Event)>>,
) -> Element {
  let tone = Rc::new(tone);
  let shown = Rc::new(shown);
  let is = |want: Tone| {
    let tone = tone.clone();
    move || tone() == want
  };
  let (off, on, warn) = (is(Tone::Off), is(Tone::On), is(Tone::Warn));
  let (show, hide) = (shown.clone(), shown);
  let clickable = on_click.is_some();
  let el = html! {
    button
      type="button"
      class="h-[22px] items-center justify-center gap-1 rounded-[4px] border px-1.5 py-0 text-[12px] font-semibold leading-none tracking-normal backdrop-blur-none active:translate-y-0"
      class:flex={ move || show() }
      class:hidden={ move || !hide() }
      class:"pointer-events-auto"={ move || clickable }
      class:"pointer-events-none"={ move || !clickable }
      class:"border-white/10 bg-white/5 text-white/40 hover:bg-white/5 focus:bg-white/5"={ move || off() }
      class:"border-sky-300/60 bg-sky-400/30 text-white hover:bg-sky-400/40 focus:bg-sky-400/40"={ move || on() }
      class:"border-rose-400/70 bg-rose-500/45 text-white hover:bg-rose-500/55 focus:bg-rose-500/55"={ move || warn() }
    {
      span { { move || label() } }
      span class="rounded-[3px] bg-white/15 px-1 py-0.5 font-sans text-[10px] leading-none text-white/70" { { key.to_owned() } }
    }
  };
  match on_click {
    Some(click) => listen::<Event>(&el, "click", ListenerOptions::new(), click).owned(),
    None => {
      let _ = el.set_attribute("tabindex", "-1");
      let _ = el.set_attribute("aria-disabled", "true");
    }
  }
  el
}

/// The compact variant of a [`toggle`]: a segmented control sized as a
/// [`compact_button`] (its height, 1px border, corners and type) for dense
/// panels, one segment per `(label, value)` of `options`, then the `key`
/// that cycles them in a chip. The segment of `selected()` is lit by
/// `tone(value)`: blue for [`Tone::On`], dimly for [`Tone::Off`] (a mode
/// that's a switch turned off), red for [`Tone::Warn`]; the others are
/// unlit. Clicking a segment calls `on_change` with its value.
pub fn compact_toggle<T: Copy + PartialEq + 'static>(
  aria_label: &str,
  options: &[(&str, T)],
  key: &str,
  selected: impl Fn() -> T + 'static,
  tone: impl Fn(T) -> Tone,
  on_change: impl Fn(T) + 'static,
) -> Element {
  let selected = Rc::new(selected);
  let on_change = Rc::new(on_change);
  let segments: Vec<Element> = options
    .iter()
    .map(|&(label, value)| {
      let lit = tone(value);
      let selected = selected.clone();
      let on_change = on_change.clone();
      compact_segment(label, "", move || (selected() == value).then_some(lit), move |_| on_change(value))
    })
    .collect();
  let group = compact_group(aria_label, segments);
  let chip = html! {
    span class="mx-1 self-center rounded-[3px] bg-white/15 px-1 py-0.5 font-sans text-[10px] leading-none text-white/70" { { key.to_owned() } }
  };
  let _ = group.append_child(&chip);
  group
}

/// The frame of a [`compact_toggle`]: its `segments` side by side.
fn compact_group(aria_label: &str, segments: Vec<Element>) -> Element {
  html! {
    div
      role="group"
      aria-label={ aria_label }
      class="pointer-events-auto flex h-[22px] items-stretch gap-px rounded-[4px] border border-white/10 bg-white/5 p-px"
    {
      { segments }
    }
  }
}

/// One button of a [`compact_group`], lit and `aria-pressed` by `tone()`, unlit
/// at `None`. `name` says in full, in a hover [`popup`], what a short `label`
/// can't; empty for none.
fn compact_segment(
  label: &str,
  name: &str,
  tone: impl Fn() -> Option<Tone> + 'static,
  on_click: impl FnMut(Event) + 'static,
) -> Element {
  let tone = Rc::new(tone);
  let is = |want: Option<Tone>| {
    let tone = tone.clone();
    move || tone() == want
  };
  let (off, on, warn, unlit) = (is(Some(Tone::Off)), is(Some(Tone::On)), is(Some(Tone::Warn)), is(None));
  let unpressed = is(None);
  let el = html! {
    button
      type="button"
      class="flex h-full grow items-center justify-center rounded-[3px] border px-1.5 py-0 text-[12px] font-semibold leading-none tracking-normal backdrop-blur-none active:translate-y-0"
      class:"border-white/20 bg-white/15 text-white/75 hover:bg-white/20 focus:bg-white/20"={ move || off() }
      class:"border-sky-300/60 bg-sky-400/30 text-white hover:bg-sky-400/40 focus:bg-sky-400/40"={ move || on() }
      class:"border-rose-400/70 bg-rose-500/45 text-white hover:bg-rose-500/55 focus:bg-rose-500/55"={ move || warn() }
      class:"border-transparent bg-transparent text-white/40 hover:bg-white/10 hover:text-white/80 focus:bg-transparent"={ move || unlit() }
      aria-pressed={ move || if unpressed() { "false" } else { "true" } }
    {
      { label.to_owned() }
    }
  };
  if !name.is_empty() {
    let _ = el.set_attribute("aria-label", name);
    popup(&el, name);
  }
  listen::<Event>(&el, "click", ListenerOptions::new(), on_click).owned();
  el
}

/// Where [`HINT_CARD`] floats, as a literal (for `concat!`).
macro_rules! hint_spot {
  () => {
    "fixed left-1/2 top-[72px] z-20 -translate-x-1/2"
  };
}

/// How [`HINT_CARD`] looks, as a literal (for `concat!`).
macro_rules! hint_look {
  () => {
    "rounded-[var(--radius-ui)] border-2 border-white/10 bg-black/55 backdrop-blur-[10px]"
  };
}

/// A note floating at the top centre of the screen, in a card: the climate
/// map legends, the spawn point prompt and the stall warning all look so.
/// It's [`HINT_SPOT`] and [`HINT_LOOK`] together.
pub const HINT_CARD: &str = concat!(hint_spot!(), " ", hint_look!());

/// Where a [`HINT_CARD`] floats (top centre), without its look: for a
/// container stacking several hint cards ([`HINT_LOOK`] each) so they don't
/// overlap.
pub const HINT_SPOT: &str = hint_spot!();

/// A [`HINT_CARD`]'s look, without where it floats: for a card inside a
/// [`HINT_SPOT`] container.
pub const HINT_LOOK: &str = hint_look!();

/// A key to press, named in a line of text: the look of a
/// [`compact_button`] (its height, border and type), showing only the key's
/// symbol, such as `↵` or `↑`.
pub fn key_chip(key: &str) -> Element {
  html! {
    kbd class="mx-1 inline-flex h-[22px] min-w-[22px] items-center justify-center rounded-[4px] border border-white/25 bg-white/15 px-1.5 align-middle font-sans text-[12px] font-semibold leading-none text-white [text-shadow:none]" {
      { key.to_owned() }
    }
  }
}

/// Compact frosted button showing inline SVG `icon` markup (see [`icons`])
/// beside the text `label`, as tall as an [`icon_button`] to sit in the same
/// rows.
pub fn labeled_icon_button(icon: &str, label: &str, on_click: impl FnMut(Event) + 'static) -> Element {
  let icon_el = html! { span class="grid place-items-center" aria-hidden="true" {} };
  icon_el.set_inner_html(icon);
  let el = html! {
    button
      type="button"
      class="flex h-8 shrink-0 items-center gap-1.5 px-2.5 py-0 text-sm"
    {
      { icon_el }
      span { { label.to_owned() } }
    }
  };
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

/// A [`button`] with the key that does the same at its end, in a chip as
/// [`compact_button`]'s: `[Spawn ↵]`.
pub fn keyed_button(label: impl Into<String>, key: &str, on_click: impl FnMut(Event) + 'static) -> Element {
  let label = label.into();
  html! {
    button type="button" class="items-center justify-center gap-2" style="display: inline-flex" @click={ on_click } {
      span { { label } }
      span class="rounded-[3px] bg-white/15 px-1 py-0.5 font-sans text-[11px] leading-none text-white/70" { { key.to_owned() } }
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

/// One switch in a [`toggle_buttons`] group.
pub struct ToggleButton {
  /// Label displayed while `is_on` returns `false`.
  pub off_label: &'static str,
  /// Label displayed (and pressed state applied) while `is_on` returns `true`.
  pub on_label: &'static str,
  /// Reactive predicate controlling active state and visible label.
  pub is_on: Rc<dyn Fn() -> bool>,
  /// Click handler invoked when the button is activated.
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
      class="grid auto-cols-fr grid-flow-col gap-1 rounded-[var(--radius-ui)] border-2 border-white/15 bg-black/25 p-0.5"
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
      class="rounded-[4px] border-2 px-2.5 py-1.5 text-xs font-semibold leading-none backdrop-blur-none transition-colors active:translate-y-0"
      class:"border-white/25 bg-white/25 text-white shadow-sm hover:bg-white/30"={ move || active() }
      class:"border-transparent bg-transparent text-white/65 hover:bg-white/10 hover:text-white/90"={ move || !inactive() }
      aria-pressed={ move || if pressed() { "true" } else { "false" } }
      @click={ on_click }
    {
      { label }
    }
  }
}

/// Frosted-glass card headed by `title` with `content` always showing, in the
/// look of an [`accordion`]: for a side with just the one.
pub fn card(title: &str, content: Element) -> Element {
  html! {
    div class="pointer-events-auto shrink-0 divide-y-2 divide-white/10 rounded-[var(--radius-ui)] border-2 border-white/10 bg-black/35 px-3 backdrop-blur-[10px]" {
      div class="select-none py-3 text-sm font-bold tracking-wide text-white" { { title.to_owned() } }
      { content }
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
      class="group pointer-events-auto shrink-0 divide-y-2 divide-white/10 rounded-[var(--radius-ui)] border-2 border-white/10 bg-black/35 px-3 backdrop-blur-[10px]"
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
    details class="group/noise mt-2 rounded-[6px] border-2 border-white/10 bg-white/5 px-2" {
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

/// One action entry in a [`more_menu`] popover.
pub struct MenuItem {
  /// Display label for the menu item.
  pub label: &'static str,
  /// Styled in red to indicate a destructive action.
  pub danger: bool,
  /// Callback invoked after the popover closes when this item is clicked.
  pub action: Box<dyn Fn()>,
}

/// Closes the open [`more_menu`] popover, if any.
pub fn close_menu() {
  OPEN_MENU.with(|open| {
    if let Some(menu) = open.borrow_mut().take() {
      menu.remove();
    }
  });
}

/// Where (left, top) a menu of `size` goes under the box `[left, top, width,
/// height]` in a window of `window`: below it, right edges lined up; above it if
/// there's no room below; never past the window's edges.
fn menu_place([left, top, width, height]: [f64; 4], size: (f64, f64), window: (f64, f64)) -> (f64, f64) {
  const GAP: f64 = 4.;
  let x = (left + width - size.0).min(window.0 - size.0 - GAP).max(GAP);
  let below = top + height + GAP;
  let y = if below + size.1 <= window.1 - GAP { below } else { (top - GAP - size.1).max(GAP) };
  (x, y)
}

/// A **⋮** icon button labelled `label` that opens a popover of `items` under
/// it. Choosing an item closes the popover, then runs its action. Clicking
/// outside, pressing `Escape`, scrolling, resizing, or blurring the window
/// closes it too. At most one popover is open at a time.
///
/// The popover is built with the button and appended to `document.body` only
/// while open (fixed positioning avoids clipping by scrolling or frosted ancestors).
pub fn more_menu(label: &str, items: Vec<MenuItem>) -> Element {
  let entries: Vec<Element> = items
    .into_iter()
    .map(|item| {
      let action = item.action;
      let entry = html! {
        button
          type="button"
          role="menuitem"
          class="flex w-full items-center rounded-[6px] border-0 bg-transparent px-3 py-1.5 text-left text-sm font-semibold backdrop-blur-none transition-colors hover:bg-white/10 focus:bg-white/10 active:translate-y-0"
          class:text-rose-400={ move || item.danger }
          class:text-white={ move || !item.danger }
        {
          { item.label }
        }
      };
      listen::<Event>(&entry, "click", ListenerOptions::new(), move |e| {
        e.stop_propagation();
        close_menu();
        action();
      })
      .owned();
      entry
    })
    .collect();
  let menu = html! {
    div
      role="menu"
      aria-label={ label.to_owned() }
      class="fixed z-[55] flex min-w-[140px] flex-col gap-0.5 rounded-[var(--radius-ui)] border-2 border-white/10 bg-black/35 p-1.5 shadow-lg backdrop-blur-[10px]"
    {
      { entries }
    }
  };
  // Presses inside the menu aren't "elsewhere".
  listen::<Event>(&menu, "pointerdown", ListenerOptions::new(), |e| e.stop_propagation()).owned();
  let anchor = html! { span class="contents" {} };
  let button = icon_button(icons::MORE, label, {
    let (menu, anchor) = (menu.clone(), anchor.clone());
    move |e| {
      e.stop_propagation();
      let open = OPEN_MENU.with(|open| open.borrow().as_ref() == Some(&menu));
      close_menu();
      if open {
        return;
      }
      let Some(target) = anchor.first_element_child() else { return };
      let _ = body().append_child(&menu);
      OPEN_MENU.with(|open| *open.borrow_mut() = Some(menu.clone()));
      let rect = target.get_bounding_client_rect();
      let own = menu.get_bounding_client_rect();
      let side = |side: Result<wasm_bindgen::JsValue, _>| side.ok().and_then(|s| s.as_f64()).unwrap_or(f64::MAX);
      let screen = (side(window().inner_width()), side(window().inner_height()));
      let (x, y) = menu_place([rect.left(), rect.top(), rect.width(), rect.height()], (own.width(), own.height()), screen);
      let _ = menu.set_attribute("style", &format!("left: {x}px; top: {y}px;"));
    }
  });
  let _ = button.set_attribute("aria-haspopup", "menu");
  let _ = anchor.append_child(&button);
  // Anything else closes it. Registered once for every menu: each just closes
  // whichever is open.
  MENU_DISMISS.with(|done| {
    if done.replace(true) {
      return;
    }
    for name in ["pointerdown", "resize", "blur"] {
      std::mem::forget(listen::<Event>(&window(), name, ListenerOptions::new(), |_| close_menu()));
    }
    std::mem::forget(listen::<Event>(&document(), "scroll", ListenerOptions::new().capture(), |_| close_menu()));
    // Escape with a menu open only closes it (capturing, before the pause
    // menu sees it).
    std::mem::forget(listen::<web_sys::KeyboardEvent>(&window(), "keydown", ListenerOptions::new().capture(), |e| {
      if e.key() == "Escape" && OPEN_MENU.with(|open| open.borrow().is_some()) {
        close_menu();
        e.prevent_default();
      }
    }));
  });
  anchor
}

thread_local! {
  /// Whether the window listeners that close any [`more_menu`] are installed.
  static MENU_DISMISS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
mod menu_tests {
  use super::menu_place;

  #[test]
  fn the_menu_opens_under_its_button_and_stays_on_screen() {
    // Under the button, right edges lined up.
    assert_eq!(menu_place([200., 100., 32., 32.], (140., 80.), (800., 600.)), (92., 136.));
    // No room below: above it.
    assert_eq!(menu_place([200., 550., 32., 32.], (140., 80.), (800., 600.)), (92., 466.));
    // Near the left edge: kept on screen.
    assert_eq!(menu_place([10., 100., 32., 32.], (140., 80.), (800., 600.)).0, 4.);
  }
}
