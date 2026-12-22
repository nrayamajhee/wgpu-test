//! Uniform ambient fill light; see [`Ambient`].

use crate::renderer::Color;

/// Constant indirect light added to every surface's diffuse term regardless of
/// normal, modulated by sky openness and occlusion. Multiple ambients add up.
pub struct Ambient {
  /// Linear RGB color (alpha is ignored).
  pub color: Color,
  /// Multiplier on `color`.
  pub intensity: f32,
}

impl Ambient {
  /// Creates an ambient light of `color` scaled by `intensity`.
  pub fn new(color: Color, intensity: f32) -> Self {
    Self { color, intensity }
  }
}
