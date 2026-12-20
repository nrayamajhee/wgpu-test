//! The space shuttle, loaded from glTF. See [`Shuttle`].

use nalgebra::{vector, Point3, Similarity3, Translation3, UnitQuaternion, Vector3};
use rapier3d::{dynamics::RigidBodyBuilder, geometry::ColliderBuilder};
use wasm_bindgen::JsValue;

use crate::renderer::{Mesh, Model, Part, Renderer};
use crate::scene::Group;

/// Builder for the space shuttle.
pub struct Shuttle;

impl Shuttle {
  /// Id of the shuttle's root physics node.
  pub const NODE: &'static str = "shuttle";
  /// Id of the glTF visuals pivot child node.
  const VISUALS_NODE: &'static str = "shuttle_visuals";
  /// Collider radius in world units.
  pub const RADIUS: f32 = 5.;

  /// The model, nose along −Z (forward). Credited in `gltf/README.md`.
  const MODEL: &'static str = "gltf/Space Shuttle Discovery.glb";
  /// Length (m) from nose to tail, as the real one; the model is scaled to it.
  const LENGTH: f32 = 37.2;

  /// Returns a [`Shuttle::NODE`] group with a dynamic rigid body and collider,
  /// spawned next to the player, with `"shuttle_visuals"` and one `shuttle_{i}`
  /// child per part of the model.
  ///
  /// # Errors
  /// If the file fails to fetch/parse or a mesh fails to upload.
  pub async fn new(renderer: &Renderer) -> Result<Group, JsValue> {
    let bytes = Renderer::fetch_bytes(Self::MODEL).await?;
    let Model { parts, .. } = Model::from_gltf(&bytes).map_err(|e| JsValue::from_str(&e.to_string()))?;
    let mut visuals = Group::new(Self::VISUALS_NODE).with_transform(Self::fit_model(&parts));
    for (i, part) in parts.into_iter().enumerate() {
      let mesh = Mesh::new(renderer, &part.geometry, &part.material).await?;
      visuals.add_child(
        Group::new(format!("shuttle_{i}"))
          .with_mesh(mesh)
          .with_transform(part.transform),
      );
    }

    let body = RigidBodyBuilder::dynamic()
      .sleeping(false)
      .translation(vector![0., 30., 0.])
      .additional_mass(5.)
      .linear_damping(0.)
      // Orbital speed covers ~8 m a step: sweep so it can't skip through terrain.
      .ccd_enabled(true)
      .lock_rotations()
      .build();
    let collider = ColliderBuilder::ball(Self::RADIUS).build();

    Ok(
      Group::new(Self::NODE)
        .with_body(body)
        .with_collider(collider)
        .with_child(visuals),
    )
  }
  /// Scales the model to [`Self::LENGTH`] and centres it on the body, with its
  /// lowest point at the bottom of the collider, so it stands on the ground
  /// the collider rests on.
  fn fit_model(parts: &[Part]) -> Similarity3<f32> {
    let (mut lo, mut hi) = (Vector3::repeat(f32::MAX), Vector3::repeat(f32::MIN));
    for part in parts {
      for v in &part.geometry.vertices {
        let p = (part.transform * Point3::from(*v)).coords;
        lo = lo.inf(&p);
        hi = hi.sup(&p);
      }
    }
    if lo.x > hi.x {
      return Similarity3::identity();
    }
    let scale = Self::LENGTH / (hi.z - lo.z).max(1e-6);
    let center = (lo + hi) / 2. * scale;
    Similarity3::from_parts(
      Translation3::new(-center.x, -Self::RADIUS - lo.y * scale, -center.z),
      UnitQuaternion::identity(),
      scale,
    )
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn the_model_stands_on_the_ground_nose_forward_at_its_real_size() {
    let Model { parts, .. } = Model::from_gltf(&std::fs::read(Shuttle::MODEL).unwrap()).unwrap();
    let fit = Shuttle::fit_model(&parts);
    let points: Vec<Vector3<f32>> = parts
      .iter()
      .flat_map(|p| p.geometry.vertices.iter().map(move |v| (fit * p.transform * Point3::from(*v)).coords))
      .collect();
    let lo = points.iter().fold(Vector3::repeat(f32::MAX), |lo, p| lo.inf(p));
    let hi = points.iter().fold(Vector3::repeat(f32::MIN), |hi, p| hi.sup(p));
    assert!((lo.y + Shuttle::RADIUS).abs() < 1e-3, "on the ground: {}", lo.y);
    assert!((hi.z - lo.z - Shuttle::LENGTH).abs() < 1e-2);
    assert!((hi.x - lo.x - 23.8).abs() < 0.5, "the real wingspan: {}", hi.x - lo.x);
    // The tail fin, the highest part, is at the back.
    assert!(points.iter().filter(|p| p.y > hi.y - 2.).all(|p| p.z > 5.), "nose along −Z");
  }
}
