//! The runway and hangar the shuttle starts from on the ground. See [`Airfield`].

use nalgebra::{Isometry3, Point3, Similarity3, Translation3, Unit, UnitQuaternion, Vector3};
use rapier3d::geometry::{ColliderBuilder, Group as CollisionGroup, InteractionGroups, SharedShape};
use serde::{Deserialize, Serialize};
use wasm_bindgen::JsValue;

use crate::game::flight_watch::LOWEST;
use crate::game::{OrbitGuide, Player, Pose, Shuttle, Vehicle};
use crate::lights::{Beam, Lamp};
use crate::renderer::{Color, Geometry, Layer, Material, Mesh, Model, Renderer, Rig, Room, Sign, TrajectoryLines, Viewport, Wear};
use crate::scene::{Group, Scene};
use crate::ui::Units;
use crate::world::{Clearing, Grading, Planet, Plot};

/// How an [`Airfield`] is pointed out from the shuttle: its labels, and the lines to
/// take off and land along.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Marker {
  Off,
  /// Up to orbit, and down from it.
  Orbit,
  /// Up to a good height to fly round it at, and down from there.
  #[default]
  Air,
}

impl Marker {
  pub const ALL: [Self; 3] = [Self::Off, Self::Orbit, Self::Air];

  pub fn label(self) -> &'static str {
    match self {
      Self::Off => "Off",
      Self::Orbit => "Orbit",
      Self::Air => "Air",
    }
  }

  pub fn next(self) -> Self {
    match self {
      Self::Off => Self::Orbit,
      Self::Orbit => Self::Air,
      Self::Air => Self::Off,
    }
  }
}

/// Why there can't be an [`Airfield`] somewhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unfit {
  /// Some of it would be in the water.
  Water,
  /// The land slopes too much, or is too uneven.
  Steep,
  /// The land hasn't been fetched yet.
  Unknown,
}

impl Unfit {
  /// What to tell the player.
  pub fn reason(self) -> &'static str {
    match self {
      Self::Water => "A runway needs dry land: look for some, or spawn in orbit",
      Self::Unknown => "Loading the land here",
      Self::Steep => "Too steep for a runway: look for flatter land, or spawn in orbit",
    }
  }
}

/// A runway, a taxiway all along it, joined to both its ends and its middle, and behind
/// that a hangar with a sliding door, between two other buildings.
///
/// Its site is a pose: the origin is on top of the runway where the shuttle
/// stands, `-Z` runs down the runway and `+Y` out of it. It lies along the land
/// rather than level, flat but for following the planet round
/// ([`Self::rise`]), and reaches deep enough under its top to cover the dips. The model of
/// the ground ([`Self::MODEL`]) is laid out from the same origin, the hangar's
/// ([`Self::HANGAR_MODEL`]) from the middle of its doorway's sill.
#[derive(Default)]
pub struct Airfield {
  /// The models, while they aren't in the scene.
  stored: Option<Group>,
  site: Option<Isometry3<f64>>,
  door: Option<Door>,
  /// Whether the door's to be open.
  open: bool,
  /// The digits that aren't in the scene.
  digits: Vec<Group>,
  /// Those that are: the two of the runway's number at its start, then the two
  /// at its far end.
  painted: Option<[usize; 4]>,
  /// The lines to fly along ([`Self::ways`]), and what they were made for: the
  /// site, which, and the radius of the orbit.
  ways: Option<((Isometry3<f64>, Marker, f64), Vec<Vec<Vector3<f64>>>)>,
  /// The arrows on them, and whether they're all turned round.
  arrows: Vec<Arrow>,
  turned: bool,
}

/// An arrow on one of the lines to fly along.
#[derive(Clone, Copy, Debug)]
struct Arrow {
  at: Vector3<f64>,
  /// The way it points (unit), landing toward the runway's start.
  along: Vector3<f64>,
  /// How far apart (m) those are that are drawn from as far off as it is.
  spacing: f64,
  /// Widest its radius may be (m) to clear the runway.
  room: f64,
}

/// The hangar's door: panels that slide apart into its front wall, following the
/// model's [`Self::CLIP`], shut at its start and open at its end.
struct Door {
  rig: Rig,
  clip: usize,
  /// Its panels' nodes, and the bone each is on.
  panels: Vec<(String, usize)>,
  /// How far (s) into the clip it is.
  time: f64,
}

impl Door {
  const CLIP: &'static str = "Door";
  /// What its panels' nodes start with in the model.
  const PREFIX: &'static str = "door_";

  /// Places its panels in `scene` for where it is now.
  fn slide(&self, scene: &mut Scene) {
    let pose = self.rig.pose(&[Layer { clip: self.clip, time: self.time as f32, weight: 1. }]);
    for (node, bone) in &self.panels {
      let at = pose[*bone].fixed_view::<3, 1>(0, 3).into_owned().cast::<f64>();
      scene.set_local_transform(node, Similarity3::new(at, Vector3::zeros(), 1.));
      scene.sync_static_collider(node);
    }
  }
}

/// A rectangle on the airfield's top: from and to, across (x) then along (z).
type Patch = [f64; 4];

/// Somewhere it fits.
#[derive(Clone, Copy, Debug)]
pub struct Fit {
  pub site: Isometry3<f64>,
  /// How far (m) the land under it is from flat, top to bottom.
  uneven: f64,
  /// How far (m) up from where it goes it clears that land before it's cut.
  pub over: f64,
}

/// How much of the land under it is looked at.
#[derive(Clone, Copy)]
enum Points {
  /// Enough to tell which way's flattest.
  Few,
  All,
}

/// A rectangle on its top turned any way.
#[derive(Clone, Copy, Debug)]
struct Piece {
  /// Its middle, across (x) and along (z).
  at: (f64, f64),
  /// The way its first side goes, as `at`: a unit.
  way: (f64, f64),
  /// Half as long as its sides are.
  half: (f64, f64),
}

impl From<Patch> for Piece {
  fn from([x0, x1, z0, z1]: Patch) -> Self {
    Self { at: ((x0 + x1) / 2., (z0 + z1) / 2.), way: (1., 0.), half: ((x1 - x0) / 2., (z1 - z0) / 2.) }
  }
}

impl Piece {
  /// The point this share of the way out along each side, `-1..=1`.
  fn point(&self, a: f64, b: f64) -> (f64, f64) {
    let ((x, z), (wx, wz), (a, b)) = (self.at, self.way, (a * self.half.0, b * self.half.1));
    (x + wx * a - wz * b, z + wz * a + wx * b)
  }

  /// How far (m) outside it a point is along its sides, below 0 inside.
  fn off(&self, x: f64, z: f64) -> f64 {
    let ((dx, dz), (wx, wz)) = ((x - self.at.0, z - self.at.1), self.way);
    ((dx * wx + dz * wz).abs() - self.half.0).max((dz * wx - dx * wz).abs() - self.half.1)
  }
}

/// A quarter of a ring on its top.
struct Quarter {
  /// Its middle: across, and along from [`Airfield::MIDDLE`].
  at: (f64, f64),
  /// Which way it is from there, each `1` or `-1`.
  way: (f64, f64),
  /// Radii (m) it goes from and to.
  from: f64,
  to: f64,
}

impl Quarter {
  const fn new(at: (f64, f64), way: (f64, f64), from: f64, to: f64) -> Self {
    Self { at, way, from, to }
  }

  /// As pieces: a few centimetres outside it at most.
  fn pieces(&self) -> impl Iterator<Item = Piece> + '_ {
    /// Longest (m) a piece's outer side is.
    const LONG: f64 = 6.;
    let n = (self.to * std::f64::consts::FRAC_PI_2 / LONG).ceil().max(3.);
    let turn = std::f64::consts::FRAC_PI_2 / n;
    (0..n as usize).map(move |i| {
      let (sin, cos) = ((i as f64 + 0.5) * turn).sin_cos();
      // From where its corners are on the inner arc.
      let from = self.from * (turn / 2.).cos();
      let (way, middle) = ((self.way.0 * sin, self.way.1 * cos), (from + self.to) / 2.);
      Piece {
        at: (self.at.0 + way.0 * middle, Airfield::MIDDLE + self.at.1 + way.1 * middle),
        way,
        half: ((self.to - from) / 2., self.to * (turn / 2.).tan()),
      }
    })
  }
}

impl Airfield {
  pub const NODE: &'static str = "airfield";
  /// Paths to the models; see `gltf/README.md`.
  const MODEL: &'static str = "gltf/Airfield.glb";
  const HANGAR_MODEL: &'static str = "gltf/Hangar.glb";
  /// The runway, 2 km between its thresholds ([`Self::ENDS`]) so a real one's
  /// markings fit from both ends, and 70 m of pavement past each. The shuttle
  /// takes some 650 m of it to lift off.
  const RUNWAY: Patch = [-30., 30., -2023., 117.];
  /// Length (m) of the ramps from its ends down into the ground, however far below
  /// that is, so there's no step to roll off.
  const RAMP: f64 = 80.;
  const ENDS: [f64; 2] = [47., -1953.];
  /// How far along the runway the middle of the hangar and the taxiway is (m): halfway
  /// between its ends, to be as near from either.
  const MIDDLE: f64 = -953.;
  /// Runs alongside the runway, as wide as the hangar. Its middle is 92 m from the
  /// runway's, so the shuttle can turn off that and then onto it.
  const TAXIWAY: Patch = [-114., -70., Self::MIDDLE - 936., Self::MIDDLE + 936.];
  /// Join it to the runway: the bends at its ends, flush with the thresholds, and
  /// straight across from the hangar.
  const LINKS: [Patch; 3] = [[Self::TAXIWAY[1], -30., Self::MIDDLE - 22., Self::MIDDLE + 22.], [-50., -30., Self::MIDDLE - 1_000., Self::MIDDLE - 956.], [-50., -30., Self::MIDDLE + 956., Self::MIDDLE + 1_000.]];
  /// Where the buildings stand, joining the taxiway, along from [`Self::MIDDLE`]: 40 m
  /// before them, for the shuttle to turn in, 24 m between them, and 8 m round the
  /// outside, for the car to go round. The model's script has the same, and
  /// [`Self::QUARTERS`].
  const APRON: [Patch; 7] = [
    [-177., -114., -61., 76.],
    [-169., -114., -69., -61.],
    [-174., -114., 76., 84.],
    [-182., -177., 30., 76.],
    [-218., -177., -22., 22.],
    [-210., -177., -30., -22.],
    [-210., -177., 22., 30.],
  ];
  /// All that's round: the taxiway's bends, the outer corners, each round a building's,
  /// and the inner ones, to past where their two sides meet.
  const QUARTERS: [Quarter; 18] = {
    const WIDE: f64 = 20.;
    const TIGHT: f64 = 8.;
    // Where the sides meet, as shares of the radius.
    const MEET: f64 = std::f64::consts::SQRT_2;
    [
      Quarter::new((-50., -936.), (-1., -1.), WIDE, 64.),
      Quarter::new((-50., 936.), (-1., 1.), WIDE, 64.),
      Quarter::new((-169., -61.), (-1., -1.), 0., TIGHT),
      Quarter::new((-174., 76.), (-1., 1.), 0., TIGHT),
      Quarter::new((-210., -22.), (-1., -1.), 0., TIGHT),
      Quarter::new((-210., 22.), (-1., 1.), 0., TIGHT),
      Quarter::new((-50., -1_020.), (1., 1.), WIDE, WIDE * MEET),
      Quarter::new((-50., 1_020.), (1., -1.), WIDE, WIDE * MEET),
      Quarter::new((-50., -936.), (1., -1.), WIDE, WIDE * MEET),
      Quarter::new((-50., 936.), (1., 1.), WIDE, WIDE * MEET),
      Quarter::new((-50., -42.), (1., 1.), WIDE, WIDE * MEET),
      Quarter::new((-50., -42.), (-1., 1.), WIDE, WIDE * MEET),
      Quarter::new((-50., 42.), (1., -1.), WIDE, WIDE * MEET),
      Quarter::new((-50., 42.), (-1., -1.), WIDE, WIDE * MEET),
      Quarter::new((-134., -89.), (1., 1.), WIDE, WIDE * MEET),
      Quarter::new((-134., 104.), (1., -1.), WIDE, WIDE * MEET),
      Quarter::new((-185., -38.), (1., 1.), TIGHT, TIGHT * MEET),
      Quarter::new((-190., 38.), (1., -1.), TIGHT, TIGHT * MEET),
    ]
  };
  /// What the buildings beside the hangar cover, along from its middle
  /// ([`Self::row`]), and how high they are (m): placeholders, one taller, the other
  /// wider.
  const BUILDINGS: [(Patch, f64); 2] = [([-169., -154., -61., -46.], 34.), ([-174., -154., 46., 76.], 10.)];
  /// How far (m) those go into the concrete, which curves away from under them.
  const FOOT: f64 = 0.2;
  /// The hangar's back and front (m).
  const HANGAR: [f64; 2] = [-210., -154.];
  /// Half the hangar's width, and the heights where its walls turn into the roof
  /// and of the roof's top (m).
  const HALF: f64 = 22.;
  const EAVES: f64 = 17.;
  const TOP: f64 = 25.;
  /// Exponent of the roof's superellipse: over 2, so it leaves the walls upright and
  /// is flatter on top than an arch.
  const ROUND: f64 = 2.3;
  /// Thickness (m) of the walls and roof, and of the front, with the open door in it.
  const WALL: f64 = 0.6;
  const FRONT: f64 = 2.2;
  /// Half the doorway's width, and its height (m): the shuttle is 23.8 m wide,
  /// and its fin 15.7 m high on its wheels. It ends at the frame that goes round the
  /// walls at [`Self::EAVES`].
  const DOORWAY: (f64, f64) = (15., 16.8);
  /// How near (m) the doorway its door can be worked from: at the door on foot, sooner
  /// from the car, and from the shuttle, slow to stop and to turn, already on the runway
  /// beside it.
  const OPENS: (f64, f64, f64) = (8., 50., 150.);
  /// Steepest (rad) the land under it may slope: 5°.
  const STEEPEST: f64 = 0.0873;
  /// Most (m) the land under it may stray from flat, top to bottom: it's cut and filled
  /// to it ([`Self::grading`]), but not a hill. Up to the first it's taken where it's
  /// found, up to the second only where nothing's flatter.
  const UNEVEN: (f64, f64) = (4., 24.);
  /// How high (m) its top is over the levelled land: clear of the grass's roots and the
  /// land's triangles.
  const LIFT: f64 = 0.3;
  /// How far (m) its sides go down from the top, and the model's: into the ground.
  const DEPTH: f64 = 1.5;
  /// How far (m) the ramps are down at their ends: just under the ground.
  const SINK: f64 = 0.35;

  /// Loads the model, kept out of the scene until [`Self::place`].
  ///
  /// # Errors
  /// If the file can't be fetched or read, or a mesh fails to upload.
  pub async fn load(renderer: &Renderer) -> Result<Self, JsValue> {
    let mut models = Vec::new();
    for path in [Self::MODEL, Self::HANGAR_MODEL] {
      let bytes = Renderer::fetch_bytes(path).await?;
      let mut model = Model::from_gltf(&bytes).map_err(|e| JsValue::from_str(&e.to_string()))?;
      let mut meshes = Vec::new();
      for part in &mut model.parts {
        if path == Self::MODEL {
          part.material.casts_shadows = false;
          // The model has no better place for it than as a light that's off.
          let map = part.material.emissive_texture.take();
          let over = if part.material_name == "Runway" { Self::RUNWAY_WEAR } else { Self::CONCRETE_WEAR };
          part.material.wear = map.filter(|_| part.name != Self::SIDES).map(|map| Wear { map, over: over.map(|x| x as f32 / Self::TILE) });
        }
        meshes.push(Some(Mesh::new(renderer, &part.geometry, &part.material).await?));
      }
      models.push((model, meshes));
    }
    // Each of the numbers' four places its own digits, in order in the model.
    let digits: Vec<_> = models[0].0.parts.iter_mut().filter(|p| p.name.starts_with(Self::DIGIT)).collect();
    let mut copies = Vec::new();
    for (digit, part) in digits.into_iter().enumerate() {
      for place in 0..4 {
        // Over the ground like all the rest, to have the grain of what it's
        // painted on.
        let on = |v: &[f32; 3]| Self::digit_place(place) * Point3::from(*v).cast::<f64>();
        part.material.texture_coordinates = part.geometry.vertices.iter().map(on).map(|p| [p.x as f32 / Self::TILE, p.z as f32 / Self::TILE]).collect();
        let mesh = Mesh::new(renderer, &part.geometry, &part.material).await?;
        copies.push(Group::new(Self::digit_node(place, digit)).with_mesh(mesh));
      }
    }
    let mut buildings = Vec::new();
    for ([x0, x1, z0, z1], height) in Self::BUILDINGS {
      let shape = Geometry::cuboid([x1 - x0, height + Self::FOOT, z1 - z0].map(|side| side as f32));
      buildings.push(Mesh::new(renderer, &shape, &Material::new(Color::rgb(0.42, 0.41, 0.39)).with_roughness(0.9)).await?);
    }
    let mut lamps = Vec::new();
    for (_, lamp) in Self::lamps() {
      // Long tubes in the roof, and small boxes on the walls.
      let size = if lamp.beam == Beam::All { [0.5, 0.5, 0.3] } else { [5., 0.5, 0.15] };
      let glow = Material::new(Color::rgb(0.8, 0.8, 0.8)).with_emissive(Color::rgb(1., 0.95, 0.85));
      lamps.push(Mesh::new(renderer, &Geometry::cuboid(size), &glow).await?);
    }
    Ok(Self { digits: copies, ..Self::with_models(models, buildings, lamps) })
  }

  /// The hangar's lamps, from its sill: three floodlights down its roof, each lighting
  /// a stretch of the floor from wall to wall, and four on the walls to light the
  /// shuttle's sides and the roof.
  fn lamps() -> Vec<(Isometry3<f64>, Lamp)> {
    let white = Color::rgb(1., 0.95, 0.86);
    let down = UnitQuaternion::face_towards(&Vector3::y(), &Vector3::x());
    let roof = [-10., -28., -46.].map(|x| {
      let lamp = Lamp::new(white.clone(), (0.5, Self::TOP as f32), 60., Beam::Rectangle([0.72, 0.5]));
      (Isometry3::from_parts(Translation3::new(x, Self::TOP - 2.2, 0.), down), lamp)
    });
    let walls = [-15., -41.].into_iter().flat_map(|x| [-1., 1.].map(|side| {
      let lamp = Lamp::new(white.clone(), (0.18, 12.), 45., Beam::All);
      (Isometry3::translation(x, 10., side * (Self::HALF - Self::WALL - 1.)), lamp)
    }));
    roof.into_iter().chain(walls).collect()
  }

  /// `models` are the ground's and the hangar's, each with its parts' meshes, and
  /// `buildings` and `lamps` the meshes of [`Self::BUILDINGS`] and [`Self::lamps`].
  fn with_models(models: Vec<(Model, Vec<Option<Mesh>>)>, buildings: Vec<Mesh>, lamps: Vec<Mesh>) -> Self {
    let mut buildings = buildings.into_iter();
    let mut group = Group::new(Self::NODE);
    let mut door = None;
    for ((model, meshes), (name, at)) in models.into_iter().zip([("ground", Isometry3::identity()), ("hall", Self::sill())]) {
      let (part, found) = Self::with_model(&format!("{}_{name}", Self::NODE), model, meshes);
      group.add_child(part.with_transform(Similarity3::from_isometry(at, 1.)));
      door = door.or(found);
    }
    // Ground, as the terrain is: craft feel it with rays, not their hulls.
    let ground = InteractionGroups::new(Planet::COLLISION_GROUP, CollisionGroup::ALL);
    for (i, ([x0, x1, z0, z1], height)) in Self::BUILDINGS.into_iter().enumerate() {
      let middle = Self::row() * Isometry3::translation((x0 + x1) / 2., (height - Self::FOOT) / 2., (z0 + z1) / 2.);
      let block = ColliderBuilder::cuboid((x1 - x0) / 2., (height + Self::FOOT) / 2., (z1 - z0) / 2.).collision_groups(Self::building());
      let node = Group { mesh: buildings.next(), ..Group::new(format!("{}_building_{i}", Self::NODE)) };
      group.add_child(node.with_transform(Similarity3::from_isometry(middle, 1.)).with_collider(block.build()));
    }
    let mut lamps = lamps.into_iter();
    let mut lit = Group::new(format!("{}_lamps", Self::NODE)).with_transform(Similarity3::from_isometry(Self::sill(), 1.));
    for (i, (at, lamp)) in Self::lamps().into_iter().enumerate() {
      let shape = lamps.next().map(|mesh| Group::new(format!("{}_lamp_{i}_shape", Self::NODE)).with_mesh(mesh));
      let node = Group::new(format!("{}_lamp_{i}", Self::NODE)).with_transform(Similarity3::from_isometry(at, 1.)).with_light(lamp);
      lit.add_child(shape.into_iter().fold(node, Group::with_child));
    }
    let group = group
      .with_child(lit)
      .with_child(Group::new("tarmac").with_collider(ColliderBuilder::new(Self::top()).collision_groups(ground).build()))
      .with_child(Group::new("pavement").with_collider(ColliderBuilder::compound(Self::slabs()).collision_groups(ground).build()))
      .with_child(Group::new("walls").with_collider(ColliderBuilder::compound(Self::walls()).collision_groups(Self::building()).build()));
    Self { stored: Some(group), site: None, door, open: false, digits: Vec::new(), painted: None, ways: None, arrows: Vec::new(), turned: false }
  }

  /// A model's parts under the node `name`, less the digits, and its door if it has one.
  fn with_model(name: &str, Model { parts, rig }: Model, meshes: Vec<Option<Mesh>>) -> (Group, Option<Door>) {
    let mut group = Group::new(name);
    let mut panels = Vec::new();
    for (i, (part, mesh)) in parts.iter().zip(meshes).enumerate() {
      if part.name.starts_with(Self::DIGIT) {
        continue;
      }
      let mut node = Group { mesh, ..Group::new(format!("{name}_{i}")) }.with_transform(part.transform);
      if part.name.starts_with(Door::PREFIX) {
        let corners: Vec<_> = part.geometry.vertices.iter().map(|v| Point3::from(*v).cast::<f64>()).collect();
        if let Some(panel) = ColliderBuilder::convex_hull(&corners) {
          node = node.with_collider(panel.collision_groups(Self::building()).build());
        }
        panels.extend(rig.bones.iter().position(|b| b.name == part.name).map(|bone| (node.name().to_owned(), bone)));
      }
      group.add_child(node);
    }
    let door = rig.clip(Door::CLIP).map(|clip| Door { rig, clip, panels, time: 0. });
    (group, door)
  }

  /// How high (m) its top is at `z` along it, over the flat its start is on:
  /// as [`Self::curve`], and on the ramps ever steeper to [`Self::SINK`] lower. The
  /// model is bent the same.
  fn rise(z: f64) -> f64 {
    let [.., far, near] = Self::RUNWAY;
    let past = (z - near).max(far - z).max(0.);
    Self::curve(z) - Self::SINK * (past / Self::RAMP).powi(2)
  }

  /// The same without the ramps: down the runway it goes round with the planet, or
  /// its far end would be 30 m up.
  fn curve(z: f64) -> f64 {
    -z.min(0.).powi(2) / (2. * Planet::RADIUS as f64)
  }

  /// The top of all that can be stood on, in one: a wheel at speed would sooner or
  /// later drop into a joint between slabs, and stop dead against the next.
  fn top() -> SharedShape {
    /// Longest (m) stretch that's flat, on the ramps and on the rest: within a few
    /// centimetres of the model.
    const FLAT: (f64, f64) = (4., 60.);
    let (mut corners, mut faces) = (Vec::new(), Vec::new());
    let mut lay = |piece: Piece, flat: f64| {
      let n = (2. * piece.half.1 / flat).ceil() as u32;
      let first = corners.len() as u32;
      let edges = (0..=n).map(|i| 2. * i as f64 / n as f64 - 1.);
      corners.extend(edges.flat_map(|b| [-1., 1.].map(|a| piece.point(a, b))).map(|(x, z)| Point3::new(x, Self::rise(z), z)));
      faces.extend((0..n).map(|i| first + 2 * i).flat_map(|i| [[i, i + 2, i + 1], [i + 1, i + 2, i + 3]]));
    };
    Self::ramps().into_iter().for_each(|patch| lay(patch.into(), FLAT.0));
    Self::paved().into_iter().for_each(|piece| lay(piece, FLAT.1));
    SharedShape::trimesh(corners, faces)
  }

  /// What's under the concrete, solid from the side: just short of the top, for that
  /// alone to be rolled on.
  fn slabs() -> Vec<(Isometry3<f64>, SharedShape)> {
    const SHORT: f64 = 0.05;
    let solid = |piece: Piece| {
      let around = [(-1., -1.), (-1., 1.), (1., -1.), (1., 1.)].map(|(a, b)| piece.point(a, b));
      let corners: Vec<_> = around.iter().flat_map(|&(x, z)| [SHORT, Self::DEPTH].map(|down| Point3::new(x, Self::rise(z) - down, z))).collect();
      SharedShape::convex_hull(&corners).map(|shape| (Isometry3::identity(), shape))
    };
    Self::concrete().into_iter().filter_map(solid).collect()
  }

  /// The ramps at either end of the runway.
  fn ramps() -> [Patch; 2] {
    let [x0, x1, far, near] = Self::RUNWAY;
    [[x0, x1, far - Self::RAMP, far], [x0, x1, near, near + Self::RAMP]]
  }

  /// How far (m) the ground's textures go: its UVs are where it is, over this.
  const TILE: f32 = 2.;
  /// What the pictures of the tyres' marks cover: the runway with its ramps, and all of
  /// the concrete.
  const RUNWAY_WEAR: Patch = [Self::RUNWAY[0], Self::RUNWAY[1], Self::RUNWAY[2] - Self::RAMP, Self::RUNWAY[3] + Self::RAMP];
  const CONCRETE_WEAR: Patch = [-218., Self::RUNWAY[0], Self::MIDDLE - 1_000., Self::MIDDLE + 1_000.];
  /// The model's node for the sides of it all, whose textures go along them instead.
  const SIDES: &'static str = "skirts";

  /// The digits' names start with this in the model: each lies about its middle, read
  /// looking along `-Z`.
  const DIGIT: &'static str = "digit_";

  /// The node of `digit` for the `place`th of [`Self::painted`]: each place has its own
  /// ten.
  fn digit_node(place: usize, digit: usize) -> String {
    format!("{}_number_{place}_{digit}", Self::NODE)
  }

  /// The two digits of the number of a runway along `heading` (degrees from
  /// north): its tens, 1 to 36, north being 36.
  fn number(heading: f64) -> [usize; 2] {
    let tens = ((heading / 10.).round() as i32 - 1).rem_euclid(36) as usize + 1;
    [tens / 10, tens % 10]
  }

  /// Paints the runway's numbers for the way it runs, `north` being the way to the
  /// planet's pole, or none if it's nowhere.
  fn paint_numbers(&mut self, scene: &mut Scene, north: Vector3<f64>) {
    let wanted = self.site.map(|site| {
      let ahead = site.inverse_transform_vector(&north);
      // Clockwise from north, seen from above, to `-Z`.
      let heading = (-ahead.x).atan2(-ahead.z).to_degrees();
      let ([a, b], [c, d]) = (Self::number(heading), Self::number(heading + 180.));
      [a, b, c, d]
    });
    if wanted != self.painted {
      for (place, digit) in self.painted.take().into_iter().flatten().enumerate() {
        self.digits.extend(scene.take_group(&Self::digit_node(place, digit)));
      }
      for (place, digit) in wanted.into_iter().flatten().enumerate() {
        let node = Self::digit_node(place, digit);
        if let Some(i) = self.digits.iter().position(|d| d.name() == node) {
          drop(scene.add_group(self.digits.swap_remove(i)));
        }
      }
      self.painted = wanted;
    }
    let (Some(site), Some(painted)) = (self.site, self.painted) else { return };
    for (place, digit) in painted.into_iter().enumerate() {
      scene.set_local_transform(&Self::digit_node(place, digit), Similarity3::from_isometry(site * Self::digit_place(place), 1.));
    }
  }

  /// Where on it the `place`th digit goes.
  fn digit_place(place: usize) -> Isometry3<f64> {
    /// How far (m) past the threshold their middles are, and to either side.
    const IN: f64 = 73.;
    const ASIDE: f64 = 4.5;
    /// Height (m) over the asphalt, as the other markings.
    const OVER: f64 = 0.002;
    let far = place >= 2;
    let z = if far { Self::ENDS[1] + IN } else { Self::ENDS[0] - IN };
    let x = if (place % 2 == 0) != far { -ASIDE } else { ASIDE };
    let tilt = UnitQuaternion::from_axis_angle(&Vector3::x_axis(), (z.min(0.) / Planet::RADIUS as f64).atan());
    let facing = UnitQuaternion::from_axis_angle(&Vector3::y_axis(), if far { std::f64::consts::PI } else { 0. });
    Isometry3::from_parts(Vector3::new(x, Self::rise(z) + OVER, z).into(), tilt * facing)
  }

  /// Solid to all, but not ground: what's under a roof mustn't be lifted onto it.
  fn building() -> InteractionGroups {
    InteractionGroups::new(!Planet::COLLISION_GROUP, CollisionGroup::ALL)
  }

  /// The concrete.
  fn concrete() -> Vec<Piece> {
    let apron = Self::APRON.map(|[x0, x1, z0, z1]| [x0, x1, Self::MIDDLE + z0, Self::MIDDLE + z1]);
    let straight = [Self::TAXIWAY].into_iter().chain(Self::LINKS).chain(apron).map(Piece::from);
    straight.chain(Self::QUARTERS.iter().flat_map(Quarter::pieces)).collect()
  }

  /// All that can be stood on but for the ramps, which end underground.
  fn paved() -> Vec<Piece> {
    std::iter::once(Self::RUNWAY.into()).chain(Self::concrete()).collect()
  }

  /// The hangar's walls and roof as convex pieces, open at the doorway.
  fn walls() -> Vec<(Isometry3<f64>, SharedShape)> {
    /// Pieces of the roof's curve.
    const ARCH: usize = 12;
    let ([back, front], (open, high)) = (Self::HANGAR, Self::DOORWAY);
    // Its cross-section `inset` (m) from the outside, `share` of the way over.
    let arch = |share: f64, inset: f64| {
      let (up, across) = (share * std::f64::consts::PI).sin_cos();
      let across = across.signum() * across.abs().powf(2. / Self::ROUND) * (Self::HALF - inset);
      (across, Self::EAVES + up.max(0.).powf(2. / Self::ROUND) * (Self::TOP - inset - Self::EAVES))
    };
    // What's between `x0` and `x1` with these corners across and up.
    let prism = |x0: f64, x1: f64, corners: &[(f64, f64)]| {
      let corners: Vec<_> = corners.iter().flat_map(|&(z, y)| [x0, x1].map(|x| Self::row() * Point3::new(x, y, z))).collect();
      SharedShape::convex_hull(&corners).map(|shape| (Isometry3::identity(), shape))
    };
    let share = |i: usize| i as f64 / ARCH as f64;
    let roof: Vec<_> = (0..=ARCH).map(|i| arch(share(i), 0.)).collect();
    let mut pieces: Vec<_> = (0..ARCH)
      .map(|i| prism(back, front, &[arch(share(i), 0.), arch(share(i + 1), 0.), arch(share(i), Self::WALL), arch(share(i + 1), Self::WALL)]))
      .collect();
    let within = front - Self::FRONT;
    for side in [-1., 1.] {
      let (outer, inner, jamb) = (side * Self::HALF, side * (Self::HALF - Self::WALL), side * open);
      pieces.push(prism(back, front, &[(outer, 0.), (inner, 0.), (outer, Self::EAVES), (inner, Self::EAVES)]));
      pieces.push(prism(within, front, &[(outer, 0.), (jamb, 0.), (outer, Self::EAVES), (jamb, high)]));
    }
    let gable: Vec<_> = roof.iter().copied().chain([(-Self::HALF, 0.), (Self::HALF, 0.)]).collect();
    pieces.push(prism(back, back + Self::WALL, &gable));
    let lintel: Vec<_> = roof.iter().copied().filter(|(_, y)| *y > high).chain([(-open, high), (open, high)]).collect();
    pieces.push(prism(within, front, &lintel));
    pieces.into_iter().flatten().collect()
  }

  /// The site with its hangar at `at`, running as near to along `nose` (world space)
  /// as the land's flat enough for, if it is any way. Unless `nose` was `chosen` by the
  /// player, flatter land goes before pointing that way.
  pub fn around(planet: &Planet, at: Vector3<f64>, nose: Vector3<f64>, chosen: bool) -> Result<Fit, Unfit> {
    /// Ways to run it, off `nose` (half turns), nearest first: every way there is, as
    /// either end does.
    const WAYS: [f64; 8] = [0., 0.125, -0.125, 0.25, -0.25, 0.375, -0.375, 0.5];
    /// How uneven (m) the few points of a flat one are, and how many are looked at all
    /// over.
    const LOOKS_FLAT: f64 = 3.;
    const BEST: usize = 3;
    let up = (at - Planet::center()).normalize();
    let hangar = Vector3::new((Self::HANGAR[0] + Self::HANGAR[1]) / 2., 0., Self::MIDDLE);
    let survey = |way: f64, points: Points| {
      let nose = UnitQuaternion::from_axis_angle(&Unit::new_normalize(up), way * std::f64::consts::PI) * nose;
      Self::survey(planet, at - UnitQuaternion::face_towards(&-nose, &up) * hangar, nose, points)
    };
    let nearest = || WAYS.iter().find_map(|way| survey(*way, Points::Few).and_then(|_| survey(*way, Points::All)).ok());
    if let Some(fit) = chosen.then(nearest).flatten() {
      return Ok(fit);
    }
    // It's looked for while the view's dragged, so all of the land only the ways that
    // look best at a glance.
    let glances = WAYS.map(|way| (way, survey(way, Points::Few)));
    let mut ways: Vec<_> = glances.iter().filter_map(|(way, site)| Some((*way, site.as_ref().ok()?.uneven))).collect();
    let seems = |uneven: f64| if uneven < LOOKS_FLAT { 0. } else { uneven };
    ways.sort_by(|a, b| seems(a.1).total_cmp(&seems(b.1)));
    if ways.is_empty() {
      return Err(glances[0].1.as_ref().err().copied().unwrap_or(Unfit::Steep));
    }
    Self::flattest(ways.into_iter().take(BEST).map(|(way, _)| survey(way, Points::All)))
  }

  /// The first of `sites` that's flat enough as it is, or else the flattest; or why the
  /// first isn't one.
  fn flattest(sites: impl Iterator<Item = Result<Fit, Unfit>>) -> Result<Fit, Unfit> {
    let mut best: Result<Fit, Unfit> = Err(Unfit::Steep);
    for (i, site) in sites.enumerate() {
      match (site, &best) {
        (Ok(fit), _) if fit.uneven <= Self::UNEVEN.0 => return site,
        (Ok(fit), Ok(best)) if fit.uneven >= best.uneven => {}
        (Ok(_), _) => best = site,
        (Err(_), Err(_)) if i == 0 => best = site,
        _ => {}
      }
    }
    best
  }

  /// The site for a shuttle at `at` heading along `nose` (world space), if the
  /// land there is dry, flat and even enough.
  fn survey(planet: &Planet, at: Vector3<f64>, nose: Vector3<f64>, points: Points) -> Result<Fit, Unfit> {
    let center = Planet::center();
    let up = (at - center).normalize();
    let ground = |p: Vector3<f64>| {
      let up = (p - center).normalize();
      center + up * planet.surface_radius(up)
    };
    let origin = ground(at);
    let level = UnitQuaternion::face_towards(&-nose, &up);
    if planet.is_underwater(origin.into()) {
      return Err(Unfit::Water);
    }
    // A few points down its middle rule most places out at once: whatever plane it
    // lies in, a point off the line between two others is as uneven as that.
    const FEW: usize = 13;
    let [.., far, near] = Self::RUNWAY;
    let middle: Vec<f64> = (0..FEW)
      .map(|i| far + (near - far) * i as f64 / (FEW - 1) as f64)
      .map(|z| (ground(origin + level * Vector3::new(0., 0., z)) - origin).dot(&up) - Self::curve(z))
      .collect();
    let bump = |i: usize, reach: usize| (middle[i] - (middle[i - reach] + middle[i + reach]) / 2.).abs();
    if (1..FEW - 1).any(|i| (1..=i.min(FEW - 1 - i)).any(|reach| bump(i, reach) > Self::UNEVEN.1 * 1.01)) {
      return Err(Unfit::Steep);
    }
    let mut under = Vec::new();
    // The distance (m) between them across and along, and what they're on.
    let (step, pieces): (_, Vec<Piece>) = match points {
      Points::All => ((10., 20.), Self::paved().into_iter().chain(Self::ramps().map(Piece::from)).collect()),
      Points::Few => ((60., 80.), vec![Self::RUNWAY.into(), Self::TAXIWAY.into(), [Self::HANGAR[0], Self::TAXIWAY[0], Self::MIDDLE - 60., Self::MIDDLE + 60.].into()]),
    };
    for piece in pieces {
      let (across, along) = ((2. * piece.half.0 / step.0).ceil() as i32, (2. * piece.half.1 / step.1).ceil() as i32);
      for (i, j) in (0..=across).flat_map(|i| (0..=along).map(move |j| (i, j))) {
        let (x, z) = piece.point(2. * i as f64 / across as f64 - 1., 2. * j as f64 / along as f64 - 1.);
        under.push((z, ground(origin + level * Vector3::new(x, 0., z))));
      }
    }
    if under.iter().any(|(_, p)| planet.is_underwater(Point3::from(*p))) {
      return Err(Unfit::Water);
    }
    // Less the planet's own curve, which it follows.
    let under: Vec<_> = under.into_iter().map(|(z, p)| p - up * Self::curve(z)).collect();
    let turn = Player::flat_on(level, up, &under).ok_or(Unfit::Steep)?;
    let normal = turn * Vector3::y();
    let heights = || under.iter().map(|p| (p - origin).dot(&normal));
    let level = heights().sum::<f64>() / under.len() as f64;
    let (lowest, highest) = (heights().fold(f64::MAX, f64::min), heights().fold(f64::MIN, f64::max));
    if normal.angle(&up) > Self::STEEPEST || highest - lowest > Self::UNEVEN.1 {
      return Err(Unfit::Steep);
    }
    let site = Isometry3::from_parts((origin + normal * (level + Self::LIFT)).into(), turn);
    // Cut that low, the sea would come in.
    let [x0, .., z0, z1] = [Self::HANGAR[0], 0., Self::RUNWAY[2], Self::RUNWAY[3]];
    let low = |(x, z): (f64, f64)| planet.is_underwater(site * Point3::new(x, Self::curve(z) - 2. * Self::LIFT, z));
    if [(x0, Self::MIDDLE), (Self::RUNWAY[1], z0), (Self::TAXIWAY[0], z0), (Self::RUNWAY[1], z1), (Self::TAXIWAY[0], z1)].into_iter().any(low) {
      return Err(Unfit::Water);
    }
    Ok(Fit { site, uneven: highest - lowest, over: highest - level })
  }

  /// What to find it by from the air, seen from `viewport`: its name and how far it
  /// is, or once there's room for them in the view, the number of each end to land
  /// on, and the hangar.
  pub fn signs(&self, viewport: &Viewport, units: Units) -> Vec<Sign> {
    /// Least apart (rad) two are across the view, or else up it, to be read.
    const APART: (f64, f64) = (0.14, 0.045);
    /// From how far (m) signs fade as they're reached, and where they're gone.
    const REACHED: (f64, f64) = (400., 150.);
    /// Opacity of one behind the planet.
    const HIDDEN: f64 = 0.35;
    /// Height (m) of the runway's signs over it, and of the hangar's over its roof.
    const OVER: f64 = 12.;
    /// Font size, of its distance.
    const SIZE: f64 = 0.021;
    let (Some(site), Some([a, b, c, d])) = (self.site, self.painted) else { return Vec::new() };
    let eye = viewport.eye_position();
    let (right, up) = (viewport.right(), viewport.right().cross(&viewport.forward()));
    let on_runway = |z: f64| Point3::new(0., Self::rise(z) + OVER, z);
    let apart = |p: Point3<f64>, q: Point3<f64>| {
      let between = (site * p - eye).normalize() - (site * q - eye).normalize();
      between.dot(&right).abs() > APART.0 || between.dot(&up).abs() > APART.1
    };
    let [near, far] = Self::ENDS.map(on_runway);
    let mut named = if apart(near, far) {
      vec![(format!("Runway {a}{b}"), near), (format!("Runway {c}{d}"), far)]
    } else {
      vec![(format!("Runway {a}{b}/{c}{d}"), on_runway((Self::ENDS[0] + Self::ENDS[1]) / 2.))]
    };
    let hangar = Self::row() * Point3::new((Self::HANGAR[0] + Self::HANGAR[1]) / 2., Self::TOP + OVER, 0.);
    if named.iter().all(|(_, at)| apart(*at, hangar)) {
      named.push(("Hangar".to_owned(), hangar));
    }
    let sign = |(name, at): (String, Point3<f64>)| {
      let at = site * at;
      let distance = (at - eye).norm();
      let shown = ((distance - REACHED.1) / (REACHED.0 - REACHED.1)).clamp(0., 1.);
      let opacity = shown * if Self::behind_planet(eye, at) { HIDDEN } else { 1. };
      Sign { lines: vec![(None, format!("{name} {}", units.away(distance)))], at: at.coords, right, up, size: SIZE / Sign::TEXT * distance, opacity }
    };
    named.into_iter().map(sign).filter(|sign| sign.opacity > 0.01).collect()
  }

  /// The lines of `marker` to fly along on `planet`, in the color of the predicted
  /// path's own marks, with arrows on them for a craft at `pose` seen from `eye`. To
  /// orbit they go as high as the [`OrbitGuide`] does, over air `air_top` (m) high.
  pub fn guide(&mut self, planet: &Planet, marker: Marker, air_top: f64, pose: &Pose, eye: Vector3<f64>) -> TrajectoryLines {
    let Some(site) = self.site.filter(|_| marker != Marker::Off) else { return TrajectoryLines::default() };
    // Looking the land up takes too long to do every frame.
    let sea = Planet::RADIUS as f64;
    let orbit = OrbitGuide::heights(air_top.max(planet.max_relief() as f64)).1;
    let wanted = (site, marker, sea + orbit);
    if self.ways.as_ref().is_none_or(|(made, _)| *made != wanted) {
      let lines = Self::ways(site, marker, sea + orbit, |up| planet.surface_radius(up).max(sea));
      self.arrows = Self::arrows(site, &lines);
      self.ways = Some((wanted, lines));
    }
    self.turn_arrows(pose);
    TrajectoryLines {
      lines: self.ways.iter().flat_map(|(_, lines)| lines).map(|line| (line.clone(), LOWEST)).collect(),
      arrows: self.arrows_from(eye),
      ..Default::default()
    }
  }

  /// Arrows all along `lines`, which are [`Self::ways`]'s, where they're off the runway.
  fn arrows(site: Isometry3<f64>, lines: &[Vec<Vector3<f64>>]) -> Vec<Arrow> {
    /// How far apart (m) the nearest are. Every other one of them is drawn from twice
    /// as far, every fourth from four times, up to this many times over.
    const NEAREST: f64 = 100.;
    const TIMES: u32 = 8;
    /// Shares of its height an arrow's radius may be, and the least (m) that may come to.
    const CLEARS: f64 = 0.8;
    const LEAST: f64 = 2.;
    let center = Planet::center();
    let [.., far, near] = Self::RUNWAY;
    let mut arrows = Vec::new();
    for (i, line) in lines.iter().enumerate() {
      // The loops join the first line going against the way it's listed.
      let way = if i == 0 { -1. } else { 1. };
      let (mut next, mut gone) = (0u32, 0.);
      for w in line.windows(2) {
        let (step, length) = (w[1] - w[0], (w[1] - w[0]).norm());
        while next as f64 * NEAREST < gone + length {
          let at = w[0] + step * ((next as f64 * NEAREST - gone) / length);
          let edge = site.inverse_transform_point(&at.into()).z.clamp(far, near);
          let under = (site * Point3::new(0., Self::rise(edge), edge)).coords - center;
          let room = CLEARS * ((at - center).norm() - under.norm());
          if room > LEAST {
            let spacing = NEAREST * f64::from(1 << next.trailing_zeros().min(TIMES));
            arrows.push(Arrow { at, along: step * (way / length), spacing, room });
          }
          next += 1;
        }
        gone += length;
      }
    }
    arrows
  }

  /// Points the arrows the way a craft at `pose` is flying along the nearest line, and
  /// so on from there: round a loop and down onto the runway. Flying across it, they
  /// stay as they were.
  fn turn_arrows(&mut self, pose: &Pose) {
    /// Slower than this (m/s) it's going where its nose points.
    const SLOW: f64 = 15.;
    /// Least cosine of its angle to the line that's along it.
    const ALONG: f64 = 0.3;
    let going = if pose.velocity.norm() > SLOW { pose.velocity } else { pose.attitude * -Vector3::z() };
    let off = |arrow: &&Arrow| (arrow.at - pose.position).norm_squared();
    if let Some(nearest) = self.arrows.iter().min_by(|a, b| off(a).total_cmp(&off(b))) {
      let along = nearest.along.dot(&going.normalize());
      if along.abs() > ALONG {
        self.turned = along < 0.;
      }
    }
  }

  /// The arrows to draw from `eye`: about as big and as far apart on screen however far
  /// they are, growing in as they get near enough.
  fn arrows_from(&self, eye: Vector3<f64>) -> Vec<(Vector3<f64>, Vector3<f64>, f32, [f32; 4])> {
    /// Radius per metre away, and the least there is (m).
    const SIZE: f64 = 0.0045;
    const LEAST: f64 = 1.;
    /// Least spacing per metre away.
    const APART: f64 = 0.12;
    /// Share of how far one can be over which it grows in.
    const GROWS: f64 = 0.25;
    let way = if self.turned { -1. } else { 1. };
    let drawn = self.arrows.iter().filter_map(|arrow| {
      let distance = (arrow.at - eye).norm();
      let shown = ((1. - distance * APART / arrow.spacing) / GROWS).min(1.);
      let radius = (SIZE * distance).max(LEAST).min(arrow.room) * shown;
      (shown > 0.05).then(|| (arrow.at, arrow.along * way, radius as f32, LOWEST))
    });
    drawn.collect()
  }

  /// The lines of `marker`, each to be flown either way: first the one along the runway,
  /// from its middle out over both ends, then a loop on either side.
  ///
  /// The line stays on the runway to the blocks to aim at, curves up from there, and
  /// arches over to level: in the air where the wings still hold it well, else in
  /// an orbit of radius `orbit` (m). The loops leave it where the turns start, go round
  /// through half a turn, along the runway's side, and back down onto it from the other
  /// end, arching over on the way too.
  ///
  /// `ground` is the land's radius along a direction. What's in the way is flown over;
  /// where there's no room to climb over it, the line ends before it, or the loop's
  /// left out.
  fn ways(site: Isometry3<f64>, marker: Marker, orbit: f64, ground: impl Fn(Vector3<f64>) -> f64) -> Vec<Vec<Vector3<f64>>> {
    /// Rise over run at the runway: 3.5°, a little steeper than airliners'. Its curve
    /// up to that is `FLARE` (m) long.
    const SLOPE: f64 = 0.0612;
    const FLARE: f64 = 600.;
    /// Where it leaves the runway, past the threshold (m): the middle of the big
    /// blocks to aim at.
    const AIM: f64 = 334.;
    /// How far out (m) from there the land may be in the way: up to there it's straight
    /// in, 14 s at the 180 m/s the shuttle lands at.
    const STRAIGHT: f64 = 2_500.;
    /// How far out (m) from the blocks it may start to climb over what's in the way.
    const START: f64 = 500.;
    /// Height (m) over the land from [`STRAIGHT`] on (at least 45 at a peak, once
    /// smoothed), and at [`START`], just past the runway, where the land's levelled: it
    /// may be this far into what was there.
    const CLEAR: f64 = 80.;
    const LEVELLED: f64 = -40.;
    /// Rise over run on the way over it: 5°, or with no room for that, 10° or 20°.
    const OVER: [f64; 3] = [0.09, 0.18, 0.36];
    /// How far (m) either way bends in the height are smoothed, at the first of those.
    const SMOOTH: f64 = 700.;
    // Each as far out (m) as the turns start, their radius, the height of the loops, and
    // how far out the line ends, and how high; then between two points (m).
    //
    // The wings hold less the thinner the air, however slowly it turns: at half a tank
    // it's 40° of bank at 250 m/s round the air's loops, and from orbit, still fast,
    // 39° at 450 m/s.
    //
    // Down from orbit in the default air with S held till 1,000 m/s, it comes past the
    // turns at 280 and needs some throttle for the last straight. At full throttle on the
    // way up it's at orbital speed by the time it's level. It's 11° at its steepest.
    let center = Planet::center();
    let up = (site.translation.vector - center).normalize();
    let sea = Planet::RADIUS as f64;
    // The loops' and the line's highest is over the sea, but always this far over the
    // runway too.
    let (join, turn, (round, round_least), (reach, top, top_least), step) = match marker {
      Marker::Orbit => {
        let reach = (20. * (orbit - sea) / 250.).round().clamp(100., 480.) * 250.;
        (10_000., 10_000., (1_100., 700.), (reach, orbit - sea, 700.), 250.)
      }
      _ => (STRAIGHT, 3_000., (600., 300.), (20_000., 600., 300.), 100.),
    };
    let level = |axis: Vector3<f64>| (axis - up * axis.dot(&up)).normalize();
    let (right, back) = (level(site.rotation * Vector3::x()), level(site.rotation * Vector3::z()));
    let aims = [(Self::ENDS[0] - AIM, 1.), (Self::ENDS[1] + AIM, -1.)];
    let [from, to] = aims.map(|(aim, out)| aim + out * join);
    // Round the planet, `height` over the runway, or over its nearest edge. Along the
    // side, from one edge's height to the other's all the way: the runway may slope.
    let place = |[x, z, height]: [f64; 3]| {
      let [x0, x1, far, near] = Self::RUNWAY;
      let edge = if x.abs() < turn { z.clamp(far, near) } else { far + (near - far) * ((z - to) / (from - to)).clamp(0., 1.) };
      let beside = x.clamp(x0, x1);
      let under = (site * Point3::new(beside, Self::rise(edge) + Self::LIFT, edge)).coords - center;
      // On from there, so over the runway it's just above that, however it slopes.
      let (up, on) = (under.normalize(), right * (x - beside) + back * (z - edge));
      let on = on - up * on.dot(&up);
      let (sin, cos) = (on.norm() / Planet::RADIUS as f64).sin_cos();
      (up * cos + on / on.norm().max(1e-9) * sin) * (under.norm() + height)
    };
    // The runway's ends, which heights are from, over the sea.
    let edges = aims.map(|(aim, out)| place([0., aim + out * STRAIGHT, 0.]).norm() - sea);
    let round = (round - (edges[0] + edges[1]) / 2.).max(round_least);
    let steps = |length: f64, step: f64| {
      let n = (length / step).ceil() as usize;
      (0..=n).map(move |i| length * i as f64 / n as f64)
    };
    // How high it is `s` out from the blocks, before the turns.
    let low = |s: f64| if s < FLARE { SLOPE * s.max(0.).powi(2) / (2. * FLARE) } else { SLOPE * (s - FLARE / 2.) };
    // From `start` high at that slope, easing over to `end` high.
    let ease = |start: f64, end: f64, s: f64| {
      let over = 2. * (end - start).max(1.) / SLOPE;
      end - SLOPE * (over - s).max(0.).powi(2) / (2. * over)
    };
    // `points` a `step` apart, over the land between the first and the last, which stay:
    // `None` if it's too near them. `room` is how far over it each is to be.
    let clear = |points: Vec<[f64; 3]>, step: f64, room: &dyn Fn(usize) -> f64| -> Option<Vec<[f64; 3]>> {
      let least: Vec<f64> = points.iter().enumerate().map(|(i, p)| {
        let under = place([p[0], p[1], 0.]);
        p[2].max(ground(under.normalize()) + room(i) - under.norm())
      }).collect();
      OVER.iter().find_map(|over| {
        let mut heights = least.clone();
        // Up to each hill, and down from it.
        for i in 1..heights.len() {
          heights[i] = heights[i].max(heights[i - 1] - over * step);
        }
        for i in (1..heights.len()).rev() {
          heights[i - 1] = heights[i - 1].max(heights[i] - over * step);
        }
        let ends = [0, points.len() - 1];
        if ends.iter().any(|&i| heights[i] > points[i][2] + 1.) {
          return None;
        }
        let most = (SMOOTH * OVER[0] / over / step).ceil() as usize;
        let smooth = |i: usize| {
          let by = most.min(i).min(heights.len() - 1 - i);
          heights[i - by..=i + by].iter().sum::<f64>() / (2 * by + 1) as f64
        };
        Some(points.iter().enumerate().map(|(i, p)| [p[0], p[1], smooth(i)]).collect())
      })
    };
    let middle = (Self::ENDS[0] + Self::ENDS[1]) / 2.;
    let arms = [0, 1].map(|end| {
      let ((aim, out), top) = (aims[end], (top - edges[end]).max(top_least));
      let to_blocks = (aim - middle).abs();
      let mut arm: Vec<_> = steps(to_blocks + START, 100.).map(|s| [0., middle + out * s, low(s - to_blocks)]).collect();
      let arch = |s: f64| {
        let (start, along) = (low(join), s - join);
        if s < join {
          low(s)
        } else if marker == Marker::Air {
          ease(start, top, along)
        } else {
          // The cubic at that slope at the start, and level at the end.
          let (length, u) = (reach - join, along / (reach - join));
          start + SLOPE * length * u * (1. - u).powi(2) + (top - start) * u * u * (3. - 2. * u)
        }
      };
      let rest = steps(reach - START, step).map(|s| [0., aim + out * (START + s), arch(START + s)]).collect();
      let rest = clear(rest, step, &|i| CLEAR.min(LEVELLED + (CLEAR - LEVELLED) * i as f64 * step / (STRAIGHT - START)));
      let joined = rest.as_ref().map(|rest| rest[((join - START) / step).round() as usize][2]);
      arm.extend(rest.into_iter().flatten().skip(1));
      (arm, joined)
    });
    let mut lines = vec![arms[0].0.iter().rev().chain(arms[1].0.iter().skip(1)).copied().collect::<Vec<_>>()];
    if let [(_, Some(start)), (_, Some(end))] = arms {
      let half = std::f64::consts::PI * turn;
      let length = 2. * half + from - to;
      lines.extend([-1., 1.].iter().filter_map(|side| {
        let points = steps(length, step).map(|s| {
          let about = |s: f64, (z, out): (f64, f64)| {
            let (sin, cos) = (s / turn).sin_cos();
            [side * turn * (1. - cos), z + out * turn * sin]
          };
          let [x, z] = if s < half {
            about(s, (from, 1.))
          } else if s > length - half {
            about(length - s, (to, -1.))
          } else {
            [side * 2. * turn, from - (s - half)]
          };
          let (start, along) = if s < length / 2. { (start, s) } else { (end, length - s) };
          // The line's own way over a hill is left the way it came.
          [x, z, if start > round { start.max(round) - SLOPE * along.min((start - round) / SLOPE) } else { ease(start, round, along) }]
        });
        // The line it leaves has cleared the land there already.
        let last = (length / step).ceil() as usize;
        clear(points.collect(), step, &|i| if i == 0 || i == last { f64::NEG_INFINITY } else { CLEAR })
      }));
    }
    lines.into_iter().map(|line| line.into_iter().map(|p| center + place(p)).collect()).collect()
  }

  /// Whether the planet, as a ball at sea level, is between `eye` and `at`.
  fn behind_planet(eye: Point3<f64>, at: Point3<f64>) -> bool {
    /// Less this much (m), so a site by the sea isn't behind its own ground.
    const LESS: f64 = 100.;
    let center = Point3::from(Planet::center());
    let way = at - eye;
    let closest = eye + way * ((center - eye).dot(&way) / way.norm_squared()).clamp(0., 1.);
    (closest - center).norm() < Planet::RADIUS as f64 - LESS
  }

  /// Where it is, if it's anywhere.
  pub fn site(&self) -> Option<Isometry3<f64>> {
    self.site
  }

  /// Puts it at `site`, or takes it away, on a planet with its pole toward `north`.
  /// It's solid there after [`Scene::sync_static_colliders`].
  pub fn place(&mut self, scene: &mut Scene, site: Option<Isometry3<f64>>, north: Vector3<f64>) {
    self.site = site;
    self.paint_numbers(scene, north);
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

  /// Turns it by `turn` about the planet's centre, along with the planet, whose
  /// pole is then toward `north`.
  pub fn turn(&mut self, scene: &mut Scene, turn: UnitQuaternion<f64>, north: Vector3<f64>) {
    let center = Planet::center();
    let turned = |site: Isometry3<f64>| Isometry3::from_parts((center + turn * (site.translation.vector - center)).into(), turn * site.rotation);
    self.place(scene, self.site.map(turned), north);
  }

  /// Where the shuttle stands at the runway's start, facing down it (world space).
  pub fn start(&self) -> Option<Isometry3<f64>> {
    Some(self.site? * Translation3::new(0., Shuttle::RIDE_HEIGHT, 0.))
  }

  /// Where the shuttle stands in the hangar, facing out (world space).
  pub fn stand(&self) -> Option<Isometry3<f64>> {
    /// Its middle (m) in from the front.
    const IN: f64 = 29.;
    let out = UnitQuaternion::from_axis_angle(&Vector3::y_axis(), -std::f64::consts::FRAC_PI_2);
    Some(self.site? * Self::row() * Isometry3::from_parts(Vector3::new(Self::HANGAR[1] - IN, Shuttle::RIDE_HEIGHT, 0.).into(), out))
  }

  /// Whether the hangar's door was last told to open.
  pub fn door_open(&self) -> bool {
    self.open
  }

  /// The hangar's inside, for its light.
  pub fn room(&self) -> Option<Room> {
    let (site, door) = (self.site?, self.door.as_ref()?);
    let t = door.time / door.rig.clips[door.clip].duration as f64;
    Some(Room {
      at: site * Self::sill(),
      size: [Self::HALF, Self::EAVES, Self::TOP, Self::HANGAR[1] - Self::HANGAR[0]],
      round: Self::ROUND,
      door: Self::DOORWAY,
      // As its clip eases.
      open: t * t * (3. - 2. * t),
    })
  }

  /// Tells the hangar's door to open or shut; [`Self::work_door`] slides it. Nothing
  /// else moves it.
  pub fn set_door(&mut self, open: bool) {
    self.open = open;
  }

  /// Where the hangar door's prompt goes (world, m), if `who` (the node of the
  /// player, or of what they're in) is near enough to work it, and on the ground.
  pub fn door_offered(&self, scene: &Scene, who: &str) -> Option<Vector3<f64>> {
    /// Highest (m) over the ground what's standing on it has its middle: the
    /// shuttle's is 6.8 m up.
    const STANDING: f64 = 9.;
    /// Height (m) of the prompt, and on foot, close under it.
    const UP: (f64, f64) = (4., 2.);
    /// How far (m) in from the doorway's sides it stays.
    const IN: f64 = 2.;
    let site = self.site?;
    let from = site.inverse_transform_point(&Point3::from(*scene.get_body(who)?.translation())) - Self::doorway();
    let beside = from.z.clamp(-Self::DOORWAY.0, Self::DOORWAY.0);
    let (walks, drives, flies) = Self::OPENS;
    let on_foot = ![Shuttle::NODE, Vehicle::NODE].contains(&who);
    let near = if on_foot { walks } else if who == Vehicle::NODE { drives } else { flies };
    // The doorway's wide: on foot it's where one stands, not off to the side.
    let at = if on_foot { Vector3::new(0., UP.1, beside.clamp(IN - Self::DOORWAY.0, Self::DOORWAY.0 - IN)) } else { Vector3::y() * UP.0 };
    ((from - Vector3::z() * beside).norm() < near && from.y.abs() < STANDING).then(|| (site * (Self::doorway() + at)).coords)
  }

  /// The middle of the hangar's doorway (world, m).
  pub fn door_at(&self) -> Option<Vector3<f64>> {
    Some((self.site? * Self::doorway()).coords)
  }

  /// Where the buildings are laid out from: the runway's middle line beside them,
  /// leaning with the ground there, which has curved away from the start's.
  fn row() -> Isometry3<f64> {
    let slope = -Self::MIDDLE / Planet::RADIUS as f64;
    Isometry3::new(Vector3::new(0., Self::rise(Self::MIDDLE), Self::MIDDLE), Vector3::x() * -slope.atan())
  }

  /// The middle of the doorway's sill, at the hangar's front: where its model's origin
  /// goes.
  fn sill() -> Isometry3<f64> {
    Self::row() * Translation3::new(Self::HANGAR[1], 0., 0.)
  }

  /// The middle of the doorway, between the front's two sides, on the site.
  fn doorway() -> Point3<f64> {
    Self::row() * Point3::new(Self::HANGAR[1] - Self::FRONT / 2., 0., 0.)
  }

  /// Slides the hangar's door on for `dt` (s) the way it was told
  /// ([`Self::set_door`]), whatever's in its way. Any of `dt` past the slide's end does nothing.
  pub fn work_door(&mut self, scene: &mut Scene, dt: f64) {
    let Some(door) = &mut self.door else { return };
    let time = (door.time + if self.open { dt } else { -dt }).clamp(0., door.rig.clips[door.clip].duration as f64);
    if time != door.time {
      door.time = time;
      door.slide(scene);
    }
  }

  /// Radius (m from the planet's centre) of its top along `up`: `None` off it.
  pub fn surface_radius(&self, up: Vector3<f64>) -> Option<f64> {
    let site = self.site?;
    let normal = site.rotation * Vector3::y();
    let center = Planet::center();
    let flat = (site.translation.vector - center).dot(&normal) / up.dot(&normal);
    let at = site.inverse_transform_point(&Point3::from(center + up * flat));
    let radius = flat + Self::rise(at.z) / up.dot(&normal);
    (radius > 0. && Self::paved().iter().any(|piece| piece.off(at.x, at.z) <= 0.)).then_some(radius)
  }

  /// Whether something at `at` (world space) is near enough to refuel; anywhere is,
  /// without an airfield.
  pub fn serves(&self, at: Vector3<f64>) -> bool {
    /// How far (m) off the pavement still is, and over or under it.
    const NEAR: (f64, f64) = (100., 40.);
    let Some(site) = self.site else { return true };
    let at = site.inverse_transform_point(&at.into());
    (at.y - Self::rise(at.z)).abs() < NEAR.1 && Self::paved().iter().any(|piece| piece.off(at.x, at.z) <= NEAR.0)
  }

  /// How the land's levelled for it: under it and between its parts.
  pub fn grading(&self) -> Option<Grading> {
    let site = self.site?;
    // Its outline, with the corners' own curves, but for the grass between the taxiway
    // and the runway: that's level too, being in one with the taxiway.
    let [x0, x1, z0, z1] = Self::RUNWAY;
    let [left, _, far, near] = Self::TAXIWAY;
    let apron = |[x0, x1, z0, z1]: Patch| [x0, x1, Self::MIDDLE + z0, Self::MIDDLE + z1];
    let bend = Self::TAXIWAY[1] - left + 20.;
    Some(Grading {
      origin: ((site * Point3::new(0., -Self::LIFT, 0.)).coords - Planet::center()).into(),
      axes: [Vector3::x(), Vector3::y(), Vector3::z()].map(|axis| (site.rotation * axis).into()),
flat: vec![
        Plot { sides: apron([-182., left, -69., 84.]), round: [8., 0.], crook: 0. },
        Plot { sides: apron([-218., left, -30., 30.]), round: [8., 0.], crook: 8. },
        Plot { sides: [left, 0., far - bend, near + bend], round: [bend, 0.], crook: 20. },
        Plot { sides: [x0, x1, z0 - Self::RAMP, z1 + Self::RAMP], round: [0.; 2], crook: 20. },
      ],
    })
  }

  /// The land under it on `planet`, for grass to keep off.
  pub fn clearing(&self, planet: &Planet) -> Vec<Clearing> {
    /// Grass this far (m) past the edge would lean over it.
    const MARGIN: f64 = 0.5;
    let Some(site) = self.site else { return Vec::new() };
    let clear = |Piece { at: (x, z), way: (wx, wz), half }: Piece| Clearing {
      middle: ((site * Point3::new(x, -Self::DEPTH / 2., z)).coords - Planet::center()).into(),
      across: (site.rotation * Vector3::new(wx, 0., wz) / (half.0 + MARGIN)).into(),
      along: (site.rotation * Vector3::new(-wz, 0., wx) / (half.1 + MARGIN)).into(),
    };
    Self::paved().into_iter().chain(self.bared(planet).into_iter().map(Piece::from)).map(clear).collect()
  }

  /// The ramps as far as they're out of the ground, in strips along them: it
  /// slopes across them too.
  fn bared(&self, planet: &Planet) -> Vec<Patch> {
    /// Width of a strip, and between the points looked at along it (m).
    const STRIP: f64 = 6.;
    const STEP: f64 = 1.;
    let Some(site) = self.site else { return Vec::new() };
    let out = |x: f64, z: f64| {
      let at = (site * Point3::new(x, Self::rise(z), z)).coords - Planet::center();
      at.norm() > planet.surface_radius(at.normalize())
    };
    let [x0, x1, far, near] = Self::RUNWAY;
    let strips = ((x1 - x0) / STRIP) as usize;
    let strip = |i: usize| (x0 + i as f64 * STRIP, x0 + (i + 1) as f64 * STRIP);
    let reach = |(a, b): (f64, f64), end: f64, way: f64| {
      let steps = (Self::RAMP / STEP) as usize;
      let last = (0..=steps).rev().map(|k| k as f64 * STEP).find(|d| [a, (a + b) / 2., b].iter().any(|x| out(*x, end + way * d)));
      last.unwrap_or(0.)
    };
    (0..strips).map(strip).flat_map(|s| [[s.0, s.1, far - reach(s, far, -1.), far], [s.0, s.1, near, near + reach(s, near, 1.)]]).collect()
  }

  /// One without anything to draw.
  #[cfg(test)]
  pub fn bare() -> Self {
    let models = [Self::MODEL, Self::HANGAR_MODEL].map(|path| {
      let model = Model::from_gltf(&std::fs::read(path).unwrap()).unwrap();
      let meshes = model.parts.iter().map(|_| None).collect();
      (model, meshes)
    });
    let digits = (0..40).map(|i| Group::new(Self::digit_node(i / 10, i % 10))).collect();
    Self { digits, ..Self::with_models(models.into(), Vec::new(), Vec::new()) }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::game::{Craft, Eyes};
  use rapier3d::dynamics::RigidBodyBuilder;

  #[test]
  fn the_shuttle_fits_through_the_door_that_opens_when_told() {
    // What's solid is where it's drawn: the hangar in its walls, standing on the
    // concrete, the ground under all that's paved, and the buildings beside it.
    let parts = [Airfield::MODEL, Airfield::HANGAR_MODEL].map(|path| Model::from_gltf(&std::fs::read(path).unwrap()).unwrap().parts);
    let points = |name: &str| parts.iter().flatten().filter(|p| p.name == name).flat_map(|p| &p.geometry.vertices).map(|v| Point3::from(*v).cast::<f64>()).collect::<Vec<_>>();
    let walls = SharedShape::compound(Airfield::walls());
    // With 8 m to spare all round, less what it leans.
    let concrete = Airfield::concrete();
    let slab = |x: f64, z: f64| concrete.iter().any(|piece| piece.off(x, z) <= 0.);
    let on_slab = |p: &Point3<f64>| (0..16).map(|i| (i as f64 * std::f64::consts::TAU / 16.).sin_cos()).all(|(sin, cos)| slab(p.x + 7.4 * sin, p.z + 7.4 * cos));
    for p in points("hangar").iter().map(|p| Airfield::sill() * p) {
      assert!(p.y >= Airfield::rise(p.z) - 0.02 && walls.distance_to_local_point(&p, true) < 0.2, "{p:?}");
      assert!(on_slab(&p), "{p:?} is off the concrete");
    }
    for ([x0, x1, z0, z1], _) in Airfield::BUILDINGS {
      for (x, z) in [(x0, z0), (x0, z1), (x1, z0), (x1, z1)] {
        assert!(on_slab(&(Airfield::row() * Point3::new(x, 0., z))), "{x} {z}");
      }
    }
    let [(tall, high), (wide, low)] = Airfield::BUILDINGS;
    assert!(high > low && wide[3] - wide[2] > tall[3] - tall[2]);
    assert!(-Airfield::HALF - tall[3] == 24. && wide[2] - Airfield::HALF == 24.);
    let paved: Vec<_> = Airfield::paved().into_iter().chain(Airfield::ramps().map(Piece::from)).collect();
    for p in points("runway").iter().chain(&points("concrete")) {
      let off = |piece: &Piece| piece.off(p.x, p.z);
      assert!((p.y - Airfield::rise(p.z)).abs() < 0.02 && paved.iter().map(off).fold(f64::MAX, f64::min) < 0.2, "{p:?} is drawn, but nothing's there");
    }

    // Room for the shuttle all the way in, a metre round it.
    let (_, hull, _) = Shuttle::test_hull();
    let wheels = Shuttle::test_gear().soles()[0].y;
    let nose_in = UnitQuaternion::from_axis_angle(&Vector3::y_axis(), std::f64::consts::FRAC_PI_2);
    for x in [-139., -155., -164., -184.] {
      let at = Airfield::row() * Isometry3::from_parts(Vector3::new(x, -wheels, 0.).into(), nose_in);
      assert!(hull.iter().all(|p| walls.distance_to_local_point(&(at * p), true) > 1.), "at {x}");
    }

    // The door: shut, opened from near it only, then shut, whatever's in its way.
    let site = Isometry3::new(Vector3::new(5., 70., -3.), Vector3::new(0.2, 1., 0.1));
    let mut scene = Scene::new();
    for node in [Player::NODE, Vehicle::NODE, Shuttle::NODE] {
      scene.add_group(Group::new(node).with_body(RigidBodyBuilder::kinematic_position_based().build())).unwrap();
    }
    let mut airfield = Airfield::bare();
    airfield.place(&mut scene, Some(site), Vector3::y());
    scene.sync_static_colliders();
    let mut after = |open: bool, player: f64, car: f64| {
      airfield.set_door(open);
      for (node, x) in [(Player::NODE, player), (Vehicle::NODE, car)] {
        scene.get_body_mut(node).unwrap().set_position(site * Airfield::row() * Isometry3::translation(x, 1., 0.), true);
      }
      for _ in 0..420 {
        airfield.work_door(&mut scene, 1. / 60.);
      }
      scene.physics();
      // From before the door in, all across it.
      let near = airfield.door_offered(&scene, Player::NODE).is_some();
      let shut = [-14., -7., -1., 1., 7., 14.].map(|z| {
        let from = site * Airfield::row() * Point3::new(-144., 3., z);
        scene.cast_ray(from, site * -Vector3::x(), 30., None).is_some()
      });
      (near, shut)
    };
    assert_eq!(after(false, -149., 0.), (true, [true; 6]), "it waits to be told");
    assert_eq!(after(true, -140., 0.), (false, [false; 6]), "open, whoever leaves");
    assert_eq!(after(false, 0., -155.), (false, [true; 6]), "shut, with the car in the way");
    // On foot from right at it, all along it; from the car a way off; from the shuttle farther.
    for (node, out, offered) in [(Player::NODE, 6., true), (Player::NODE, 10., false), (Vehicle::NODE, 45., true), (Vehicle::NODE, 60., false), (Shuttle::NODE, 120., true), (Shuttle::NODE, 170., false)] {
      for z in [-14., 0., 14.] {
        let at = Airfield::row() * Point3::new(Airfield::HANGAR[1] + out, 1., z);
        scene.get_body_mut(node).unwrap().set_position(site * Translation3::from(at.coords) * UnitQuaternion::identity(), true);
        assert_eq!(airfield.door_offered(&scene, node).is_some(), offered, "{node} {out} m out, {z} m along");
      }
    }
  }

  #[test]
  fn the_camera_stays_in_the_hangar_however_near_a_wall_and_whichever_way_it_looks() {
    let mut scene = Scene::new();
    let mut airfield = Airfield::bare();
    airfield.place(&mut scene, Some(Isometry3::identity()), Vector3::y());
    scene.sync_static_colliders();
    scene.physics();
    let up = Airfield::row() * Vector3::y();
    // Against the side, the back and a corner, in the middle, and by the shut door.
    let walker = [(-180., 21.), (-209., 0.), (-208.9, -20.9), (-190., 0.), (-157.5, 3.)].map(|(x, z)| (None, x, 1.8, z));
    let car = [(-180., 20.), (-207., 0.), (-207., 20.), (-185., 5.)].map(|(x, z)| (Some(Craft::Vehicle), x, 0.8, z));
    let shuttle = [(-182., 0.), (-186., 8.)].map(|(x, z)| (Some(Craft::Shuttle), x, 6.8, z));
    for (craft, x, y, z) in walker.into_iter().chain(car).chain(shuttle) {
      let target = Airfield::row() * Point3::new(x, y, z);
      for (around, elevation) in (0..24).flat_map(|i| [-1.2, -0.3, 0.1].map(|e| (i as f64 * 0.262, e))) {
        let mut camera = Viewport::for_tests();
        Player::fit_camera_to(&mut camera, craft);
        camera.follow(target.coords, up);
        camera.lock_axis(Some(1.48));
        camera.set_angles(around, elevation);
        camera.resolve_collision(&scene, &[], None);
        let away = camera.eye_position() - target;
        let through = scene.cast_sphere_to_walls(target, away.normalize(), 0.01, away.norm());
        assert!(through.is_none(), "{craft:?} at {x}, {z}: out to {:?} looking {around}, {elevation}", Airfield::row().inverse() * camera.eye_position());
        if craft.is_none() {
          // Nor from the player's eyes, leaning into the wall as far as at a run.
          let mut eyes = Eyes::default();
          eyes.start(true, 5.);
          eyes.settle();
          eyes.follow(Vector3::new(0., 0.76, -0.36), 0.1);
          let level = (camera.forward() - up * camera.forward().dot(&up)).normalize();
          let body = Isometry3::from_parts((target.coords - up * 0.82).into(), UnitQuaternion::face_towards(&-level, &up));
          let middle = target - up * 0.06;
          let (eye, _) = eyes.position(&scene, &camera, &body, &[]).unwrap();
          for way in [camera.forward(), camera.right(), -camera.right(), up] {
            // As far as the corners of the view through the widest lens.
            let to = eye + way * 0.23;
            assert!(scene.cast_sphere_to_walls(middle, (to - middle).normalize(), 0.001, (to - middle).norm()).is_none(), "at {x}, {z} looking {around}, {elevation}");
          }
        }
        assert!(away.norm() > 0.9 * craft.map_or(1., |craft| if craft == Craft::Vehicle { 3.5 } else { 10. }), "{craft:?} at {x}, {z}: only {} m off", away.norm());
      }
    }
  }

  #[test]
  fn its_numbers_say_which_way_it_runs() {
    let mut scene = Scene::new();
    let mut airfield = Airfield::bare();
    // On the equator at +X, turning clockwise from north seen from above.
    for (heading, number) in [(0., [3, 6, 1, 8]), (88., [0, 9, 2, 7]), (184., [1, 8, 3, 6]), (296., [3, 0, 1, 2]), (357., [3, 6, 1, 8]), (3., [3, 6, 1, 8])] {
      let turn = UnitQuaternion::from_axis_angle(&Vector3::x_axis(), -f64::to_radians(heading)) * UnitQuaternion::face_towards(&-Vector3::y(), &Vector3::x());
      let ahead = turn * -Vector3::z();
      assert!((ahead.y - f64::to_radians(heading).cos()).abs() < 1e-9 && (ahead.dot(&Vector3::y().cross(&Vector3::x())) - f64::to_radians(heading).sin()).abs() < 1e-9);
      airfield.place(&mut scene, Some(Isometry3::from_parts(Vector3::zeros().into(), turn)), Vector3::y());
      assert_eq!(airfield.painted, Some(number), "along {heading}°");
      let shown = (0..40).filter(|i| scene.contains(&Airfield::digit_node(i / 10, i % 10))).count();
      assert_eq!((shown, airfield.digits.len()), (4, 36));
    }
    airfield.place(&mut scene, None, Vector3::y());
    assert_eq!(airfield.digits.len(), 40, "none left behind");
  }

  #[test]
  fn the_lines_run_from_the_runways_middle_up_over_both_ends_and_round_either_side_clear_of_the_land() {
    let (center, radius) = (Planet::center(), Planet::RADIUS as f64);
    // How high it ends, how tight it turns, and how high the loops go.
    for (marker, high, turn, round) in [(Marker::Air, 600., 3_000., 600.), (Marker::Orbit, 16_500., 10_000., 1_100.)] {
      // Level, and as steep as it's ever built, along and across.
      for lean in [Vector3::zeros(), Vector3::x() * Airfield::STEEPEST, Vector3::x() * -Airfield::STEEPEST, Vector3::z() * Airfield::STEEPEST] {
        let site = Isometry3::new(center + Vector3::y() * radius, lean);
        let local = |p: &Vector3<f64>| site.inverse_transform_point(&Point3::from(*p));
        let height = |p: &Vector3<f64>| (p - center).norm() - radius;
        let plain = |_| radius - 200.;
        let lines = Airfield::ways(site, marker, radius + 16_500., plain);
        assert_eq!(lines.len(), 3, "one line along the runway, and a loop either side");
        // It's on the runway to the blocks at each end, and off it from there.
        for p in lines[0].iter().map(local).filter(|p| (-2_023. ..117.).contains(&p.z)) {
          let over = p.y - Airfield::rise(p.z);
          assert!(p.x.abs() < 0.8 && if (-1_619. ..-287.).contains(&p.z) { (0.1..0.5).contains(&over) } else { (0.1..12.).contains(&over) }, "{p:?}, leaning {lean:?}");
        }
        assert!(lines[0].iter().any(|p| (local(p).z + 953.).abs() < 1.), "through its middle");
        for end in [lines[0].first(), lines[0].last()] {
          assert!((height(end.unwrap()) - high).abs() < 100., "{marker:?} ends {} m up", height(end.unwrap()));
        }
        // The loops leave the line and come back to it the way it goes, each on its side.
        for (line, side) in lines[1..].iter().zip([-1., 1.]) {
          for (at, on) in [(line[0], line[1]), (line[line.len() - 1], line[line.len() - 2])] {
            let near = |p: &&Vector3<f64>| (**p - at).norm();
            let nearest = lines[0].iter().min_by(|a, b| near(a).total_cmp(&near(b))).unwrap();
            assert!((nearest - at).norm() < 1., "{:?}", nearest - at);
            assert!((on - at).normalize().dot(&(at - center - Vector3::y() * radius).normalize()) > 0.95, "on the way out");
          }
          let middle = line[line.len() / 2];
          assert!(local(&middle).x * side > 1.8 * turn && (height(&middle) - round).abs() < 100., "{marker:?} {middle:?}");
        }
        // Arrows lead along whichever way it's flown, and round the loops down onto the
        // runway: off it, no bigger than there's room for, and not too many.
        let mut airfield = Airfield::bare();
        airfield.arrows = Airfield::arrows(site, &lines);
        let zenith = Vector3::y();
        for way in [-1., 1.] {
          for (place, going) in [(Vector3::new(0., 300., 8_000. * way), -way), (Vector3::new(2. * turn, round, -953.), way)] {
            let position = (site * Point3::from(place)).coords;
            airfield.turn_arrows(&Pose { position, velocity: site * Vector3::z() * going * 200., attitude: UnitQuaternion::identity(), grounded: false });
            let kept = airfield.turned;
            airfield.turn_arrows(&Pose { position, velocity: site * Vector3::x() * 200., attitude: UnitQuaternion::identity(), grounded: false });
            assert_eq!(airfield.turned, kept, "flying across it turned them");
            // Going down the loop's side they're the other way than on the line.
            let on_line = if place.x > 0. { -going } else { going };
            let near = airfield.arrows_from(position);
            assert!((20..crate::renderer::MAX_ARROWS).contains(&near.len()), "{} arrows", near.len());
            for (at, along, radius, _) in near {
              let (at, along) = (local(&at), site.inverse_transform_vector(&along));
              // Farther off they go round with the planet.
              if at.x.abs() < 1. && at.z.abs() < 20_000. {
                assert!(along.z * on_line > 0.9 && !(-1_700. ..-200.).contains(&at.z), "{marker:?} {at:?} {along:?}");
              } else if (at.x.abs() - 2. * turn).abs() < 1. {
                assert!(along.z * on_line < -0.9, "{marker:?} {at:?} {along:?}");
              }
              // Over the runway, or over its nearest end's height.
              let edge = at.z.clamp(-2_023., 117.);
              let over = height(&(site * at).coords) - height(&(site * Point3::new(0., Airfield::rise(edge), edge)).coords);
              assert!((at.z + 953.).abs() > 4_000. || (radius as f64) < over + 1., "{radius} at {at:?}, leaning {lean:?}");
            }
            assert!((airfield.arrows_from(position + zenith * 30_000.).len() as f64) < 300.);
          }
        }
        // No tighter than the turns are, nor steeper than 4° in the air, or 11° to orbit.
        for w in lines.iter().flat_map(|line| line.windows(3)) {
          let (a, b) = (w[1] - w[0], w[2] - w[1]);
          let up = (w[1] - center).normalize();
          let turned = (a - up * up.dot(&a)).angle(&(b - up * up.dot(&b)));
          assert!(a.norm() / turned.max(1e-9) > 0.9 * turn && up.dot(&b.normalize()).asin().to_degrees().abs() < if marker == Marker::Air { 4. } else { 11.5 } + lean.norm().to_degrees(), "{marker:?} {w:?}");
        }

        // It goes over a mountain on the way, and a loop with one where it leaves the line
        // is left out, and the other isn't.
        let across = |up: Vector3<f64>| (0.2..0.22).contains(&up.z);
        let mountain = |up: Vector3<f64>| radius + if across(up) { 850. } else { -200. };
        let over = Airfield::ways(site, marker, radius + 16_500., mountain);
        assert!(over[0].iter().any(|p| across((p - center).normalize())), "{marker:?} leaning {lean:?}: cut short");
        for p in over.iter().flatten().filter(|p| local(p).coords.norm() > 4_000.) {
          assert!(radius + height(p) > mountain((p - center).normalize()) + 45., "{marker:?} leaning {lean:?}: {} m up", height(p));
        }
        let join = lines[1][0] - center;
        let beside = |up: Vector3<f64>| radius + if up.x < -0.01 && (up - join.normalize()).norm() < turn / radius { 6_000. } else { -200. };
        let left = Airfield::ways(site, marker, radius + 16_500., beside);
        assert!(left.len() == 2 && local(&left[1][left[1].len() / 2]).x > 0., "{marker:?}: only the right loop's left");
      }
    }
  }
}
