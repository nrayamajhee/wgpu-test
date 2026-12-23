//! Shuttle flight instruments HUD shown in the bottom corners while piloting.
//! See [`FlightPanel`].

use std::cell::Cell;
use std::rc::Rc;

use fluid::{Context, Signal};
use fluid_macro::html;
use web_sys::Element;

use crate::game::{Hold, AttitudeMode, Craft, Telemetry, ThrottleMode};
use crate::ui::components::{HINT_LOOK, HINT_SPOT};
use crate::ui::{attitude_indicator, compact_button, compact_toggle, heading_indicator, key_chip, AppMode, AppState, OrbitCoach, Tone, Units};

/// Where the throttle mode is remembered in the browser.
const MODE_KEY: &str = "moksha.flight.throttle_mode";
/// Where whether the predicted path is drawn is remembered.
const PATH_KEY: &str = "moksha.flight.path";

/// Shown telemetry: none while not piloting (or driving, on the car's panel).
pub(super) type Reading<T = Telemetry> = Rc<Signal<Option<T>>>;

/// A card of a panel (the shuttle has two, the car one): one 12 px spacing (`p-3`, `gap-3`) round
/// and between the gauges, dials and key/value columns.
pub(super) const CARD: &str = "flex select-none gap-3 whitespace-nowrap rounded-[10px] bg-black/55 p-3 text-[13px] leading-tight text-white tabular-nums shadow-lg backdrop-blur-[10px]";

/// Instruments for the shuttle, shown while piloting it, in two cards in the
/// bottom corners, the middle left clear for the shuttle. On the left, flying
/// it: the throttle gauge; the [`attitude_indicator()`] (pitch and bank);
/// speed, altitude and what an orbit takes here; on top the attitude hold
/// mode ([`AttitudeMode`], a [`compact_toggle`] cycled with `H` or by click);
/// and along the bottom the [`compact_button`]s (throttle mode Auto/Hold, `T`,
/// clickable; predicted path lines, `L`, clickable; landing gear, `G`;
/// brakes, `C`). On the right, as tall: predicted path, attitude (angle of
/// attack and firing RCS thrusters), status (mass, G, and stall in red), the
/// [`heading_indicator()`], the fuel gauge, and the buttons of the
/// [`OrbitCoach`]'s note (`N`) and guide (`B`). While the path is drawn, a key
/// to its lines and markers sits at the bottom centre between the cards.
pub struct FlightPanel {
  /// Root container element mounted to the DOM.
  root: Element,
  /// Latest shuttle telemetry, or `None` while not piloting.
  reading: Reading,
  /// The shuttle's hold, for the car.
  hold: Rc<Signal<Hold>>,
  /// The throttle mode button asked for this mode.
  asked_mode: Rc<Cell<Option<ThrottleMode>>>,
  /// The attitude hold control asked for this mode.
  asked_attitude: Rc<Cell<Option<AttitudeMode>>>,
  /// The predicted path's lines are drawn (the **Path** switch, L).
  path: Rc<Signal<bool>>,
  /// The stall guide is showing ([`GUIDE_MS`] from a stall's start).
  guide: Rc<Signal<bool>>,
  /// Which stall's guide is up: a later stall's timer isn't cut short by an
  /// earlier one's.
  guide_turn: Rc<Cell<u32>>,
  /// The escape note showing.
  escape: Rc<Signal<Escape>>,
  /// The note and guide on reaching orbit.
  coach: OrbitCoach,
}

/// How long (ms) the stall guide shows once a stall starts.
const GUIDE_MS: u32 = 2000;

/// Share of escape speed at or above which the "Near escape" notice turns on.
const NEAR_ESCAPE: f64 = 0.9;
/// Hysteresis threshold below which the "Near escape" notice turns back off.
const NEAR_ESCAPE_OFF: f64 = 0.88;

/// The escape note: none, near escape speed, or past it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Escape {
  #[default]
  None,
  Near,
  Escaping,
}

impl Escape {
  /// The note at `share` of the escape speed, `was` the note before;
  /// none on the ground.
  fn at(share: f64, grounded: bool, was: Self) -> Self {
    if grounded {
      Self::None
    } else if share >= 1. {
      Self::Escaping
    } else if share >= NEAR_ESCAPE || (was != Self::None && share >= NEAR_ESCAPE_OFF) {
      Self::Near
    } else {
      Self::None
    }
  }
}

/// Reads `f` of the shown telemetry, reactively; its default with none.
pub(super) fn watch<T: 'static, R: Default + 'static>(reading: &Reading<T>, f: impl Fn(&T) -> R + 'static) -> impl Fn() -> R + 'static {
  let reading = reading.clone();
  move || reading.with(|t| t.as_ref().map(&f).unwrap_or_default())
}

/// A reactive line of text: `f` of the shown telemetry.
pub(super) fn text<T: 'static>(reading: &Reading<T>, f: impl Fn(&T) -> String + 'static) -> Element {
  let line = watch(reading, f);
  html! { span { { move || line() } } }
}

/// A section's caption, as the menus' cards have.
pub(super) const CAPTION: &str = "text-[11px] font-semibold uppercase tracking-wide text-white/55";

/// A section of key/value rows under `caption`: each row a gray name and a
/// white value, all one size.
pub(super) fn section(caption: &str, rows: Vec<Element>) -> Element {
  html! {
    div class="grid grid-cols-[auto_1fr] content-start gap-x-3 gap-y-0.5" {
      span class={ format!("col-span-2 {CAPTION}") } { { caption.to_owned() } }
      { rows }
    }
  }
}

/// A key/value row of a [`section`]: `name`, and `value` right-aligned.
pub(super) fn row(name: &str, value: Element) -> Element {
  html! {
    div class="contents" {
      span class="text-white/55" { { name.to_owned() } }
      span class="text-right" { { value } }
    }
  }
}

/// Predicted path colors encoded for the sRGB canvas, matching the linear
/// colors drawn by [`FlightWatch`](crate::game::FlightWatch)
/// (`src/game/flight_watch.rs`): the line, plus highest, lowest, impact, and
/// escape markers.
const PATH_COLORS: [(&str, &str, bool); 5] = [
  ("Path", "#00e7ff", false),
  ("Highest", "#aaf3ff", true),
  ("Lowest", "#f9f9f9", true),
  ("Impact", "#ff7c7c", true),
  ("Escape", "#cb89ff", true),
];

/// The dark rim round each marker (linear 0.05 gray, in sRGB), so it shows on
/// bright ground and sky alike.
const MARK_RIM: &str = "#3f3f3f";

/// A key to the predicted path's lines and markers, one short row of
/// swatches (a short bar for a line, a rimmed dot for a marker) and labels,
/// in the climate map legends' look ([`HINT_LOOK`]). Shown while `on()`.
fn path_key(on: impl Fn() -> bool + 'static) -> Element {
  let on = Rc::new(on);
  let (show, hide) = (on.clone(), on);
  let items: Vec<Element> = PATH_COLORS
    .iter()
    .map(|&(label, color, mark)| {
      let swatch = if mark {
        let style = format!("background: {color}; border: 2px solid {MARK_RIM}");
        html! { span aria-hidden="true" class="size-3 shrink-0 rounded-full" style={ style } {} }
      } else {
        let style = format!("background: {color}; opacity: 0.9");
        html! { span aria-hidden="true" class="h-[3px] w-4 shrink-0 rounded-full" style={ style } {} }
      };
      html! {
        span class="flex items-center gap-1.5" {
          { swatch }
          span { { label } }
        }
      }
    })
    .collect();
  html! {
    div
      aria-label="Predicted path key"
      class={ format!("{HINT_LOOK} select-none items-center gap-3 whitespace-nowrap px-3 py-1.5 text-[11px] text-white/80") }
      class:flex={ move || show() }
      class:hidden={ move || !hide() }
    {
      { items }
    }
  }
}

/// A vertical gauge filled to `fill()` (a CSS height) in the class `color`, or in
/// amber (its `value` too) while not `ok()`, under `caption`, over `value`. While
/// `rising()`, light runs up it.
pub(super) fn gauge(
  caption: &str,
  color: &'static str,
  fill: impl Fn() -> String + 'static,
  ok: impl Fn() -> bool + 'static,
  rising: impl Fn() -> bool + 'static,
  value: Element,
) -> Element {
  let ok = Rc::new(ok);
  let (good, good_text, low_text) = (ok.clone(), ok.clone(), ok);
  html! {
    div class="flex w-9 flex-col items-center gap-1" {
      span class={ CAPTION } { { caption.to_owned() } }
      div class="relative w-2.5 flex-1 overflow-hidden rounded-full bg-white/15" {
        div
          class={ move || format!("absolute inset-x-0 bottom-0 overflow-hidden {}", if good() { color } else { "bg-amber-400" }) }
          style={ move || fill() }
        {
          div
            class="absolute inset-0 animate-charge bg-linear-to-t from-transparent via-white/90 to-transparent"
            class:invisible={ move || !rising() }
          {}
        }
      }
      span
        class:text-amber-300={ move || !low_text() }
        class:text-white={ move || good_text() }
      {
        { value }
      }
    }
  }
}

/// A vertical gauge as tall as its card, filled upward by `up()` (`0..=1`) over
/// a line three quarters down, and by `down()` in red under it.
fn two_way_gauge(
  caption: &str,
  up: impl Fn() -> f64 + 'static,
  down: impl Fn() -> f64 + 'static,
  value: Element,
) -> Element {
  html! {
    div class="flex w-9 flex-col items-center gap-1" {
      span class={ CAPTION } { { caption.to_owned() } }
      div class="relative w-2.5 flex-1 overflow-hidden rounded-full bg-white/15" {
        div class="absolute inset-x-0 bottom-1/4 bg-sky-400" style={ move || format!("height: {:.1}%", 75. * up()) } {}
        div class="absolute inset-x-0 top-3/4 bg-rose-500" style={ move || format!("height: {:.1}%", 25. * down()) } {}
        div class="absolute inset-x-0 top-3/4 h-px bg-white/80" {}
      }
      span { { value } }
    }
  }
}

/// A time from now (s), as m:ss or h:mm:ss.
pub fn clock(seconds: f64) -> String {
  let s = seconds.max(0.).round() as u64;
  if s >= 3600 {
    format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
  } else {
    format!("{}:{:02}", s / 60, s % 60)
  }
}

impl FlightPanel {
  /// Builds the panel owned by `ctx`; append [`Self::element`] to the DOM.
  /// It hides out of [`AppMode::Game`]; while the game is paused it stays,
  /// showing the last reading.
  pub fn new(ctx: &Context, app_state: &Rc<AppState>) -> Self {
    let reading: Reading = ctx.create_signal(None);
    let asked_mode = Rc::new(Cell::new(None));
    let hold = ctx.create_signal(Hold::default());
    let asked_attitude = Rc::new(Cell::new(None));
    let draw_path = ctx.create_signal(Self::stored_path());
    let guide = ctx.create_signal(false);
    let escape = ctx.create_signal(Escape::None);
    let coach = OrbitCoach::new(ctx);
    let (escape_show, escape_hide, escape_near, escape_far) = (escape.clone(), escape.clone(), escape.clone(), escape.clone());
    let t = &reading;
    let root = ctx.run(|| {
      let playing = {
        let (reading, app_state) = (reading.clone(), app_state.clone());
        move || reading.with(Option::is_some) && app_state.mode() == AppMode::Game
      };
      let (show, hide) = (playing.clone(), playing);
      let (guide_show, guide_hide) = (guide.clone(), guide.clone());
      let thrust_bar = watch(t, |t| t.throttle);
      let reverse_bar = watch(t, |t| t.reverse);
      let stalled = watch(t, |t| t.stalled);
      let impact = watch(t, |t| t.impact.is_some());
      // Round, but through the air: it won't last.
      let orbit = watch(t, Telemetry::safe_orbit);
      let decaying = watch(t, |t| t.orbit && !t.safe_orbit());
      let escaping = watch(t, |t| t.escaping);
      let throttle = text(t, |t| {
        if t.reverse > 0. {
          format!("R{:.0}%", 100. * t.reverse)
        } else {
          format!("{:.0}%", 100. * t.throttle)
        }
      });
      let throttle = two_way_gauge("Thr", thrust_bar, reverse_bar, throttle);
      let fuel = gauge(
        "Fuel",
        "bg-emerald-400",
        watch(t, |t| format!("height: {:.1}%", 100. * t.fuel)),
        watch(t, |t| t.fuel >= 0.2),
        || false,
        text(t, |t| format!("{:.0}%", 100. * t.fuel)),
      );
      let when = |at: Option<(f64, f64)>| at.map_or_else(|| "—".to_owned(), |(h, s)| format!("{} in {}", Units::now().altitude(h), clock(s)));
      let attack = text(t, |t| format!("{:+.1}°", t.attack));
      {
        let attack = attack.clone();
        fluid::create_effect(move || {
          let _ = attack.class_list().toggle_with_force("text-rose-400", stalled());
        });
      }
      // Stall: a status line that turns red.
      let stall_row = row("Stall", text(t, |t| if t.stalled { "Stalled".to_owned() } else { "—".to_owned() }));
      {
        let (stall_row, stalled) = (stall_row.clone(), watch(t, |t| t.stalled));
        fluid::create_effect(move || {
          let on = stalled();
          let mut child = stall_row.first_element_child();
          while let Some(el) = child {
            let _ = el.class_list().toggle_with_force("!text-rose-400", on);
            let _ = el.class_list().toggle_with_force("font-semibold", on);
            child = el.next_element_sibling();
          }
        });
      }
      let speed = section("Speed", vec![
        row("Air", text(t, |t| Units::now().speed_text(t.speed))),
        row("Ground", text(t, |t| Units::now().speed_text(t.ground_speed))),
        row("Climb", text(t, |t| {
          let (climb, unit) = Units::now().slow_speed(t.climb);
          format!("{:+.0} {unit}", if climb.abs() < 0.5 { 0. } else { climb })
        })),
      ]);
      let altitude = section("Altitude", vec![
        row("Sea", text(t, |t| Units::now().altitude(t.altitude))),
        row("Ground", text(t, |t| Units::now().altitude(t.above_ground))),
      ]);
      // Pitch and bank show on the attitude indicator beside the throttle,
      // and heading on the compass beside the fuel gauge.
      // The thrusters doing the turning or pushing, amber, where the air
      // can't (space, or too slow and high for the surfaces).
      let rcs = text(t, |t| t.rcs.label().unwrap_or_else(|| "—".to_owned()));
      {
        let (rcs, firing) = (rcs.clone(), watch(t, |t| t.rcs.label().is_some()));
        fluid::create_effect(move || {
          let _ = rcs.class_list().toggle_with_force("text-amber-300", firing());
        });
      }
      let attitude = section("Attitude", vec![row("AoA", attack), row("RCS", rcs)]);
      let horizon = attitude_indicator(watch(t, |t| t.pitch), watch(t, |t| t.bank));
      let compass = heading_indicator(Craft::Shuttle, watch(t, |t| t.heading));
      // Where the path ends, one row that's always there (the panel keeps its
      // height): impact, in orbit, an orbit low enough to decay, escaping, or
      // nothing yet.
      let fate_name = text(t, |t| if t.orbit || t.escaping { "Path".to_owned() } else { "Impact".to_owned() });
      let fate_value = text(t, |t| match (t.impact, t.orbit, t.escaping) {
        (Some(at), _, _) => clock(at),
        (None, true, _) if t.safe_orbit() => "In orbit".to_owned(),
        (None, true, _) => "Decaying".to_owned(),
        (None, _, true) => "Escaping".to_owned(),
        _ => "—".to_owned(),
      });
      {
        let (value, impact, orbit, escaping) = (fate_value.clone(), impact, orbit, escaping);
        fluid::create_effect(move || {
          let list = value.class_list();
          let _ = list.toggle_with_force("font-semibold", impact() || orbit() || decaying() || escaping());
          let _ = list.toggle_with_force("text-rose-400", impact());
          let _ = list.toggle_with_force("text-emerald-400", !impact() && orbit());
          let _ = list.toggle_with_force("text-amber-300", !impact() && !orbit() && (decaying() || escaping()));
        });
      }
      let fate = html! {
        div class="contents" {
          span class="text-white/55" { { fate_name } }
          span class="text-right" { { fate_value } }
        }
      };
      let path = section("Path", vec![
        row("Highest", text(t, move |t| when(t.highest))),
        row("Lowest", text(t, move |t| when(t.lowest))),
        fate,
      ]);
      let status = section("Status", vec![
        row("Mass", text(t, |t| Units::now().weight(t.mass))),
        row("G", text(t, |t| format!("{:.1}", t.g))),
        stall_row,
      ]);
      // What an orbit takes here, beside the speed and height to match:
      // the speed a circular one needs at this height, and the lowest one can
      // go round at.
      let orbit = section("Orbit", vec![
        row("Speed", text(t, |t| Units::now().speed_text(t.orbit_speed))),
        row("Lowest", text(t, |t| Units::now().target(t.lowest_orbit))),
      ]);
      let lit = |on: fn(&Telemetry) -> bool, warns: bool| {
        let on = watch(t, on);
        move || match (on(), warns) {
          (false, _) => Tone::Off,
          (true, false) => Tone::On,
          (true, true) => Tone::Warn,
        }
      };
      let named = |name: &'static str| move || name.to_owned();
      let ask = asked_mode.clone();
      let mode_now = watch(t, |t| t.mode);
      let mode_tone = watch(t, |t| t.mode);
      // Blue while it holds the throttle, gray on Auto.
      let mode = compact_button(
        watch(t, |t| match t.mode {
          ThrottleMode::Auto => "Auto Thr".to_owned(),
          ThrottleMode::Hold => "Hold Thr".to_owned(),
        }),
        "T",
        move || if mode_tone() == ThrottleMode::Hold { Tone::On } else { Tone::Off },
        || true,
        Some(Box::new(move |_| {
          ask.set(Some(match mode_now() {
            ThrottleMode::Auto => ThrottleMode::Hold,
            ThrottleMode::Hold => ThrottleMode::Auto,
          }))
        })),
      );
      let _ = mode.set_attribute("title", "Throttle: Auto eases back to idle when W is let go; Hold stays where it's left");
      // Attitude hold: every mode, the one on lit (blue, or dim when Off).
      let attitude_modes: Vec<(&str, AttitudeMode)> = AttitudeMode::ALL.iter().map(|&m| (m.label(), m)).collect();
      let attitude_hold = {
        let ask = asked_attitude.clone();
        compact_toggle(
          "Attitude hold",
          &attitude_modes,
          "H",
          watch(t, |t| t.attitude),
          |m| if m.holds() { Tone::On } else { Tone::Off },
          move |m| ask.set(Some(m)),
        )
      };
      let _ = attitude_hold.set_attribute(
        "title",
        "Attitude hold (H cycles): Off holds nothing; Hold keeps the attitude to the horizon and levels small banks; \
         Pro(grade) points the nose along the velocity, Retro(grade) against it, wings level; Inert(ial) stays fixed among the stars",
      );
      let switches = vec![
        {
          let (lit, flip) = (draw_path.clone(), draw_path.clone());
          compact_button(
            named("Path"),
            "L",
            move || if lit.value() { Tone::On } else { Tone::Off },
            || true,
            Some(Box::new(move |_| Self::set_path(&flip, !flip.value()))),
          )
        },
        // Always there, so the row never shifts: the gear is lit while down,
        // the brakes while on (on the ground only).
        compact_button(named("Gear"), "G", lit(|t| t.gear, false), || true, None),
        compact_button(named("Brakes"), "C", lit(|t| t.braking, false), || true, None),
        {
          // Says what X does; lit when it can.
          let (label, lit) = (hold.clone(), hold.clone());
          let car = compact_button(
            move || if label.value().stowed { "Drop Car" } else { "Stow Car" }.to_owned(),
            "X",
            move || if lit.value().ready { Tone::On } else { Tone::Off },
            || true,
            None,
          );
          let _ = car.set_attribute("title", "X stows the car in the shuttle, or puts it down. Lit when it can: standing still on the ground, near the car");
          car
        },
      ];
      let help = vec![
        {
          let (lit, flip) = (coach.clone(), coach.clone());
          compact_button(
            named("Note"),
            "N",
            move || if lit.note_open() { Tone::On } else { Tone::Off },
            || true,
            Some(Box::new(move |_| flip.toggle_note())),
          )
        },
        {
          let (lit, flip) = (coach.clone(), coach.clone());
          compact_button(
            named("Guide"),
            "B",
            move || if lit.guiding() { Tone::On } else { Tone::Off },
            || true,
            Some(Box::new(move |_| flip.toggle_guide())),
          )
        },
      ];
      let (fov_low, fov_high) = (app_state.clone(), app_state.clone());
      let key = {
        let path = draw_path.clone();
        path_key(move || path.value())
      };
      let note = coach.note();
      let popup = {
        let (stall, escape) = (guide.clone(), escape.clone());
        coach.popup(move || stall.value() || escape.value() != Escape::None)
      };
      html! {
        div
          class="pointer-events-none fixed inset-x-4 bottom-4 z-20 items-stretch justify-between"
          class:flex={ move || show() }
          class:hidden={ move || !hide() }
        {
          // The key to the path's lines while they're drawn: at the bottom
          // centre, between the cards, lined up with their bottoms.
          // It moves up while the field of view shows there.
          div
            class="fixed left-1/2 -translate-x-1/2"
            class:bottom-4={ move || !fov_low.fov_shown() }
            class:bottom-14={ move || fov_high.fov_shown() }
          { { key } }
          { note }
          // Notes at the top, stacked so they don't overlap: the stall note,
          // the escape note, and with neither, the way to orbit.
          div class={ format!("{HINT_SPOT} flex flex-col items-center gap-2") } {
            // What to do about a stall, for a moment once it starts: a
            // note in the spawn point prompt's look.
            p
              role="status"
              aria-label="Stalling: pitch with the up and down arrows"
              class={ format!("{HINT_LOOK} select-none items-center whitespace-nowrap px-4 py-2 text-sm font-semibold text-white") }
              class:flex={ move || guide_show.value() }
              class:hidden={ move || !guide_hide.value() }
            {
              span class="mr-1 uppercase tracking-wide text-red-500" { "Stalling" }
              { key_chip("↑") }
              { key_chip("↓") }
            }
            // Near escape speed or past it, while it lasts, with the key that
            // picks Retro (H), which brings it back.
            p
              role="status"
              aria-label="Near escape speed: pick Retro with H and burn to stay in orbit"
              class={ format!("{HINT_LOOK} select-none items-center whitespace-nowrap px-4 py-2 text-sm font-semibold text-white") }
              class:flex={ move || escape_show.value() != Escape::None }
              class:hidden={ move || escape_hide.value() == Escape::None }
            {
              span class="mr-1 uppercase tracking-wide text-amber-400" class:hidden={ move || escape_near.value() != Escape::Near } { "Near escape" }
              span class="mr-1 uppercase tracking-wide text-red-500" class:hidden={ move || escape_far.value() != Escape::Escaping } { "Escaping" }
              { key_chip("H") }
            }
            { popup }
          }
          // Left: flying it. Throttle, speed and altitude, attitude, and
          // every switch.
          div class={ format!("{CARD} items-stretch") } {
            { throttle }
            div class="flex flex-col gap-2" {
              // Lined up with the card's right edge.
              div class="flex justify-end" { { attitude_hold } }
              div class="flex items-stretch gap-3" {
                { horizon }
                // One column of key/value sections, as the right card's.
                div class="flex w-40 flex-col gap-2" {
                  { speed }
                  hr class="border-t-2 border-white/10" {}
                  { altitude }
                  hr class="border-t-2 border-white/10" {}
                  { orbit }
                }
              }
              div class="flex items-center gap-1 pt-0.5" { { mode } { switches } }
            }
          }
          // Right: where it's going and what it has left; as tall as the
          // left card, the gauges filling it.
          div class={ format!("{CARD} flex-col") } {
            div class="flex flex-1 items-stretch gap-3" {
              div class="flex w-40 flex-col gap-2" {
                { path }
                hr class="border-t-2 border-white/10" {}
                { attitude }
                hr class="border-t-2 border-white/10" {}
                { status }
              }
              // Mirroring the left card: the dial, then the full-height gauge.
              { compass }
              { fuel }
            }
            div class="flex justify-end gap-1" { { help } }
          }
        }
      }
    });
    Self { root, reading, hold, asked_mode, asked_attitude, path: draw_path, guide, guide_turn: Rc::new(Cell::new(0)), escape, coach }
  }

  /// Root element; append it to the DOM.
  pub fn element(&self) -> &Element {
    &self.root
  }

  /// Shows `reading`, or hides the panel with none. A stall starting shows
  /// the stall guide for [`GUIDE_MS`].
  pub fn show(&self, reading: Option<Telemetry>) {
    let was = self.reading.with(|r| r.as_ref().is_some_and(|t| t.stalled));
    let stalled = reading.as_ref().is_some_and(|t| t.stalled);
    let escape = reading.as_ref().map_or(Escape::None, |t| Escape::at(t.escape_share, t.grounded, self.escape.value()));
    self.escape.set_if_changed(escape);
    if reading.is_none() {
      self.guide.set_if_changed(false);
    } else if stalled && !was {
      self.guide.set(true);
      let turn = self.guide_turn.get().wrapping_add(1);
      self.guide_turn.set(turn);
      let (guide, now) = (self.guide.clone(), self.guide_turn.clone());
      gloo_timers::callback::Timeout::new(GUIDE_MS, move || {
        if now.get() == turn {
          guide.set_if_changed(false);
        }
      })
      .forget();
    }
    self.reading.set_if_changed(reading);
  }

  /// Shows whether the car's in the shuttle's `hold`.
  pub fn show_hold(&self, hold: Hold) {
    self.hold.set_if_changed(hold);
  }

  /// The note and guide on reaching orbit.
  pub fn coach(&self) -> &OrbitCoach {
    &self.coach
  }

  /// Whether the predicted path's lines are drawn.
  pub fn shows_path(&self) -> bool {
    self.path.value()
  }

  /// Toggles whether the predicted path's lines are drawn (`L`).
  pub fn toggle_path(&self) {
    Self::set_path(&self.path, !self.path.value());
  }

  /// Updates the predicted-path visibility signal and persists it in
  /// `localStorage`.
  fn set_path(path: &Signal<bool>, on: bool) {
    path.set(on);
    #[cfg(target_arch = "wasm32")]
    if let Ok(Some(storage)) = gloo_utils::window().local_storage() {
      let _ = storage.set_item(PATH_KEY, if on { "true" } else { "false" });
    }
  }

  /// Whether the path's lines were last drawn: not until asked for.
  fn stored_path() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
      let stored = gloo_utils::window().local_storage().ok().flatten().and_then(|s| s.get_item(PATH_KEY).ok().flatten());
      stored.as_deref() == Some("true")
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
      let _ = PATH_KEY;
      false
    }
  }

  /// The throttle mode the button last asked for, once.
  pub fn take_asked_mode(&self) -> Option<ThrottleMode> {
    self.asked_mode.take()
  }

  /// The attitude hold mode the panel's control last asked for, once.
  pub fn take_asked_attitude(&self) -> Option<AttitudeMode> {
    self.asked_attitude.take()
  }

  /// The throttle mode remembered in the browser.
  pub fn stored_mode() -> Option<ThrottleMode> {
    #[cfg(target_arch = "wasm32")]
    {
      let raw = gloo_utils::window().local_storage().ok()??.get_item(MODE_KEY).ok()??;
      serde_json::from_str(&raw).ok()
    }
    #[cfg(not(target_arch = "wasm32"))]
    None
  }

  /// Remembers throttle `mode` in the browser.
  pub fn store_mode(mode: ThrottleMode) {
    #[cfg(target_arch = "wasm32")]
    if let (Ok(Some(storage)), Ok(json)) = (gloo_utils::window().local_storage(), serde_json::to_string(&mode)) {
      let _ = storage.set_item(MODE_KEY, &json);
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (MODE_KEY, mode);
  }
}

#[cfg(test)]
mod tests {
  use super::Escape;

  #[test]
  fn the_escape_note_warns_near_escape_speed_without_flickering() {
    assert_eq!(Escape::at(0.71, false, Escape::None), Escape::None, "an orbit");
    assert_eq!(Escape::at(0.9, false, Escape::None), Escape::Near);
    assert_eq!(Escape::at(1.0, false, Escape::Near), Escape::Escaping);
    assert_eq!(Escape::at(0.89, false, Escape::Near), Escape::Near, "stays on the edge");
    assert_eq!(Escape::at(0.89, false, Escape::None), Escape::None, "not on yet");
    assert_eq!(Escape::at(0.87, false, Escape::Near), Escape::None);
    assert_eq!(Escape::at(1.2, true, Escape::None), Escape::None, "not on the ground");
  }
}
