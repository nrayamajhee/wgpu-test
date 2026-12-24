//! Space shuttle asset loader, convex collider builder, and ground-feeler
//! sampling. See [`Shuttle`].

use std::collections::BTreeMap;

use nalgebra::{vector, Isometry3, Point3, Similarity3, Translation3, UnitQuaternion, Vector3};
use rapier3d::{
  dynamics::RigidBodyBuilder,
  geometry::{Collider, ColliderBuilder, Group as CollisionGroup, InteractionGroups, SharedShape},
};
use wasm_bindgen::JsValue;

use crate::game::{ControlSurfaces, LandingGear};
use crate::lights::{Beam, Lamp};
use crate::renderer::{Color, Mesh, Model, Part, Renderer};
use crate::scene::{Group, Scene};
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
  /// Rapier collider mass (kg): heavy enough that the player leaning on the
  /// parked shuttle doesn't move it (flight physics uses
  /// [`crate::game::flight::Flight::mass`] instead).
  const MASS: f64 = 500.;

  /// Path to the glTF model, nose along −Z (forward); credited in
  /// `gltf/README.md`.
  const MODEL: &'static str = "gltf/Space Shuttle Discovery.glb";
  /// Target nose-to-tail length (m), matching the real Space Shuttle orbiter;
  /// the model is scaled to fit.
  pub const LENGTH: f64 = 37.2;

  /// Corners of the convex pieces of [`Self::collider`] with x ≥ 0 (m, in
  /// [`Self::NODE`]), read off cross-sections of the hull. A piece across the
  /// middle (`true`) has their mirror images as well; any other is there twice,
  /// once on each side.
  const PIECES: [(bool, &'static [[f64; 3]]); 7] = [
    // Nose, up to the windshield's top.
    (true, &[
      [0.3, -3.3, -18.6], [0.3, -2.5, -18.6], [1.1, -2.9, -17.8], [1.3, -3.8, -17.], [1.2, -1.9, -17.], [0.4, -1.5, -17.],
      [2.3, -3.9, -14.], [1.6, -4.3, -14.], [2.2, -1.6, -14.], [0.8, -0.4, -14.],
      [2.4, -4.4, -12.], [2.8, -3.8, -12.], [2.7, -1., -12.], [2.1, 0.5, -12.], [1.2, 1.2, -12.],
    ]),
    // Fuselage.
    (true, &[
      [2.4, -4.4, -12.], [2.8, -3.8, -12.], [2.7, -1., -12.], [2.1, 0.5, -12.], [1.2, 1.2, -12.],
      [2.4, -4.8, -4.], [3.1, -4., -8.], [3.1, -0.5, -8.], [2.8, 0.7, -8.], [1.2, 1.35, -8.],
      [2.8, -5., 5.], [3.1, -4.6, 13.8], [3.1, -0.5, 13.8], [2.8, 0.7, 13.8], [1.2, 1.35, 13.8],
    ]),
    // The wings' long roots, and the wings.
    (false, &[
      [2.4, -4.5, -10.], [3.1, -3.5, -10.], [2.4, -4.8, -4.], [3.6, -4.2, -4.], [4., -3.5, -4.], [2.8, -2.9, -4.],
      [2.8, -4.95, 2.], [5., -4.4, 2.], [5.6, -3.7, 2.], [4.6, -3., 2.], [2.8, -2.9, 2.],
    ]),
    (false, &[
      [2.8, -4.95, 2.], [5., -4.4, 2.], [5.6, -3.7, 2.], [4.6, -3., 2.], [2.8, -2.9, 2.],
      [9.4, -4.1, 6.], [9.4, -3.6, 6.], [11.4, -4., 8.], [11.4, -3.6, 8.], [11.9, -4., 10.], [11.9, -3.7, 10.],
      [11.8, -4., 12.4], [11.8, -3.8, 12.4], [2.8, -5., 8.], [6., -3.05, 8.], [2.8, -2.9, 8.], [3., -4.6, 13.8], [3., -4., 13.8],
    ]),
    // The engine pods on its back, as one.
    (true, &[
      [2.8, 0., 9.], [2.6, 1.3, 9.], [1.6, 2., 9.9], [3.6, 0.8, 9.9], [3.4, -0.4, 10.2], [2.5, 2.2, 10.3], [3.7, 0., 11.], [3.8, 0.6, 11.], [3.5, 1.6, 11.], [2.6, 2.1, 11.],
      [3.7, 0., 14.6], [3.8, 0.6, 14.6], [3.5, 1.6, 14.6], [2.6, 2.1, 14.6], [3.4, -0.4, 14.7], [2.4, 0.2, 15.4], [2.6, 1.8, 15.4],
      [0.9, 1.8, 15.7], [1.1, 1.4, 15.9],
    ]),
    // Tail fin.
    (true, &[
      [0.35, 1.3, 8.8], [0.35, 3.1, 10.], [0.3, 1.3, 15.], [0.3, 8.9, 16.], [0.3, 5., 16.9], [0.2, 8.95, 18.6], [0.2, 8., 18.6],
    ]),
    // The engines and the flap under them.
    (true, &[
      [3.1, -4.6, 13.8], [3., -0.5, 13.8], [2., 0.8, 13.8], [2.7, -4.6, 16.45], [2., -3.5, 16.6], [2.8, -1.8, 16.6], [1.2, 0.5, 16.6],
    ]),
  ];

  /// Loads the glTF shuttle model and returns its root [`Group`], its
  /// local-space [`Self::feelers`], its landing gear, down, and its
  /// flaps and rudder.
  ///
  /// The returned [`Self::NODE`] group carries a rotation-locked dynamic rigid
  /// body (initially at `(0, 30, 0)` with zero linear damping), its
  /// [`Self::collider`], and a [`Self::VISUALS_NODE`] child with one
  /// `shuttle_{i}` mesh node per model part. The feelers are the hull's,
  /// with the gear up.
  ///
  /// # Errors
  /// Returns an error if the glTF file fails to fetch or parse, or if a mesh
  /// fails to upload.
  pub async fn new(renderer: &Renderer) -> Result<(Group, Vec<Vector3<f64>>, Option<LandingGear>, ControlSurfaces), JsValue> {
    let bytes = Renderer::fetch_bytes(Self::MODEL).await?;
    let Model { mut parts, rig } = Model::from_gltf(&bytes).map_err(|e| JsValue::from_str(&e.to_string()))?;
    let open: Vec<_> = parts.iter().map(|p| p.transform).collect();
    LandingGear::shut(&rig, &mut parts);
    let fit = Self::fit_model(&parts);
    let collider = Self::collider();
    let feelers = Self::feelers(&Self::points(&parts, &fit));
    let gear = LandingGear::new(rig, &parts, fit, |i| format!("shuttle_{i}"));
    let surfaces = ControlSurfaces::new(&parts, |i| format!("shuttle_{i}"));
    let mut visuals = Group::new(Self::VISUALS_NODE).with_transform(fit);
    for (i, (part, open)) in parts.into_iter().zip(open).enumerate() {
      let mesh = Mesh::new(renderer, &part.geometry, &part.material).await?;
      visuals.add_child(
        Group::new(format!("shuttle_{i}"))
          .with_mesh(mesh)
          .with_transform(open),
      );
    }

    let body = RigidBodyBuilder::dynamic()
      .sleeping(false)
      .translation(vector![0., 30., 0.])
      .linear_damping(0.)
      .lock_rotations()
      .build();

    let group = Group::new(Self::NODE).with_body(body).with_collider(collider).with_child(visuals);
    let group = Self::lamps().into_iter().fold(group, Group::with_child);
    Ok((group, feelers, gear, surfaces))
  }

  /// Its lamps: two landing lights by the nose, ovals ahead and down, and on either
  /// side floodlights over the wing, one along the cabin and the cargo bay's side and
  /// one on the engine pod and the fin.
  fn lamps() -> Vec<Group> {
    let white = Color::rgb(1., 0.96, 0.9);
    // Very wide, and over half as strong as the noon sun 100 m off: deep down, water
    // takes four fifths of it on the way there, and as much again on the way back.
    let ahead = Lamp::new(white.clone(), (5., 100.), 1_200., Beam::Oval([1.15, 0.9]));
    let side = Lamp::new(white.clone(), (0.22, 6.), 26., Beam::Rectangle([1.05, 0.6]));
    let tail = Lamp::new(white, (0.2, 9.), 30., Beam::Rectangle([0.5, 0.62]));
    // Each where it is, and what it's pointed at.
    let lamps = [(ahead, [1.4, -3.4, -15.5], [2.6, -9.4, -75.]), (side, [9., -2.6, 1.5], [2.9, -1.2, -2.]), (tail, [7.5, -2.6, 9.5], [0., 4., 14.])];
    let mut nodes = Vec::new();
    for (lamp, at, to) in lamps {
      for side in [-1., 1.] {
        let [at, to] = [at, to].map(|[x, y, z]: [f64; 3]| Vector3::new(side * x, y, z));
        let turn = UnitQuaternion::face_towards(&(at - to), &Vector3::y());
        let at = Similarity3::from_parts(at.into(), turn, 1.);
        nodes.push(Group::new(Self::lamp_node(nodes.len())).with_transform(at).with_light(lamp.clone()));
      }
    }
    nodes
  }

  const LAMPS: usize = 6;

  fn lamp_node(i: usize) -> String {
    format!("shuttle_lamp_{i}")
  }

  /// Switches its lamps on or off.
  pub fn switch_lamps(scene: &mut Scene, on: bool) {
    for i in 0..Self::LAMPS {
      scene.switch_lamp(&Self::lamp_node(i), on);
    }
  }

  /// Builds the simplified hull the player, the camera and the car touch:
  /// [`Self::PIECES`], solid so that nothing can become trapped inside.
  ///
  /// Collides with everything except [`Planet::COLLISION_GROUP`]: even these few
  /// against dense terrain triangles are expensive, so terrain contact is
  /// handled via [`Self::feelers`] instead.
  pub(crate) fn collider() -> Collider {
    let hulls = Self::PIECES.iter().flat_map(|&(across, corners)| {
      let side = move |mirror: f64| corners.iter().map(move |&[x, y, z]| Point3::new(x * mirror, y, z));
      if across { vec![side(1.).chain(side(-1.)).collect()] } else { vec![side(1.).collect::<Vec<_>>(), side(-1.).collect()] }
    });
    let shapes = hulls.filter_map(|corners| Some((Isometry3::identity(), SharedShape::convex_hull(&corners)?))).collect();
    ColliderBuilder::compound(shapes)
      .mass(Self::MASS)
      .collision_groups(InteractionGroups::new(CollisionGroup::ALL, !Planet::COLLISION_GROUP))
      .build()
  }

  /// Transforms all vertices of the skin among `parts` into the shuttle's local
  /// body frame via `fit`.
  fn points(parts: &[Part], fit: &Similarity3<f64>) -> Vec<Point3<f64>> {
    parts
      .iter()
      .filter(|p| LandingGear::is_skin(p))
      .flat_map(|p| p.geometry.vertices.iter().map(move |v| fit * p.transform.cast::<f64>() * Point3::from(*v).cast::<f64>()))
      .collect()
  }

  /// Selects local-space hull sample points for terrain contact from all mesh
  /// `points`.
  ///
  /// Keeps the lowest vertex in each 3 m × 3 m XZ grid cell (for upright
  /// landing) plus the extremal vertex along 40 Fibonacci-sphere directions (so
  /// nose, tail, wingtips, and fin catch the ground when pitched or rolled).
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

  /// Computes the similarity transform scaling `parts` to [`Self::LENGTH`]
  /// along Z, centring X and Z on the origin, and placing the lowest Y vertex
  /// [`Self::RIDE_HEIGHT`] below the origin (or `Similarity3::identity()` if
  /// `parts` is empty).
  fn fit_model(parts: &[Part]) -> Similarity3<f64> {
    let (mut lo, mut hi) = (Vector3::repeat(f64::MAX), Vector3::repeat(f64::MIN));
    for part in parts.iter().filter(|p| LandingGear::is_skin(p)) {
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
  /// The collider, the model's points in the same frame, and
  /// its feelers.
  pub(crate) fn test_hull() -> (Collider, Vec<Point3<f64>>, Vec<Vector3<f64>>) {
    let Model { mut parts, rig } = Model::from_gltf(&std::fs::read(Self::MODEL).unwrap()).unwrap();
    LandingGear::shut(&rig, &mut parts);
    let fit = Self::fit_model(&parts);
    let points = Self::points(&parts, &fit);
    let feelers = Self::feelers(&points);
    (Self::collider(), points, feelers)
  }

  /// The model file's parts.
  pub(crate) fn test_parts() -> Vec<Part> {
    Model::from_gltf(&std::fs::read(Self::MODEL).unwrap()).unwrap().parts
  }

  /// The landing gear from the model file, down.
  pub(crate) fn test_gear() -> LandingGear {
    let Model { mut parts, rig } = Model::from_gltf(&std::fs::read(Self::MODEL).unwrap()).unwrap();
    LandingGear::shut(&rig, &mut parts);
    let fit = Self::fit_model(&parts);
    LandingGear::new(rig, &parts, fit, |i| format!("shuttle_{i}")).unwrap()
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
    assert_eq!(pieces, 9);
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
    let (_, points, _) = Shuttle::test_hull();
    let points: Vec<Vector3<f64>> = points.iter().map(|p| p.coords).collect();
    let lo = points.iter().fold(Vector3::repeat(f64::MAX), |lo, p| lo.inf(p));
    let hi = points.iter().fold(Vector3::repeat(f64::MIN), |hi, p| hi.sup(p));
    assert!((lo.y + Shuttle::RIDE_HEIGHT).abs() < 1e-3, "on the ground: {}", lo.y);
    assert!((hi.z - lo.z - Shuttle::LENGTH).abs() < 1e-2);
    assert!((hi.x - lo.x - 23.8).abs() < 0.5, "the real wingspan: {}", hi.x - lo.x);
    // The tail fin, the highest part, is at the back.
    assert!(points.iter().filter(|p| p.y > hi.y - 2.).all(|p| p.z > 5.), "nose along −Z");
  }

  #[test]
  fn the_landing_gear_swings_between_its_bays_and_level_ground() {
    let (hull, points, _) = Shuttle::test_hull();
    let Model { rig, .. } = Model::from_gltf(&std::fs::read(Shuttle::MODEL).unwrap()).unwrap();
    let clip = &rig.clips[rig.clip("Gear").unwrap()];
    assert!(clip.tracks.len() == 7 && clip.tracks.iter().all(|t| t.times.len() == 2 && t.eased), "three legs and four doors, each up and down");

    let mut gear = Shuttle::test_gear();
    let belly = points.iter().map(|p| p.y).fold(f64::MAX, f64::min);
    let down = gear.soles();
    assert_eq!((down.len(), gear.out()), (3, 1.));
    assert!(down.iter().all(|p| (p.y - down[0].y).abs() < 0.01 && (1.5..2.).contains(&(belly - p.y))), "{down:?} under {belly}");
    // One under the nose, the others behind the middle, on either side.
    assert!(down.iter().filter(|p| p.z < -10. && p.x.abs() < 0.01).count() == 1 && down.iter().filter(|p| p.z > 3.).map(|p| p.x).sum::<f64>().abs() < 0.01);

    // It never jumps on its way up, nor back, and ends inside the hull.
    let mut before = down.clone();
    let mut steps = 0;
    while gear.out() > 0. {
      gear.step(false, None, 1. / 60.);
      let now = gear.soles();
      assert!(now.iter().zip(&before).all(|(a, b)| (a - b).norm() < 0.06), "{now:?} from {before:?}");
      (before, steps) = (now, steps + 1);
    }
    assert!((120..400).contains(&steps), "{steps} steps");
    for sole in gear.soles() {
      assert!(hull.shape().distance_to_local_point(&Point3::from(sole + Vector3::y() * 0.3), true) < 0.1, "{sole:?} sticks out");
    }
    gear.step(true, None, 1e3);
    assert!(gear.soles().iter().zip(&down).all(|(a, b)| (a - b).norm() < 1e-6));
  }
}
