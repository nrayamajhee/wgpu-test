//! The moon: NASA's model, sized and placed to fit the planet. See [`Moon`].

use nalgebra::{Point3, Similarity3, Vector3};
use wasm_bindgen::JsValue;

use super::Planet;
use crate::lights::Sun;
use crate::renderer::{Atmosphere, Color, Mesh, Model, Renderer};
use crate::scene::Group;

/// Builder for the moon, and its measurements.
pub struct Moon;

impl Moon {
  /// Scene node of the moon and its light, placed by
  /// [`SkyParams::moon_transform`](super::SkyParams::moon_transform).
  pub const NODE: &'static str = "moon";
  /// The model: near side along −Z, north along +Y. Credited in `gltf/README.md`.
  const MODEL: &'static str = "gltf/Moon.glb";

  /// Radius (m): the real moon's (1737.4 km), shrunk as much as the planet is
  /// from Earth (6378.1 km).
  pub const RADIUS: f32 = Planet::RADIUS * 1737.4 / 6378.1;
  /// Distance (m) from the planet's centre at which it looks as wide as the
  /// sun's disc from the ground. That's nearer overhead than on the horizon, by
  /// the planet's radius, so this matches halfway in between. The real moon,
  /// shrunk as much, would be at 384 km: both are drawn larger than life, so the
  /// moon has to come closer.
  pub const DISTANCE: f32 = Self::RADIUS / Atmosphere::SUN_RADIUS + Planet::RADIUS / 2.;

  /// Light of a full moon. The real one is 400 000 times dimmer than the sun;
  /// this is what it looks like to eyes that have adjusted to it.
  const LIGHT: f32 = 0.15;
  /// Moonlight only looks blue because eyes see color poorly in it.
  const COLOR: Color = Color::rgb(0.75, 0.88, 1.);
  /// Darkens the model's map, which is stretched to full brightness.
  const ALBEDO: f32 = 0.45;

  /// Strength of the moonlight with a share `lit` of the disc lit. It falls off
  /// faster than that share, since a slanted sun fills the craters with shadow.
  pub fn light(lit: f32) -> f32 {
    Self::LIGHT * lit.clamp(0., 1.).powf(1.5)
  }

  /// Returns a [`Moon::NODE`] group with the moonlight and one `moon_{i}` child
  /// per part of the model, at the planet's centre.
  ///
  /// # Errors
  /// If the file fails to fetch/parse or a mesh fails to upload.
  pub async fn new(renderer: &Renderer) -> Result<Group, JsValue> {
    let bytes = Renderer::fetch_bytes(Self::MODEL).await?;
    let Model { parts, .. } = Model::from_gltf(&bytes).map_err(|e| JsValue::from_str(&e.to_string()))?;
    let reach = parts
      .iter()
      .flat_map(|p| p.geometry.vertices.iter().map(|v| (p.transform * Point3::from(*v)).coords.norm()))
      .fold(1e-6, f32::max);
    let fit = Similarity3::from_scaling(Self::RADIUS / reach);
    // Shines back along the node's −Z, where the planet is.
    let mut moon = Group::new(Self::NODE).with_light(Sun::new(-Vector3::z(), Self::COLOR, 0.));
    for (i, mut part) in parts.into_iter().enumerate() {
      part.material.color = Color::rgb(Self::ALBEDO, Self::ALBEDO, Self::ALBEDO);
      // The file is flat-shaded, which shows its facets.
      part.geometry.smooth_normals();
      // A closed ball: its inside never shows.
      part.material.double_sided = false;
      let mesh = Mesh::new(renderer, &part.geometry, &part.material).await?;
      moon.add_child(Group::new(format!("moon_{i}")).with_mesh(mesh).with_transform(fit * part.transform));
    }
    Ok(moon)
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::collections::HashMap;

  #[test]
  fn the_moon_is_smooth() {
    let bytes = std::fs::read(Moon::MODEL).unwrap();
    for mut part in Model::from_gltf(&bytes).unwrap().parts {
      part.geometry.smooth_normals();
      let mut seen: HashMap<[u32; 3], [f32; 3]> = HashMap::new();
      for (v, n) in part.geometry.vertices.iter().zip(&part.geometry.normals) {
        // One normal per point, pointing about straight up.
        assert_eq!(seen.entry(v.map(f32::to_bits)).or_insert(*n), n);
        assert!(Vector3::from(*v).normalize().dot(&Vector3::from(*n)) > 0.95);
      }
    }
  }
}
