//! Directional sunlight or moonlight; see [`Sun`].

use nalgebra::{Unit, Vector3};

use crate::renderer::Color;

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
