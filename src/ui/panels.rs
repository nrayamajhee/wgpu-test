//! The panels at both sides of the page. See [`Panels`].

use std::rc::Rc;

use fluid::{listen, Context, ListenerOptions, Signal};
use fluid_macro::html;
use gloo_utils::window;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlInputElement, KeyboardEvent};

use super::components::{icon_button, icons};

/// Which side of the page a panel's at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
  Left,
  Right,
}

impl Side {
  /// The key that folds it away and back: its code, and what's on it.
  const fn key(self) -> (&'static str, &'static str) {
    match self {
      Self::Left => ("KeyT", "T"),
      Self::Right => ("KeyN", "N"),
    }
  }
}

/// How a panel's made: how wide, how tall, and whose glass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
  /// The World Builder's: as tall as the page leaves room for.
  Editor,
  /// The World Builder's, only as tall as what's in it: for the few settings of a model,
  /// which is to be seen.
  Short,
  /// The **Settings** menu's: wider, as five levels go side by side.
  Settings,
}

/// A panel at the left and one at the right, each of which slides off the page by a
/// button in its outer corner, or by a key (T and N). The button stays where it was, by
/// itself, to bring it back.
pub struct Panels {
  /// Whether the left and the right one are there.
  open: [Rc<Signal<bool>>; 2],
}

impl Panels {
  /// The two of a page, whose keys work while `shown`.
  pub fn new(ctx: &Context, shown: impl Fn() -> bool + 'static) -> Rc<Self> {
    let panels = Rc::new(Self { open: [ctx.create_signal(true), ctx.create_signal(true)] });
    let keyed = panels.clone();
    ctx.run(|| {
      listen::<KeyboardEvent>(&window(), "keydown", ListenerOptions::new(), move |e| {
        let typing = e.target().and_then(|t| t.dyn_into::<HtmlInputElement>().ok());
        let typing = typing.is_some_and(|input| !matches!(input.type_().as_str(), "range" | "checkbox" | "color"));
        if e.repeat() || e.default_prevented() || e.ctrl_key() || e.meta_key() || e.alt_key() || typing || !shown() {
          return;
        }
        if let Some(side) = [Side::Left, Side::Right].into_iter().find(|side| side.key().0 == e.code()) {
          keyed.toggle(side);
        }
      })
      .owned();
    });
    panels
  }

  fn toggle(&self, side: Side) {
    self.open[side as usize].update(|open| *open = !*open);
  }

  pub fn open(&self, side: Side) {
    self.open[side as usize].set_if_changed(true);
  }

  /// The panel at `side`, headed by `title()`, with `content` scrolling under it and
  /// `foot` staying at the bottom.
  pub fn panel(self: &Rc<Self>, side: Side, look: Look, title: impl Fn() -> String + 'static, content: Vec<Element>, foot: Vec<Element>) -> Element {
    let (left, open) = (side == Side::Left, &self.open[side as usize]);
    let button = |label: &str| {
      let panels = self.clone();
      let icon = if left { icons::LEFT_PANEL } else { icons::RIGHT_PANEL };
      icon_button(icon, &format!("{label} ({})", side.key().1), move |_| panels.toggle(side))
    };
    let (width, tall, glass, inner) = match look {
      Look::Editor => ("w-[280px]", "md:h-full", "frost-editor", ""),
      Look::Short => ("w-[280px]", "", "frost-editor", ""),
      Look::Settings => ("w-[22rem]", "md:h-full", "frost-menu", "[&_button]:px-1"),
    };
    let away = if left { "invisible -translate-x-[calc(100%+1.25rem)] max-md:hidden" } else { "invisible translate-x-[calc(100%+1.25rem)] max-md:hidden" };
    let (shown, alone) = (open.clone(), open.clone());
    let panel = move || {
      let slid = if shown.value() { "" } else { away };
      format!("pointer-events-auto flex flex-col rounded-[var(--radius-ui)] border-2 border-white/10 bg-black/35 transition-[translate,visibility] duration-200 ease-out {tall} {glass} {slid}")
    };
    let corner = if left { "left-0" } else { "right-0" };
    // Where it is in the panel's corner, border and room round it.
    let by_itself = move || {
      let there = if alone.value() { "invisible opacity-0" } else { "pointer-events-auto" };
      format!("absolute {corner} top-0 p-2 transition-opacity duration-200 {there}")
    };
    let order = if left { "" } else { "flex-row-reverse justify-between pl-3" };
    html! {
      div class={ format!("pointer-events-none relative min-h-12 max-w-full shrink-0 {width} {tall}") } {
        section class={ move || panel() } {
          header class={ format!("flex items-center gap-2.5 border-b-2 border-white/10 p-1.5 {order}") } {
            { button("Hide panel") }
            h2 class="select-none text-sm font-bold tracking-wide text-white" { { move || title() } }
          }
          div class={ format!("panel-scroll flex min-h-0 flex-1 flex-col divide-y-2 divide-white/10 px-3 md:overflow-y-auto {inner}") } { { content } }
          { foot }
        }
        span class={ move || by_itself() } {
          { button("Show panel") }
        }
      }
    }
  }
}
