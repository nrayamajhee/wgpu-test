//! The shuttle's instruments, bottom centre while piloting it. See
//! [`FlightPanel`].

use std::cell::Cell;
use std::rc::Rc;

use fluid::{Context, Signal};
use fluid_macro::html;
use web_sys::Element;

use crate::game::flight::{Telemetry, ThrottleMode};
use crate::ui::toggle;

/// Where the throttle mode is remembered in the browser.
const MODE_KEY: &str = "moksha.flight.throttle_mode";

/// Shown telemetry: none while not piloting.
type Reading = Rc<Signal<Option<Telemetry>>>;

/// Instruments for the shuttle, shown while piloting it: throttle and fuel
/// bars either side; speed (km/h), height, attitude and where its path goes
/// between them; under them the switches (stability assist, gear, brakes)
/// and the Arcade/Manual throttle toggle.
pub struct FlightPanel {
  root: Element,
  reading: Reading,
  /// The throttle mode toggle asked for this mode.
  asked_mode: Rc<Cell<Option<ThrottleMode>>>,
}

/// Reads `f` of the shown telemetry, reactively; its default with none.
fn watch<R: Default + 'static>(reading: &Reading, f: impl Fn(&Telemetry) -> R + 'static) -> impl Fn() -> R + 'static {
  let reading = reading.clone();
  move || reading.with(|t| t.as_ref().map(&f).unwrap_or_default())
}

/// A reactive line of text: `f` of the shown telemetry.
fn text(reading: &Reading, f: impl Fn(&Telemetry) -> String + 'static) -> Element {
  let line = watch(reading, f);
  html! { span { { move || line() } } }
}

/// A switch's light: `label` and its `key`, lit while `on()`, in red if it
/// `warns`.
fn light(label: &str, key: &str, on: impl Fn() -> bool + 'static, warns: bool) -> Element {
  let on = Rc::new(on);
  let (lit, alarm, unlit) = (on.clone(), on.clone(), on);
  html! {
    span
      class="flex items-center gap-1 rounded-[4px] border px-1.5 py-1 text-[10px] font-semibold leading-none tracking-wider"
      class:"border-sky-300/60 bg-sky-400/30 text-white"={ move || !warns && lit() }
      class:"border-rose-400/70 bg-rose-500/45 text-white"={ move || warns && alarm() }
      class:"border-white/10 text-white/35"={ move || !unlit() }
    {
      { label.to_owned() }
      span class="rounded-[3px] bg-white/15 px-1 font-sans text-[9px] text-white/70" { { key.to_owned() } }
    }
  }
}

/// `m/s` in km/h, with thousands separated.
pub fn kmh(speed: f64) -> String {
  let whole = (speed * 3.6).round() as i64;
  let digits = whole.abs().to_string();
  let mut out = String::new();
  for (i, c) in digits.chars().enumerate() {
    if i > 0 && (digits.len() - i).is_multiple_of(3) {
      out.push(',');
    }
    out.push(c);
  }
  format!("{}{out} km/h", if whole < 0 { "-" } else { "" })
}

/// A distance (m): metres below 10 km, else km.
pub fn distance(m: f64) -> String {
  if m.abs() < 10_000. {
    format!("{m:.0} m")
  } else {
    format!("{:.1} km", m / 1000.)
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
  pub fn new(ctx: &Context) -> Self {
    let reading: Reading = ctx.create_signal(None);
    let asked_mode = Rc::new(Cell::new(None));
    let t = &reading;
    let root = ctx.run(|| {
      let ask = asked_mode.clone();
      let mode = toggle(
        "Throttle mode",
        &[("Arcade", ThrottleMode::Arcade), ("Manual", ThrottleMode::Manual)],
        watch(t, |t| t.mode),
        move |chosen| ask.set(Some(chosen)),
      );
      let show = watch(t, |_| true);
      let hide = watch(t, |_| true);
      let thrust_bar = watch(t, |t| format!("height: {:.1}%", 75. * t.throttle));
      let reverse_bar = watch(t, |t| format!("height: {:.1}%", 25. * t.reverse));
      let fuel_bar = watch(t, |t| format!("height: {:.1}%", 100. * t.fuel));
      let fuel_ok = watch(t, |t| t.fuel >= 0.2);
      let fuel_low = watch(t, |t| t.fuel < 0.2);
      let stalled = watch(t, |t| t.stalled);
      let impact = watch(t, |t| t.impact.is_some());
      let no_impact = watch(t, |t| t.impact.is_none());
      let no_orbit = watch(t, |t| !t.orbit);
      let escaping = watch(t, |t| t.escaping);
      let throttle = text(t, |t| {
        if t.reverse > 0. {
          format!("R {:.0}%", 100. * t.reverse)
        } else {
          format!("{:.0}%", 100. * t.throttle)
        }
      });
      let speed = text(t, |t| kmh(t.speed));
      let ground_speed = text(t, |t| format!("Ground {}", kmh(t.ground_speed)));
      let climb = text(t, |t| format!("Climb {:+.0} m/s", if t.climb.abs() < 0.5 { 0. } else { t.climb }));
      let orbit_speed = text(t, |t| format!("Orbit at {}", kmh(t.orbit_speed)));
      let altitude = text(t, |t| distance(t.altitude));
      let above_ground = text(t, |t| format!("Ground {}", distance(t.above_ground)));
      let mass = text(t, |t| format!("Mass {:.0} t", t.mass / 1000.));
      let pitch = text(t, |t| format!("{:+.0}°", t.pitch));
      let bank = text(t, |t| format!("{:+.0}°", t.bank));
      let heading = text(t, |t| format!("{:03.0}°", t.heading));
      let attack = text(t, |t| format!("{:+.1}°", t.attack));
      let g = text(t, |t| format!("{:.1}", t.g));
      let when = |at: Option<(f64, f64)>| at.map_or_else(|| "—".to_owned(), |(h, s)| format!("{} in {}", distance(h), clock(s)));
      let highest = text(t, move |t| when(t.highest));
      let lowest = text(t, move |t| when(t.lowest));
      let impact_in = text(t, |t| t.impact.map_or_else(String::new, clock));
      let fuel = text(t, |t| format!("{:.0}%", 100. * t.fuel));
      let switches = [
        light("ASSIST", "T", watch(t, |t| t.assist), false),
        light("GEAR", "G", watch(t, |t| t.gear), false),
        light("BRAKES", "S", watch(t, |t| t.braking), false),
        light("STALL", "↓↑", watch(t, |t| t.stalled), true),
        light("LOW FUEL", "W", watch(t, |t| t.fuel < 0.1), true),
      ];
      let label = "text-[10px] font-semibold tracking-wider text-white/55";
      html! {
        div
          class="pointer-events-none fixed inset-x-0 bottom-4 z-20 justify-center"
          class:flex={ move || show() }
          class:hidden={ move || !hide() }
        {
          div class="flex select-none flex-col gap-2.5 rounded-[10px] bg-black/55 px-4 py-3 text-[12px] leading-tight text-white tabular-nums shadow-lg backdrop-blur-[10px]" {
            div class="flex items-stretch gap-5" {
              // Throttle: forward above the line, reverse below it.
              div class="flex w-10 flex-col items-center gap-1" {
                span class={ label } { "THR" }
                div class="relative h-20 w-3 overflow-hidden rounded-full bg-white/15" {
                  div class="absolute inset-x-0 bottom-1/4 bg-sky-400" style={ move || thrust_bar() } {}
                  div class="absolute inset-x-0 top-3/4 bg-rose-500" style={ move || reverse_bar() } {}
                  div class="absolute inset-x-0 top-3/4 h-px bg-white/80" {}
                }
                span class="font-semibold" { { throttle } }
              }
              div class="flex w-36 flex-col gap-0.5" {
                span class={ label } { "SPEED" }
                span class="text-xl font-semibold" { { speed } }
                span class="text-white/80" { { ground_speed } }
                span class="text-white/80" { { climb } }
                span class="text-white/50" { { orbit_speed } }
              }
              div class="flex w-28 flex-col gap-0.5" {
                span class={ label } { "ALTITUDE" }
                span class="text-xl font-semibold" { { altitude } }
                span class="text-white/80" { { above_ground } }
                span class="text-white/50" { { mass } }
              }
              div class="grid w-28 grid-cols-[auto_1fr] content-start gap-x-3 gap-y-0.5" {
                span class={ format!("col-span-2 {label}") } { "ATTITUDE" }
                span class="text-white/60" { "Pitch" }
                span class="text-right" { { pitch } }
                span class="text-white/60" { "Bank" }
                span class="text-right" { { bank } }
                span class="text-white/60" { "Heading" }
                span class="text-right" { { heading } }
                span class="text-white/60" { "AoA" }
                span class="text-right" class:text-rose-400={ move || stalled() } { { attack } }
                span class="text-white/60" { "G" }
                span class="text-right" { { g } }
              }
              div class="grid w-44 grid-cols-[auto_1fr] content-start gap-x-3 gap-y-0.5" {
                span class={ format!("col-span-2 {label}") } { "PATH" }
                span class="text-white/60" { "Highest" }
                span class="text-right" { { highest } }
                span class="text-white/60" { "Lowest" }
                span class="text-right" { { lowest } }
                span class="text-white/60" class:hidden={ move || no_impact() } { "Impact" }
                span class="text-right font-semibold text-rose-400" class:hidden={ move || !impact() } { { impact_in } }
                span class="col-span-2 font-semibold text-emerald-400" class:hidden={ move || no_orbit() } { "In orbit" }
                span class="col-span-2 font-semibold text-amber-300" class:hidden={ move || !escaping() } { "Escaping" }
              }
              // Fuel.
              div class="flex w-10 flex-col items-center gap-1" {
                span class={ label } { "FUEL" }
                div class="relative h-20 w-3 overflow-hidden rounded-full bg-white/15" {
                  div
                    class="absolute inset-x-0 bottom-0"
                    class:bg-emerald-400={ move || fuel_ok() }
                    class:bg-amber-400={ move || fuel_low() }
                    style={ move || fuel_bar() }
                  {}
                }
                span class="font-semibold" { { fuel } }
              }
            }
            div class="flex items-center justify-between gap-3 border-t border-white/10 pt-2.5" {
              div class="flex gap-1.5" { { Vec::from(switches) } }
              div class="pointer-events-auto flex items-center gap-2" {
                span class={ label } { "THROTTLE (M)" }
                { mode }
              }
            }
          }
        }
      }
    });
    Self { root, reading, asked_mode }
  }

  /// Root element; append it to the DOM.
  pub fn element(&self) -> &Element {
    &self.root
  }

  /// Shows `reading`, or hides the panel with none.
  pub fn show(&self, reading: Option<Telemetry>) {
    self.reading.set_if_changed(reading);
  }

  /// The throttle mode the toggle was last set to, once.
  pub fn take_asked_mode(&self) -> Option<ThrottleMode> {
    self.asked_mode.take()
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
