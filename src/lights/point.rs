//! Omnidirectional local light; see [`PointLight`].

use crate::renderer::Color;

/// Omnidirectional light at its node's world position (evaluated on PBR
/// surfaces).
///
/// Falloff follows glTF `KHR_lights_punctual`: inverse-square, smoothly
/// windowed to zero at `range`.
pub struct PointLight {
  /// Linear RGB color (alpha is ignored).
  pub color: Color,
  /// Multiplier on `color` (irradiance at 1 m before range windowing).
  pub intensity: f32,
  /// Distance (m, must be > 0) at which the light fades to zero.
  pub range: f32,
}

impl PointLight {
  /// Creates a point light of `color` × `intensity` reaching `range` m.
  pub fn new(color: Color, intensity: f32, range: f32) -> Self {
    Self {
      color,
      intensity,
      range,
    }
  }
}
