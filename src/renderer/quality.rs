//! How well frames are drawn, against how fast. See [`Quality`].

use serde::{Deserialize, Serialize};

/// Which [`ShadowQuality`] is chosen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShadowLevel {
  Off,
  Low,
  Medium,
  #[default]
  High,
  /// The player's own details.
  Custom,
}

impl ShadowLevel {
  /// All, with their labels.
  pub const ALL: [(&'static str, Self); 5] = [
    ("Off", Self::Off),
    ("Low", Self::Low),
    ("Medium", Self::Medium),
    ("High", Self::High),
    ("Custom", Self::Custom),
  ];
}

/// How the sun's (and the moon's) shadows are drawn. Mountains shade the land,
/// and clouds the ground, whatever these are.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShadowQuality {
  pub level: ShadowLevel,
  /// Maps the view's distance is cut into. Everything near is drawn into each.
  pub maps: f64,
  /// Width (texels) of each map: how fine shadows are.
  pub resolution: f64,
  /// Distance (m) shadows reach from a camera on the ground.
  pub distance: f64,
  /// How fast they soften away from what casts them, against the real sun's (1).
  /// At 0 they're as sharp everywhere, and take half the samples.
  pub softness: f64,
  /// Looks into the map for each pixel, up to the shader's 16: fewer are
  /// grainier.
  pub samples: f64,
}

impl Default for ShadowQuality {
  fn default() -> Self {
    Self { level: ShadowLevel::High, maps: 4., resolution: 2048., distance: 1500., softness: 1., samples: 16. }
  }
}

impl ShadowQuality {
  /// What each detail can be: `(least, most, step)`.
  pub const MAPS: (f64, f64, f64) = (1., 4., 1.);
  pub const RESOLUTION: (f64, f64, f64) = (512., 4096., 512.);
  pub const DISTANCE: (f64, f64, f64) = (50., 5000., 50.);
  pub const SOFTNESS: (f64, f64, f64) = (0., 4., 0.25);
  pub const SAMPLES: (f64, f64, f64) = (1., 16., 1.);

  /// At `level`. Off and custom keep the details there are.
  pub fn at(self, level: ShadowLevel) -> Self {
    match level {
      ShadowLevel::Off | ShadowLevel::Custom => Self { level, ..self },
      ShadowLevel::Low => Self { level, maps: 2., resolution: 1024., distance: 250., softness: 0., samples: 4. },
      ShadowLevel::Medium => Self { level, maps: 3., resolution: 2048., distance: 700., softness: 1., samples: 8. },
      ShadowLevel::High => Self::default(),
    }
  }

  pub fn on(&self) -> bool {
    self.level != ShadowLevel::Off
  }

  /// The nearest to `value` in a detail's `(least, most, step)`; `usual` if it's
  /// no number.
  pub fn fit(value: f64, (least, most, step): (f64, f64, f64), usual: f64) -> f64 {
    if value.is_finite() { ((value / step).round() * step).clamp(least, most) } else { usual }
  }
}

/// The **Settings** that trade looks for speed, kept in saved games.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Quality {
  /// Pixels drawn for each of the page's, each way.
  pub scale: f64,
  /// MSAA 4x: smooth edges.
  pub antialiased: bool,
  pub shadows: ShadowQuality,
  pub grass: bool,
  /// Contact shading.
  pub occlusion: bool,
}

impl Default for Quality {
  fn default() -> Self {
    Self { scale: 1., antialiased: true, shadows: ShadowQuality::default(), grass: true, occlusion: true }
  }
}

impl Quality {
  /// The scales offered, with their labels. 2x is a Retina screen's own.
  pub const SCALES: [(&'static str, f64); 5] = [("0.5x", 0.5), ("0.75x", 0.75), ("1x", 1.), ("1.5x", 1.5), ("2x", 2.)];

  /// These settings, each made one that's on offer: a save may be from when others
  /// were, and sizes go straight to the GPU.
  pub fn offered(self) -> Self {
    let usual = Self::default();
    let shadows = self.shadows;
    let details = ShadowQuality {
      level: shadows.level,
      maps: ShadowQuality::fit(shadows.maps, ShadowQuality::MAPS, usual.shadows.maps),
      resolution: ShadowQuality::fit(shadows.resolution, ShadowQuality::RESOLUTION, usual.shadows.resolution),
      distance: ShadowQuality::fit(shadows.distance, ShadowQuality::DISTANCE, usual.shadows.distance),
      softness: ShadowQuality::fit(shadows.softness, ShadowQuality::SOFTNESS, usual.shadows.softness),
      samples: ShadowQuality::fit(shadows.samples, ShadowQuality::SAMPLES, usual.shadows.samples),
    };
    Self {
      scale: if Self::SCALES.iter().any(|(_, scale)| *scale == self.scale) { self.scale } else { usual.scale },
      shadows: details.at(shadows.level),
      ..self
    }
  }

  /// The canvas's size for a page of `size` pixels: scaled, but never past
  /// `most` on a side, keeping its shape.
  pub fn canvas_size(&self, (width, height): (u32, u32), most: u32) -> (u32, u32) {
    let (width, height) = (width.max(1) as f64, height.max(1) as f64);
    let scale = self.scale.min(most as f64 / width.max(height));
    ((width * scale).round().max(1.) as u32, (height * scale).round().max(1.) as u32)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn only_offered_settings_are_used_and_the_canvas_fits_the_gpu() {
    let usual = Quality::default();
    let mut seen = Vec::new();
    for (_, level) in ShadowLevel::ALL {
      let quality = Quality { shadows: usual.shadows.at(level), ..usual };
      assert_eq!((quality.offered(), quality.shadows.on()), (quality, level != ShadowLevel::Off));
      seen.push(quality.shadows.samples);
    }
    assert_eq!(seen, [16., 4., 8., 16., 16.], "off and custom keep what there was");

    let custom = usual.shadows.at(ShadowLevel::Custom);
    let own = Quality { shadows: ShadowQuality { resolution: 4096., softness: 0.25, ..custom }, scale: 1.5, antialiased: false, grass: false, occlusion: true };
    assert_eq!(own.offered(), own);
    let broken = ShadowQuality { maps: 9., resolution: 999., distance: -1., softness: f64::NAN, samples: 0., ..custom };
    let fitted = ShadowQuality { maps: 4., resolution: 1024., distance: 50., softness: 1., samples: 1., ..custom };
    assert_eq!(Quality { scale: 9., shadows: broken, ..usual }.offered(), Quality { shadows: fitted, ..usual });

    let at = |scale, size| Quality { scale, ..Quality::default() }.canvas_size(size, 8192);
    assert_eq!([at(1.5, (1600, 900)), at(0.5, (1, 0)), at(2., (5120, 1440))], [(2400, 1350), (1, 1), (8192, 2304)]);
  }
}
