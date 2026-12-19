//! Space Shuttle Discovery (`OV-103`) loaded from glTF. See [`Shuttle`].

use nalgebra::{vector, Similarity3, Translation3, UnitQuaternion, Vector3};
use rapier3d::{dynamics::RigidBodyBuilder, geometry::ColliderBuilder};
use wasm_bindgen::JsValue;

use crate::renderer::{Geometry, Mesh, Renderer};
use crate::scene::Group;

/// Builder for the space shuttle loaded from
/// `gltf/orbiter_space_shuttle_ov-103_discovery.glb`.
pub struct Shuttle;

impl Shuttle {
  /// Id of the shuttle's root physics node.
  pub const NODE: &'static str = "shuttle";
  /// Id of the glTF visuals pivot child node.
  const VISUALS_NODE: &'static str = "shuttle_visuals";
  /// Collider radius in world units.
  pub const RADIUS: f32 = 5.;

  /// Returns a [`Shuttle::NODE`] group with a dynamic rigid body and collider,
  /// spawned next to the player, with `"shuttle_visuals"` and one `shuttle_{i}`
  /// child per glTF primitive.
  ///
  /// # Errors
  /// If the file fails to fetch/parse or a mesh fails to upload.
  pub async fn new(renderer: &Renderer) -> Result<Group, JsValue> {
    let glb_bytes = Renderer::fetch_bytes("gltf/orbiter_space_shuttle_ov-103_discovery.glb").await?;
    let gltf_nodes =
      Geometry::from_gltf(&glb_bytes).map_err(|e| JsValue::from_str(&e.to_string()))?;

    let mut visuals = Group::new(Self::VISUALS_NODE).with_transform(Similarity3::from_parts(
      Translation3::identity(),
      UnitQuaternion::from_axis_angle(&Vector3::y_axis(), std::f32::consts::PI),
      1.,
    ));

    for (i, (geo, material, local_sim)) in gltf_nodes.into_iter().enumerate() {
      let mesh = Mesh::new(renderer, &geo, &material).await?;
      visuals.add_child(
        Group::new(format!("shuttle_{i}"))
          .with_mesh(mesh)
          .with_transform(local_sim),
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
}
