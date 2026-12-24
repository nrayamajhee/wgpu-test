//! Live FPS counter HUD built with `fluid` signals and a native SVG cubic
//! Bézier curve graph. See [`FpsCounter`].

use std::collections::VecDeque;
use std::fmt::Write;
use std::rc::Rc;

use fluid::{Context, Signal};
use fluid_macro::html;
use web_sys::Element;

/// Reactive top-right HUD widget showing a rolling SVG cubic Bézier FPS chart
/// next to the current FPS number (inverse of true frame-to-frame latency),
/// styled like a frosted-glass button with even padding.
pub struct FpsCounter {
  /// Root DOM element built via `fluid`'s `html!` macro.
  root: Element,
  /// Reactive readout number (e.g. `"60"`).
  label: Rc<Signal<String>>,
  /// Reactive `(line_d, area_d)` SVG path data for the Bézier curve.
  paths: Rc<Signal<(String, String)>>,
  /// Rolling history of instantaneous FPS samples (`1000.0 / frame_dt_ms`).
  samples: VecDeque<f32>,
  /// `performance.now()` timestamp (ms) at the end of the previous frame.
  last_frame_ms: Option<f64>,
}

impl FpsCounter {
  /// Number of recent frames displayed across the graph.
  const HISTORY: usize = 60;
  /// SVG viewBox width.
  const WIDTH: f32 = 70.;
  /// SVG viewBox height.
  const HEIGHT: f32 = 16.;
  /// Vertical padding inside the SVG so peaks don't clip the stroke.
  const PAD_Y: f32 = 1.5;
  /// Minimum Y-axis ceiling in FPS (auto-scales higher on >60 Hz displays).
  const MIN_MAX_FPS: f32 = 60.;

  /// Creates the `fluid`-backed FPS counter DOM subtree owned by `ctx`.
  pub fn new(ctx: &Context) -> Self {
    let label = ctx.create_signal("--".to_owned());
    let paths = ctx.create_signal((String::new(), String::new()));
    let label_sig = label.clone();

    let area_paths = paths.clone();
    let line_paths = paths.clone();
    let view_box = format!("0 0 {} {}", Self::WIDTH, Self::HEIGHT);
    let mid_y = Self::HEIGHT * 0.5;

    let root = ctx.run(|| {
      html! {
        // 32 px tall like the icon buttons, on a darker borderless fill:
        // even 8 px padding and gap, 16 px content (digits trimmed to cap height).
        div class="pointer-events-none select-none box-border flex h-8 items-center gap-2 rounded-[8px] bg-black/45 p-2 text-[16px] leading-none font-semibold text-white frost-menu" {
          svg
            class="block h-4 w-[70px] overflow-visible"
            viewBox={ view_box }
            aria-hidden="true"
          {
            line
              class="stroke-white/15"
              stroke-width="1"
              stroke-dasharray="3 3"
              x1="0"
              x2={ Self::WIDTH }
              y1={ mid_y }
              y2={ mid_y }
            {}
            path
              class="fill-green-400/16 stroke-none"
              d={ move || area_paths.with(|(_, area)| area.clone()) }
            {}
            path
              class="fill-none stroke-green-400"
              stroke-width="1.75"
              stroke-linecap="round"
              stroke-linejoin="round"
              d={ move || line_paths.with(|(line, _)| line.clone()) }
            {}
          }
          span class="w-[3ch] shrink-0 whitespace-nowrap text-right tabular-nums [text-box:trim-both_cap_alphabetic]" {
            #text{ |label_sig| label_sig.cloned() }
          }
        }
      }
    });

    Self {
      root,
      label,
      paths,
      samples: VecDeque::with_capacity(Self::HISTORY),
      last_frame_ms: None,
    }
  }

  /// Root DOM element to mount in the top bar.
  pub fn element(&self) -> &Element {
    &self.root
  }

  /// Forgets the last frame, so the time until the next isn't counted as one
  /// long frame: call while nothing is drawn (paused, behind the main menu).
  /// The counter keeps showing what it last measured.
  pub fn skip(&mut self) {
    self.last_frame_ms = None;
  }

  /// Records a completed frame using `performance.now()` (`fluid::now()`),
  /// measuring true frame-to-frame latency (including update, physics, render,
  /// and vsync wait), ignoring intervals `<= 0.1 ms` and clamping samples to
  /// 240 FPS.
  pub fn tick(&mut self) {
    let now_ms = fluid::now();
    let Some(prev_ms) = self.last_frame_ms.replace(now_ms) else {
      return;
    };
    let dt = (now_ms - prev_ms) as f32;
    if !dt.is_finite() || dt <= 0.1 {
      return;
    }
    let fps = (1000. / dt).min(240.);
    if self.samples.len() >= Self::HISTORY {
      self.samples.pop_front();
    }
    self.samples.push_back(fps);

    let max_fps = self
      .samples
      .iter()
      .copied()
      .fold(Self::MIN_MAX_FPS, f32::max);
    let points = Self::sample_points(&self.samples, max_fps);
    let line_d = Self::bezier_path(&points);
    let area_d = if let (Some(&(first_x, _)), Some(&(last_x, _))) = (points.first(), points.last()) {
      format!(
        "{line_d} L {last_x:.1} {:.1} L {first_x:.1} {:.1} Z",
        Self::HEIGHT,
        Self::HEIGHT
      )
    } else {
      String::new()
    };

    self.label.set(format!("{fps:.0}"));
    self.paths.set((line_d, area_d));
  }

  /// Maps FPS samples into `(x, y)` coordinates in the SVG viewBox.
  fn sample_points(samples: &VecDeque<f32>, max_fps: f32) -> Vec<(f32, f32)> {
    let len = samples.len();
    if len == 0 {
      return Vec::new();
    }
    let usable_h = Self::HEIGHT - 2. * Self::PAD_Y;
    let step_x = Self::WIDTH / (Self::HISTORY.saturating_sub(1).max(1)) as f32;
    let start_x = Self::WIDTH - (len.saturating_sub(1)) as f32 * step_x;
    samples
      .iter()
      .enumerate()
      .map(|(i, &fps)| {
        let x = start_x + i as f32 * step_x;
        let t = (fps / max_fps.max(1.)).clamp(0., 1.);
        let y = Self::HEIGHT - Self::PAD_Y - t * usable_h;
        (x, y)
      })
      .collect()
  }

  /// Builds a smooth SVG cubic Bézier path (`M ... C ...`) through `points`
  /// using Catmull-Rom tangents.
  fn bezier_path(points: &[(f32, f32)]) -> String {
    let Some(&(x0, y0)) = points.first() else {
      return String::new();
    };
    let mut d = String::with_capacity(points.len() * 32);
    let _ = write!(d, "M {x0:.1} {y0:.1}");
    if points.len() == 1 {
      return d;
    }
    let last = points.len() - 1;
    for i in 0..last {
      let p0 = points[i.saturating_sub(1)];
      let p1 = points[i];
      let p2 = points[i + 1];
      let p3 = points[(i + 2).min(last)];

      let c1x = p1.0 + (p2.0 - p0.0) / 6.;
      let c1y = (p1.1 + (p2.1 - p0.1) / 6.).clamp(Self::PAD_Y, Self::HEIGHT - Self::PAD_Y);
      let c2x = p2.0 - (p3.0 - p1.0) / 6.;
      let c2y = (p2.1 - (p3.1 - p1.1) / 6.).clamp(Self::PAD_Y, Self::HEIGHT - Self::PAD_Y);
      let _ = write!(
        d,
        " C {c1x:.1} {c1y:.1}, {c2x:.1} {c2y:.1}, {:.1} {:.1}",
        p2.0, p2.1
      );
    }
    d
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn bezier_path_emits_cubic_curves_for_samples() {
    assert_eq!(FpsCounter::bezier_path(&[]), "");
    assert_eq!(FpsCounter::bezier_path(&[(10., 20.)]), "M 10.0 20.0");

    let samples: VecDeque<f32> = [30., 45., 60., 55., 60.].into_iter().collect();
    let pts = FpsCounter::sample_points(&samples, 60.);
    assert_eq!(pts.len(), 5);
    let path = FpsCounter::bezier_path(&pts);
    assert!(path.starts_with("M "));
    assert_eq!(path.matches(" C ").count(), 4);
  }
}
