//! Light sources. Attach one to a scene node with
//! [`Group::with_light`](crate::scene::Group::with_light); the renderer
//! gathers them every frame.
//!
//! | Type | Placement from its node |
//! |---|---|
//! | [`Ambient`] | none (uniform) |
//! | [`Sun`] | direction is rotated by the node's world rotation |
//! | [`PointLight`] | position is the node's world translation |

use nalgebra::{Unit, Vector3};

use crate::renderer::Color;

/// Maximum directional lights evaluated per frame (brightest first; extras are
/// ignored). Must match `MAX_SUNS` in `pbr.wgsl`.
pub const MAX_SUNS: usize = 4;

/// Maximum point lights evaluated per frame (extras are ignored). Must match
/// `MAX_POINT_LIGHTS` in `pbr.wgsl`.
pub const MAX_POINT_LIGHTS: usize = 8;

/// Any light a scene node can carry.
pub enum Light {
  /// Uniform light from all directions.
  Ambient(Ambient),
  /// Parallel light from infinitely far away.
  Sun(Sun),
  /// Light radiating from a point.
  Point(PointLight),
}

impl From<Ambient> for Light {
  fn from(light: Ambient) -> Self {
    Light::Ambient(light)
  }
}

impl From<Sun> for Light {
  fn from(light: Sun) -> Self {
    Light::Sun(light)
  }
}

impl From<PointLight> for Light {
  fn from(light: PointLight) -> Self {
    Light::Point(light)
  }
}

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
