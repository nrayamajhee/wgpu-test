//! The pilot's note on reaching orbit, and the guide that follows the flight
//! there. See [`OrbitCoach`].

use std::cell::RefCell;
use std::rc::Rc;

use fluid::{Context, Signal};
use fluid_macro::html;
use web_sys::Element;

use crate::game::{Cue, OrbitGuide, Pitch, Telemetry};
use crate::ui::components::HINT_LOOK;
use crate::ui::{key_chip, Units};

/// Where whether the note is open is remembered in the browser.
const NOTE_KEY: &str = "moksha.flight.note";
/// Where whether the guide is on is remembered.
const GUIDE_KEY: &str = "moksha.flight.guide";

/// A piece of a line telling the pilot what to do.
enum Part {
  Text(String),
  /// A key to press, as a [`key_chip`].
  Key(&'static str),
  /// A reading that keeps changing: not read out by assistive tech.
  Live(String),
}

impl Part {
  fn element(self) -> Element {
    match self {
      Self::Text(text) => html! { span { { text } } },
      Self::Key(key) => key_chip(key),
      Self::Live(text) => html! { span class="ml-1.5 tabular-nums text-white/70" aria-hidden="true" { { text } } },
    }
  }
}

fn say(text: impl Into<String>) -> Part {
  Part::Text(text.into())
}

/// The note's lines where the lowest orbit is `lowest_orbit` m up, in the
/// order of [`Cue::step`].
fn note_lines(lowest_orbit: f64) -> [Vec<Part>; 7] {
  use Part::Key;
  /// Speed (m/s) to pitch up at.
  const LIFT_OFF: f64 = 125.;
  let units = Units::now();
  let (steep, flat) = OrbitGuide::CLIMB;
  let (ease, highest) = OrbitGuide::heights(lowest_orbit);
  [
    vec![say("Hold"), Key("W"), say(format!("to {}, then pitch up", units.speed_text(LIFT_OFF))), Key("↓")],
    vec![say("Gear up"), Key("G"), say(format!("then climb at {steep:.0}°"))],
    vec![say(format!("From {}, ease the nose down to {flat:.0}°", units.target(ease)))],
    vec![say(format!("Highest at {}: release", units.target(highest))), Key("W"), say("and tap"), Key("S")],
    vec![Key("H"), say("to Pro, coast to the top")],
    vec![say("Burn"), Key("W"), say(format!("until Lowest is above {}", units.target(lowest_orbit)))],
    vec![say("Trim:"), Key("W"), say("at Highest,"), Key("S"), say("at Lowest")],
  ]
}

/// What the popup says for `cue`: a title (none for a plain step), and what to
/// do.
fn cue_line(cue: Cue) -> (Option<&'static str>, Vec<Part>) {
  use Part::{Key, Live};
  let seconds = |s: u32| Live(format!("in {}:{:02}", s / 60, s % 60));
  // Which way to pitch, once it's far enough off to matter.
  let nose = |Pitch { target, now, .. }: Pitch| {
    let mut parts = vec![say(format!("Nose to {target}°"))];
    if (target - now).abs() > 3 {
      parts.push(Key(if now < target { "↓" } else { "↑" }));
    }
    parts.push(Live(format!("now {now}°")));
    parts
  };
  match cue {
    Cue::SpeedUp => (None, vec![say("Hold"), Key("W")]),
    Cue::GearUp => (None, vec![say("Gear up"), Key("G")]),
    Cue::PitchUp(pitch) | Cue::Climb(pitch) => (None, nose(pitch)),
    Cue::CutEngines => (None, vec![say("Cut engines: release"), Key("W"), say("and tap"), Key("S")]),
    Cue::Prograde => (None, vec![say("Set Pro"), Key("H")]),
    Cue::BurnIn(s) => (None, vec![say("Burn"), Key("W"), seconds(s)]),
    Cue::Burn => (None, vec![say("Burn"), Key("W")]),
    Cue::Release => (None, vec![say("Release"), Key("W"), say("and tap"), Key("S")]),
    Cue::Nudge => (None, vec![say("Almost: tap"), Key("W")]),
    Cue::Reached => (Some("Orbit reached"), vec![]),
    Cue::TrimIn(s) => (None, vec![say("To round the orbit: tap"), Key("S"), seconds(s)]),
    Cue::Trim => (None, vec![say("Round the orbit: tap"), Key("S")]),
    Cue::NoseUp(pitch) => (Some("Too flat"), nose(pitch)),
    Cue::NoseDown(pitch) => (Some("Too steep"), nose(pitch)),
    Cue::TooHigh => (Some("Too high"), vec![say("Release"), Key("W"), say("and tap"), Key("S")]),
    Cue::FallsBack(s) => (Some("Will fall back"), vec![say("At Highest, burn"), Key("W"), seconds(s)]),
    Cue::Falling => (Some("Falling"), vec![say("Burn now"), Key("W")]),
    Cue::NoFuel => (Some("Not enough fuel"), vec![say("Stop on the ground to refuel")]),
  }
}

/// A switch remembered in the browser under a key.
#[derive(Clone)]
struct Switch {
  on: Rc<Signal<bool>>,
  key: &'static str,
}

impl Switch {
  /// As last left; `first` the first time.
  fn new(ctx: &Context, key: &'static str, first: bool) -> Self {
    #[cfg(target_arch = "wasm32")]
    let first = gloo_utils::window()
      .local_storage()
      .ok()
      .flatten()
      .and_then(|s| s.get_item(key).ok().flatten())
      .map_or(first, |stored| stored == "true");
    Self { on: ctx.create_signal(first), key }
  }

  fn set(&self, on: bool) {
    self.on.set(on);
    #[cfg(target_arch = "wasm32")]
    if let Ok(Some(storage)) = gloo_utils::window().local_storage() {
      let _ = storage.set_item(self.key, if on { "true" } else { "false" });
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = self.key;
  }
}

/// Helps the pilot to orbit, two ways, each with its own switch remembered in
/// the browser: a short note of the whole way up ([`Self::note`], `N`), closed
/// at first; and a popup with what to do right now ([`Self::popup`], `B`), from
/// [`OrbitGuide`], on until the pilot has made it once.
///
/// The note marks the step the flight is at, with the popup on or off. Both
/// show how high the orbit will be if the pilot goes on as told
/// ([`OrbitGuide::orbit`]).
#[derive(Clone)]
pub struct OrbitCoach {
  guide: Rc<RefCell<OrbitGuide>>,
  note: Switch,
  popup: Switch,
  cue: Rc<Signal<Option<Cue>>>,
  /// Lowest and highest (m) of the orbit the flight is heading for.
  orbit: Rc<Signal<Option<(f64, f64)>>>,
  /// Height (m) of the lowest orbit here, which the note's heights follow.
  lowest_orbit: Rc<Signal<f64>>,
}

impl OrbitCoach {
  pub fn new(ctx: &Context) -> Self {
    Self {
      guide: Rc::default(),
      note: Switch::new(ctx, NOTE_KEY, false),
      popup: Switch::new(ctx, GUIDE_KEY, true),
      cue: ctx.create_signal(None),
      orbit: ctx.create_signal(None),
      lowest_orbit: ctx.create_signal(0.),
    }
  }

  /// Follows the flight by its `telemetry` (none when not piloting), `dt` s
  /// after the last. Switches the popup off once the pilot has made it.
  pub fn update(&self, telemetry: Option<&Telemetry>, dt: f64) {
    let mut guide = self.guide.borrow_mut();
    let cue = guide.update(telemetry, dt);
    if let Some(t) = telemetry {
      self.lowest_orbit.set_if_changed(t.lowest_orbit);
    }
    if guide.finished() && self.popup.on.value() {
      self.popup.set(false);
    }
    let orbit = guide.orbit();
    drop(guide);
    self.orbit.set_if_changed(orbit);
    self.cue.set_if_changed(cue);
  }

  /// Whether the note is open.
  pub fn note_open(&self) -> bool {
    self.note.on.value()
  }

  /// Opens or closes the note (`N`).
  pub fn toggle_note(&self) {
    self.note.set(!self.note_open());
  }

  /// Whether the guide's popup is switched on.
  pub fn guiding(&self) -> bool {
    self.popup.on.value()
  }

  /// Switches the guide's popup on or off (`B`). Switched on it starts afresh,
  /// so having made it before doesn't switch it off again.
  pub fn toggle_guide(&self) {
    let on = !self.guiding();
    if on {
      *self.guide.borrow_mut() = OrbitGuide::default();
    }
    self.popup.set(on);
  }

  /// The note's card, for the top left corner. Build it in a reactive scope.
  pub fn note(&self) -> Element {
    let list = html! { ol class="flex flex-col gap-0.5" {} };
    let (into, lowest_orbit, cue) = (list.clone(), self.lowest_orbit.clone(), self.cue.clone());
    fluid::create_effect(move || {
      into.set_inner_html("");
      for (i, parts) in note_lines(lowest_orbit.value()).into_iter().enumerate() {
        let parts: Vec<Element> = parts.into_iter().map(Part::element).collect();
        let line = html! {
          li class="flex min-h-[26px] items-center rounded-[4px] px-1.5 py-0.5" {
            span class="w-4 shrink-0 text-white/55" { { (i + 1).to_string() } }
            { parts }
          }
        };
        let _ = into.append_child(&line);
      }
    });
    let lines = list.clone();
    let lowest_orbit = self.lowest_orbit.clone();
    fluid::create_effect(move || {
      // Written afresh above when the heights or units change.
      lowest_orbit.value();
      Units::now();
      let at = cue.value().and_then(Cue::step);
      let items = std::iter::successors(lines.first_element_child(), Element::next_element_sibling);
      for (i, item) in items.enumerate() {
        let _ = item.class_list().toggle_with_force("bg-sky-400/25", at == Some(i));
      }
    });
    let (show, hide) = (self.clone(), self.clone());
    let orbit = self.orbit.clone();
    html! {
      div
        aria-label="How to reach orbit"
        class={ format!("{HINT_LOOK} fixed left-4 top-[72px] select-none flex-col gap-1 whitespace-nowrap p-2 text-[13px] leading-tight text-white") }
        class:flex={ move || show.note_open() }
        class:hidden={ move || !hide.note_open() }
      {
        div class="flex items-baseline justify-between gap-4 px-1.5" {
          span class="text-[11px] font-semibold uppercase tracking-wide text-white/55" { "Reach orbit" }
          span class="tabular-nums text-sky-300" {
            "Orbit at "
            { move || orbit.value().map_or("—".to_owned(), |orbit| Units::now().orbit(orbit)) }
          }
        }
        { list }
      }
    }
  }

  /// The guide's popup, shown while it has something to say and not
  /// `hushed()`: by a more pressing note. Build it in a reactive scope.
  pub fn popup(&self, hushed: impl Fn() -> bool + 'static) -> Element {
    let line = html! {
      p
        role="status"
        class={ format!("{HINT_LOOK} select-none items-center whitespace-nowrap px-4 py-2 text-sm font-semibold text-white") }
      {}
    };
    let (into, coach) = (line.clone(), self.clone());
    fluid::create_effect(move || {
      let cue = coach.cue.value().filter(|_| coach.guiding() && !hushed());
      let _ = into.class_list().toggle_with_force("flex", cue.is_some());
      let _ = into.class_list().toggle_with_force("hidden", cue.is_none());
      into.set_inner_html("");
      let Some(cue) = cue else { return };
      // Warnings are read out at once, steps when there's a pause.
      let _ = into.set_attribute("role", if cue.warns() { "alert" } else { "status" });
      let (title, parts) = cue_line(cue);
      if let Some(title) = title {
        let color = match cue {
          Cue::Reached => "text-emerald-400",
          Cue::Falling | Cue::NoFuel => "text-red-500",
          _ => "text-amber-400",
        };
        let space = if parts.is_empty() { "" } else { "mr-2" };
        let title = html! { span class={ format!("{space} uppercase tracking-wide {color}") } { { title.to_owned() } } };
        let _ = into.append_child(&title);
      }
      for part in parts {
        let _ = into.append_child(&part.element());
      }
      if let Some(orbit) = coach.orbit.value() {
        let height = html! {
          span class="ml-3 border-l border-white/25 pl-3 tabular-nums text-sky-300" aria-hidden="true" {
            { format!("Orbit at {}", Units::now().orbit(orbit)) }
          }
        };
        let _ = into.append_child(&height);
      }
    });
    line
  }
}
