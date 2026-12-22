//! The space shuttle, loaded from glTF. See [`Shuttle`].

use std::collections::BTreeMap;

use nalgebra::{vector, Point3, Similarity3, Translation3, UnitQuaternion, Vector3};
use rapier3d::{
  dynamics::RigidBodyBuilder,
  geometry::{Collider, ColliderBuilder, Group as CollisionGroup, InteractionGroups},
  parry::transformation::vhacd::VHACDParameters,
};
use wasm_bindgen::JsValue;

use crate::renderer::{Mesh, Model, Part, Renderer};
use crate::scene::Group;
use crate::world::Planet;

/// Builder for the space shuttle.
pub struct Shuttle;

impl Shuttle {
  /// Id of the shuttle's root physics node.
  pub const NODE: &'static str = "shuttle";
  /// Id of the glTF visuals pivot child node.
  const VISUALS_NODE: &'static str = "shuttle_visuals";
  /// Height (m) of the node's origin above the lowest point of the hull.
  pub const RIDE_HEIGHT: f64 = 5.;
  /// Mass (kg, as far as anything here has one): enough that a player leaning on it
  /// doesn't move it.
  const MASS: f64 = 500.;

  /// The model, nose along −Z (forward). Credited in `gltf/README.md`.
  const MODEL: &'static str = "gltf/Space Shuttle Discovery.glb";
  /// Length (m) from nose to tail, as the real one; the model is scaled to it.
  pub const LENGTH: f64 = 37.2;

  /// Returns a [`Shuttle::NODE`] group with a dynamic rigid body and collider,
  /// spawned next to the player, with `"shuttle_visuals"` and one `shuttle_{i}`
  /// child per part of the model; and its [`Self::feelers`].
  ///
  /// # Errors
  /// If the file fails to fetch/parse or a mesh fails to upload.
  pub async fn new(renderer: &Renderer) -> Result<(Group, Vec<Vector3<f64>>), JsValue> {
    let bytes = Renderer::fetch_bytes(Self::MODEL).await?;
    let Model { parts, .. } = Model::from_gltf(&bytes).map_err(|e| JsValue::from_str(&e.to_string()))?;
    let fit = Self::fit_model(&parts);
    let collider = Self::collider(&parts, &fit);
    let feelers = Self::feelers(&Self::points(&parts, &fit));
    let mut visuals = Group::new(Self::VISUALS_NODE).with_transform(fit);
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
      .linear_damping(0.)
      .lock_rotations()
      .build();

    let group = Group::new(Self::NODE).with_body(body).with_collider(collider).with_child(visuals);
    Ok((group, feelers))
  }

  /// The shape of the model's `parts`, placed by `fit`, as a collider: the mesh
  /// cut into some 20 convex pieces, within a few centimetres of it nearly
  /// everywhere. Unlike its triangles the pieces are solid, so nothing ends up
  /// inside.
  ///
  /// It meets everything but the terrain: the hull lies over tens of thousands
  /// of its triangles, which take the physics engine some 30 ms a step. The
  /// [`Self::feelers`] do that instead.
  ///
  /// Takes about 0.1 s.
  pub(crate) fn collider(parts: &[Part], fit: &Similarity3<f64>) -> Collider {
    let (mut base, mut triangles) = (0, Vec::new());
    for part in parts {
      triangles.extend(part.geometry.indices.chunks_exact(3).map(|t| [t[0], t[1], t[2]].map(|i| base + i as u32)));
      base += part.geometry.vertices.len() as u32;
    }
    // Finer pieces than the default, to follow the wings' thin edges.
    let pieces = VHACDParameters { concavity: 0.003, ..Default::default() };
    ColliderBuilder::convex_decomposition_with_params(&Self::points(parts, fit), &triangles, &pieces)
      .mass(Self::MASS)
      .collision_groups(InteractionGroups::new(CollisionGroup::ALL, !Planet::COLLISION_GROUP))
      .build()
  }

  /// The model's points relative to the node.
  fn points(parts: &[Part], fit: &Similarity3<f64>) -> Vec<Point3<f64>> {
    parts
      .iter()
      .flat_map(|p| p.geometry.vertices.iter().map(move |v| fit * p.transform.cast::<f64>() * Point3::from(*v).cast::<f64>()))
      .collect()
  }

  /// The points of the hull to keep out of the ground, out of all its `points`:
  /// the lowest in each square of a grid under it, and the ones that stick out
  /// farthest every way, for when it isn't upright.
  fn feelers(points: &[Point3<f64>]) -> Vec<Vector3<f64>> {
    /// Size of a square (m).
    const SQUARE: f64 = 3.;
    /// Ways to look for points sticking out.
    const WAYS: usize = 40;
    let mut lowest: BTreeMap<(i32, i32), Vector3<f64>> = BTreeMap::new();
    for p in points {
      let square = ((p.x / SQUARE).round() as i32, (p.z / SQUARE).round() as i32);
      let low = lowest.entry(square).or_insert(p.coords);
      if p.y < low.y {
        *low = p.coords;
      }
    }
    let mut feelers: Vec<_> = lowest.into_values().collect();
    for i in 0..WAYS {
      // Evenly over a sphere.
      let y = 1. - 2. * (i as f64 + 0.5) / WAYS as f64;
      let (angle, r) = (i as f64 * 2.399_963, (1. - y * y).sqrt());
      let way = Vector3::new(r * angle.cos(), y, r * angle.sin());
      let farthest = points.iter().max_by(|a, b| a.coords.dot(&way).total_cmp(&b.coords.dot(&way)));
      feelers.extend(farthest.map(|p| p.coords).filter(|p| !feelers.contains(p)));
    }
    feelers
  }

  /// Scales the model to [`Self::LENGTH`] and centres it on the body, with its
  /// lowest point [`Self::RIDE_HEIGHT`] below the origin.
  fn fit_model(parts: &[Part]) -> Similarity3<f64> {
    let (mut lo, mut hi) = (Vector3::repeat(f64::MAX), Vector3::repeat(f64::MIN));
    for part in parts {
      for v in &part.geometry.vertices {
        let p = (part.transform * Point3::from(*v)).coords.cast::<f64>();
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
      Translation3::new(-center.x, -Self::RIDE_HEIGHT - lo.y * scale, -center.z),
      UnitQuaternion::identity(),
      scale,
    )
  }
}

#[cfg(test)]
impl Shuttle {
  /// The collider from the model file, the model's points in the same frame, and
  /// its feelers.
  pub(crate) fn test_hull() -> (Collider, Vec<Point3<f64>>, Vec<Vector3<f64>>) {
    let Model { parts, .. } = Model::from_gltf(&std::fs::read(Self::MODEL).unwrap()).unwrap();
    let fit = Self::fit_model(&parts);
    let points = Self::points(&parts, &fit);
    let feelers = Self::feelers(&points);
    (Self::collider(&parts, &fit), points, feelers)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn the_collider_has_the_shape_of_the_model() {
    use rapier3d::parry::query::Ray;
    let (collider, points, feelers) = Shuttle::test_hull();
    let shape = collider.shape();
    let pieces = shape.as_compound().expect("convex pieces").shapes().len();
    assert!((5..60).contains(&pieces), "{pieces} pieces");
    assert!((collider.mass() - Shuttle::MASS).abs() < 1.);
    // All of the model is in it, to within a few centimetres.
    let outside = points.iter().map(|p| shape.distance_to_local_point(p, true)).fold(0., f64::max);
    assert!(outside < 0.25, "sticks out {outside} m");
    // And little else: the air above the wings and beside the fin is free.
    for free in [[8., 0., 9.], [-8., 0., 9.], [2., 6., 15.], [5., -2., -10.], [8., -4., -5.]] {
      assert!(!shape.contains_local_point(&Point3::from(free)), "{free:?} is air");
    }
    for part in [[0., -2., 0.], [8., -4., 9.5], [-8., -4., 9.5], [0., 6., 16.]] {
      assert!(shape.distance_to_local_point(&Point3::from(part), true) < 0.2, "{part:?} is shuttle");
    }
    // The feelers are on its underside all over, and at its ends.
    assert!((50..150).contains(&feelers.len()), "{} feelers", feelers.len());
    for p in feelers.iter().filter(|p| p.y < -3.) {
      let hit = shape.cast_local_ray(&Ray::new(Point3::new(p.x, -20., p.z), Vector3::y()), 40., true);
      assert!(hit.is_none_or(|d| (d - 20. - p.y).abs() < 0.6), "{p:?} isn't the underside: {hit:?}");
    }
    for axis in 0..3 {
      let reach = |p: &mut dyn Iterator<Item = f64>| p.fold((f64::MAX, f64::MIN), |(lo, hi), x| (lo.min(x), hi.max(x)));
      let (hull, felt) = (reach(&mut points.iter().map(|p| p[axis])), reach(&mut feelers.iter().map(|p| p[axis])));
      assert!((hull.0 - felt.0).abs() < 0.3 && (hull.1 - felt.1).abs() < 0.3, "{hull:?} {felt:?}");
    }
  }

  #[test]
  fn the_model_stands_on_the_ground_nose_forward_at_its_real_size() {
    let Model { parts, .. } = Model::from_gltf(&std::fs::read(Shuttle::MODEL).unwrap()).unwrap();
    let fit = Shuttle::fit_model(&parts);
    let points: Vec<Vector3<f64>> = parts
      .iter()
      .flat_map(|p| p.geometry.vertices.iter().map(move |v| (fit * p.transform.cast::<f64>() * Point3::from(*v).cast::<f64>()).coords))
      .collect();
    let lo = points.iter().fold(Vector3::repeat(f64::MAX), |lo, p| lo.inf(p));
    let hi = points.iter().fold(Vector3::repeat(f64::MIN), |hi, p| hi.sup(p));
    assert!((lo.y + Shuttle::RIDE_HEIGHT).abs() < 1e-3, "on the ground: {}", lo.y);
    assert!((hi.z - lo.z - Shuttle::LENGTH).abs() < 1e-2);
    assert!((hi.x - lo.x - 23.8).abs() < 0.5, "the real wingspan: {}", hi.x - lo.x);
    // The tail fin, the highest part, is at the back.
    assert!(points.iter().filter(|p| p.y > hi.y - 2.).all(|p| p.z > 5.), "nose along −Z");
  }
}
