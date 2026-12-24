//! Light sources. Attach one to a scene node with
//! [`Group::with_light`](crate::scene::Group::with_light); the renderer
//! gathers them every frame.
//!
//! | Type | Placement from its node |
//! |---|---|
//! | [`Sun`] | direction is rotated by the node's world rotation |
//! | [`Lamp`] | where the node is, shining along its −Z, +Y up |

use nalgebra::{Unit, UnitQuaternion, Vector3};

use crate::renderer::Color;

/// Maximum directional lights evaluated per frame (brightest first; extras are
/// ignored). Must match `MAX_SUNS` in `pbr.wgsl`.
pub const MAX_SUNS: usize = 4;

/// Maximum lamps evaluated per frame (extras are ignored): the shuttle's, the car's
/// and the hangar's are 15. Must match `MAX_LAMPS` in `pbr.wgsl`.
pub const MAX_LAMPS: usize = 16;

/// Any light a scene node can carry.
pub enum Light {
  /// Parallel light from infinitely far away.
  Sun(Sun),
  /// Light from somewhere near.
  Lamp(Lamp),
}

impl From<Sun> for Light {
  fn from(light: Sun) -> Self {
    Light::Sun(light)
  }
}

impl From<Lamp> for Light {
  fn from(light: Lamp) -> Self {
    Light::Lamp(light)
  }
}

/// Directional light: parallel rays with no distance falloff, like sunlight.
///
/// The renderer sorts suns by `intensity` descending; the brightest sun drives
/// the atmosphere and sky, while dimmer suns act as secondary directional
/// lights (such as moonlight).
pub struct Sun {
  /// Unit direction the light travels, in the node's local space.
  pub direction: Unit<Vector3<f32>>,
  /// Linear RGB color (alpha is ignored).
  pub color: Color,
  /// Multiplier on `color` (irradiance above the air on a surface facing the light).
  pub intensity: f32,
}

impl Sun {
  /// Creates a directional light shining along `direction` (normalized here; must
  /// be non-zero).
  pub fn new(direction: Vector3<f32>, color: Color, intensity: f32) -> Self {
    Self {
      direction: Unit::new_normalize(direction),
      color,
      intensity,
    }
  }
}

/// What a [`Lamp`] throws its light on: half as wide and as high as it is (rad).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Beam {
  /// All around.
  All,
  /// An oval, fading out toward its rim, as headlights do.
  Oval([f32; 2]),
  /// A rectangle, even up to its edges, as floodlights do.
  Rectangle([f32; 2]),
}

/// A lamp at its node, shining along the node's −Z.
///
/// Its light falls off with the square of the distance, as if it came from a tenth
/// of `range` behind it, so it doesn't burn out what's right before it, and reaches
/// zero at `range`. It casts no shadows, but the hangar's walls stop it
/// ([`Room`](crate::renderer::Room)).
#[derive(Clone, Debug)]
pub struct Lamp {
  /// Linear RGB color (alpha is ignored).
  pub color: Color,
  /// Multiplier on `color`: as bright as sunlight is at [`Sun::intensity`], times
  /// the distance (m) squared.
  pub intensity: f32,
  /// Distance (m, must be > 0) at which the light fades to zero.
  pub range: f32,
  pub beam: Beam,
  /// Whether it's switched on.
  pub lit: bool,
}

impl Lamp {
  /// A lamp lighting a surface `far` (m) off, that faces it, with `strength`, and
  /// nothing from `range` (m) on.
  pub fn new(color: Color, (strength, far): (f32, f32), range: f32, beam: Beam) -> Self {
    let intensity = strength * (far * far + (Self::SOURCE * range).powi(2)) / (1. - (far / range).powi(4)).powi(2);
    Self { color, intensity, range, beam, lit: true }
  }

  /// How far behind it the light seems to come from, as a share of its range. Must
  /// match `LAMP_SOURCE` in `pbr.wgsl`.
  pub const SOURCE: f32 = 0.1;

  /// As `Lamp` in `pbr.wgsl` has it, for one at `position` turned by `rotation`;
  /// `indoors`: in the hangar.
  pub(crate) fn uniforms(&self, position: Vector3<f32>, rotation: UnitQuaternion<f32>, indoors: bool) -> [f32; 16] {
    let (kind, [across, high]) = match self.beam {
      Beam::All => (0., [0.; 2]),
      Beam::Oval(half) => (1., half),
      Beam::Rectangle(half) => (2., half),
    };
    let (right, up) = (rotation * Vector3::x(), rotation * Vector3::y());
    let [r, g, b] = [self.color.r, self.color.g, self.color.b].map(|c| c * self.intensity);
    let kind = kind + if indoors { 4. } else { 0. };
    [
      position.x, position.y, position.z, self.range,
      r, g, b, kind,
      right.x, right.y, right.z, across.tan(),
      up.x, up.y, up.z, high.tan(),
    ]
  }
}
