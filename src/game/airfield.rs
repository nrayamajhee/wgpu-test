//! The runway and hangar the shuttle starts from on the ground. See [`Airfield`].

use nalgebra::{Isometry3, Point3, Similarity3, UnitQuaternion, Vector3};
use rapier3d::geometry::{ColliderBuilder, Group as CollisionGroup, InteractionGroups};
use wasm_bindgen::JsValue;

use crate::game::Player;
use crate::renderer::{Color, Geometry, Material, Mesh, Renderer};
use crate::scene::{Group, Scene};
use crate::world::{Clearing, Planet};

/// Why there can't be an [`Airfield`] somewhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unfit {
  /// Some of it would be in the water.
  Water,
  /// The land slopes too much, or is too uneven.
  Steep,
}

impl Unfit {
  /// What to tell the player.
  pub fn reason(self) -> &'static str {
    match self {
      Self::Water => "A runway needs dry land: look for some, or spawn in orbit",
      Self::Steep => "Too steep for a runway: look for flatter land, or spawn in orbit",
    }
  }
}

/// A runway with a hangar beside it, plain boxes for now.
///
/// Its site is a pose: the origin is on top of the runway where the shuttle
/// stands, `-Z` runs down the runway and `+Y` out of it. It lies along the land
/// rather than level, and reaches deep enough under its top to cover the dips.
#[derive(Default)]
pub struct Airfield {
  /// Its boxes, while they aren't in the scene.
  stored: Option<Group>,
  site: Option<Isometry3<f64>>,
}

impl Airfield {
  pub const NODE: &'static str = "airfield";
  const WIDTH: f64 = 60.;
  /// How far (m) the runway goes behind the shuttle and ahead of it, which
  /// takes some 650 m to lift off. The planet falls away 1.3 m from flat over it.
  const REACH: (f64, f64) = (40., 760.);
  /// Side and height (m) of the hangar: room for the shuttle, 37 m long.
  const HANGAR: (f64, f64) = (44., 20.);
  /// The hangar's middle, left of the runway (m): on the far side of the
  /// shuttle from the player, so it's in view from the start.
  const HANGAR_X: f64 = -(Self::WIDTH / 2. + 10. + Self::HANGAR.0 / 2.);
  /// Steepest (rad) the land under it may slope: 5°.
  const STEEPEST: f64 = 0.0873;
  /// Most (m) the land under it may stray from flat, top to bottom. With the
  /// slope's limit, about half of the default world's land will do.
  const UNEVEN: f64 = 4.;
  /// Height (m) of its top over the highest ground under it: the land's drawn
  /// and touched as triangles, a little off the ground surveyed.
  const LIFT: f64 = 0.3;
  /// Depth (m) of the boxes under its top: past the lowest ground allowed.
  const DEPTH: f64 = Self::LIFT + Self::UNEVEN + 0.7;

  /// Uploads its meshes, kept out of the scene until [`Self::place`].
  pub async fn load(renderer: &Renderer) -> Result<Self, JsValue> {
    let mut boxes = Vec::new();
    for ((size, _), color, roughness) in [(Self::runway(), Color::rgb(0.06, 0.06, 0.065), 0.9), (Self::hangar(), Color::rgb(0.5, 0.52, 0.55), 0.6)] {
      let material = Material::new(color).with_roughness(roughness);
      boxes.push(Mesh::new(renderer, &Geometry::cuboid(size.cast::<f32>().into()), &material).await?);
    }
    let mut boxes = boxes.into_iter();
    Ok(Self::with_meshes(boxes.next(), boxes.next()))
  }

  fn with_meshes(runway: Option<Mesh>, hangar: Option<Mesh>) -> Self {
    let part = |name: &str, (_, middle): (Vector3<f64>, Vector3<f64>), mesh: Option<Mesh>, collider: ColliderBuilder| {
      let group = Group::new(name).with_transform(Similarity3::new(middle, Vector3::zeros(), 1.)).with_collider(collider.build());
      Group { mesh, ..group }
    };
    let solid = |(size, _): (Vector3<f64>, Vector3<f64>)| ColliderBuilder::cuboid(size.x / 2., size.y / 2., size.z / 2.);
    // Ground, as the terrain is: craft feel it with rays, not their hulls.
    let ground = InteractionGroups::new(Planet::COLLISION_GROUP, CollisionGroup::ALL);
    let group = Group::new(Self::NODE)
      .with_child(part("runway", Self::runway(), runway, solid(Self::runway()).collision_groups(ground)))
      .with_child(part("hangar", Self::hangar(), hangar, solid(Self::hangar())));
    Self { stored: Some(group), site: None }
  }

  /// Size of the runway's box, and its middle from the site.
  fn runway() -> (Vector3<f64>, Vector3<f64>) {
    let (behind, ahead) = Self::REACH;
    (Vector3::new(Self::WIDTH, Self::DEPTH, behind + ahead), Vector3::new(0., -Self::DEPTH / 2., (behind - ahead) / 2.))
  }

  /// Size of the hangar's box, and its middle from the site.
  fn hangar() -> (Vector3<f64>, Vector3<f64>) {
    let (side, height) = Self::HANGAR;
    (Vector3::new(side, height + Self::DEPTH, side), Vector3::new(Self::HANGAR_X, (height - Self::DEPTH) / 2., 0.))
  }

  /// The site for a shuttle at `at` heading along `nose` (world space), if the
  /// land there is dry, flat and even enough.
  pub fn survey(planet: &Planet, at: Vector3<f64>, nose: Vector3<f64>) -> Result<Isometry3<f64>, Unfit> {
    /// Distance (m) between the points looked at.
    const STEP: f64 = 10.;
    let center = Planet::center();
    let up = (at - center).normalize();
    let ground = |p: Vector3<f64>| {
      let up = (p - center).normalize();
      center + up * planet.surface_radius(up)
    };
    let origin = ground(at);
    let level = UnitQuaternion::face_towards(&-nose, &up);
    let mut under = Vec::new();
    for (size, middle) in [Self::runway(), Self::hangar()] {
      let (across, along) = ((size.x / STEP).ceil() as i32, (size.z / STEP).ceil() as i32);
      for (i, j) in (0..=across).flat_map(|i| (0..=along).map(move |j| (i, j))) {
        let from = |k: i32, n: i32, size: f64| (k as f64 / n as f64 - 0.5) * size;
        under.push(ground(origin + level * Vector3::new(middle.x + from(i, across, size.x), 0., middle.z + from(j, along, size.z))));
      }
    }
    if under.iter().any(|p| planet.is_underwater(Point3::from(*p))) {
      return Err(Unfit::Water);
    }
    let turn = Player::flat_on(level, up, &under).ok_or(Unfit::Steep)?;
    let normal = turn * Vector3::y();
    let heights = || under.iter().map(|p| (p - origin).dot(&normal));
    let (lowest, highest) = (heights().fold(f64::MAX, f64::min), heights().fold(f64::MIN, f64::max));
    if normal.angle(&up) > Self::STEEPEST || highest - lowest > Self::UNEVEN {
      return Err(Unfit::Steep);
    }
    Ok(Isometry3::from_parts((origin + normal * (highest + Self::LIFT)).into(), turn))
  }

  /// Where it is, if it's anywhere.
  pub fn site(&self) -> Option<Isometry3<f64>> {
    self.site
  }

  /// Puts it at `site`, or takes it away. It's solid there after
  /// [`Scene::sync_static_colliders`].
  pub fn place(&mut self, scene: &mut Scene, site: Option<Isometry3<f64>>) {
    self.site = site;
    match site {
      Some(site) => {
        let site = Similarity3::from_isometry(site, 1.);
        match self.stored.take() {
          Some(group) => drop(scene.add_group(group.with_transform(site))),
          None => drop(scene.set_local_transform(Self::NODE, site)),
        }
      }
      None => self.stored = scene.take_group(Self::NODE).or(self.stored.take()),
    }
  }

  /// Turns it by `turn` about the planet's centre, along with the planet.
  pub fn turn(&mut self, scene: &mut Scene, turn: UnitQuaternion<f64>) {
    let center = Planet::center();
    let turned = |site: Isometry3<f64>| Isometry3::from_parts((center + turn * (site.translation.vector - center)).into(), turn * site.rotation);
    self.place(scene, self.site.map(turned));
  }

  /// Radius (m from the planet's centre) of the runway's top along `up`: `None`
  /// off the runway.
  pub fn surface_radius(&self, up: Vector3<f64>) -> Option<f64> {
    let site = self.site?;
    let normal = site.rotation * Vector3::y();
    let center = Planet::center();
    let radius = (site.translation.vector - center).dot(&normal) / up.dot(&normal);
    let at = site.inverse_transform_point(&Point3::from(center + up * radius));
    let (behind, ahead) = Self::REACH;
    (radius > 0. && at.x.abs() <= Self::WIDTH / 2. && (-ahead..=behind).contains(&at.z)).then_some(radius)
  }

  /// The land under the runway, for grass to keep off. What's in the hangar's
  /// box is hidden by it.
  pub fn clearing(&self) -> Option<Clearing> {
    /// Grass this far (m) past the edge would lean over it.
    const MARGIN: f64 = 0.5;
    let (size, middle) = Self::runway();
    self.site.map(|site| Clearing {
      middle: ((site * Point3::from(middle)).coords - Planet::center()).into(),
      across: (site.rotation * Vector3::x() / (size.x / 2. + MARGIN)).into(),
      along: (site.rotation * Vector3::z() / (size.z / 2. + MARGIN)).into(),
    })
  }

  /// One without anything to draw.
  #[cfg(test)]
  pub fn bare() -> Self {
    Self::with_meshes(None, None)
  }
}
