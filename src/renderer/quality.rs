//! How well frames are drawn, against how fast. See [`Quality`].

use serde::{Deserialize, Deserializer, Serialize};

use super::{GRASS_LAYER, GRASS_REACH};
use crate::world::LodParams;

/// Which of its presets a [`Graded`] setting is at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Level {
  Off,
  Low,
  Medium,
  #[default]
  High,
  /// The player's own details.
  Custom,
}

impl Level {
  /// All, with their labels.
  pub const ALL: [(&'static str, Self); 5] = [
    ("Off", Self::Off),
    ("Low", Self::Low),
    ("Medium", Self::Medium),
    ("High", Self::High),
    ("Custom", Self::Custom),
  ];
}

/// One number of a [`Graded`] setting, as the **Settings** menu shows it.
pub struct Detail<T: 'static> {
  pub name: &'static str,
  /// What it does, for the player.
  pub about: &'static str,
  /// `(least, most, step)`.
  pub range: (f64, f64, f64),
  pub field: fn(&mut T) -> &mut f64,
}

impl<T: Copy> Detail<T> {
  pub fn get(&self, mut of: T) -> f64 {
    *(self.field)(&mut of)
  }

  /// The nearest to `value` it can be; `usual` if it's no number.
  pub fn fit(&self, value: f64, usual: f64) -> f64 {
    let (least, most, step) = self.range;
    if value.is_finite() { ((value / step).round() * step).clamp(least, most) } else { usual }
  }
}

/// A setting with a [`Level`], and the details it comes to.
pub trait Graded: Copy + Default + 'static {
  const DETAILS: &'static [Detail<Self>];
  /// The levels it can be at, with their labels.
  const LEVELS: &'static [(&'static str, Level)] = &Level::ALL;

  fn level(&self) -> Level;

  /// At `level`. Off and custom keep the details there are.
  fn at(self, level: Level) -> Self;

  fn on(&self) -> bool {
    self.level() != Level::Off
  }

  /// With every detail one it can be, and those of its level if it has any.
  fn fitted(mut self) -> Self {
    for detail in Self::DETAILS {
      let value = detail.fit(detail.get(self), detail.get(Self::default()));
      *(detail.field)(&mut self) = value;
    }
    self.at(self.level())
  }
}

/// How the sun's (and the moon's) shadows are drawn. Mountains shade the land,
/// and clouds the ground, whatever these are.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShadowQuality {
  pub level: Level,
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
    Self { level: Level::High, maps: 4., resolution: 2048., distance: 1500., softness: 1., samples: 16. }
  }
}

impl Graded for ShadowQuality {
  const DETAILS: &'static [Detail<Self>] = &[
    Detail { name: "Maps", about: "How many the distance is cut into. Fewer are faster and coarser.", range: (1., 4., 1.), field: |s| &mut s.maps },
    Detail { name: "Resolution", about: "How fine shadows are.", range: (512., 4096., 512.), field: |s| &mut s.resolution },
    Detail { name: "Distance (m)", about: "How far off shadows are drawn.", range: (50., 5000., 50.), field: |s| &mut s.distance },
    Detail { name: "Softness", about: "How fast shadows blur away from what casts them. 0 is sharp.", range: (0., 4., 0.25), field: |s| &mut s.softness },
    Detail { name: "Samples", about: "Looks into the shadows for each pixel. Fewer are faster and grainier.", range: (1., 16., 1.), field: |s| &mut s.samples },
  ];

  fn level(&self) -> Level {
    self.level
  }

  fn at(self, level: Level) -> Self {
    match level {
      Level::Off | Level::Custom => Self { level, ..self },
      Level::Low => Self { level, maps: 2., resolution: 1024., distance: 250., softness: 0., samples: 4. },
      Level::Medium => Self { level, maps: 3., resolution: 2048., distance: 700., softness: 1., samples: 8. },
      Level::High => Self::default(),
    }
  }
}

/// How the grass is drawn. Far clumps are both fewer and wider, so fewer alone
/// hardly saves any time: nearly all of it goes into the blades' pixels, by how
/// many blades each has and how many looks each takes for shade.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GrassQuality {
  pub level: Level,
  /// Distance (m) from the eye grass is drawn within.
  pub reach: f64,
  /// Distance (m) every clump is drawn within; past it a share falling with the
  /// square of the distance.
  pub thick: f64,
  /// Distance (m) full clumps reach, up to all of their layer; simple ones
  /// take over from there.
  pub full: f64,
  /// How much wider far clumps are drawn at most, making up for those left out:
  /// the ground stays as covered out to this many times `thick`.
  pub widest: f64,
  /// Most looks into the shadow map for each pixel, if the shadows' own
  /// aren't fewer. With one they aren't softened.
  pub shadow_samples: f64,
}

impl Default for GrassQuality {
  fn default() -> Self {
    Self { level: Level::High, reach: 250., thick: 12.5, full: GRASS_LAYER as f64, widest: 4., shadow_samples: 4. }
  }
}

impl GrassQuality {
  /// How far (m) before its reach the last clumps shrink into the ground.
  pub fn fade(&self) -> f64 {
    0.4 * self.reach
  }
}

impl Graded for GrassQuality {
  const DETAILS: &'static [Detail<Self>] = &[
    Detail { name: "Reach (m)", about: "How far off grass is drawn.", range: (50., GRASS_REACH as f64, 10.), field: |g| &mut g.reach },
    // The layers' tiles hold no more clumps than 12.5 m takes.
    Detail { name: "Full Thickness (m)", about: "How far off every clump is drawn. Past it there are fewer, but wider.", range: (2., 12.5, 0.5), field: |g| &mut g.thick },
    Detail { name: "Full Detail (m)", about: "How far off clumps have all their blades. Past it they are simpler.", range: (5., GRASS_LAYER as f64, 1.), field: |g| &mut g.full },
    Detail { name: "Widening (×)", about: "How much wider far clumps get at most, to cover for those left out.", range: (1., 8., 0.5), field: |g| &mut g.widest },
    Detail { name: "Shadow Samples", about: "Looks into the shadows for each pixel of grass. Fewer are faster and grainier.", range: (1., 16., 1.), field: |g| &mut g.shadow_samples },
  ];

  fn level(&self) -> Level {
    self.level
  }

  fn at(self, level: Level) -> Self {
    match level {
      Level::Off | Level::Custom => Self { level, ..self },
      Level::Low => Self { level, reach: 120., thick: 6., full: 12., widest: 4., shadow_samples: 1. },
      Level::Medium => Self { level, reach: 180., thick: 10., full: 25., widest: 4., shadow_samples: 4. },
      Level::High => Self::default(),
    }
  }
}

/// How finely the land and the sea are divided into triangles ([`LodParams`]).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerrainQuality {
  pub level: Level,
  pub detail: f64,
  pub sharp_area: f64,
  pub falloff: f64,
  /// How often the land's faces are divided into the smallest triangles
  /// ([`LodParams::finest_triangle`]).
  pub finest: f64,
}

impl Default for TerrainQuality {
  fn default() -> Self {
    let lod = LodParams::default();
    let round = |v: f32| (v as f64 * 100.).round() / 100.;
    Self { level: Level::High, detail: round(lod.detail), sharp_area: round(lod.sharp_area), falloff: round(lod.falloff), finest: lod.finest_triangle().0 as f64 }
  }
}

impl TerrainQuality {
  pub fn lod(&self) -> LodParams {
    LodParams { detail: self.detail as f32, sharp_area: self.sharp_area as f32, falloff: self.falloff as f32, finest: self.finest as u8 - LodParams::SAVED_SUBDIVISIONS as u8 }
  }
}

impl Graded for TerrainQuality {
  const DETAILS: &'static [Detail<Self>] = &[
    Detail { name: "Sharpness", about: "How small triangles are for how high up you are.", range: (1., 5., 0.1), field: |t| &mut t.detail },
    Detail { name: "Sharp Area (× height)", about: "How far around you they stay that small.", range: (0.5, 3., 0.1), field: |t| &mut t.sharp_area },
    Detail { name: "Falloff", about: "How fast they grow past that. Higher is faster and coarser.", range: (1., 4., 0.05), field: |t| &mut t.falloff },
    // One finer, and someone running would cross patches so often that the ground jolts
    // as they're swapped.
    Detail { name: "Subdivisions", about: "How finely the land is divided at most, right beside you.", range: (13., 18., 1.), field: |t| &mut t.finest },
  ];
  /// There's always land.
  const LEVELS: &'static [(&'static str, Level)] = &[
    ("Low", Level::Low),
    ("Medium", Level::Medium),
    ("High", Level::High),
    ("Custom", Level::Custom),
  ];

  fn level(&self) -> Level {
    self.level
  }

  fn at(self, level: Level) -> Self {
    match level {
      Level::Custom => Self { level, ..self },
      Level::Low => Self { level, detail: 1.8, sharp_area: 1., falloff: 1.6, finest: 17. },
      Level::Medium => Self { level, detail: 2.4, sharp_area: 1.5, falloff: 1.4, finest: 18. },
      Level::Off | Level::High => Self::default(),
    }
  }
}

/// How finely the clouds are marched through. Each step along a ray that's in a
/// cloud takes more steps towards the light, so the two multiply.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CloudQuality {
  pub level: Level,
  /// Length of the steps along each ray, against High's.
  pub stride: f64,
  /// Most steps along a ray.
  pub steps: f64,
  /// Steps from each towards the light; `clouds.wgsl` lengthens fewer to reach
  /// about as far.
  pub light_steps: f64,
}

impl Default for CloudQuality {
  fn default() -> Self {
    Self { level: Level::High, stride: 1., steps: 72., light_steps: 5. }
  }
}

impl Graded for CloudQuality {
  const DETAILS: &'static [Detail<Self>] = &[
    Detail { name: "Step Length (×)", about: "How far apart clouds are looked at along each ray. Longer is faster and coarser.", range: (0.5, 4., 0.25), field: |c| &mut c.stride },
    // At least the 12 a ray always takes, at the shortest stride.
    Detail { name: "Most Steps", about: "Where long rays stop taking more steps and take longer ones.", range: (24., 128., 8.), field: |c| &mut c.steps },
    Detail { name: "Light Steps", about: "Steps towards the sun from each, for the clouds' own shade.", range: (2., 5., 1.), field: |c| &mut c.light_steps },
  ];

  fn level(&self) -> Level {
    self.level
  }

  fn at(self, level: Level) -> Self {
    match level {
      Level::Off | Level::Custom => Self { level, ..self },
      Level::Low => Self { level, stride: 2.5, steps: 24., light_steps: 2. },
      Level::Medium => Self { level, stride: 1.5, steps: 40., light_steps: 3. },
      Level::High => Self::default(),
    }
  }
}

/// Reads a setting that saves once held as only on or off, or only its level.
fn graded<'de, D: Deserializer<'de>, T: Graded + Deserialize<'de>>(from: D) -> Result<T, D::Error> {
  #[derive(Deserialize)]
  #[serde(untagged)]
  enum Saved<T> {
    On(bool),
    Level(Level),
    Details(T),
  }
  Ok(match Saved::deserialize(from)? {
    Saved::On(on) => T::default().at(if on { Level::High } else { Level::Off }),
    Saved::Level(level) => T::default().at(level),
    Saved::Details(details) => details,
  })
}

/// One of the [`Frost`]'s sections, as the **Settings** menu shows it.
pub struct FrostSection {
  pub name: &'static str,
  /// What's in it, for the player.
  pub about: &'static str,
  /// Class on `<body>` while it doesn't blur: `tailwind.css` does the rest.
  pub off_class: &'static str,
  pub field: fn(&mut Frost) -> &mut bool,
}

/// Which of the page's glass blurs what's behind it. The browser does that afresh
/// for each frame of a moving game, which can take longer than the game's shadows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Frost {
  /// Off, no section blurs, whatever its own switch.
  pub on: bool,
  pub buttons: bool,
  pub editor: bool,
  pub menus: bool,
  /// Also whether anything blurs at all while driving or flying.
  pub panels: bool,
  pub paused: bool,
}

impl Default for Frost {
  fn default() -> Self {
    Self { on: true, buttons: true, editor: true, menus: true, panels: false, paused: true }
  }
}

impl Frost {
  pub const SECTIONS: [FrostSection; 5] = [
    FrostSection { name: "Buttons", about: "Buttons, such as the menu's and the top bar's.", off_class: "no-frost-buttons", field: |f| &mut f.buttons },
    FrostSection { name: "Editor Panels", about: "The World Builder's panels.", off_class: "no-frost-editor", field: |f| &mut f.editor },
    FrostSection { name: "Menus", about: "Settings, saved games, dialogs, popups and notes.", off_class: "no-frost-menu", field: |f| &mut f.menus },
    FrostSection { name: "Flight & Car Panels", about: "The instruments. Off, nothing blurs while driving or flying, which is fastest.", off_class: "no-frost-panel", field: |f| &mut f.panels },
    FrostSection { name: "Paused Game", about: "The game behind the pause menu.", off_class: "no-frost-pause", field: |f| &mut f.paused },
  ];

  /// Whether `section` blurs.
  pub fn blurs(mut self, section: &FrostSection) -> bool {
    self.on && *(section.field)(&mut self)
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
  pub terrain: TerrainQuality,
  pub shadows: ShadowQuality,
  #[serde(deserialize_with = "graded")]
  pub grass: GrassQuality,
  #[serde(deserialize_with = "graded")]
  pub clouds: CloudQuality,
  /// Contact shading.
  pub occlusion: bool,
  pub frost: Frost,
}

impl Default for Quality {
  fn default() -> Self {
    Self { scale: 1., antialiased: true, terrain: TerrainQuality::default(), shadows: ShadowQuality::default(), grass: GrassQuality::default(), clouds: CloudQuality::default(), occlusion: true, frost: Frost::default() }
  }
}

impl Quality {
  /// The scales offered, with their labels. 2x is a Retina screen's own.
  pub const SCALES: [(&'static str, f64); 5] = [("0.5x", 0.5), ("0.75x", 0.75), ("1x", 1.), ("1.5x", 1.5), ("2x", 2.)];

  /// These settings, each made one that's on offer: a save may be from when others
  /// were, and sizes go straight to the GPU.
  pub fn offered(self) -> Self {
    Self {
      scale: if Self::SCALES.iter().any(|(_, scale)| *scale == self.scale) { self.scale } else { Self::default().scale },
      terrain: self.terrain.fitted(),
      shadows: self.shadows.fitted(),
      grass: self.grass.fitted(),
      clouds: self.clouds.fitted(),
      ..self
    }
  }

  /// How far (m) from the eye grass grows, if any does.
  pub fn grass_reach(&self) -> Option<f64> {
    self.grass.on().then_some(self.grass.reach)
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
    for (_, level) in Level::ALL {
      let quality = Quality { terrain: usual.terrain.at(level), shadows: usual.shadows.at(level), grass: usual.grass.at(level), clouds: usual.clouds.at(level), ..usual };
      assert_eq!((quality.offered(), quality.grass.on()), (quality, level != Level::Off), "{level:?} is one its sliders can show");
      seen.push((quality.shadows.samples, quality.grass.reach, quality.clouds.steps));
      let lod = quality.terrain.lod();
      assert_eq!((lod, lod == LodParams::default()), (lod.clamped(), !matches!(level, Level::Low | Level::Medium)), "{level:?}");
    }
    let high = (16., 250., 72.);
    assert_eq!(seen, [high, (4., 120., 24.), (8., 180., 40.), high, high], "off and custom keep what there was");

    let shadows = usual.shadows.at(Level::Custom);
    let grass = usual.grass.at(Level::Custom);
    let own = Quality { shadows: ShadowQuality { resolution: 4096., softness: 0.25, ..shadows }, scale: 1.5, antialiased: false, grass: GrassQuality { reach: 80., ..grass }, clouds: usual.clouds.at(Level::Off), terrain: TerrainQuality { finest: 15., ..usual.terrain.at(Level::Custom) }, occlusion: true, frost: Frost { buttons: false, ..usual.frost } };
    assert_eq!(own.offered(), own);
    let broken = Quality {
      scale: 9.,
      shadows: ShadowQuality { maps: 9., resolution: 999., distance: -1., softness: f64::NAN, samples: 0., ..shadows },
      grass: GrassQuality { reach: 1e9, thick: 0., ..grass },
      ..usual
    };
    let fitted = Quality {
      shadows: ShadowQuality { maps: 4., resolution: 1024., distance: 50., softness: 1., samples: 1., ..shadows },
      grass: GrassQuality { reach: 500., thick: 2., ..grass },
      ..usual
    };
    assert_eq!(broken.offered(), fitted);

    let clear = |saved: &str| {
      let frost = serde_json::from_str::<Quality>(saved).unwrap().frost;
      Frost::SECTIONS.iter().filter(|section| !frost.blurs(section)).map(|section| section.off_class).collect::<Vec<_>>()
    };
    assert_eq!(clear("{}"), ["no-frost-panel"], "saves from before it blur as they did");
    assert_eq!(clear(r#"{"frost": {"buttons": false, "panels": true}}"#), ["no-frost-buttons"]);
    assert_eq!(clear(r#"{"frost": {"on": false, "panels": true}}"#).len(), 5, "off is off everywhere");

    let at = |scale, size| Quality { scale, ..Quality::default() }.canvas_size(size, 8192);
    assert_eq!([at(1.5, (1600, 900)), at(0.5, (1, 0)), at(2., (5120, 1440))], [(2400, 1350), (1, 1), (8192, 2304)]);
  }
}
