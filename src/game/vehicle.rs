//! The car: its model, and how it drives. See [`Vehicle`].

use nalgebra::{vector, Isometry3, Matrix3, Point3, Similarity3, Translation3, UnitQuaternion, Vector3};
use rapier3d::{
  dynamics::{MassProperties, RigidBodyBuilder},
  geometry::{Collider, ColliderBuilder, Group as CollisionGroup, InteractionGroups, SharedShape},
};
use serde::{Deserialize, Serialize};
use wasm_bindgen::JsValue;

use super::flight::SEA_AIR;
use crate::game::{Environment, Gravity};
use crate::input::InputState;
use crate::lights::{Beam, Lamp};
use crate::renderer::{Color, Mesh, Model, Part, Renderer};
use crate::scene::{Group, Scene};
use crate::world::Planet;

/// Color (sRGB) of the car's body: any at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "SavedPaint")]
pub struct Paint(pub [u8; 3]);

impl Default for Paint {
  fn default() -> Self {
    Self::ALL[3].1
  }
}

impl Paint {
  /// The ready-made ones, by name.
  pub const ALL: [(&'static str, Self); 5] = [
    ("Boost Blue", Self([0, 112, 200])),
    ("Red", Self([120, 10, 16])),
    ("Black", Self([12, 13, 15])),
    ("White", Self([240, 240, 236])),
    ("Orange", Self([232, 88, 10])),
  ];

  /// As linear light, which the renderer multiplies the model's color by.
  fn linear(self) -> [f32; 3] {
    self.0.map(|c| {
      let c = c as f32 / 255.;
      if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    })
  }
}

/// A [`Paint`] as saved: its color, or in older saves the name of one of two.
#[derive(Deserialize)]
#[serde(untagged)]
enum SavedPaint {
  Color([u8; 3]),
  Name(String),
}

impl From<SavedPaint> for Paint {
  fn from(saved: SavedPaint) -> Self {
    match saved {
      SavedPaint::Color(color) => Self(color),
      SavedPaint::Name(name) => Self::ALL.iter().find(|(known, _)| *known == name).map_or_else(Self::default, |(_, paint)| *paint),
    }
  }
}

/// A car on four sprung wheels.
///
/// Each wheel feels for the ground with a ray, holds its corner up with a
/// spring and damper, and pushes along the ground through its tyre with at most
/// [`Self::GRIP`] times the load on it. Leaning into turns, diving under the
/// brakes, sliding and leaving the ground over a crest all follow from that.
///
/// It's electric: what the motor puts into the wheels comes out of the battery,
/// and slowing down puts some back.
///
/// Rapier moves the body and keeps it out of the player and the shuttle; the
/// terrain is felt with rays only, as the shuttle does. Everything here is per
/// kilogram of car, so accelerations stand in for forces.
#[derive(Default)]
pub struct Vehicle {
  /// The car while it isn't in the scene: stowed in the shuttle.
  parked: Option<Group>,
  paint: Paint,
  /// Angle (rad) of the front wheels, positive to the right.
  steer: f64,
  wheels: [Wheel; 4],
  /// Driven since it last stood: left now, it rolls on. One put down with nobody
  /// in it has its brakes on, or it would roll off a slope.
  pub adrift: bool,
  /// Whether the shuttle's charging it ([`Self::charge`]).
  plugged: bool,
  /// Energy (J/kg) used of [`Self::BATTERY`].
  used: f64,
  /// Share of [`Self::POWER`] going into the wheels, negative while charging
  /// from them, a little smoothed.
  power: f64,
  /// Energy (J/kg) used for each metre over the last while; `None` before
  /// driving off.
  appetite: Option<f64>,
  pub setup: Setup,
}

/// The wheels the motor turns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Wheels {
  Front,
  Rear,
  #[default]
  All,
}

impl Wheels {
  /// Every choice after its label, in the order `H` goes through them.
  pub const ALL: [(&'static str, Self); 3] = [("FWD", Self::Front), ("RWD", Self::Rear), ("AWD", Self::All)];

  /// Whether wheel `i` of [`Vehicle::HUBS`] is one.
  fn turns(self, i: usize) -> bool {
    match self {
      Self::Front => i < 2,
      Self::Rear => i >= 2,
      Self::All => true,
    }
  }

  fn next(self) -> Self {
    match self {
      Self::Front => Self::Rear,
      Self::Rear => Self::All,
      Self::All => Self::Front,
    }
  }
}

/// What the driver sets of how it drives.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Setup {
  pub wheels: Wheels,
  /// Holds the motor back to what the tyres can take.
  pub traction_control: bool,
  /// Letting go slows it with the motor, which charges the battery. Otherwise it
  /// rolls on freely, and only the brakes charge.
  pub regen: bool,
  /// Whether the headlights are on.
  pub lights: bool,
}

impl Default for Setup {
  fn default() -> Self {
    Self { wheels: Wheels::default(), traction_control: true, regen: true, lights: true }
  }
}

/// What the car's panel shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Drive {
  /// Speed (m/s), negative backwards.
  pub speed: f64,
  /// Compass heading clockwise from north (deg, `0..360`).
  pub heading: f64,
  /// Share of the motor's power in use, negative while slowing charges the
  /// battery (`-1..=1`).
  pub power: f64,
  /// Charge left (`0..=1`).
  pub battery: f64,
  /// How far (m) that goes, driven as over the last while.
  pub range: f64,
  pub setup: Setup,
  /// The battery's filling up: from slowing down, or from the shuttle.
  pub charging: bool,
}

/// How one wheel is drawn.
#[derive(Clone, Copy, Default)]
struct Wheel {
  /// Speed (m/s) of its tread, positive forward.
  speed: f64,
  /// How much faster (m/s) that is than the ground under it, the way it's
  /// driven, while it spins.
  spin: f64,
  /// Height (m) of its hub above where it rests under the car's weight.
  lift: f64,
  /// `lift` as drawn, a little behind.
  shown: f64,
  /// How far it has rolled (rad).
  turn: f64,
}

/// Where a wheel, or a point of the body, meets the ground.
struct Contact {
  /// From the car's centre to the ground there (m).
  arm: Vector3<f64>,
  normal: Vector3<f64>,
  /// How far (m) the ground has pushed in: up a wheel's travel, or into the
  /// body (negative while clear of it).
  depth: f64,
}

/// The car's velocity while a step works it out.
struct Motion {
  linear: Vector3<f64>,
  angular: Vector3<f64>,
  /// Inverse of its inertia (per kg) in the world frame.
  ease: Matrix3<f64>,
}

impl Motion {
  /// Velocity (m/s) of the car at `arm` from its centre.
  fn at(&self, arm: &Vector3<f64>) -> Vector3<f64> {
    self.linear + self.angular.cross(arm)
  }

  /// Changes the velocity by a push of `impulse` (m/s) at `arm`.
  fn push(&mut self, arm: &Vector3<f64>, impulse: Vector3<f64>) {
    self.linear += impulse;
    self.angular += self.ease * arm.cross(&impulse);
  }

  /// The push at `arm` along `way` that changes the velocity there by 1 m/s.
  fn weight(&self, arm: &Vector3<f64>, way: &Vector3<f64>) -> f64 {
    let turn = arm.cross(way);
    1. / (1. + turn.dot(&(self.ease * turn)))
  }
}

impl Vehicle {
  /// Id of the car's root physics node, at its centre of mass.
  pub const NODE: &'static str = "vehicle";
  /// Id of the node of the painted part of the body.
  const PAINT_NODE: &'static str = "vehicle_paint";
  /// Materials with some panels facing in, such as the cowl between dashboard
  /// and windshield: one-sided, they'd leave gaps.
  const DOUBLE_SIDED: [&'static str; 2] = ["Trim", "RedSeats"];
  /// The model's material for the paint: white, for [`Paint`] to color.
  const PAINT_MATERIAL: &'static str = "Paint";
  /// Roughness of the paint, in place of the model's 0.3, which smears the sun's
  /// highlight over the whole hood. Lacquered, but not quite a mirror.
  const PAINT_ROUGHNESS: f32 = 0.12;
  /// Path to the glTF model: nose along −Z, standing on the origin at its real
  /// size. Each hub has a node for the wheel and one for its brake, which steers
  /// with it but doesn't turn ([`Self::STILL`]). Credited in `gltf/README.md`.
  const MODEL: &'static str = "gltf/Civic.glb";
  /// How the names of the nodes that don't turn with their wheel start.
  const STILL: &'static str = "brake";
  /// How those of its steering wheel start, which turns with the steering.
  const STEERED: &'static str = "steer";
  const STEERING_NODE: &'static str = "vehicle_steering";
  /// Middle of the steering wheel (m), as [`Self::HUBS`], and how far (rad) its
  /// column tilts down toward the front.
  const STEERING_WHEEL: [f64; 3] = Self::scaled([[-0.365, 0.8637, -0.4138]])[0];
  const COLUMN: f64 = 0.3475;
  /// How much bigger than life it is. The player is 2 m tall, a fifth more than
  /// most people, and a car of its real size looks like a toy beside them.
  const SCALE: f64 = 1.2;
  /// Height (m) of the centre of mass above the ground: low enough that on the
  /// level its tyres slide before it tips over, but not across a steep slope or
  /// when something trips it.
  pub const HEIGHT: f64 = 0.66 * Self::SCALE;
  /// Distance (m) from the middle of the car to its ends.
  pub const REACH: f64 = 2.3 * Self::SCALE;

  /// Hubs (m) on the ground at rest, `[front left, front right, rear left,
  /// rear right]`, from the ground under the middle of the car.
  const HUBS: [[f64; 3]; 4] =
    Self::scaled([[-0.795, 0.3235, -1.367], [0.795, 0.3235, -1.367], [-0.795, 0.3235, 1.367], [0.795, 0.3235, 1.367]]);
  const WHEEL_RADIUS: f64 = 0.3235 * Self::SCALE;
  /// Distance (m) between the axles.
  const WHEELBASE: f64 = 2.734 * Self::SCALE;
  /// Points of the body that catch the ground, as [`Self::HUBS`]. Those at the
  /// ends are higher than the bumpers: the ground is much rougher than a road.
  const CORNERS: [[f64; 3]; 10] = Self::scaled([
    [-0.75, 0.45, -2.15], [0.75, 0.45, -2.15], [-0.75, 0.45, 2.15], [0.75, 0.45, 2.15],
    [-0.8, 0.18, 0.], [0.8, 0.18, 0.],
    [-0.6, 1.38, -0.2], [0.6, 1.38, -0.2], [-0.6, 1.38, 1.1], [0.6, 1.38, 1.1],
  ]);

  /// Where the middle of a driver is (m, from the ground under the middle of the
  /// car) for the character's `Driving` clip to have its hips in the seat, its
  /// hands on the steering wheel and its feet on the floor. The clip is made to
  /// fit just this car.
  const DRIVER: [f64; 3] = [-0.44, 0.98, -0.225];

  /// Mass (kg) when bumping into things: little enough not to shove the parked
  /// shuttle (500 kg) about. Driving doesn't depend on it.
  const MASS: f64 = 100.;
  /// Moments of inertia (m², per kg) for pitch, yaw and roll: a box as big as
  /// the car.
  const INERTIA: [f64; 3] = [
    1.91 * Self::SCALE * Self::SCALE,
    2.05 * Self::SCALE * Self::SCALE,
    0.46 * Self::SCALE * Self::SCALE,
  ];

  /// How fast (rad/s) it bobs on its springs: 2.2 times a second, sinking
  /// 13 cm under its weight in this planet's gravity.
  const BOB: f64 = 13.8;
  /// Share of critical damping: it settles after about one bob.
  const DAMPING: f64 = 0.45;
  /// Farthest (m) a wheel is pushed up before the body itself is hit.
  const TRAVEL: f64 = 0.12;
  /// Greatest push along the ground of a tyre, for the load on it.
  const GRIP: f64 = 1.;
  /// Steepness of the ground (rad) from which it's loose under the tyres, and at
  /// which they have only [`Self::LOOSE_GRIP`] of their grip.
  const LOOSE: (f64, f64) = (0.61, 0.87);
  const LOOSE_GRIP: f64 = 0.55;
  /// The same as [`Self::GRIP`] of a tyre that spins.
  const SPINNING_GRIP: f64 = 0.75;
  /// Share of the car's mass that a driven wheel, with its part of the motor,
  /// is as hard to get spinning as.
  const SPINNING_MASS: f64 = 0.04;
  /// Friction of the body scraping along the ground.
  const SCRAPE: f64 = 0.4;

  /// Pull (m/s²) from standing: enough for a 30° slope.
  const PULL: f64 = 14.;
  /// Motor power (W/kg), which limits the pull above 18 m/s: 300 kW, about as
  /// fast as a battery of 20 kWh can be emptied. There's no top speed but where
  /// [`Self::DRAG`] and [`Self::ROLLING`] take all of it.
  const POWER: f64 = 250.;
  /// Top speed (m/s) in reverse.
  const REVERSE_SPEED: f64 = 10.;
  /// Slowing (m/s²) by the brakes, if the tyres hold.
  const BRAKES: f64 = 22.;
  /// Rolling resistance for the weight on the wheels: that of tyres on grass and
  /// earth, several times a road's.
  const ROLLING: f64 = 0.05;
  /// Slowing (m/s²) by it, with nothing pressed.
  const COASTING: f64 = Self::ROLLING * Gravity::SURFACE_G;
  /// The same with the motor's help, up to [`Self::RECOVERY_POWER`]: felt, but gentle.
  const REGEN: f64 = 2.5;
  /// Air drag (1/m) in sea-level air, the same as the shuttle's in: a drag
  /// coefficient of 0.28 on 2.2 m² of front, before [`Self::SCALE`].
  const DRAG: f64 = 0.5 * SEA_AIR * 0.28 * 2.2 * Self::SCALE * Self::SCALE / Self::KERB_MASS;
  /// The same in water, for what [`Environment`] makes of its density: a car isn't
  /// slippery there, and manages about 50 km/h.
  const WATER_DRAG: f64 = 0.0035;

  /// Mass (kg) the battery's size goes by, and that it adds to the shuttle's when
  /// it's aboard: a small electric car's.
  pub const KERB_MASS: f64 = 1200.;
  /// Energy (J/kg) in a full battery: 20 kWh, small so that the shuttle's never
  /// far from mind. Flat out it lasts under 3 minutes; at 70 km/h, about 37 km.
  const BATTERY: f64 = 20. * 3.6e6 / Self::KERB_MASS;
  /// Share of the battery's energy that reaches the wheels.
  const EFFICIENCY: f64 = 0.9;
  /// Share of the energy taken out by slowing that gets back into the battery.
  const RECOVERY: f64 = 0.4;
  /// Most power (W/kg) the motor takes in when slowing (60 kW): the brake
  /// pads do the rest.
  const RECOVERY_POWER: f64 = 50.;
  /// Share of the battery the shuttle charges each second.
  const CHARGING: f64 = 0.02;
  /// Distance (m) over which the range forgets how it was driven.
  const MEMORY: f64 = 500.;

  /// Farthest (rad) the front wheels turn, at low speed.
  const STEER: f64 = 0.6;
  /// Sideways acceleration (m/s²) that full steering asks for at speed: well
  /// within [`Self::GRIP`], to leave some for the brakes.
  const CORNERING: f64 = 13.;
  /// How fast (rad/s) the handbrake lets it turn before holding it back, for a
  /// half turn in about two seconds, and the rate (1/s) at which it does.
  const SPIN: f64 = 1.3;
  const SPIN_RATE: f64 = 10.;
  /// How fast (rad/s) a front wheel steered into the ground rolls it off its
  /// side, and the rate (1/s) at which it gets there: enough to lift its weight.
  const TIP: f64 = 1.6;
  const TIP_RATE: f64 = 25.;
  /// Rate (1/s) at which the wheels turn to where they're steered.
  const STEER_RATE: f64 = 7.;

  /// `points` of the model in the game's size.
  const fn scaled<const N: usize>(mut points: [[f64; 3]; N]) -> [[f64; 3]; N] {
    let mut i = 0;
    while i < 3 * N {
      points[i / 3][i % 3] *= Self::SCALE;
      i += 1;
    }
    points
  }

  /// The car whose `group` ([`Self::group`]) is still to be put in the scene;
  /// with `None` there never is one.
  pub fn new(group: Option<Group>) -> Self {
    Self { parked: group, ..Self::default() }
  }

  /// Paints it in `paint` from now on.
  pub fn wear(&mut self, scene: &mut Scene, paint: Paint) {
    self.paint = paint;
    Self::paint_model(scene, paint);
  }

  /// Colors the car's model in `scene`, if it's there: the renderer multiplies
  /// its white paint by `paint`.
  pub fn paint_model(scene: &mut Scene, paint: Paint) {
    if let Some(mesh) = scene.get_mesh_mut(Self::PAINT_NODE) {
      let [r, g, b] = paint.linear();
      mesh.color = Color::rgb(r, g, b);
    }
  }

  /// The paint it's in.
  pub fn paint(&self) -> Paint {
    self.paint
  }

  /// Loads the model into a group for the scene.
  ///
  /// # Errors
  /// If the model is missing or can't be read or uploaded.
  pub async fn group(renderer: &Renderer) -> Result<Group, JsValue> {
    let bytes = Renderer::fetch_bytes(Self::MODEL).await?;
    let Model { parts, .. } = Model::from_gltf(&bytes).map_err(|e| JsValue::from_str(&e.to_string()))?;
    let mut group = Self::bare_group();
    let at_hubs = |name: fn(usize) -> String| -> Vec<Group> {
      (0..4).map(|i| Group::new(name(i)).with_transform(Self::wheel_pose(i, 0., 0., 0.))).collect()
    };
    let (mut wheels, mut brakes) = (at_hubs(Self::wheel_node), at_hubs(Self::brake_node));
    let mut body = Group::new("vehicle_body").with_transform(Similarity3::from_parts(
      Translation3::new(0., -Self::HEIGHT, 0.),
      UnitQuaternion::identity(),
      Self::SCALE,
    ));
    let mut steering = Group::new(Self::STEERING_NODE).with_transform(Self::steering_pose(0.));
    for (i, mut part) in parts.into_iter().enumerate() {
      part.material.double_sided |= Self::DOUBLE_SIDED.contains(&part.material_name.as_str());
      let painted = part.material_name == Self::PAINT_MATERIAL;
      if painted {
        part.material.roughness = Self::PAINT_ROUGHNESS;
      }
      let mesh = Mesh::new(renderer, &part.geometry, &part.material).await?;
      let name = if painted { Self::PAINT_NODE.to_owned() } else { format!("vehicle_{i}") };
      let node = Group::new(name).with_mesh(mesh);
      match Self::wheel_of(&part) {
        Some((wheel, true)) => wheels[wheel].add_child(node),
        Some((wheel, false)) => brakes[wheel].add_child(node),
        None if part.name.starts_with(Self::STEERED) => steering.add_child(node),
        None => body.add_child(node.with_transform(part.transform)),
      };
    }
    group.add_child(body);
    group.add_child(steering);
    for hub in wheels.into_iter().chain(brakes) {
      group.add_child(hub);
    }
    Ok(group)
  }

  /// Where the player sits, in [`Self::NODE`].
  pub fn seat() -> Similarity3<f64> {
    let at = Vector3::from(Self::DRIVER) - Vector3::y() * Self::HEIGHT;
    Similarity3::from_parts(at.into(), UnitQuaternion::identity(), 1.)
  }

  /// The car without its looks.
  pub(crate) fn bare_group() -> Group {
    let [x, y, z] = Self::INERTIA.map(|i| i * Self::MASS);
    let body = RigidBodyBuilder::dynamic()
      .sleeping(false)
      .linear_damping(0.)
      .additional_mass_properties(MassProperties::new(Point3::origin(), Self::MASS, vector![x, y, z]))
      .build();
    let group = Group::new(Self::NODE).with_body(body).with_collider(Self::collider());
    Self::headlights().into_iter().fold(group, Group::with_child)
  }

  /// The headlights: wide ovals that turn out a little to either side and down to the
  /// road.
  fn headlights() -> [Group; 2] {
    const AT: [f64; 3] = Vehicle::scaled([[0.72, 0.68, -2.15]])[0];
    const OUT: f64 = 0.12;
    const DOWN: f64 = 0.06;
    let [x, y, z] = AT;
    [-1., 1.].map(|side: f64| {
      let toward = Vector3::new(side * OUT, -DOWN, -1.);
      let lamp = Lamp::new(Color::rgb(1., 0.97, 0.9), (0.35, 25.), 110., Beam::Oval([0.62, 0.2]));
      let turn = UnitQuaternion::face_towards(&-toward, &Vector3::y());
      Group::new(Self::headlight_node((side > 0.) as usize))
        .with_transform(Similarity3::from_parts(Translation3::new(side * x, y - Self::HEIGHT, z), turn, 1.))
        .with_light(lamp)
    })
  }

  fn headlight_node(i: usize) -> String {
    format!("vehicle_headlight_{i}")
  }

  /// The lower body and the cabin. Terrain is left to [`Self::step`].
  fn collider() -> Collider {
    let cabin = [(-0.85, 0.9, -1.3), (-0.85, 0.9, 2.2), (-0.62, 1.4, -0.25), (-0.62, 1.4, 1.4), (-0.7, 1.05, 2.2)];
    let cabin: Vec<_> = cabin.iter().flat_map(|&(x, y, z)| [x, -x].map(|x| Point3::new(x, y, z) * Self::SCALE - Vector3::y() * Self::HEIGHT)).collect();
    let mut shapes = vec![(
      Isometry3::translation(0., 0.55 * Self::SCALE - Self::HEIGHT, 0.),
      SharedShape::cuboid(0.9 * Self::SCALE, 0.35 * Self::SCALE, 2.2 * Self::SCALE),
    )];
    shapes.extend(SharedShape::convex_hull(&cabin).map(|cabin| (Isometry3::identity(), cabin)));
    ColliderBuilder::compound(shapes)
      .density(0.)
      .friction(0.3)
      .collision_groups(InteractionGroups::new(CollisionGroup::ALL, !Planet::COLLISION_GROUP))
      .build()
  }

  fn wheel_node(i: usize) -> String {
    format!("vehicle_wheel_{i}")
  }

  fn brake_node(i: usize) -> String {
    format!("vehicle_brake_{i}")
  }

  /// Which of [`Self::HUBS`] a part of the model is at, and whether it turns
  /// with the wheel; `None` for the body's, all at the origin.
  fn wheel_of(part: &Part) -> Option<(usize, bool)> {
    let at = part.transform.isometry.translation.vector.cast::<f64>() * Self::SCALE;
    let hub = Self::HUBS.iter().position(|hub| (Vector3::from(*hub) - at).norm() < 0.1)?;
    Some((hub, !part.name.starts_with(Self::STILL)))
  }

  /// Places wheel `i` in the car: `lift` (m) up its travel, steered by `steer`
  /// (rad, to the right) and rolled forward by `turn` (rad).
  fn wheel_pose(i: usize, lift: f64, steer: f64, turn: f64) -> Similarity3<f64> {
    let hub = Vector3::from(Self::HUBS[i]) + Vector3::y() * (lift - Self::HEIGHT);
    let steer = if i < 2 { steer } else { 0. };
    let rotation = UnitQuaternion::from_axis_angle(&Vector3::y_axis(), -steer) * UnitQuaternion::from_axis_angle(&Vector3::x_axis(), -turn);
    Similarity3::from_parts(hub.into(), rotation, Self::SCALE)
  }

  /// Places the steering wheel in the car, turned as far as [`Self::steered`]
  /// says: 60° at most, as far as the driver's arms reach without letting go.
  fn steering_pose(steered: f64) -> Similarity3<f64> {
    let at = Vector3::from(Self::STEERING_WHEEL) - Vector3::y() * Self::HEIGHT;
    let column = nalgebra::Unit::new_normalize(vector![0., -Self::COLUMN.sin(), -Self::COLUMN.cos()]);
    let rotation = UnitQuaternion::from_axis_angle(&column, steered * std::f64::consts::FRAC_PI_3);
    Similarity3::from_parts(at.into(), rotation, Self::SCALE)
  }

  /// How far it's steered, from `-1.0` (left) to `1.0` (right).
  pub fn steered(&self) -> f64 {
    (self.steer / Self::STEER).clamp(-1., 1.)
  }

  /// Charge left in the battery (`0..=1`).
  pub fn battery(&self) -> f64 {
    1. - self.used / Self::BATTERY
  }

  /// Leaves `share` (`0..=1`) in the battery.
  pub fn set_battery(&mut self, share: f64) {
    self.used = (1. - share.clamp(0., 1.)) * Self::BATTERY;
  }

  /// What its panel shows, with the planet's north pole toward `north`; `None`
  /// if it's not in `scene`.
  pub fn read(&self, scene: &Scene, gravity: &Gravity, north: Vector3<f64>) -> Option<Drive> {
    /// Energy (J/kg) for a metre at about 70 km/h, till it knows better.
    const TYPICAL: f64 = 1.6;
    /// Least it counts on, however far it has rolled downhill.
    const LEAST: f64 = 0.5;
    let body = scene.get_body(Self::NODE)?;
    let up = gravity.up(*body.translation());
    let nose = body.rotation() * -Vector3::z();
    let east = north.cross(&up);
    let heading = nose.dot(&east).atan2(nose.dot(&up.cross(&east))).to_degrees().rem_euclid(360.);
    Some(Drive {
      speed: body.linvel().dot(&nose),
      heading,
      power: self.power,
      battery: self.battery(),
      range: (Self::BATTERY - self.used) / self.appetite.unwrap_or(TYPICAL).max(LEAST),
      setup: self.setup,
      charging: self.used > 0. && (self.power < -0.01 || self.plugged),
    })
  }

  /// Charges it for `dt` (s) if the shuttle's `near`: the only place it can be,
  /// but for what slowing down gives back.
  pub fn charge(&mut self, near: bool, dt: f64) {
    self.plugged = near;
    if near {
      self.used = (self.used - Self::CHARGING * Self::BATTERY * dt).max(0.);
    }
  }

  /// Uses or puts back the energy for `power` (W/kg) at the wheels over `dt`
  /// (s), having gone `distance` (m).
  fn spend(&mut self, power: f64, distance: f64, dt: f64) {
    let share = (power / Self::POWER).clamp(-Self::RECOVERY_POWER / Self::POWER, 1.);
    self.power += (share - self.power) * (1. - (-10. * dt).exp());
    let taken = share * Self::POWER * dt * if share > 0. { 1. / Self::EFFICIENCY } else { Self::RECOVERY };
    self.used = (self.used + taken).clamp(0., Self::BATTERY);
    if distance > 1e-3 {
      let last = self.appetite.unwrap_or(1.6);
      self.appetite = Some(last + (taken / distance - last) * (1. - (-distance / Self::MEMORY).exp()));
    }
  }

  /// Puts the car in `scene` at rest at `pose`, or moves it there. Does nothing
  /// without a model.
  pub fn place(&mut self, scene: &mut Scene, pose: Isometry3<f64>) {
    self.adrift = false;
    if let Some(group) = self.parked.take() {
      let _ = scene.add_group(group);
    }
    if let Some(body) = scene.get_body_mut(Self::NODE) {
      body.set_position(pose, true);
      body.set_linvel(Vector3::zeros(), true);
      body.set_angvel(Vector3::zeros(), true);
    }
    self.steer = 0.;
    self.wheels = Default::default();
  }

  /// Takes the car out of `scene`, till [`Self::place`] puts it back.
  pub fn stow(&mut self, scene: &mut Scene) {
    if let Some(group) = scene.take_group(Self::NODE) {
      self.parked = Some(group);
    }
  }

  /// Whether it's stowed; never without a model.
  pub fn stowed(&self) -> bool {
    self.parked.is_some()
  }

  /// Where the wheels touch the ground, from the car's centre.
  pub fn soles() -> [Vector3<f64>; 4] {
    Self::HUBS.map(|[x, _, z]| vector![x, -Self::HEIGHT, z])
  }

  /// Whether it's lying on its side or its roof.
  pub fn overturned(scene: &Scene, gravity: &Gravity) -> bool {
    scene.get_body(Self::NODE).is_some_and(|body| (body.rotation() * Vector3::y()).dot(&gravity.up(*body.translation())) <= 0.5)
  }

  /// The way to steer to push it back onto its wheels when it's lying on its
  /// side, `1.` for right: toward the ground. `None` on its wheels, and on
  /// its roof, where they face the sky.
  pub fn tips_back(scene: &Scene, gravity: &Gravity) -> Option<f64> {
    let body = scene.get_body(Self::NODE)?;
    let up = gravity.up(*body.translation());
    let [right, roof] = [Vector3::x(), Vector3::y()].map(|way| (body.rotation() * way).dot(&up));
    // Up to where its own weight takes over.
    ((-0.35..0.65).contains(&roof) && right.abs() > 0.6).then(|| -right.signum())
  }

  /// Whether it's come to rest, neither sliding nor rolling over.
  pub fn at_rest(scene: &Scene) -> bool {
    scene.get_body(Self::NODE).is_some_and(|body| body.linvel().norm() < 0.5 && body.angvel().norm() < 0.5)
  }

  /// Puts it back on its wheels if it's [`Self::overturned`].
  pub fn set_upright(scene: &mut Scene, gravity: &Gravity) {
    let overturned = Self::overturned(scene, gravity);
    let Some(body) = scene.get_body_mut(Self::NODE).filter(|_| overturned) else {
      return;
    };
    let up = gravity.up(*body.translation());
    let nose = body.rotation() * -Vector3::z();
    let ahead = (nose - up * nose.dot(&up)).try_normalize(1e-3).unwrap_or_else(|| up.cross(&Vector3::x()).normalize());
    let pose = Isometry3::from_parts((body.translation() + up * 0.8).into(), UnitQuaternion::face_towards(&-ahead, &up));
    body.set_position(pose, true);
    body.set_angvel(Vector3::zeros(), true);
  }

  /// Pull (m/s²) of the motor at `speed` (m/s) the way it's driving, `back` for
  /// in reverse.
  fn pull(speed: f64, back: bool) -> f64 {
    // Fading out over the last tenth.
    let left = if back { (10. * (1. - speed / Self::REVERSE_SPEED)).clamp(0., 1.) } else { 1. };
    Self::PULL.min(Self::POWER / speed.max(1.)) * left
  }

  /// Finds the ground under each wheel, and where the body touches it (or will
  /// within `dt` at `speed`).
  fn feel(scene: &Scene, pose: &Isometry3<f64>, up: Vector3<f64>, speed: f64, dt: f64) -> ([Option<Contact>; 4], Vec<Contact>) {
    // How far above to look from (m): more than the ground can rise in a step.
    let above = 2. + speed * dt;
    let center = pose.translation.vector;
    let from_ground = |p: &[f64; 3]| pose.rotation * (Vector3::from(*p) - Vector3::y() * Self::HEIGHT);
    let axis = pose.rotation * Vector3::y();
    let upright = axis.dot(&up) > 0.3;
    let wheels = Self::HUBS.map(|hub| {
      let hub = from_ground(&hub);
      // As far down as its spring still pushes.
      let droop = Gravity::SURFACE_G / Self::BOB.powi(2);
      let reach = above + Self::WHEEL_RADIUS + droop;
      let (distance, normal) = scene.cast_ray_to_fixed(Point3::from(center + hub + axis * above), -axis, reach).filter(|_| upright)?;
      let below = distance - above;
      Some(Contact { arm: hub - axis * below, normal, depth: Self::WHEEL_RADIUS - below })
    });
    let body = Self::CORNERS.iter().filter_map(|corner| {
      let arm = from_ground(corner);
      let (distance, normal) = scene.cast_ray_to_fixed(Point3::from(center + arm + up * above), -up, above + speed * dt + 0.1)?;
      Some(Contact { arm, normal, depth: (above - distance) * normal.dot(&up) })
    });
    (wheels, body.collect())
  }

  /// Drives it on by `dt` (s) as `input` says; with `None` nobody's in it: it
  /// rolls on till it stands, then its brakes hold it. Returns `None` if it's not in `scene`.
  pub fn step(&mut self, scene: &mut Scene, gravity: &Gravity, environment: &Environment, input: Option<&InputState>, dt: f64) -> Option<()> {
    /// Share of a dent undone each step, and the fastest (m/s) it's pushed out.
    const LIFT: (f64, f64) = (0.2, 4.);
    /// Speed (m/s) below which it counts as standing.
    const STANDING: f64 = 0.5;
    let body = scene.get_body(Self::NODE)?;
    let pose = *body.position();
    let turn = pose.rotation.to_rotation_matrix();
    let ease = turn.matrix() * Matrix3::from_diagonal(&Vector3::from(Self::INERTIA).map(|i| 1. / i)) * turn.matrix().transpose();
    let mut motion = Motion { linear: *body.linvel(), angular: *body.angvel(), ease };
    let center = pose.translation.vector;
    let up = gravity.up(center);
    let (nose, axis) = (pose.rotation * -Vector3::z(), pose.rotation * Vector3::y());
    let forward = motion.linear.dot(&nose);
    let (wheels, scrapes) = Self::feel(scene, &pose, up, motion.linear.norm(), dt);

    if input.is_some_and(|input| input.just_pressed("KeyH")) {
      self.setup.wheels = self.setup.wheels.next();
    }
    if input.is_some_and(|input| input.just_pressed("KeyT")) {
      self.setup.traction_control = !self.setup.traction_control;
    }
    if input.is_some_and(|input| input.just_pressed("KeyC")) {
      self.setup.regen = !self.setup.regen;
    }
    if input.is_some_and(|input| input.just_pressed("KeyK")) {
      self.setup.lights = !self.setup.lights;
    }
    let held = |key| input.is_some_and(|input| input.is_held(key));
    let axis_of = |plus, minus| held(plus) as i8 as f64 - held(minus) as i8 as f64;
    let (go, side) = (axis_of("KeyW", "KeyS"), axis_of("KeyD", "KeyA"));
    // The other way than it's rolling is the brakes, till it stands.
    let against = go * forward < 0. && forward.abs() > STANDING;
    // The handbrake locks the back wheels and takes the motor off; the front
    // ones roll on, and steer.
    let handbrake = held("Space");
    let go = if handbrake && !against { 0. } else { go };
    let locked = |i: usize| handbrake && i >= 2;
    self.adrift &= input.is_some() || forward.abs() >= STANDING;
    let braking = input.is_none() && !self.adrift || against || go == 0. && forward.abs() < STANDING;
    let charged = if self.used < Self::BATTERY { 1. } else { 0. };
    let coasting = !braking && go == 0. && (handbrake || !self.setup.regen || input.is_none());
    let slowing = if braking {
      Self::BRAKES
    } else if coasting {
      Self::COASTING
    } else if go == 0. {
      Self::REGEN.min(Self::COASTING + Self::RECOVERY_POWER / forward.abs().max(1.))
    } else {
      0.
    };
    let most = Self::STEER.min((Self::WHEELBASE * Self::CORNERING / forward.powi(2).max(1e-3)).atan());
    // That's from the way it's going: in a slide the front wheels can turn that
    // much further into it, to catch it.
    let slide = if forward > STANDING { -motion.linear.dot(&nose.cross(&axis)).atan2(forward) } else { 0. };
    let most = (most - (side * slide).min(0.)).min(Self::STEER);
    // Let go in a handbrake turn, they swing into the slide by themselves, which
    // catches it; held straight, they'd push the nose on round.
    let steer = if handbrake && side == 0. { -slide.clamp(-Self::STEER, Self::STEER) } else { side * most };
    self.steer += (steer - self.steer) * (1. - (-Self::STEER_RATE * dt).exp());

    let density = environment.density(gravity, center);
    let drag = if density > environment.air_density { Self::WATER_DRAG } else { Self::DRAG };
    motion.linear += (gravity.accel(center) - motion.linear * (drag * density * motion.linear.norm())) * dt;
    // The same air stops it spinning for ever.
    motion.angular *= (-0.3 * density * dt).exp();
    if handbrake {
      // With the tail loose nothing else stops the front tyres from winding it up.
      let yaw = motion.angular.dot(&axis);
      let over = yaw - yaw.clamp(-Self::SPIN, Self::SPIN);
      motion.angular -= axis * (over * (1. - (-Self::SPIN_RATE * dt).exp()));
    }

    // On its side, the front wheel down there levers it up as it's steered into
    // the ground.
    let lying = scrapes.iter().any(|c| c.depth > -0.05) && Self::tips_back(scene, gravity) == Some(side);
    if lying {
      let over = Self::TIP * nose.dot(&axis.cross(&up)).signum();
      motion.angular += nose * ((over - motion.angular.dot(&nose)) * (1. - (-Self::TIP_RATE * dt).exp()));
    }

    // Springs first: the tyres' grip follows from the load on them.
    let mut loads = [0.; 4];
    let mut firm = [1.; 4];
    for (i, contact) in wheels.iter().enumerate() {
      let Some(Contact { arm, normal, depth }) = contact else {
        continue;
      };
      // Share of the weight on it: more at the back, the axle nearer the middle.
      let share = (1. - Self::HUBS[i][2].abs() / Self::WHEELBASE) / 2.;
      let closing = -motion.at(arm).dot(normal);
      let spring = Gravity::SURFACE_G + Self::BOB.powi(2) * depth + 2. * Self::DAMPING * Self::BOB * closing;
      loads[i] = (share * spring * dt).max(0.);
      let (from, to) = Self::LOOSE;
      let loose = ((normal.angle(&up) - from) / (to - from)).clamp(0., 1.);
      firm[i] = 1. - (1. - Self::LOOSE_GRIP) * loose;
    }
    for (contact, load) in wheels.iter().zip(loads) {
      if let Some(Contact { arm, normal, .. }) = contact {
        motion.push(arm, normal * load);
      }
    }
    // Coasting and braking, it's in how fast they slow.
    if slowing == 0. && forward.abs() > STANDING {
      motion.linear -= nose * (forward.signum() * Self::ROLLING * loads.iter().sum::<f64>());
    }
    // Then what mustn't go into the ground: the body, and wheels at the end of
    // their travel. Each can push another in: a few rounds settle it.
    for _ in 0..4 {
      let hard = wheels.iter().flatten().filter(|c| c.depth > Self::TRAVEL).map(|c| (c, c.depth - Self::TRAVEL, 0.));
      for (Contact { arm, normal, .. }, depth, friction) in hard.chain(scrapes.iter().map(|c| (c, c.depth, Self::SCRAPE))) {
        let least = if depth > 0. { (depth * LIFT.0 / dt).min(LIFT.1) } else { depth / dt };
        let push = (least - motion.at(arm).dot(normal)) * motion.weight(arm, normal);
        if push <= 0. {
          continue;
        }
        motion.push(arm, normal * push);
        let velocity = motion.at(arm);
        let along = velocity - normal * velocity.dot(normal);
        if let Some(way) = along.try_normalize(1e-6) {
          motion.push(arm, -way * (along.norm() * motion.weight(arm, &way)).min(friction * push));
        }
      }
    }

    // The tyres last, so that a parked car ends each step standing still.
    let touching = wheels.iter().flatten().count().max(1) as f64;
    // The motor's pull goes to the driven wheels on the ground.
    let driven: Vec<bool> = wheels.iter().enumerate().map(|(i, c)| c.is_some() && self.setup.wheels.turns(i)).collect();
    let driving = driven.iter().filter(|&&d| d).count().max(1) as f64;
    // A spinning wheel turns faster than the car goes, so the motor's power gives
    // it less pull.
    let pulls: [f64; 4] =
      std::array::from_fn(|i| if driven[i] { charged * Self::pull(forward * go + self.wheels[i].spin, go < 0.) * dt / driving } else { 0. });
    let steered = UnitQuaternion::from_axis_angle(&nalgebra::Unit::new_normalize(axis), -self.steer) * nose;
    let tyres: Vec<_> = wheels
      .iter()
      .enumerate()
      .filter_map(|(i, contact)| {
        let Contact { arm, normal, .. } = contact.as_ref()?;
        let ahead = if i < 2 { steered } else { nose };
        let ahead = (ahead - normal * ahead.dot(normal)).try_normalize(1e-3)?;
        Some((i, arm, ahead, ahead.cross(normal)))
      })
      .collect();
    let mut pushed = [(0., 0.); 4];
    let mut power = 0.;
    for round in 0..8 {
      for &(i, arm, ahead, across) in &tyres {
        let velocity = motion.at(arm);
        let (along, sideways) = pushed[i];
        // The motor pushes by the same amount whatever the speed; the brakes
        // by as much as it takes to stop, up to their strength.
        let mut to_along = if slowing > 0. {
          let most = if locked(i) { f64::MAX } else { slowing * dt / touching };
          (along - velocity.dot(&ahead) * motion.weight(arm, &ahead)).clamp(-most, most)
        } else {
          go * pulls[i]
        };
        let weight = motion.weight(arm, &across);
        let mut to_sideways = sideways - velocity.dot(&across) * weight;
        // A locked tyre slides whichever way the car goes, and spends its grip
        // against that: hardly any is left to hold the tail in line.
        let sliding = locked(i) && motion.linear.norm() > STANDING;
        let grip = firm[i] * loads[i] * if sliding { Self::SPINNING_GRIP } else { Self::GRIP };
        let spin = self.wheels[i].spin;
        if slowing == 0. && self.setup.traction_control {
          // Steering first: the motor gets the grip that leaves.
          to_sideways = to_sideways.clamp(-grip, grip);
          let left = (grip.powi(2) - to_sideways.powi(2)).max(0.).sqrt();
          to_along = to_along.clamp(-left, left);
        } else if slowing == 0. && spin > 0. {
          // It rubs against the way its tread slides over the ground: the
          // faster it spins, the less of that is sideways.
          let slide = to_sideways / weight;
          let rub = Self::SPINNING_GRIP * firm[i] * loads[i] / spin.hypot(slide);
          to_along = go * rub * spin;
          to_sideways = to_sideways.clamp(-rub * slide.abs(), rub * slide.abs());
        } else {
          let share = grip / to_along.hypot(to_sideways).max(1e-9);
          if share < 1. {
            (to_along, to_sideways) = (to_along * share, to_sideways * share);
          }
        }
        motion.push(arm, ahead * (to_along - along) + across * (to_sideways - sideways));
        pushed[i] = (to_along, to_sideways);
        if round == 7 {
          let wheel = &mut self.wheels[i];
          let ground = velocity.dot(&ahead);
          wheel.speed = if locked(i) { 0. } else { ground + go * wheel.spin };
          if locked(i) {
            wheel.spin = 0.;
          } else if slowing > 0. || self.setup.traction_control {
            power += to_along * ground / dt;
            wheel.spin = 0.;
          } else {
            power += go * pulls[i] * wheel.speed / dt;
            // What of the pull the ground doesn't take spins it up.
            wheel.spin = (wheel.spin + (pulls[i] - go * to_along) / Self::SPINNING_MASS).max(0.);
          }
        }
      }
    }
    for (wheel, contact) in self.wheels.iter_mut().zip(&wheels) {
      let droop = -Gravity::SURFACE_G / Self::BOB.powi(2);
      if contact.is_none() {
        wheel.spin = 0.;
      }
      wheel.lift = contact.as_ref().map_or(droop, |c| c.depth.clamp(droop, Self::TRAVEL));
    }
    // Rolling resistance charges nothing.
    let power = if coasting { 0. } else { power };
    self.spend(power, motion.linear.norm() * dt, dt);

    let body = scene.get_body_mut(Self::NODE)?;
    body.set_linvel(motion.linear, true);
    body.set_angvel(motion.angular, true);
    Some(())
  }

  /// Rolls, steers and lifts the wheels as they are now, `dt` (s) after the
  /// last frame.
  pub fn animate(&mut self, scene: &mut Scene, dt: f64) {
    scene.set_local_transform(Self::STEERING_NODE, Self::steering_pose(self.steered()));
    for i in 0..2 {
      scene.switch_lamp(&Self::headlight_node(i), self.setup.lights);
    }
    for (i, wheel) in self.wheels.iter_mut().enumerate() {
      wheel.turn = (wheel.turn + wheel.speed / Self::WHEEL_RADIUS * dt) % std::f64::consts::TAU;
      wheel.shown += (wheel.lift - wheel.shown) * (1. - (-30. * dt).exp());
      scene.set_local_transform(&Self::wheel_node(i), Self::wheel_pose(i, wheel.shown, self.steer, wheel.turn));
      scene.set_local_transform(&Self::brake_node(i), Self::wheel_pose(i, wheel.shown, self.steer, 0.));
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::input::Event;

  const DT: f64 = 1. / 60.;
  /// Big enough for flat ground to stay level under a car that goes kilometres.
  const PLANET: f64 = 1e8;

  /// A car on ground sloping up ahead of it by `slope` (rad), with how to step it.
  struct Rig {
    scene: Scene,
    car: Vehicle,
    gravity: Gravity,
    input: InputState,
    air: Environment,
  }

  impl Rig {
    fn new(slope: f64) -> Self {
      let mut scene = Scene::new();
      let tilt = UnitQuaternion::from_axis_angle(&Vector3::x_axis(), slope);
      let ground = ColliderBuilder::cuboid(9000., 1., 9000.).collision_groups(InteractionGroups::new(Planet::COLLISION_GROUP, CollisionGroup::ALL)).position(Isometry3::from_parts((tilt * -Vector3::y()).into(), tilt)).build();
      scene.add_group(Group::new("ground").with_collider(ground)).unwrap();
      let mut car = Vehicle::new(Some(Vehicle::bare_group()));
      car.place(&mut scene, Isometry3::from_parts((tilt * Vector3::y() * (Vehicle::HEIGHT + 0.1)).into(), tilt));
      scene.refresh_queries();
      Self { scene, car, gravity: Gravity::new(-Vector3::y() * PLANET, PLANET), input: InputState::default(), air: Environment::default() }
    }

    fn hold(&mut self, keys: &[&str]) -> &mut Self {
      self.input = InputState::default();
      self.input.apply(keys.iter().map(|k| Event::KeyDown(k.to_string())));
      self
    }

    /// Steps `seconds` on, calling `each` after every step.
    fn run(&mut self, seconds: f64, mut each: impl FnMut(&Self)) -> &mut Self {
      for _ in 0..(seconds / DT) as usize {
        self.car.step(&mut self.scene, &self.gravity, &self.air, Some(&self.input), DT).unwrap();
        self.scene.physics();
        each(self);
      }
      self
    }

    /// Holds `keys` until it's all but stopped, then lets go for a moment.
    fn brake(&mut self, keys: &[&str], mut each: impl FnMut(&Self)) {
      self.hold(keys);
      for _ in 0..(10. / DT) as usize {
        if self.speed() < 0.6 {
          break;
        }
        self.run(1.5 * DT, &mut each);
      }
      self.hold(&[]).run(0.5, |_| {});
    }

    fn pose(&self) -> Isometry3<f64> {
      *self.scene.get_body(Vehicle::NODE).unwrap().position()
    }

    fn velocity(&self) -> Vector3<f64> {
      *self.scene.get_body(Vehicle::NODE).unwrap().linvel()
    }

    /// Speed forward (m/s).
    fn speed(&self) -> f64 {
      self.velocity().dot(&(self.pose() * -Vector3::z()))
    }

    fn lean(&self) -> f64 {
      (self.pose() * Vector3::y()).angle(&Vector3::y()).to_degrees()
    }
  }

  #[test]
  fn it_settles_on_its_wheels_and_stands_still_on_a_slope() {
    for slope in [0., 0.3, -0.3, 0.6] {
      let mut drive = Rig::new(slope);
      drive.run(2., |_| {});
      let at = drive.pose().translation.vector;
      let height = at.dot(&(drive.pose() * Vector3::y()));
      assert!((height - Vehicle::HEIGHT).abs() < 0.06, "slope {slope}: {height} m up");
      assert!((drive.lean() - slope.abs().to_degrees()).abs() < 5., "slope {slope}: leans {}°", drive.lean());
      drive.run(5., |_| {});
      let crept = (drive.pose().translation.vector - at).norm();
      assert!(crept < 0.02, "slope {slope}: crept {crept} m");
    }
  }

  #[test]
  fn it_speeds_up_brakes_and_backs_up() {
    let mut drive = Rig::new(0.);
    drive.run(1., |_| {});
    let mut to_100 = 0.;
    drive.hold(&["KeyW"]).run(50., |d| to_100 += if d.speed() < 27.8 { DT } else { 0. });
    // Nothing holds it back but the air and the ground, which take all its power.
    let taken = |v: f64, air: f64| (Vehicle::DRAG * air * v * v + Vehicle::ROLLING * Gravity::SURFACE_G) * v / Vehicle::POWER;
    let top = drive.speed();
    println!("0-100 km/h in {to_100:.1} s, top {:.0} km/h, battery {:.2}", 3.6 * top, drive.car.battery());
    assert!((1.5..5.).contains(&to_100) && (0.97..1.01).contains(&taken(top, 1.)), "{to_100} s, {top} m/s");
    let mut high = Rig::new(0.);
    high.air.air_density = 0.5;
    let fast = high.run(1., |_| {}).hold(&["KeyW"]).run(50., |_| {}).speed();
    println!("in half the air {:.0} km/h", 3.6 * fast);
    assert!(fast > 1.1 * top && (0.95..1.01).contains(&taken(fast, 0.5)), "{fast} m/s");
    let start = drive.pose().translation.vector;
    drive.brake(&["KeyS"], |d| assert!(d.lean() < 12., "nose down {}°", d.lean()));
    let stopped = (drive.pose().translation.vector - start).norm();
    println!("stops in {stopped:.0} m");
    assert!(drive.velocity().norm() < 0.05 && stopped < 170., "{stopped} m, {:?}", drive.velocity());
    drive.hold(&["KeyS"]).run(5., |_| {});
    assert!((-10. ..-8.).contains(&drive.speed()), "back at {} m/s", drive.speed());
  }

  #[test]
  fn driving_drains_the_battery_slowing_puts_some_back_and_the_shuttle_charges_it() {
    let mut drive = Rig::new(0.);
    drive.run(1., |_| {});
    assert_eq!(drive.car.battery(), 1.);
    let mut most = 0f64;
    drive.hold(&["KeyW"]).run(20., |d| most = most.max(d.car.power));
    assert!((0.95..=1.001).contains(&most), "all of its power at most: {most}");
    let (north, gravity) = (Vector3::x(), drive.gravity);
    let reading = drive.car.read(&drive.scene, &gravity, north).unwrap();
    println!("{reading:?}");
    assert!((0.75..=1.).contains(&reading.power) && (5e3..13e3).contains(&reading.range));
    assert!((reading.heading - 270.).abs() < 1., "west, with north to the right: {}", reading.heading);
    let left = drive.car.battery();
    // 20 s of up to 300 kW out of 20 kWh.
    assert!((0.88..0.94).contains(&left), "{left}");
    let mut least = 0f64;
    drive.brake(&["KeyS"], |d| {
      least = least.min(d.car.power);
      assert!(d.car.power > -0.02 || d.car.read(&d.scene, &gravity, north).unwrap().charging);
    });
    let back = drive.car.battery() - left;
    // What it was moving with is 3 kJ/kg of 60.
    assert!((-0.21..-0.1).contains(&least) && back > 0. && back < 0.4 * 3. / 60., "{least}, {back}");
    drive.car.set_battery(0.5);
    drive.hold(&[]).run(5., |_| {});
    assert_eq!(drive.car.battery(), 0.5, "not by standing about");
    assert!(!drive.car.read(&drive.scene, &gravity, north).unwrap().charging);
    drive.car.charge(true, 5.);
    assert!((drive.car.battery() - 0.6).abs() < 1e-9 && drive.car.read(&drive.scene, &gravity, north).unwrap().charging);
    drive.car.charge(false, 5.);
    drive.car.set_battery(0.);
    let empty = drive.car.read(&drive.scene, &gravity, north).unwrap();
    assert!(empty.battery == 0. && empty.range == 0. && !empty.charging);
    drive.hold(&["KeyW"]).run(2., |_| {});
    assert!(drive.speed().abs() < 0.1, "nothing left to drive with: {}", drive.speed());
  }

  #[test]
  fn each_drive_mode_pulls_and_corners_its_own_way() {
    /// Time to 100 km/h, most spin of a wheel, and the most the nose swings off
    /// the way it goes under power in a turn (deg).
    fn drive(wheels: Wheels, traction_control: bool) -> (f64, f64, f64) {
      let mut rig = Rig::new(0.);
      rig.car.setup = Setup { wheels, traction_control, ..Setup::default() };
      rig.run(1., |_| {});
      let (mut time, mut spin, mut swing) = (0., 0f64, 0f64);
      rig.hold(&["KeyW"]).run(8., |r| {
        time += if r.speed() < 100. / 3.6 { DT } else { 0. };
        spin = r.car.wheels.iter().fold(spin, |most, w| most.max(w.spin));
      });
      assert!(time < 6., "{wheels:?} {traction_control}: {time} s");
      let mut turning = Rig::new(0.);
      turning.car.setup = Setup { wheels, traction_control, ..Setup::default() };
      turning.run(1., |_| {}).hold(&["KeyW"]).run(1., |_| {});
      turning.hold(&["KeyW", "KeyD"]).run(3., |r| {
        let nose = r.pose() * -Vector3::z();
        swing = swing.max(r.velocity().angle(&nose).to_degrees());
        assert!(r.lean() < 20., "{wheels:?} {traction_control}: leans {}", r.lean());
      });
      println!("{wheels:?}, TC {traction_control}: {time:.1} s, spin {spin:.1} m/s, swing {swing:.0} deg");
      (time, spin, swing)
    }
    let [front, rear, all] = [Wheels::Front, Wheels::Rear, Wheels::All].map(|wheels| [true, false].map(|tc| drive(wheels, tc)));
    for [held, _] in [front, rear, all] {
      assert!(held.1 == 0. && held.2 < 15., "traction control keeps it in line: {held:?}");
    }
    assert!(front[0].0 > rear[0].0 + 0.2 && rear[0].0 < all[0].0 + 0.3);
    assert!(front[1].1 > 1. && front[1].0 > front[0].0, "spinning is slower");
    assert!(rear[1].2 > rear[0].2 + 10., "the tail steps out");
  }

  #[test]
  fn letting_go_charges_in_regen_only_and_braking_in_both() {
    // Distance (m) and share of the battery gained from 25 m/s, holding `keys`,
    // till it's at walking pace or 20 s are over.
    let slow = |regen: bool, keys: &[&str]| {
      let mut rig = Rig::new(0.);
      rig.car.setup.regen = regen;
      rig.run(0.5, |_| {}).hold(&["KeyW"]).run(2.2, |_| {});
      let (start, left, speed) = (rig.pose().translation.vector, rig.car.battery(), rig.speed());
      rig.hold(keys);
      let mut seconds = 0.;
      while rig.speed() > 1.5 && seconds < 20. {
        rig.run(1.5 * DT, |_| {});
        seconds += DT;
      }
      let (gone, gained) = ((rig.pose().translation.vector - start).norm(), rig.car.battery() - left);
      println!("regen {regen}, {keys:?} from {speed:.0} m/s: {gone:.0} m in {seconds:.1} s, {:+.2}%", 100. * gained);
      (gone, gained)
    };
    let (regen, coast) = (slow(true, &[]), slow(false, &[]));
    assert!(regen.1 > 5e-4 && coast.1 == 0., "{regen:?}, {coast:?}");
    assert!(coast.0 > 1.7 * regen.0, "{regen:?}, {coast:?}");
    let brakes = [true, false].map(|regen| slow(regen, &["KeyS"]));
    assert_eq!(brakes[0], brakes[1], "the brakes are the same in both");
    // The harder it stops, the more goes to the brake pads instead.
    assert!(brakes[0].1 > 1e-4 && brakes[0].1 < regen.1 && brakes[0].0 < regen.0 / 2., "{brakes:?}, {regen:?}");
  }

  #[test]
  fn the_handbrake_locks_the_back_wheels_and_kicks_the_tail_out() {
    // From 20 m/s, steering right for 0.3 s, then holding `keys` for 0.7 s: how
    // far its nose turned, and how far that is from the way it goes (degrees).
    let turn = |keys: &[&str]| {
      let mut rig = Rig::new(0.);
      rig.run(0.5, |_| {}).hold(&["KeyW"]).run(1.6, |_| {}).hold(&["KeyD"]).run(0.3, |_| {});
      let nose = |rig: &Rig| rig.pose() * -Vector3::z();
      let before = nose(&rig);
      let mut worst = 0f64;
      rig.hold(keys).run(0.7, |d| worst = worst.max(d.lean()));
      let speeds = rig.car.wheels.each_ref().map(|wheel| wheel.speed);
      println!("{keys:?}: turned {:.0}°, sliding {:.0}°, leaning {worst:.0}°, wheels {speeds:.0?}", nose(&rig).angle(&before).to_degrees(), nose(&rig).angle(&rig.velocity()).to_degrees());
      assert!(worst < 20., "{worst}°");
      (nose(&rig).angle(&before).to_degrees(), nose(&rig).angle(&rig.velocity()).to_degrees(), speeds)
    };
    let (steered, _, _) = turn(&["KeyD"]);
    for keys in [&["KeyD", "Space"][..], &["KeyD", "Space", "KeyW"]] {
      let (turned, slid, wheels) = turn(keys);
      assert!(turned > 1.5 * steered && slid > 15., "{turned}° against {steered}°, sliding {slid}°");
      assert!(wheels[0] > 0.2 && wheels[1] > 0.2 && wheels[2..] == [0., 0.], "{wheels:?}");
    }
  }

  #[test]
  fn a_handbrake_turn_can_be_caught() {
    // From 20 m/s, steering right for `steered` s with the handbrake on till it
    // stops: how far it turned, and how fast at most (degrees, and a second).
    let turn = |steered: f64| {
      let mut rig = Rig::new(0.);
      rig.run(0.5, |_| {}).hold(&["KeyW"]).run(1.6, |_| {}).hold(&["KeyD"]).run(0.3, |_| {});
      let (mut turned, mut fastest, mut t) = (0f64, 0f64, 0.3);
      while rig.velocity().norm() > 0.5 {
        rig.hold(if t < steered { &["KeyD", "Space"] } else { &["Space"] }).run(0.05, |_| {});
        let turning = rig.scene.get_body(Vehicle::NODE).unwrap().angvel().norm().to_degrees();
        (turned, fastest, t) = (turned + turning * 0.05, fastest.max(turning), t + 0.05);
      }
      (turned, fastest)
    };
    let (held, flicked) = (turn(9.), turn(0.3));
    assert!((80.0..140.).contains(&held.0) && held.1 < 120., "{held:?}");
    assert!(flicked.0 < 60., "let go, it straightens out: {flicked:?}");
  }

  #[test]
  fn it_tips_over_past_55_degrees_and_slides_off_steep_slopes() {
    let lean = |angle: f64| UnitQuaternion::from_axis_angle(&Vector3::z_axis(), angle.to_radians());
    let dropped = |angle: f64| {
      let mut rig = Rig::new(0.);
      let pose = Isometry3::from_parts((Vector3::y() * 1.6).into(), lean(angle));
      rig.scene.get_body_mut(Vehicle::NODE).unwrap().set_position(pose, true);
      rig.run(3., |_| {}).lean()
    };
    assert!(dropped(50.) < 5. && dropped(62.) > 70., "{}°, {}°", dropped(50.), dropped(62.));
    // Parked across a slope.
    let slid = |slope: f64| {
      let mut rig = Rig::new(0.);
      let turn = lean(slope);
      let middle = Vector3::y() * 60.;
      let ground = ColliderBuilder::cuboid(400., 1., 400.).position(Isometry3::from_parts((middle - turn * Vector3::y()).into(), turn)).build();
      rig.scene.add_group(Group::new("ramp").with_collider(ground)).unwrap();
      let pose = Isometry3::from_parts((middle + turn * Vector3::y() * (Vehicle::HEIGHT + 0.05)).into(), turn);
      rig.scene.get_body_mut(Vehicle::NODE).unwrap().set_position(pose, true);
      rig.scene.refresh_queries();
      rig.run(2., |_| {}).velocity().norm()
    };
    assert!(slid(30.) < 0.2 && slid(47.) > 3., "{} m/s, {} m/s", slid(30.), slid(47.));
  }

  #[test]
  fn the_handbrake_stops_it_slower_than_s_in_a_straight_line_and_charges_nothing() {
    let stop = |keys: &[&str]| {
      let mut rig = Rig::new(0.);
      rig.run(0.5, |_| {}).hold(&["KeyW"]).run(2.2, |_| {});
      let (start, left) = (rig.pose().translation.vector, rig.car.battery());
      let mut gained = 0.;
      rig.brake(keys, |d| if d.speed() > 1. { gained = d.car.battery() - left });
      ((rig.pose().translation.vector - start).norm(), gained)
    };
    let (feet, hand) = (stop(&["KeyS"]), stop(&["Space"]));
    println!("S: {:.0} m, Space: {:.0} m", feet.0, hand.0);
    assert!(hand.0 > 1.8 * feet.0 && hand.0 < 200. && hand.1 <= 0. && feet.1 > 0., "{hand:?}, {feet:?}");
  }

  #[test]
  fn the_handbrake_holds_it_on_a_slope_and_never_backs_up() {
    for slope in [0., 0.2, -0.2] {
      let mut rig = Rig::new(slope);
      rig.run(1., |_| {});
      for keys in [&["Space"][..], &["Space", "KeyS"], &["Space", "KeyW"]] {
        let start = rig.pose().translation.vector;
        rig.hold(keys).run(2., |_| {});
        let moved = (rig.pose().translation.vector - start).norm();
        assert!(moved < 0.1, "{keys:?} on {slope}: {moved} m");
      }
    }
  }

  #[test]
  fn h_t_and_r_change_how_it_drives() {
    let mut rig = Rig::new(0.);
    let mut seen = vec![rig.car.setup];
    for key in ["KeyH", "KeyH", "KeyH", "KeyT", "KeyT", "KeyC", "KeyC", "KeyK"] {
      rig.hold(&[key]).run(DT * 1.5, |_| {});
      seen.push(rig.car.setup);
    }
    let setup = |wheels, traction_control| Setup { wheels, traction_control, regen: true, lights: true };
    let all = setup(Wheels::All, true);
    assert_eq!(seen, [all, setup(Wheels::Front, true), setup(Wheels::Rear, true), all, setup(Wheels::All, false), all, Setup { regen: false, ..all }, all, Setup { lights: false, ..all }]);
  }

  #[test]
  fn it_climbs_a_steep_hill() {
    let mut drive = Rig::new(0.45);
    drive.hold(&["KeyW"]).run(4., |_| {});
    assert!(drive.speed() > 5., "{} m/s", drive.speed());
  }

  #[test]
  fn it_turns_the_way_its_steered_without_tipping_over_at_any_speed() {
    for seconds in [0.5, 2., 6., 20.] {
      for (key, way) in [("KeyD", 1.), ("KeyA", -1.)] {
        let mut drive = Rig::new(0.);
        drive.run(0.5, |_| {}).hold(&["KeyW"]).run(seconds, |_| {});
        let speed = drive.speed();
        let mut worst = 0f64;
        drive.hold(&["KeyW", key]).run(1., |d| worst = worst.max(d.lean()));
        let nose = drive.pose() * -Vector3::z();
        println!("{speed:.0} m/s {key}: heads {:.0}° off, leans {worst:.1}°", nose.x.atan2(-nose.z).to_degrees());
        assert!(nose.x * way > 0.1, "{key} at {speed} m/s: {nose:?}");
        drive.brake(&["KeyS", key], |d| worst = worst.max(d.lean()));
        assert!(worst < 15., "{key} at {speed} m/s leans {worst}°");
        // Not spun round: it slid at most a little.
        assert!(drive.velocity().norm() < 1., "{key} at {speed} m/s: stops");
      }
    }
  }

  #[test]
  fn it_goes_nowhere_by_itself_in_the_air_and_lands_on_its_wheels() {
    let mut drive = Rig::new(0.);
    drive.scene.get_body_mut(Vehicle::NODE).unwrap().set_translation(Vector3::y() * 20., true);
    let mut lowest = f64::MAX;
    drive.hold(&["KeyW", "KeyD"]).run(1., |d| assert!(d.velocity().xz().norm() < 1e-9, "no grip in the air"));
    drive.hold(&[]).run(3., |d| lowest = lowest.min(d.pose().translation.y));
    assert!(lowest > 0.2, "into the ground: {lowest} m");
    assert!(drive.velocity().norm() < 0.1 && drive.lean() < 3., "{:?}, {}°", drive.velocity(), drive.lean());
  }

  #[test]
  fn on_its_roof_it_lies_on_the_ground_until_set_upright() {
    let mut drive = Rig::new(0.);
    let over = Isometry3::from_parts((Vector3::y() * 2.).into(), UnitQuaternion::from_axis_angle(&Vector3::z_axis(), 3.));
    drive.scene.get_body_mut(Vehicle::NODE).unwrap().set_position(over, true);
    drive.run(4., |_| {});
    let height = drive.pose().translation.y;
    assert!((0.75..1.15).contains(&height) && drive.velocity().norm() < 0.3, "{height} m up, {:?}", drive.velocity());
    Vehicle::set_upright(&mut drive.scene, &drive.gravity);
    drive.run(2., |_| {});
    assert!(drive.lean() < 3., "{}°", drive.lean());
  }

  #[test]
  fn steered_into_the_ground_it_gets_off_its_side_but_not_off_its_roof() {
    // How far it leans after lying there, and then after steering.
    let steer = |lean: f64, key: &str| {
      let mut rig = Rig::new(0.);
      let over = UnitQuaternion::from_axis_angle(&Vector3::z_axis(), lean.to_radians());
      rig.scene.get_body_mut(Vehicle::NODE).unwrap().set_position(Isometry3::from_parts((Vector3::y() * 1.3).into(), over), true);
      let lay = rig.run(3., |_| {}).lean();
      let mut fastest = 0f64;
      let after = rig.hold(&[key]).run(4., |r| fastest = fastest.max(r.velocity().norm())).lean();
      println!("dropped at {lean}°: lies at {lay:.0}°, {key}: {after:.0}°, at most {fastest:.1} m/s");
      assert!(fastest < 6., "it isn't thrown about: {fastest} m/s");
      (lay, after)
    };
    // Turned about its tail, it lies on its right side when that's negative.
    for (lean, into, away) in [(-90., "KeyD", "KeyA"), (90., "KeyA", "KeyD")] {
      let ((lay, up), (_, still)) = (steer(lean, into), steer(lean, away));
      assert!(lay > 70. && lay < 110. && up < 5. && (still - lay).abs() < 5., "{lean}: {lay}°, {up}°, {still}°");
    }
    for key in ["KeyA", "KeyD"] {
      let (lay, after) = steer(175., key);
      assert!(lay > 150. && (after - lay).abs() < 2., "{lay}°, {after}°");
    }
  }

  #[test]
  fn the_wheels_roll_forward_and_steer_to_the_right() {
    // The top of a wheel moves forward, and its front to the right.
    let rolled = Vehicle::wheel_pose(0, 0., 0., 0.5).isometry.rotation * Vector3::y();
    assert!(rolled.z < 0.);
    let steered = Vehicle::wheel_pose(0, 0., 0.5, 0.).isometry.rotation * -Vector3::z();
    assert!(steered.x > 0.);
    let turned = Vehicle::steering_pose(1.).isometry.rotation * Vector3::y();
    assert!(turned.x > 0.8, "the steering wheel's top goes to the right too: {turned:?}");
    assert!((Vehicle::wheel_pose(2, 0., 0.5, 0.).isometry.rotation * -Vector3::z()).x.abs() < 1e-9, "not at the back");
  }

  #[test]
  fn the_model_fits_the_car() {
    let Model { parts, .. } = Model::from_gltf(&std::fs::read(Vehicle::MODEL).unwrap()).unwrap();
    let (mut wheels, mut brakes, mut steering) = ([0; 4], [0; 4], 0);
    let collider = Vehicle::collider();
    for part in &parts {
      let wheel = Vehicle::wheel_of(part);
      if part.name.starts_with(Vehicle::STEERED) {
        // On the driver's side, and flat across its column: it turns in place.
        let at = part.transform.isometry.translation.vector.cast::<f64>() * Vehicle::SCALE;
        assert!((at - Vector3::from(Vehicle::STEERING_WHEEL)).norm() < 1e-3 && at.x < 0., "{at:?}");
        let column = Vehicle::steering_pose(0.).isometry.rotation * vector![0., -Vehicle::COLUMN.sin(), -Vehicle::COLUMN.cos()];
        for v in &part.geometry.vertices {
          let along = Vector3::from(*v).cast::<f64>().dot(&column);
          assert!((-0.04..0.06).contains(&along), "{} is {along} m along the column", part.name);
        }
        steering += 1;
        continue;
      }
      for v in &part.geometry.vertices {
        let v = Point3::from(*v).cast::<f64>() * Vehicle::SCALE;
        if wheel.is_some() {
          assert!(v.y.hypot(v.z) < Vehicle::WHEEL_RADIUS + 0.01, "round its hub: {v:?}");
        } else {
          let outside = collider.shape().distance_to_local_point(&(v - Vector3::y() * Vehicle::HEIGHT), true);
          assert!(outside < 0.3, "{v:?} sticks out {outside} m");
        }
      }
      match wheel {
        Some((i, true)) => wheels[i] += 1,
        Some((i, false)) => brakes[i] += 1,
        None => {}
      }
    }
    assert!(wheels.iter().chain(&brakes).all(|n| *n > 0) && steering > 0, "{wheels:?}, {brakes:?}, {steering}");
    assert!(Vehicle::DOUBLE_SIDED.iter().all(|name| parts.iter().any(|part| part.material_name == *name)));
    let painted: Vec<_> = parts.iter().filter(|part| part.material_name == Vehicle::PAINT_MATERIAL).collect();
    assert_eq!(painted.len(), 1);
    let Color { r, g, b, .. } = painted[0].material.color;
    assert!(r.min(g).min(b) > 0.9 && painted[0].material.base_color_texture.is_none(), "white, to take any color");
  }

  #[test]
  fn paint_is_saved_as_its_color_and_read_by_name_from_older_saves() {
    let paint = Paint([1, 2, 3]);
    let saved = serde_json::to_string(&paint).unwrap();
    assert_eq!((saved.as_str(), serde_json::from_str::<Paint>(&saved).unwrap()), ("[1,2,3]", paint));
    assert_eq!(serde_json::from_str::<Paint>("\"Red\"").unwrap(), Paint::ALL[1].1);
    assert_eq!(serde_json::from_str::<Paint>("\"White\"").unwrap(), Paint::default());
  }
}
