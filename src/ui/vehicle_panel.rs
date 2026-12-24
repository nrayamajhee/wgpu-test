//! The car's instruments, shown along the bottom while driving. See
//! [`VehiclePanel`].

use std::cell::Cell;
use std::rc::Rc;

use fluid::Context;
use fluid_macro::html;
use web_sys::{Element, Event};

use crate::game::{Craft, Drive, Setup, Wheels};
use crate::ui::flight_panel::{gauge, text, watch, Reading, CAPTION, CARD};
use crate::ui::{compact_button, compact_toggle, heading_indicator, AppMode, AppState, Tone, Units};

/// Instruments for the car, in the look of the shuttle's
/// ([`FlightPanel`](crate::ui::FlightPanel)). On the left, driving it: the share
/// of its power in use, speed and range (green while the battery's charging), the
/// drive mode (`H`), what letting go does (`C`) and traction control (`T`),
/// clickable. On the right, as tall, the [`heading_indicator()`] and the battery.
pub struct VehiclePanel {
  root: Element,
  /// Latest reading, or `None` while not driving.
  reading: Reading<Drive>,
  /// What a click asked for.
  asked: Rc<Cell<Option<Setup>>>,
}

impl VehiclePanel {
  /// Builds the panel owned by `ctx`; append [`Self::element`] to the DOM.
  pub fn new(ctx: &Context, app_state: &Rc<AppState>) -> Self {
    let reading: Reading<Drive> = ctx.create_signal(None);
    let asked = Rc::new(Cell::new(None));
    let t = &reading;
    let root = ctx.run(|| {
      let playing = {
        let (reading, app_state) = (reading.clone(), app_state.clone());
        move || reading.with(Option::is_some) && app_state.mode() == AppMode::Game
      };
      let (show, hide) = (playing.clone(), playing);
      let power = gauge(
        "Pwr",
        "bg-sky-400",
        watch(t, |t| format!("height: {:.1}%", 100. * t.power.max(0.))),
        || true,
        || false,
        text(t, |t| format!("{:.0}%", 100. * t.power.max(0.))),
      );
      let battery = gauge(
        "Bat",
        "bg-emerald-400",
        watch(t, |t| format!("height: {:.1}%", 100. * t.battery)),
        watch(t, |t| t.battery >= 0.2),
        watch(t, |t| t.charging),
        text(t, |t| format!("{:.0}%", 100. * t.battery)),
      );
      let compass = heading_indicator(Craft::Vehicle, watch(t, |t| t.heading));
      // A number under its name and unit, with room for three digits: the panel
      // stays as wide at any speed.
      let figure = |name: &str, unit: fn(Units) -> &'static str, size: &str, number: Element| {
        html! {
          div class="flex flex-col gap-1.5" {
            div class="flex items-baseline gap-1" {
              span class={ CAPTION } { { name } }
              span class="text-white/55" { { move || unit(Units::now()) } }
            }
            span class={ format!("{size} min-w-[3ch] font-semibold leading-none tabular-nums") } { { number } }
          }
        }
      };
      // Negative backing up, and never "-0".
      let speed = text(t, |t| format!("{}", Units::now().speed(t.speed).0.round() as i32).replace('-', "−"));
      let speed = figure("Speed", |units| units.speed(0.).1, "text-4xl", speed);
      let range = figure("Range", |units| units.road(0.).1, "text-xl", text(t, |t| format!("{:.0}", Units::now().road(t.range).0)));
      let lit = |on: fn(&Drive) -> bool| {
        let on = watch(t, on);
        move || if on() { Tone::On } else { Tone::Off }
      };
      let setup = watch(t, |t| t.setup);
      let wheels = {
        let (ask, setup) = (asked.clone(), watch(t, |t| t.setup));
        compact_toggle("Drive mode", &Wheels::ALL, "H", watch(t, |t| t.setup.wheels), |_| Tone::On, move |wheels| {
          ask.set(Some(Setup { wheels, ..setup() }))
        })
      };
      let _ = wheels.set_attribute("title", "Driven wheels (H cycles): front, rear, or all four");
      let ask = asked.clone();
      let traction = compact_button(
        || "TC".to_owned(),
        "T",
        lit(|t| t.setup.traction_control),
        || true,
        Some(Box::new(move |_| {
          let setup = setup();
          ask.set(Some(Setup { traction_control: !setup.traction_control, ..setup }));
        })),
      );
      let _ = traction.set_attribute("title", "Traction control: keeps the driven tyres from spinning");
      let lights = {
        let (ask, setup) = (asked.clone(), watch(t, |t| t.setup));
        compact_button(
          || "Lights".to_owned(),
          "K",
          lit(|t| t.setup.lights),
          || true,
          Some(Box::new(move |_| {
            let setup = setup();
            ask.set(Some(Setup { lights: !setup.lights, ..setup }));
          })),
        )
      };
      let _ = lights.set_attribute("title", "Headlights");
      let release = {
        let (ask, setup) = (asked.clone(), watch(t, |t| t.setup));
        let modes = [("Regen", true), ("Coast", false)];
        compact_toggle("Letting go", &modes, "C", watch(t, |t| t.setup.regen), |_| Tone::On, move |regen| {
          ask.set(Some(Setup { regen, ..setup() }))
        })
      };
      let _ = release.set_attribute("title", "Letting go (C switches): Regen slows and charges the battery; Coast rolls on");
      let charging = watch(t, |t| t.charging);
      html! {
        div
          aria-label="Car instruments"
          class="pointer-events-none fixed inset-x-4 bottom-4 z-20 items-stretch justify-between"
          class:flex={ move || show() }
          class:hidden={ move || !hide() }
          // A clicked button mustn't take the focus: `Space` would press it again.
          @mousedown={ |e: Event| e.prevent_default() }
        {
          div class={ format!("{CARD} items-stretch") } {
            { power }
            div class="flex flex-col justify-between gap-3" {
              div class="flex" { { wheels } }
              div class="flex items-end justify-between gap-4" {
                { speed }
                div class="transition-colors" class:text-emerald-400={ move || charging() } { { range } }
              }
              div class="flex gap-2" { { release } { traction } { lights } }
            }
          }
          div class={ format!("{CARD} items-stretch") } {
            { compass }
            { battery }
          }
        }
      }
    });
    Self { root, reading, asked }
  }

  /// Root element; append it to the DOM.
  pub fn element(&self) -> &Element {
    &self.root
  }

  /// How a click asked for the car to be set up, once.
  pub fn take_asked(&self) -> Option<Setup> {
    self.asked.take()
  }

  /// Shows `reading`, or hides the panel with none.
  pub fn show(&self, reading: Option<Drive>) {
    self.reading.set_if_changed(reading);
  }
}
