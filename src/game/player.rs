//! Playable character and the shuttle it pilots. See [`Player`] and the book's
//! *Movement* and *Flight* chapters.
//!
//! On foot, the character moves via [`motion::step`] with camera-relative WASD
//! and analytical terrain footing. Pressing `F` boards or exits the nearby
//! [`Shuttle`]; while aboard, input drives the shuttle's [`Flight`] model
//! (engines, fuel, aerodynamics, and landing gear).


use nalgebra::{vector, Isometry3, Matrix4, Point3, Similarity3, Translation3, UnitQuaternion, Vector3};
use rapier3d::{
  dynamics::{CoefficientCombineRule, RigidBodyBuilder},
  geometry::{ColliderBuilder, Ray, SharedShape},
};
use wasm_bindgen::JsValue;

use crate::game::chase::Chase;
use crate::game::flight::{Controls, Flight, Grip, Pose, FUEL_MASS, GRIP};
use crate::game::motion::{self, Body, Environment, Gravity, Handling};
use crate::game::{ControlSurfaces, Drive, Eyes, Gait, LandingGear, Movement, Offer, Paint, Setup, Shuttle, Vehicle};
use crate::input::InputState;
use crate::renderer::{Mesh, Model, Part, Renderer, Viewport};
use crate::scene::{Group, Scene};

/// On-foot movement speed tier selected by Shift and crouching.
#[derive(Clone, Copy, PartialEq)]
pub enum MovementSpeed {
  /// Walking (`0.33×` thrust, ~2.5 m/s at sea level): slow enough for the walk
  /// clips' feet to keep up with the ground.
  Normal,
  /// Sprinting speed with Shift held (`1.5×` thrust, ~11.2 m/s at sea level).
  Fast,
  /// Crouched (`0.25×` thrust, ~1.9 m/s at sea level): about as
  /// fast as the crouched walk's feet can follow.
  Crouched,
}

impl MovementSpeed {
  /// Selects [`Self::Crouched`] while `crouched`, else [`Self::Fast`] with
  /// Shift, else [`Self::Normal`].
  fn from_input(input: &InputState, crouched: bool) -> Self {
    if crouched {
      MovementSpeed::Crouched
    } else if input.shift() {
      MovementSpeed::Fast
    } else {
      MovementSpeed::Normal
    }
  }

  /// Thrust (and therefore top-speed) multiplier.
  fn factor(self) -> f64 {
    match self {
      MovementSpeed::Normal => 1. / 3.,
      MovementSpeed::Fast => 1.5,
      MovementSpeed::Crouched => 0.25,
    }
  }
}

/// What `E` does, as things are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
  /// Stows the car in the shuttle, or puts it down.
  Hold,
  /// Turns the overturned car back onto its wheels.
  Flip,
  /// Opens the hangar's door, or shuts it.
  Door,
}

/// Terrain sample directly beneath (or above, if buried) a shuttle hull feeler.
struct Felt {
  /// World-space surface hit point (m).
  point: Vector3<f64>,
  /// Unit surface normal at [`Self::point`].
  normal: Vector3<f64>,
  /// Perpendicular distance (m) from the hull feeler to the surface plane;
  /// negative when buried.
  gap: f64,
}

/// Something the player gets into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Craft {
  Shuttle,
  Vehicle,
}

impl Craft {
  /// Id of its root physics node.
  pub fn node(self) -> &'static str {
    match self {
      Self::Shuttle => Shuttle::NODE,
      Self::Vehicle => Vehicle::NODE,
    }
  }

  /// Distance (m) to its right where the player gets out: clear of the
  /// shuttle's wing, or beside the car's door.
  fn exit_offset(self) -> f64 {
    match self {
      Self::Shuttle => 14.,
      Self::Vehicle => 1.8,
    }
  }
}

/// The shuttle's hold, for the car. See [`Player::hold`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hold {
  pub stowed: bool,
  /// Whether it can be stowed or put down now.
  pub ready: bool,
}

/// Drives the on-foot player capsule or the piloted [`Shuttle`], and steps the
/// parked shuttle while on foot. Pressing `F` boards or exits within
/// [`Self::BOARD_DISTANCE`].
///
/// - **On foot:** camera-relative WASD to walk, Shift to sprint, Space to jump.
///   Ground friction stops the capsule when keys are released.
/// - **Flying:** `W`/`S` throttle and reverse thrust, `A`/`D` yaw (or
///   nose-wheel steering on the ground), `↑`/`↓` pitch, `←`/`→` roll,
///   `Q`/`E` and `Space`/`Shift` RCS strafe off the ground, `C` wheel brakes, and
///   `H`/`G`/`T` for attitude hold, gear, and throttle mode (see
///   [`Controls::from_input`] and [`Flight::switch`]). In space the shuttle
///   coasts freely on gravity alone.
///
/// While piloting, the player capsule is removed from [`Scene`] and stashed
/// until disembarking. Build the scene [`Group`] with [`Player::group`], then
/// step each physics tick with [`Player::update`].
pub struct Player {
  /// Scene node id of the player rigid body.
  node: String,
  /// Scene node id of the eye-level head child (`"{node}_head"`) targeted by
  /// the camera on foot.
  head_node: String,
  /// Planet's inverse-square gravity field.
  gravity: Gravity,
  /// Atmosphere and ocean medium densities (mutable via [`Self::environment_mut`]).
  environment: Environment,
  /// Last unit world-space facing direction of the player capsule along the ground.
  facing: Vector3<f64>,
  /// Shuttle flight state (throttle, fuel, angular rates, gear, and modes).
  flight: Flight,
  /// Shuttle-local hull sample points for terrain contact (from [`Shuttle::new`]).
  shuttle_feelers: Vec<Vector3<f64>>,
  /// The shuttle's legs and wheels, following [`Flight::gear`].
  gear: Option<LandingGear>,
  /// The shuttle's flaps and rudder, following [`Flight::steering`].
  surfaces: ControlSurfaces,
  vehicle: Vehicle,
  /// What the player is in, if anything.
  riding: Option<Craft>,
  /// What `F` gets into: of what's in reach, the nearest to the middle of the view.
  aimed: Option<Craft>,
  /// Whether the hangar's door is open, if it's near enough to work.
  by_door: Option<bool>,
  /// Stashed player [`Group`] held meanwhile (`Some` iff riding).
  stashed_player: Option<Group>,
  /// Whether the shuttle stood still on the ground at the last step.
  landed: bool,
  /// Character animation controller, if the model has the clips.
  gait: Option<Gait>,
  /// Whether the player is crouched: `C` on foot switches it, and boarding the
  /// shuttle, where `C` brakes, ends it.
  crouched: bool,
  /// Whether direction keys are held on foot.
  going: bool,
  /// Whether it's backward that it goes, facing ahead still.
  backward: bool,
  /// Auto-recentering chase camera controller.
  chase: Chase,
  /// First person on foot.
  eyes: Eyes,
  /// Where the model is in the player's node, from the first time it's animated.
  fit: Option<Similarity3<f64>>,
}

impl Player {
  /// Default scene node id for the player capsule.
  pub const NODE: &'static str = "player";
  /// Height (m) from soles to crown; the node origin sits halfway up.
  pub const HEIGHT: f64 = 2.0;
  /// Physics capsule radius (m).
  const RADIUS: f64 = 0.32;
  /// Gap (m) between the soles and the bottom of the physics capsule. On
  /// walkable ground the legs carry the body ([`Self::walk_on`]), so the
  /// capsule never snags on terrain triangle edges and only meets walls and
  /// steep slopes. Wide enough to clear a [`Self::MAX_SLOPE`] slope.
  const LEG_GAP: f64 = 0.25;
  /// Half-height (m) of the physics capsule's cylindrical midsection, spanning
  /// from [`Self::LEG_GAP`] above the soles to the crown.
  const HALF_HEIGHT: f64 = (Self::HEIGHT - Self::LEG_GAP) / 2. - Self::RADIUS;
  /// Steepest walkable slope as rise over run (~50°); steeper terrain acts as
  /// a wall going up and a slide going down.
  const MAX_SLOPE: f64 = 1.19;
  /// Maximum sole-to-ground gap (m) still treated as standing on the ground.
  const FOOTING: f64 = 0.05;
  /// Step-height discrepancy (m) below which [`Self::walk_on`] uses the
  /// surface slope rather than ray-height differences (filtering ~1 mm float
  /// jitter far from the planet's centre).
  const EVEN_GROUND: f64 = 0.01;
  /// Exponential rate (1/s) at which the capsule closes sole-to-ground gaps
  /// (e.g. when a terrain patch changes LOD underneath).
  const SETTLE_RATE: f64 = 15.;

  /// The lowest bone of what isn't seen through the player's own eyes.
  const NECK: &'static str = "NeckTwist01";
  /// Character glTF asset path and yaw rotation (rad) about `+Y` that aligns
  /// it with the player's forward (`-Z`). Its clips drive [`Gait`];
  /// without them it stands in its rest pose.
  const MODEL: (&'static str, f32) = ("gltf/Character.glb", std::f32::consts::PI);
  /// Ambient occlusion map strength applied to character materials (baked with
  /// legs together, so full strength darkens inner thighs during strides).
  const OCCLUSION: f32 = 0.4;
  /// Height (m) of `"{node}_head"` above the node origin (1.82 m above the
  /// soles, roughly eye level).
  const HEAD_HEIGHT: f64 = 0.82;

  /// Fixed 60 Hz timestep for tests, matching Rapier's default `IntegrationParameters`.
  #[cfg(test)]
  const DT: f64 = 1. / 60.;
  /// Target upward velocity (m/s) set on jump.
  const JUMP_SPEED: f64 = 12.;
  /// On-foot movement tuning: top speed ~2.5 m/s in sea-level air (~11.2 m/s
  /// with Shift), stopping within ~0.3 s on release; minimal air control; air
  /// drag caps terminal fall speed at ~60 m/s.
  const WALKER: Handling = Handling {
    thrust: 78.,
    air_control: 0.1,
    drag: 0.42,
    ground_friction: 10.,
    lift: 0.,
  };
  /// Slerp rate (1/s) at which a grounded shuttle settles flat onto terrain.
  const SHUTTLE_SETTLE_RATE: f64 = 1.5;
  /// Where the car is parked when landing, from the player: this far (m) the way
  /// the shuttle's nose points, and this far toward the shuttle: in view, as
  /// the player faces the shuttle.
  const CAR_PLACE: (f64, f64) = (5., 2.5);
  /// Maximum distance (m) from the shuttle to board it with `F`.
  const BOARD_DISTANCE: f64 = 25.;
  /// Maximum distance (m) from the middle of the car to get in with `F`.
  const GET_IN_DISTANCE: f64 = 4.5;
  /// Farthest (m) the car may be from the middle of the shuttle to be stowed in
  /// it, or charged by it: anywhere round it.
  const STOW_DISTANCE: f64 = 30.;
  /// Slerp rate (1/s) for turning the player capsule toward its facing direction.
  const PLAYER_ROT_SMOOTH: f64 = 12.;
  /// The same in first person: close on the view, or its shoulders would trail
  /// behind it.
  const EYES_ROT_SMOOTH: f64 = 30.;
  /// On-foot camera zoom distances (m): `(min, max, default, collision_min)`.
  const PLAYER_ZOOM: (f64, f64, f64, f64) = (1., 15., 5., 1.5);
  /// Shuttle camera zoom distances (m): `(min, max, default, collision_min)`.
  pub(crate) const SHUTTLE_ZOOM: (f64, f64, f64, f64) = (25., 180., 50., 10.);
  /// Car camera zoom distances (m): `(min, max, default, collision_min)`.
  const VEHICLE_ZOOM: (f64, f64, f64, f64) = (4.5, 40., 9., 3.5);

  /// Creates a controller for body node `node` (camera head `"{node}_head"`)
  /// under `gravity` and [`Environment::default`].
  pub fn new(node: impl Into<String>, gravity: Gravity) -> Self {
    let node = node.into();
    let head_node = format!("{node}_head");
    Self {
      node,
      head_node,
      gravity,
      environment: Environment::default(),
      facing: -Vector3::z(),
      flight: Flight::default(),
      shuttle_feelers: Vec::new(),
      gear: None,
      surfaces: ControlSurfaces::default(),
      vehicle: Vehicle::default(),
      riding: None,
      aimed: None,
      by_door: None,
      stashed_player: None,
      landed: false,
      gait: None,
      crouched: false,
      going: false,
      backward: false,
      chase: Chase::default(),
      eyes: Eyes::default(),
      fit: None,
    }
  }

  /// Animates the character with `gait`, from [`Self::group`].
  pub fn with_gait(mut self, gait: Option<Gait>) -> Self {
    self.gait = gait;
    self
  }

  /// Uses `environment` for air and water resistance.
  pub fn with_environment(mut self, environment: Environment) -> Self {
    self.environment = environment;
    self
  }

  /// The air and water around the planet: change it at any time (thicker
  /// air, a denser ocean) and every body feels it from the next step.
  pub fn environment_mut(&mut self) -> &mut Environment {
    &mut self.environment
  }

  /// Sets the shuttle down at rest on the ground beneath it (fitted to the
  /// local slope), disembarks if aboard, places the player's soles 0.3 m above
  /// the ground facing the shuttle, and syncs scene transforms. `surface`
  /// returns the ground radius (m from the planet's centre) along a unit
  /// direction.
  pub fn spawn_beside_shuttle(&mut self, scene: &mut Scene, surface: impl Fn(Vector3<f64>) -> f64) {
    let gravity = self.gravity;
    let ground = |pos: Vector3<f64>, height: f64| {
      let up = gravity.up(pos);
      let center = gravity.center;
      center + up * (surface(up) + height)
    };
    // It stands on its wheels.
    self.flight.gear = true;
    self.settle_gear(scene);
    let feelers = self.feelers();
    let Some(shuttle) = scene.get_body_mut(Shuttle::NODE) else {
      return;
    };
    // Lay it along the ground, just high enough to clear it all over, plus a
    // little to settle.
    let mut shuttle_pos = ground(*shuttle.translation(), Shuttle::RIDE_HEIGHT);
    let mut attitude = *shuttle.rotation();
    let up = gravity.up(shuttle_pos);
    // Turning it moves it over other ground: a few rounds find the fit.
    for _ in 0..4 {
      let under: Vec<_> = feelers.iter().map(|p| ground(shuttle_pos + attitude * p, 0.)).collect();
      attitude = Self::flat_on(attitude, up, &under).unwrap_or(attitude);
    }
    let buried = |p: &Vector3<f64>| {
      let p = shuttle_pos + attitude * p;
      (ground(p, 0.) - p).dot(&up)
    };
    let lift = feelers.iter().map(buried).fold(f64::MIN, f64::max);
    if lift.is_finite() {
      shuttle_pos += up * (lift + 0.1);
    }
    shuttle.set_translation(shuttle_pos, true);
    shuttle.set_rotation(attitude, true);
    shuttle.set_linvel(Vector3::zeros(), true);
    self.flight.rates = Vector3::zeros();
    self.flight.throttle = 0.;
    self.flight.adrift = false;
    self.ride(scene, None);
    if let Some(body) = scene.get_body_mut(&self.node) {
      // Soles 0.3 m above the ground; it drops onto it.
      let pos = ground(*body.translation(), Self::HEIGHT / 2. + 0.3);
      body.set_translation(pos, true);
      body.set_linvel(Vector3::zeros(), true);
      let up = gravity.up(pos);
      let to_shuttle = shuttle_pos - pos;
      if let Some(facing) = (to_shuttle - up * to_shuttle.dot(&up)).try_normalize(1e-6) {
        self.facing = facing;
        body.set_rotation(UnitQuaternion::face_towards(&-facing, &up), true);
      }
      // The car, ahead of the shuttle's wing and out of the camera's way.
      let nose = attitude * -Vector3::z();
      let nose = (nose - up * nose.dot(&up)).try_normalize(1e-6).unwrap_or(self.facing);
      let car = Self::parked_on(&gravity, pos + nose * Self::CAR_PLACE.0 + self.facing * Self::CAR_PLACE.1, nose, ground);
      self.vehicle.place(scene, car);
    }
    scene.sync_transforms();
  }

  /// Puts the player in the shuttle, and the car in its hold.
  pub fn board_with_car(&mut self, scene: &mut Scene) {
    self.vehicle.stow(scene);
    self.ride(scene, Some(Craft::Shuttle));
    scene.sync_transforms();
  }

  /// Places the shuttle in a circular orbit `altitude` m above sea level over
  /// its current radial position, wings level along its horizontal nose
  /// heading at circular orbital speed, with gear up, engines off, half its fuel
  /// gone getting there, and the player aboard.
  pub fn spawn_in_orbit(&mut self, scene: &mut Scene, altitude: f64) {
    let gravity = self.gravity;
    let Some(shuttle) = scene.get_body_mut(Shuttle::NODE) else {
      return;
    };
    let up = gravity.up(*shuttle.translation());
    let nose = shuttle.rotation() * -Vector3::z();
    let ahead = (nose - up * nose.dot(&up))
      .try_normalize(1e-6)
      .unwrap_or_else(|| up.cross(&Vector3::x()).try_normalize(1e-6).unwrap_or_else(Vector3::z));
    let r = gravity.surface_radius + altitude;
    shuttle.set_translation(gravity.center + up * r, true);
    shuttle.set_rotation(UnitQuaternion::face_towards(&-ahead, &up), true);
    shuttle.set_linvel(ahead * gravity.circular_speed(r), true);
    shuttle.set_angvel(Vector3::zeros(), true);
    let mode = self.flight.attitude;
    self.flight.set_attitude(mode);
    self.flight.rates = Vector3::zeros();
    self.flight.throttle = 0.;
    self.flight.reverse = 0.;
    self.flight.gear = false;
    self.flight.fuel = FUEL_MASS / 2.;
    self.settle_gear(scene);
    (self.flight.braking, self.flight.adrift) = (false, false);
    self.ride(scene, Some(Craft::Shuttle));
    scene.sync_transforms();
  }

  /// Starts the session aboard the [`Shuttle`], stashing `player_group` until
  /// the player disembarks.
  pub fn with_shuttle_start(mut self, player_group: Group) -> Self {
    self.stashed_player = Some(player_group);
    self.riding = Some(Craft::Shuttle);
    self
  }

  /// The car standing at `at` with its nose toward `nose` (level), its wheels on
  /// the ground: `ground` returns the point so high (m) above the ground there.
  fn parked_on(gravity: &Gravity, at: Vector3<f64>, nose: Vector3<f64>, ground: impl Fn(Vector3<f64>, f64) -> Vector3<f64>) -> Isometry3<f64> {
    let mut at = ground(at, Vehicle::HEIGHT);
    let up = gravity.up(at);
    let mut turn = UnitQuaternion::face_towards(&-nose, &up);
    for _ in 0..4 {
      let under = Vehicle::soles().map(|p| ground(at + turn * p, 0.));
      turn = Self::flat_on(turn, up, &under).unwrap_or(turn);
    }
    let buried = |p: Vector3<f64>| (ground(at + turn * p, 0.) - at - turn * p).dot(&up);
    at += up * (Vehicle::soles().map(buried).into_iter().fold(f64::MIN, f64::max) + 0.05);
    Isometry3::from_parts(at.into(), turn)
  }

  /// What `E` would do now, if anything: on foot, to what's looked at before the
  /// hangar's door; from a seat, the door before the car. Shut, the door's first from
  /// either: beside the shuttle in the hangar, it's the way out.
  pub fn usable(&self, scene: &Scene) -> Option<Use> {
    let door = self.by_door.map(|_| Use::Door);
    let hold = || self.hold(scene).ready.then_some(Use::Hold);
    match (self.riding, self.aimed) {
      (Some(Craft::Shuttle), _) => door.or_else(hold),
      (None, Some(Craft::Shuttle)) if self.by_door != Some(false) => hold().or(door),
      (None, Some(Craft::Vehicle)) if self.in_reach(scene, Craft::Vehicle) && self.flippable(scene) => Some(Use::Flip),
      _ => door,
    }
  }

  /// Tells whether the hangar's door is open, if it's near enough to work.
  pub fn set_by_door(&mut self, open: Option<bool>) {
    self.by_door = open;
  }

  /// Turns the player on foot to `at` (world, m).
  pub fn turn_to(&mut self, scene: &mut Scene, at: Vector3<f64>) {
    let gravity = self.gravity;
    let Some(body) = scene.get_body_mut(&self.node) else { return };
    let (up, to) = (gravity.up(*body.translation()), at - body.translation());
    if let Some(facing) = (to - up * to.dot(&up)).try_normalize(1e-6) {
      self.facing = facing;
      body.set_rotation(UnitQuaternion::face_towards(&-facing, &up), true);
    }
  }

  /// Where the prompt to stow the car or put it down goes for the pilot (world, m):
  /// over the shuttle.
  pub fn over_shuttle(&self, scene: &Scene) -> Option<Vector3<f64>> {
    /// Height (m) over its middle: clear of its back.
    const OVER: f64 = 6.;
    let at = *scene.get_body(Shuttle::NODE)?.translation();
    Some(at + self.gravity.up(at) * OVER)
  }

  /// The shuttle's hold: whether the car's in it, and whether `E` would do
  /// anything about it now.
  pub fn hold(&self, scene: &Scene) -> Hold {
    let stowed = self.vehicle.stowed();
    // From the shuttle, or on foot beside it.
    let there = match self.riding {
      Some(craft) => craft == Craft::Shuttle,
      None => self.in_reach(scene, Craft::Shuttle),
    };
    let ready = there && self.landed && if stowed { self.unloaded(scene).is_some() } else { self.car_in_reach(scene) };
    Hold { stowed, ready }
  }

  /// Whether the car's on its side or roof.
  pub fn overturned(&self, scene: &Scene) -> bool {
    Vehicle::overturned(scene, &self.gravity)
  }

  /// Whether the car can be flipped back: overturned, and done tumbling.
  pub fn flippable(&self, scene: &Scene) -> bool {
    self.overturned(scene) && Vehicle::at_rest(scene)
  }

  /// Where the driver's prompt to get out goes (world, m), over the car while
  /// it's lying overturned: it's put back on its wheels from outside.
  pub fn stuck(&self, scene: &Scene) -> Option<Vector3<f64>> {
    let at = *scene.get_body(Vehicle::NODE)?.translation();
    let lying = self.riding == Some(Craft::Vehicle) && self.flippable(scene);
    lying.then(|| at + self.gravity.up(at) * 2. * Self::OVER_CAR)
  }

  /// See [`Vehicle::tips_back`].
  pub fn tips_back(&self, scene: &Scene) -> Option<f64> {
    Vehicle::tips_back(scene, &self.gravity)
  }

  /// Whether the car's near enough to the shuttle to stow.
  fn car_in_reach(&self, scene: &Scene) -> bool {
    let at = |node| scene.get_body(node).map(|body| *body.translation());
    at(Vehicle::NODE).zip(at(Shuttle::NODE)).is_some_and(|(car, shuttle)| (car - shuttle).norm() <= Self::STOW_DISTANCE)
  }

  /// Where the car's put down from the shuttle: as when landing, ahead of its
  /// right wing. `None` with no ground there, or none level enough to stand on.
  fn unloaded(&self, scene: &Scene) -> Option<Isometry3<f64>> {
    /// How far (m) above and below the shuttle's middle to look for the ground.
    const LOOK: f64 = 15.;
    let shuttle = *scene.get_body(Shuttle::NODE)?.position();
    let center = shuttle.translation.vector;
    let up = self.gravity.up(center);
    let level = |v: Vector3<f64>| (v - up * v.dot(&up)).try_normalize(1e-6);
    let (nose, right) = (level(shuttle.rotation * -Vector3::z())?, level(shuttle.rotation * Vector3::x())?);
    let mut at = center + nose * Self::CAR_PLACE.0 + right * (Craft::Shuttle.exit_offset() - Self::CAR_PLACE.1);
    // Not onto the player.
    let walker = scene.get_body(&self.node).filter(|_| self.riding.is_none()).map(|body| *body.translation());
    if walker.is_some_and(|walker| (walker - at).norm() < 2. * Vehicle::REACH) {
      at += nose * (3. * Vehicle::REACH);
    }
    let below = |p: Vector3<f64>| {
      let up = self.gravity.up(p);
      let above = p + up * (LOOK + (center - p).dot(&up));
      let (depth, _) = scene.cast_ray_to_fixed(above.into(), -up, 2. * LOOK)?;
      Some((above - up * depth, up))
    };
    below(at)?;
    let car = Self::parked_on(&self.gravity, at, nose, |p, height| below(p).map_or(p, |(ground, up)| ground + up * height));
    let steep = (car.rotation * Vector3::y()).dot(&self.gravity.up(car.translation.vector)) < 0.7;
    (!steep).then_some(car)
  }

  /// Takes the car into the shuttle, or puts it down beside it, if it can.
  fn stow_or_unload(&mut self, scene: &mut Scene) {
    let Hold { stowed, ready } = self.hold(scene);
    match self.unloaded(scene).filter(|_| ready && stowed) {
      Some(at) => self.vehicle.place(scene, at),
      None if ready && !stowed => self.vehicle.stow(scene),
      None => {}
    }
  }

  /// Has `vehicle` for the player to drive.
  pub fn with_vehicle(mut self, vehicle: Vehicle) -> Self {
    self.vehicle = vehicle;
    self
  }

  /// Paints the car in `paint` from now on.
  pub fn paint_vehicle(&mut self, scene: &mut Scene, paint: Paint) {
    self.vehicle.wear(scene, paint);
  }

  /// The car.
  pub fn vehicle(&self) -> &Vehicle {
    &self.vehicle
  }

  /// Leaves `share` (`0..=1`) in the car's battery.
  pub fn set_vehicle_battery(&mut self, share: f64) {
    self.vehicle.set_battery(share);
  }

  /// Has the car driven as `setup` says.
  pub fn set_up_vehicle(&mut self, setup: Setup) {
    self.vehicle.setup = setup;
  }

  /// What the car's panel shows while the player drives it.
  pub fn drive(&self, scene: &Scene, north: Vector3<f64>) -> Option<Drive> {
    (self.riding == Some(Craft::Vehicle)).then(|| self.vehicle.read(scene, &self.gravity, north)).flatten()
  }

  /// Puts the car at rest at `pose`: a saved game's.
  pub fn place_vehicle(&mut self, scene: &mut Scene, pose: Isometry3<f64>) {
    self.vehicle.place(scene, pose);
  }

  /// Sets the shuttle-local hull contact feelers (from [`Shuttle::new`]).
  /// Without feelers the shuttle passes through terrain.
  pub fn with_shuttle_feelers(mut self, feelers: Vec<Vector3<f64>>) -> Self {
    self.shuttle_feelers = feelers;
    self
  }

  /// Gives the shuttle its landing gear (from [`Shuttle::new`]): without, it
  /// rests on its belly.
  pub fn with_landing_gear(mut self, gear: Option<LandingGear>) -> Self {
    self.gear = gear;
    self
  }

  /// Gives the shuttle its flaps and rudder (from [`Shuttle::new`]).
  pub fn with_control_surfaces(mut self, surfaces: ControlSurfaces) -> Self {
    self.surfaces = surfaces;
    self
  }

  /// Puts the landing gear all the way where [`Flight::gear`] has it.
  pub fn settle_gear(&mut self, scene: &mut Scene) {
    if let Some(gear) = &mut self.gear {
      gear.settle(scene, self.flight.gear);
    }
  }

  /// What of the shuttle can touch the ground: its hull, and its wheels where
  /// they are now.
  fn feelers(&self) -> Vec<Vector3<f64>> {
    let mut feelers = self.shuttle_feelers.clone();
    feelers.extend(self.gear.iter().flat_map(LandingGear::soles));
    feelers
  }

  /// The shuttle's [`Flight`] state.
  pub fn flight(&self) -> &Flight {
    &self.flight
  }

  /// Mutable access to the shuttle's [`Flight`] state.
  pub fn flight_mut(&mut self) -> &mut Flight {
    &mut self.flight
  }

  /// The planet's [`Gravity`] and [`Environment`].
  pub fn surroundings(&self) -> (&Gravity, &Environment) {
    (&self.gravity, &self.environment)
  }

  /// Returns the shuttle's current [`Pose`] (with `grounded` true if any feeler
  /// is within [`Self::FOOTING`] of terrain), or `None` if [`Shuttle::NODE`]
  /// has no rigid body.
  pub fn shuttle_pose(&self, scene: &Scene) -> Option<Pose> {
    let body = scene.get_body(Shuttle::NODE)?;
    let ground = Self::feel_ground(scene, &self.gravity, body.position(), &self.feelers());
    Some(Pose {
      position: *body.translation(),
      velocity: *body.linvel(),
      attitude: *body.rotation(),
      grounded: ground.iter().any(|g| g.gap < Self::FOOTING),
    })
  }

  /// Has the player in `craft` however far it is, or on foot beside the one
  /// they're in. Does nothing if they already are, or if there's no such craft.
  pub fn ride(&mut self, scene: &mut Scene, craft: Option<Craft>) {
    if craft == self.riding || craft.is_some_and(|craft| !scene.contains(craft.node())) {
      return;
    }
    self.get_out(scene);
    if let Some(craft) = craft {
      self.get_in(scene, craft);
    }
  }

  /// Sets the on-foot facing direction (projected onto the local horizontal
  /// plane on the next step).
  pub fn face(&mut self, direction: Vector3<f64>) {
    self.facing = direction;
  }

  /// Whether the player is currently inside the [`Shuttle`].
  pub fn in_shuttle(&self) -> bool {
    self.riding == Some(Craft::Shuttle)
  }

  /// What the player is in; `None` on foot.
  pub fn riding(&self) -> Option<Craft> {
    self.riding
  }

  /// Scene node id of the active rigid body: the craft the player is in,
  /// otherwise the player's.
  pub fn active_node(&self) -> &str {
    self.riding.map_or(&self.node, |craft| craft.node())
  }

  /// Scene node id followed by the orbit camera: the craft the player is in,
  /// otherwise the eye-level head node (`"{node}_head"`).
  pub fn camera_target_node(&self) -> &str {
    self.riding.map_or(&self.head_node, |craft| craft.node())
  }

  /// Builds a dynamic rigid body for the player at `position` with CCD enabled,
  /// zero linear damping, and locked rotations (upright attitude is driven
  /// explicitly).
  pub(crate) fn make_body(position: Vector3<f64>) -> rapier3d::dynamics::RigidBody {
    RigidBodyBuilder::dynamic()
      // A fall covers up to a metre a step: sweep it so it can't pass through
      // the thin terrain mesh.
      .ccd_enabled(true)
      .sleeping(false)
      .translation(position)
      .additional_mass(1.)
      .linear_damping(0.)
      .lock_rotations()
      .build()
  }

  /// Builds a frictionless capsule collider spanning from [`Self::LEG_GAP`]
  /// above the soles to the crown.
  pub(crate) fn make_collider() -> rapier3d::geometry::Collider {
    ColliderBuilder::capsule_y(Self::HALF_HEIGHT, Self::RADIUS)
      .translation(vector![0., Self::LEG_GAP / 2., 0.])
      // [`Self::WALKER`] has the legs' friction. The solver's own would pin
      // the body to whatever it touches.
      .friction(0.)
      .friction_combine_rule(CoefficientCombineRule::Min)
      .build()
  }

  /// The legs, from the soles to the collider, for the collision view: a thin
  /// post where [`Self::ground_at`] feels for the ground. They hold the body up
  /// without a collider of their own. `None` while the player isn't in `scene`.
  pub fn legs(scene: &Scene) -> Option<(SharedShape, Isometry3<f64>)> {
    /// Radius (m) of the post: only for show, as the ray has none.
    const POST: f64 = 0.04;
    thread_local! {
      // One shape, so the view uploads it once.
      static LEGS: SharedShape = SharedShape::capsule_y(Player::LEG_GAP / 2. - POST, POST);
    }
    let middle = Translation3::new(0., (Self::LEG_GAP - Self::HEIGHT) / 2., 0.);
    Some((LEGS.with(SharedShape::clone), scene.world_transform(Self::NODE)?.isometry * middle))
  }

  /// Loads the character glTF ([`Self::MODEL`]) and builds the [`Player::NODE`]
  /// scene [`Group`] (dynamic body, capsule collider, 2 m scaled model, and
  /// eye-level `"player_head"` child) alongside its [`Gait`] controller.
  ///
  /// # Errors
  /// Returns an error if the model fails to fetch or parse, or a mesh upload
  /// fails.
  pub async fn group(renderer: &Renderer) -> Result<(Group, Option<Gait>), JsValue> {
    let bytes = Renderer::fetch_bytes(Self::MODEL.0).await?;
    let Model { mut parts, rig } = Model::from_gltf(&bytes).map_err(|e| JsValue::from_str(&e.to_string()))?;
    let fit = Self::fit_model(&parts, Self::MODEL.1);
    let head: Vec<_> = (0..parts.len()).filter(|&i| rig.hangs_from(&parts[i], Self::NECK)).collect();
    // The skin is what's cut: hair only hangs over it.
    let skin = head.iter().find(|&&i| parts[i].material_name.contains("Skin"));
    let closing = skin.and_then(|&i| rig.stump(&parts[i], Self::NECK));
    let stump = closing.is_some().then_some(parts.len());
    parts.extend(closing);
    let gait = Gait::new(rig, fit.scaling()).map(|gait| gait.with_head(head, stump));
    let pose = gait.as_ref().map(Gait::pose);
    let mut model = Group::new(Self::model_node()).with_transform(fit);
    for (i, mut part) in parts.into_iter().enumerate() {
      let mut transform = part.transform;
      if pose.is_none() {
        part.binding = None;
      }
      part.material.occlusion_strength = Self::OCCLUSION;
      let mut mesh = Mesh::new_skinned(renderer, part).await?;
      mesh.only_shadow = Some(i) == stump;
      if let (Some(_), Some(pose)) = (&mesh.skin, &pose) {
        // The bones place it.
        mesh.set_pose(pose);
        transform = Similarity3::identity();
      }
      model.add_child(Group::new(Self::part_node(i)).with_mesh(mesh).with_transform(transform));
    }
    let head = Group::new(format!("{}_head", Self::NODE)).with_transform(Similarity3::from_parts(
      Translation3::new(0., Self::HEAD_HEIGHT, 0.),
      UnitQuaternion::identity(),
      1.,
    ));
    let group = Group::new(Self::NODE)
      .with_body(Self::make_body(vector![0., 25., 0.]))
      .with_collider(Self::make_collider())
      .with_child(model)
      .with_child(head);
    Ok((group, gait))
  }

  /// Node of the whole model.
  fn model_node() -> String {
    format!("{}_model", Self::NODE)
  }

  /// Node of the model's part `i`.
  fn part_node(i: usize) -> String {
    format!("{}_model_{i}", Self::NODE)
  }

  /// Plays the character's animation on for a frame of `dt` seconds, to match
  /// how it's moving. Call once a frame, after the physics steps.
  pub fn animate(&mut self, scene: &mut Scene, dt: f64) {
    /// Soles this close (m) to the ground are on it.
    const ON_GROUND: f64 = 0.3;
    self.vehicle.animate(scene, dt);
    if let Some(gear) = &mut self.gear {
      gear.animate(scene, dt);
    }
    self.surfaces.animate(scene);
    if let Some(craft) = self.riding {
      if let (Craft::Vehicle, Some(gait)) = (craft, &mut self.gait) {
        gait.drive(self.vehicle.steered() as f32);
        Self::pose(scene, gait);
      }
      return;
    }
    let (Some(gait), Some(body)) = (&mut self.gait, scene.get_body(&self.node)) else {
      return;
    };
    let (position, velocity) = (*body.translation(), *body.linvel());
    let grounded = Self::ground_at(scene, &self.node, &self.gravity, position).is_some_and(|(gap, _)| gap < ON_GROUND);
    let up = self.gravity.up(position);
    // Falling doesn't move the legs.
    let climb = velocity.dot(&up);
    let speed = if grounded { velocity } else { velocity - up * climb }.norm();
    let now = Movement { speed: speed as f32, climb: climb as f32, grounded, crouched: self.crouched, going: self.going, backward: self.backward };
    gait.advance(now, dt as f32);
    let pose = Self::pose(scene, gait);
    self.fit = self.fit.or_else(|| scene.local_transform(&Self::model_node()));
    if let Some(fit) = self.fit {
      self.eyes.follow((fit * gait.between_eyes(&pose).cast()).coords, dt);
    }
  }

  /// Puts the character in `scene` in `gait`'s pose, and returns it.
  pub fn pose(scene: &mut Scene, gait: &Gait) -> Vec<Matrix4<f32>> {
    let pose = gait.pose();
    for i in 0.. {
      let Some(mesh) = scene.get_mesh_mut(&Self::part_node(i)) else {
        break;
      };
      mesh.set_pose(&pose);
    }
    pose
  }

  /// Computes the [`Similarity3`] that turns `parts` by `yaw` (rad) about `+Y`,
  /// scales total height to [`Self::HEIGHT`], centres X/Z on the node axis,
  /// and places the lowest vertex at the soles (`-HEIGHT / 2`). Returns
  /// identity if `parts` has no vertices.
  fn fit_model(parts: &[Part], yaw: f32) -> Similarity3<f32> {
    let turn = UnitQuaternion::from_axis_angle(&Vector3::y_axis(), yaw);
    let (mut lo, mut hi) = (Vector3::repeat(f32::MAX), Vector3::repeat(f32::MIN));
    for part in parts {
      for v in &part.geometry.vertices {
        let p = turn * (part.transform * Point3::from(*v)).coords;
        lo = lo.inf(&p);
        hi = hi.sup(&p);
      }
    }
    if lo.x > hi.x {
      return Similarity3::identity();
    }
    let scale = (Self::HEIGHT as f32) / (hi.y - lo.y).max(1e-6);
    let center = (lo + hi) / 2.;
    Similarity3::from_parts(
      Translation3::new(-center.x * scale, -(Self::HEIGHT as f32) / 2. - lo.y * scale, -center.z * scale),
      turn,
      scale,
    )
  }

  /// Advances one physics step of `dt` (s): handles `F` to get in or out
  /// (resetting chase state and camera zoom on transition) `R` held to
  /// look behind and `V` to bring the camera back, then steps the
  /// shuttle, the car and the on-foot player. Returns `None` if the active node has no rigid body.
  pub fn update(
    &mut self,
    scene: &mut Scene,
    viewport: &mut Viewport,
    input: &InputState,
    dt: f64,
  ) -> Option<()> {
    let was_riding = self.riding;
    let (forward, right) = if was_riding.is_some() {
      (viewport.forward(), viewport.right())
    } else {
      self.chase.walking_directions(viewport, Self::direction_keys(input))
    };
    let first = self.offers(scene, viewport.eye_position(), viewport.forward()).into_iter().next();
    self.aimed = first.filter(|offer| offer.off < Offer::AIM).map(|offer| offer.craft);
    let result = self.update_with_basis(scene, forward, right, input, dt);
    if self.riding != was_riding {
      // Got in from beside the car, it's no way to look when driving off.
      self.chase.reset();
      if self.riding != Some(Craft::Vehicle) {
        self.chase.restart();
      }
      self.fit_camera(viewport);
    }
    if input.just_pressed("KeyX") && self.riding.is_none() {
      if self.eyes.on() {
        viewport.set_distance(self.eyes.leave());
      } else {
        self.eyes.enter(viewport.distance());
      }
    }
    self.chase.set_inside(self.first_person_on_foot());
    self.chase.look_back(input.is_held("KeyR"));
    if input.just_pressed("KeyV") {
      self.chase.reset();
    }
    result
  }

  /// Whether it's played from the player's eyes, whenever they're on foot.
  pub fn first_person(&self) -> bool {
    self.eyes.on()
  }

  /// [`Self::first_person`], and they are.
  pub fn first_person_on_foot(&self) -> bool {
    self.eyes.on() && self.riding.is_none()
  }

  /// Starts a game in first person or not, the camera coming in from `distance` (m)
  /// or the usual, and going out to there again.
  pub fn start_view(&mut self, first_person: bool, distance: Option<f64>) {
    let (min, _, usual, _) = Self::PLAYER_ZOOM;
    // Come all the way in by scrolling, it was at the least.
    self.eyes.start(first_person, distance.filter(|distance| *distance > min).unwrap_or(usual));
    self.chase = Chase::default();
  }

  /// Scrolls into first person by `wheel` (`< 0` in) once there's no nearer to
  /// come, and out again. Returns whether that's all it does.
  pub fn scroll_view(&mut self, viewport: &mut Viewport, wheel: f32) -> bool {
    let (min, _, usual, _) = Self::PLAYER_ZOOM;
    if self.riding.is_some() || wheel == 0. {
      return false;
    }
    if self.eyes.on() {
      if wheel > 0. {
        self.eyes.leave();
        viewport.set_distance(min);
      }
      return true;
    }
    let enters = wheel < 0. && viewport.distance() <= min;
    if enters {
      self.eyes.enter(usual);
    }
    enters
  }

  /// Has `viewport`, orbiting the player or what they're in, where it's seen from
  /// `dt` (s) on: from outside, clear of anything in the way, or from the
  /// player's eyes.
  pub fn place_camera(&mut self, scene: &Scene, viewport: &mut Viewport, dt: f64) {
    let body = scene.world_transform(&self.node).filter(|_| self.riding.is_none());
    if let Some(body) = body {
      // The car isn't a wall: the camera goes over it.
      self.eyes.place(scene, viewport, &body.isometry, &[&self.node], Some(Vehicle::NODE), dt);
    } else {
      viewport.resolve_collision(scene, &[self.active_node()], None);
      self.eyes.settle();
    }
  }

  /// Where the player's own eyes are, turned as `viewport` is; `None` unless in
  /// first person on foot.
  pub fn eye(&self, scene: &Scene, viewport: &Viewport) -> Option<Point3<f64>> {
    let body = scene.world_transform(&self.node).filter(|_| self.first_person_on_foot())?;
    self.eyes.position(scene, viewport, &body.isometry, &[&self.node]).map(|(eye, _)| eye)
  }

  /// Leaves the character's head out of the view from inside it, but for its
  /// shadow, and draws the body as far from a wall as its eyes are. Call once the
  /// camera is where it's seen from.
  pub fn show_body(&self, scene: &mut Scene, viewport: &Viewport) {
    let body = scene.world_transform(&self.node).filter(|_| self.riding.is_none());
    if let Some(fit) = self.fit {
      let pushed = body.map_or_else(Vector3::zeros, |body| body.isometry.rotation.inverse() * self.eyes.pushed());
      scene.set_local_transform(&Self::model_node(), Translation3::from(pushed) * fit);
    }
    let hidden = body.is_some_and(|body| self.eyes.in_head(viewport.eye_position(), &body.isometry));
    for &i in self.gait.iter().flat_map(Gait::head) {
      if let Some(mesh) = scene.get_mesh_mut(&Self::part_node(i)) {
        mesh.only_shadow = hidden;
      }
    }
    // At a wide lens the hole at the neck comes into view.
    if let Some(mesh) = self.gait.as_ref().and_then(Gait::stump).and_then(|i| scene.get_mesh_mut(&Self::part_node(i))) {
      mesh.only_shadow = !hidden;
    }
  }

  /// Direction keys held as `(right, forward)` from `D`/`A` and `W`/`S`, each
  /// in `{-1.0, 0.0, 1.0}`.
  fn direction_keys(input: &InputState) -> (f64, f64) {
    let axis = |plus, minus| (input.is_held(plus) as i8 - input.is_held(minus) as i8) as f64;
    (axis("KeyD", "KeyA"), axis("KeyW", "KeyS"))
  }

  /// World-space forward direction of whoever is active: the nose (`-Z`) of
  /// the craft the player is in, or `self.facing` on foot.
  fn ahead(&self, scene: &Scene) -> Vector3<f64> {
    let craft = self.riding.and_then(|craft| scene.world_transform(craft.node()));
    craft.map_or(self.facing, |craft| craft.isometry.rotation * -Vector3::z())
  }

  /// Snaps `camera` immediately to its resting angle behind and above the
  /// active character or shuttle.
  pub fn rest_camera(&self, scene: &Scene, camera: &mut Viewport) {
    Chase::rest(camera, self.ahead(scene));
  }

  /// Updates the chase camera for a render frame of `dt` (s), gliding back
  /// behind the active character or shuttle once `moved` stays `false`.
  pub fn steer_camera(&mut self, scene: &Scene, camera: &mut Viewport, moved: bool, dt: f64) {
    let ahead = self.ahead(scene);
    self.chase.steer(camera, ahead, moved, dt);
  }

  /// Applies the zoom limits and default distance for what the player is in to
  /// `viewport`.
  pub fn fit_camera(&self, viewport: &mut Viewport) {
    Self::fit_camera_to(viewport, self.riding);
  }

  /// [`Self::fit_camera`] for looking at `craft`, or at the player on foot.
  pub fn fit_camera_to(viewport: &mut Viewport, craft: Option<Craft>) {
    let (min, max, distance, collision) = match craft {
      Some(Craft::Shuttle) => Self::SHUTTLE_ZOOM,
      Some(Craft::Vehicle) => Self::VEHICLE_ZOOM,
      None => Self::PLAYER_ZOOM,
    };
    // Min first, so a lower max can't be clamped up by the old min.
    viewport.set_min_distance(min);
    viewport.set_max_distance(max);
    viewport.set_distance(distance);
    viewport.set_collision_min_distance(collision);
  }

  /// Core per-step update over `dt` (s) using explicit `cam_forward` and
  /// `cam_right` basis vectors (used only on foot; shuttle mode steers in its
  /// own frame). Unlike [`Self::update`], does not update camera zoom or chase
  /// state.
  pub(crate) fn update_with_basis(
    &mut self,
    scene: &mut Scene,
    cam_forward: Vector3<f64>,
    cam_right: Vector3<f64>,
    input: &InputState,
    dt: f64,
  ) -> Option<()> {
    if input.just_pressed("KeyF") {
      let riding = self.riding.is_some();
      self.get_in_or_out(scene);
      if let (true, Some(gait)) = (riding, &mut self.gait) {
        gait.stand();
      }
    }
    if input.just_pressed("KeyE") {
      match self.usable(scene) {
        Some(Use::Hold) => self.stow_or_unload(scene),
        Some(Use::Flip) => Vehicle::set_upright(scene, &self.gravity),
        // The airfield's, so not for the player to slide.
        Some(Use::Door) | None => {}
      }
    }
    self.crouched = self.riding.is_none() && self.crouched != input.just_pressed("KeyC");
    self.going = Self::direction_keys(input) != (0., 0.);
    // Outside it turns round to come back instead.
    self.backward = self.first_person_on_foot() && Self::direction_keys(input).1 < 0.;

    let (gravity, environment) = (self.gravity, self.environment);
    // What's been left goes on by itself: the shuttle flies, the car rolls.
    let controls = |craft| (self.riding == Some(craft)).then_some(input);
    self.flight.cargo = if self.vehicle.stowed() { Vehicle::KERB_MASS } else { 0. };
    let feelers = self.feelers();
    let shuttle = Self::step_shuttle_body(scene, &gravity, &environment, &feelers, &mut self.flight, controls(Craft::Shuttle), dt);
    if let (Some(gear), Some(body)) = (&mut self.gear, scene.get_body(Shuttle::NODE)) {
      let ahead = body.linvel().dot(&(body.rotation() * -Vector3::z()));
      gear.step(self.flight.gear, (shuttle == Some(true)).then_some(ahead), dt);
    }
    self.surfaces.step(self.flight.steering, dt);
    Shuttle::switch_lamps(scene, self.flight.lights);
    self.landed = shuttle.is_some_and(|grounded| grounded)
      && scene.get_body(Shuttle::NODE).is_some_and(|body| body.linvel().norm() < 0.5);
    let vehicle = self.vehicle.step(scene, &gravity, &environment, controls(Craft::Vehicle), dt);
    // It charges beside the shuttle, and in it.
    let near = self.vehicle.stowed() || self.car_in_reach(scene);
    self.vehicle.charge(near, dt);
    match self.riding {
      Some(Craft::Shuttle) => shuttle.map(|_| ()),
      Some(Craft::Vehicle) => vehicle,
      None => Self::step_player_body(
        scene,
        &self.node,
        &gravity,
        &environment,
        &mut self.facing,
        cam_forward,
        cam_right,
        input,
        self.crouched,
        self.eyes.on(),
        dt,
      ),
    }
  }

  /// Returns `true` when `|velocity| * dt > 0.75 * radius` so Rapier sweeps
  /// the collider (CCD) only when it could tunnel through thin terrain.
  fn needs_sweep(velocity: Vector3<f64>, radius: f64, dt: f64) -> bool {
    velocity.norm() * dt > 0.75 * radius
  }

  /// What `F` would get into, as of the last step.
  pub fn aimed(&self) -> Option<Craft> {
    self.aimed
  }

  /// The craft in reach of the player on foot, for an eye at `eye` looking along
  /// `forward`: the nearest to the middle of its view first.
  pub fn offers(&self, scene: &Scene, eye: Point3<f64>, forward: Vector3<f64>) -> Vec<Offer> {
    /// How far (m) to look for what's in the middle of the view.
    const SIGHT: f64 = 100.;
    let Some(player) = scene.get_body(&self.node).filter(|_| self.riding.is_none()) else {
      return Vec::new();
    };
    let player = *player.translation();
    let up = self.gravity.up(player);
    // The camera looks down on the player, so what they face is often over the
    // middle of the view: that counts too, if less than what's in the middle.
    const RAISED: [f64; 6] = [0., 0.1, 0.2, 0.3, 0.4, 0.5];
    const RAISED_OFF: f64 = 0.35;
    let across = forward.cross(&up).try_normalize(1e-6);
    let sights = RAISED.map(|angle| {
      let raise = across.map_or(UnitQuaternion::identity(), |across| UnitQuaternion::from_scaled_axis(across * angle));
      (angle, Ray::new(eye, raise * forward))
    });
    let mut offers: Vec<(Offer, f64)> = Self::REACHES
      .into_iter()
      .filter(|&(craft, _)| self.in_reach(scene, craft))
      .filter_map(|(craft, _)| {
        let center = *scene.get_body(craft.node())?.translation();
        let shape = scene.shape_of(craft.node());
        // In the middle of each, whichever way the player walks round it.
        let at = match craft {
          // Over its roof.
          Craft::Vehicle => center + up * Self::OVER_CAR,
          Craft::Shuttle => center,
        };
        let hit = shape.and_then(|(shape, pose)| {
          sights.iter().find_map(|(angle, sight)| Some((*angle, shape.cast_ray(pose, sight, SIGHT, true)?)))
        });
        let off = hit.map_or_else(|| (at - eye.coords).angle(&forward), |(angle, _)| angle * RAISED_OFF);
        // How far it is in the very middle, to hide what's behind it.
        let middle = hit.filter(|(angle, _)| *angle == 0.).map_or(SIGHT, |(_, distance)| distance);
        Some((Offer { craft, at, off }, middle))
      })
      .collect();
    // One in front of the other hides it.
    let first = offers.iter().map(|(_, hit)| *hit).fold(SIGHT, f64::min);
    for (offer, hit) in &mut offers {
      if *hit > first && *hit < SIGHT {
        offer.off = (offer.at - eye.coords).angle(&forward).max(1e-3);
      }
    }
    offers.sort_by(|(a, _), (b, _)| a.off.total_cmp(&b.off));
    offers.into_iter().map(|(offer, _)| offer).collect()
  }

  /// How high (m) over the middle of the car its prompts are.
  const OVER_CAR: f64 = 0.7;
  /// How near (m) the player must be to the middle of each to get in.
  const REACHES: [(Craft, f64); 2] = [(Craft::Vehicle, Self::GET_IN_DISTANCE), (Craft::Shuttle, Self::BOARD_DISTANCE)];

  fn in_reach(&self, scene: &Scene, craft: Craft) -> bool {
    let (Some(player), Some(body)) = (scene.get_body(&self.node), scene.get_body(craft.node())) else {
      return false;
    };
    let (_, reach) = Self::REACHES[(craft == Craft::Shuttle) as usize];
    (player.translation() - body.translation()).norm() <= reach
  }

  /// Gets into the car or the shuttle if it's looked at and in reach, or out of
  /// the one the player is in. The car must be on its wheels.
  fn get_in_or_out(&mut self, scene: &mut Scene) {
    if self.riding.is_some() {
      return self.get_out(scene);
    }
    let near = self.aimed.filter(|&craft| self.in_reach(scene, craft));
    if let Some(craft) = near.filter(|&craft| craft != Craft::Vehicle || !self.overturned(scene)) {
      self.get_in(scene, craft);
    }
  }

  fn get_in(&mut self, scene: &mut Scene, craft: Craft) {
    let player = scene.take_group(&self.node);
    self.riding = Some(craft);
    if craft == Craft::Vehicle {
      self.vehicle.adrift = true;
      // Seen in the seat, carried along by the car.
      if let Some(mut player) = player {
        (player.body, player.collider) = (None, None);
        let _ = scene.add_group_to(Vehicle::NODE, player.with_transform(Vehicle::seat()));
      }
    } else {
      self.flight.adrift = true;
      self.stashed_player = player;
    }
  }

  /// Puts the player beside the craft they're in, at the car's left door or on the
  /// shuttle's right, facing the way it does: standing on the ground as when they spawn, moving along it with
  /// the craft, or with none below, floating beside it.
  fn get_out(&mut self, scene: &mut Scene) {
    let Some(craft) = self.riding.take() else {
      return;
    };
    let Some(mut player_group) = self.stashed_player.take().or_else(|| scene.take_group(&self.node)) else {
      return;
    };
    let (spawn_pos, spawn_vel) = if let Some(body) = scene.get_body(craft.node()) {
      let craft_pos = *body.translation();
      let up = self.gravity.up(craft_pos);
      let side = body.rotation() * if craft == Craft::Vehicle { -Vector3::x() } else { Vector3::x() };
      let away = (side - up * side.dot(&up))
        .try_normalize(1e-6)
        .unwrap_or_else(|| up.cross(&Vector3::z()).try_normalize(1e-6).unwrap_or_else(Vector3::x));
      self.facing = body.rotation() * -Vector3::z();
      let mut velocity = *body.linvel();
      let beside = craft_pos + away * craft.exit_offset();
      let up = self.gravity.up(beside);
      // Well above any slope between here and the craft.
      let height = craft.exit_offset().max(3.);
      let above = beside + up * height;
      let ground = scene.cast_ray_to_surface(Point3::from(above), -up, 2.5 * height, Some(craft.node()));
      if ground.is_some() {
        velocity -= up * velocity.dot(&up);
      }
      let position = ground.map_or(beside + up * 2., |(depth, _)| above - up * (depth - Self::HEIGHT / 2.));
      (position, velocity)
    } else {
      (vector![0., 25., 0.], Vector3::zeros())
    };
    let mut body = Self::make_body(spawn_pos);
    body.set_linvel(spawn_vel, true);
    let up = self.gravity.up(spawn_pos);
    if let Some(facing) = (self.facing - up * self.facing.dot(&up)).try_normalize(1e-6) {
      self.facing = facing;
      body.set_rotation(UnitQuaternion::face_towards(&-facing, &up), true);
    }
    player_group.body = Some(body);
    player_group.collider = Some(Self::make_collider());
    let _ = scene.add_group(player_group);
  }

  /// Casts downward from body centre `position` up to 1.5 m past the soles
  /// (ignoring `node`). Returns `(gap, slope)`: distance (m) from soles to
  /// ground (negative if buried) and the horizontal slope gradient (rise per
  /// metre along each world axis, so `slope.norm()` is rise over run).
  fn ground_at(
    scene: &Scene,
    node: &str,
    gravity: &Gravity,
    position: Vector3<f64>,
  ) -> Option<(f64, Vector3<f64>)> {
    /// How far (m) below the soles to look.
    const REACH: f64 = 1.5;
    let up = gravity.up(position);
    let (distance, normal) = scene
      .cast_ray_to_surface(Point3::from(position), -up, Self::HEIGHT / 2. + REACH, Some(node))?;
    let rise = normal.dot(&up).max(1e-3);
    Some((distance - Self::HEIGHT / 2., (up * rise - normal) / rise))
  }

  /// Keeps a body moving at `velocity` on its feet over the next `dt`: they
  /// follow the ground exactly, so its speed along the ground is untouched by
  /// the terrain's bumps. Walls (ground rising steeper than
  /// [`Self::MAX_SLOPE`]) stop only the part of the motion into them.
  /// `gap` is how far the soles are above the ground now. Returns the new
  /// velocity, or `None` if the ground drops away and the body should fall.
  fn walk_on(
    scene: &Scene,
    node: &str,
    gravity: &Gravity,
    position: Vector3<f64>,
    velocity: Vector3<f64>,
    gap: f64,
    dt: f64,
  ) -> Option<Vector3<f64>> {
    let up = gravity.up(position);
    let mut along = velocity - up * velocity.dot(&up);
    // Walls the capsule leans on: walk beside them, not up them.
    for normal in scene.contact_normals(node) {
      let away = normal - up * normal.dot(&up);
      let steep = away.norm() > Self::MAX_SLOPE * normal.dot(&up).abs();
      if let Some(away) = away.try_normalize(1e-3).filter(|_| steep) {
        along -= away * along.dot(&away).min(0.);
      }
    }
    // Part of the gap to close in this step.
    let settle = gap * (1. - (-Self::SETTLE_RATE * dt).exp());
    // Enough turns to slide along a wall into a corner and stop there.
    for _ in 0..3 {
      let (next_gap, slope) = Self::ground_at(scene, node, gravity, position + along * dt)?;
      let climb = gap - next_gap;
      let limit = along.norm() * dt * Self::MAX_SLOPE + Self::FOOTING;
      if climb < -limit {
        return None;
      }
      if climb <= limit && (slope.norm() <= Self::MAX_SLOPE || climb <= 0.) {
        // Positions this far from the planet's centre round to about a
        // millimetre, so `climb` shakes by that much: on an even slope take
        // the slope's own, which doesn't.
        let even = slope.dot(&along) * dt;
        let climb = if (climb - even).abs() < Self::EVEN_GROUND { even } else { climb };
        return Some(along + up * ((climb - settle) / dt));
      }
      let uphill = slope.try_normalize(1e-6)?;
      along -= uphill * along.dot(&uphill).max(0.);
    }
    Some(-up * settle / dt)
  }

  /// Advances the player capsule: camera-relative WASD pushes it along the
  /// ground, Space jumps, and [`motion::step`] adds gravity and resistance.
  /// On walkable ground the feet follow it ([`Self::walk_on`]). The capsule
  /// turns smoothly to face where it walks, or `by_view` where the camera looks,
  /// upright.
  #[allow(clippy::too_many_arguments)]
  fn step_player_body(
    scene: &mut Scene,
    node: &str,
    gravity: &Gravity,
    environment: &Environment,
    facing_state: &mut Vector3<f64>,
    cam_forward: Vector3<f64>,
    cam_right: Vector3<f64>,
    input: &InputState,
    crouched: bool,
    by_view: bool,
    dt: f64,
  ) -> Option<()> {
    let body = scene.get_body(node)?;
    let (position, last_velocity) = (*body.translation(), *body.linvel());
    let up = gravity.up(position);
    // Standing: soles on walkable ground. A jump clears it in one step.
    let footing = Self::ground_at(scene, node, gravity, position)
      .filter(|(gap, slope)| {
        // Leaning on a wall can hold the soles up a little.
        let jumping = last_velocity.dot(&up) > Self::JUMP_SPEED / 2.;
        let reach = if scene.has_contact(node) && !jumping { Self::LEG_GAP } else { Self::FOOTING };
        *gap <= reach && slope.norm() <= Self::MAX_SLOPE
      });
    let grounded = footing.is_some();

    // Project camera forward onto the tangent plane perpendicular to `up`.
    let forward = (cam_forward - up * cam_forward.dot(&up))
      .try_normalize(1e-4)
      .or_else(|| up.cross(&cam_right).try_normalize(1e-6))
      .unwrap_or_else(|| {
        let fallback = if up.z.abs() < 0.9 {
          -Vector3::z()
        } else {
          Vector3::x()
        };
        (fallback - up * fallback.dot(&up)).normalize()
      });
    let right = forward.cross(&up).normalize();

    let (dx, dy) = Self::direction_keys(input);
    let mut push = Vector3::zeros();
    if let Some(dir) = (forward * dy + right * dx).try_normalize(1e-6) {
      push = dir * MovementSpeed::from_input(input, crouched).factor();
      *facing_state = dir;
    }
    if by_view {
      *facing_state = forward;
    }

    let state = Body {
      position,
      velocity: last_velocity,
      grounded,
      nose: None,
    };
    // Legs push along the slope, so walking is as fast on it as on the flat.
    if let Some((_, slope)) = footing {
      push /= (1. + slope.norm_squared()).sqrt();
    }
    let mut velocity = motion::step(&state, push, &Self::WALKER, gravity, environment, dt);
    // A body wedged between steep slopes has no footing but can jump out.
    if input.just_pressed("Space") && (grounded || scene.has_contact(node)) {
      velocity += up * (Self::JUMP_SPEED - velocity.dot(&up));
    } else if let Some((gap, _)) = footing {
      velocity = Self::walk_on(scene, node, gravity, position, velocity, gap, dt).unwrap_or(velocity);
    }

    let facing = (*facing_state - up * facing_state.dot(&up))
      .try_normalize(1e-6)
      .unwrap_or(forward);
    *facing_state = facing;
    let target_rot = UnitQuaternion::face_towards(&-facing, &up);
    let body = scene.get_body_mut(node)?;
    let smooth_rot = body
      .rotation()
      .slerp(&target_rot, (if by_view { Self::EYES_ROT_SMOOTH } else { Self::PLAYER_ROT_SMOOTH } * dt).min(1.));
    body.set_rotation(smooth_rot, true);
    body.set_linvel(velocity, true);
    body.enable_ccd(Self::needs_sweep(velocity, Self::RADIUS, dt));
    Some(())
  }

  /// Samples fixed terrain vertically (`±15` m) at each feeler below 1.5 m
  /// above the shuttle origin. Returns empty when a `±60` m check at the
  /// origin finds no terrain.
  fn feel_ground(scene: &Scene, gravity: &Gravity, pose: &Isometry3<f64>, feelers: &[Vector3<f64>]) -> Vec<Felt> {
    /// Ray half-length (m) above and below each feeler, wider than one step's travel.
    const REACH: f64 = 15.;
    /// Maximum local-up height (m) above the shuttle origin for a feeler to be
    /// queried (skips upper features like the tail fin when upright).
    const TOP: f64 = 1.5;
    let up = gravity.up(pose.translation.vector);
    let below = |p: Vector3<f64>, reach: f64| {
      let top = p + up * reach;
      let (distance, normal) = scene.cast_ray_to_fixed(Point3::from(top), -up, 2. * reach)?;
      Some(Felt { point: top - up * distance, normal, gap: (distance - reach) * normal.dot(&up) })
    };
    if below(pose.translation.vector, 4. * REACH).is_none() {
      return Vec::new();
    }
    let felt = feelers.iter().map(|p| pose.rotation * p).filter(|p| p.dot(&up) < TOP);
    felt.filter_map(|p| below(pose.translation.vector + p, REACH)).collect()
  }

  /// Returns the smallest rotation of `attitude` that aligns the hull's `+Y`
  /// axis with the normal of the least-squares plane fitted to `under`.
  /// Returns `None` with fewer than 3 non-collinear points or if the fitted
  /// slope exceeds 45°.
  pub(super) fn flat_on(attitude: UnitQuaternion<f64>, up: Vector3<f64>, under: &[Vector3<f64>]) -> Option<UnitQuaternion<f64>> {
    let middle = under.iter().sum::<Vector3<f64>>() / under.len().max(1) as f64;
    let (right, back) = (attitude * Vector3::x(), attitude * Vector3::z());
    let (a, b) = (right - up * right.dot(&up), back - up * back.dot(&up));
    // Least squares: height = x·slope_a + y·slope_b.
    let (mut xx, mut xy, mut yy, mut xh, mut yh) = (0., 0., 0., 0., 0.);
    for p in under {
      let d = p - middle;
      let (x, y, h) = (d.dot(&a), d.dot(&b), d.dot(&up));
      xx += x * x;
      xy += x * y;
      yy += y * y;
      xh += x * h;
      yh += y * h;
    }
    let det = xx * yy - xy * xy;
    if det < 1e-3 * xx * yy || under.len() < 3 {
      return None;
    }
    let slope = a * ((xh * yy - yh * xy) / det) + b * ((yh * xx - xh * xy) / det);
    if slope.norm() > 1. {
      return None;
    }
    Some(UnitQuaternion::rotation_between(&(attitude * Vector3::y()), &(up - slope))? * attitude)
  }

  /// Adjusts `velocity` over `dt` (s) so no feeler in `ground` penetrates the
  /// surface (lifting buried points gently out), then applies longitudinal and
  /// lateral surface friction from `grip` proportional to the normal impulse.
  fn keep_above(ground: &[Felt], velocity: Vector3<f64>, grip: &Grip, dt: f64) -> Vector3<f64> {
    /// Fraction of burial depth resolved per step and maximum unbury speed (m/s).
    const LIFT: (f64, f64) = (0.2, 6.);
    let mut out = velocity;
    // Each point in turn can push it into another: a few rounds settle it.
    for _ in 0..6 {
      for felt in ground {
        let least = if felt.gap > 0. { -felt.gap / dt } else { (-felt.gap * LIFT.0 / dt).min(LIFT.1) };
        out += felt.normal * (least - out.dot(&felt.normal)).max(0.);
      }
    }
    let push = out - velocity;
    let Some(normal) = push.try_normalize(1e-6) else {
      return out;
    };
    let along = out - normal * out.dot(&normal);
    let nose = (grip.nose - normal * grip.nose.dot(&normal)).try_normalize(1e-6);
    let ahead = nose.map_or_else(Vector3::zeros, |n| n * along.dot(&n));
    let slowed = |v: Vector3<f64>, friction: f64| v * (1. - friction * push.norm() / v.norm().max(1e-6)).max(0.);
    out - along + slowed(ahead, grip.along) + slowed(along - ahead, grip.side)
  }

  /// Advances the shuttle rigid body by `dt` (s) using [`Flight::step`]. When
  /// `input` is `Some`, processes switches (`H`, `G`, `T`) and
  /// [`Controls::from_input`]; when `None` (nobody aboard), it goes on as it was
  /// left, engines and all, and once stopped at idle is parked, with full grip
  /// ([`GRIP`]).
  ///
  /// Terrain contact is resolved via [`Self::keep_above`] (adding the reaction
  /// acceleration to `flight.felt`) rather than Rapier's mesh collider. While
  /// grounded without pitch-up or roll input, the hull settles flat onto the
  /// slope at [`Self::SHUTTLE_SETTLE_RATE`].
  fn step_shuttle_body(
    scene: &mut Scene,
    gravity: &Gravity,
    environment: &Environment,
    feelers: &[Vector3<f64>],
    flight: &mut Flight,
    input: Option<&InputState>,
    dt: f64,
  ) -> Option<bool> {
    let pose = *scene.get_body(Shuttle::NODE)?.position();
    let ground = Self::feel_ground(scene, gravity, &pose, feelers);
    let grounded = ground.iter().any(|g| g.gap < Self::FOOTING);
    let body = scene.get_body_mut(Shuttle::NODE)?;
    let position = *body.translation();
    let velocity = *body.linvel();
    let up = gravity.up(position);

    let attitude = *body.rotation();
    let controls = match input {
      Some(input) => {
        flight.switch(input, grounded);
        Controls::from_input(input)
      }
      None => Controls { unattended: true, ..Default::default() },
    };
    let pose = Pose { position, velocity, attitude, grounded };
    let (velocity, mut attitude) = flight.step(&pose, &controls, gravity, environment, dt);
    if grounded && controls.turn.x <= 0. && controls.turn.z == 0. {
      let under: Vec<_> = ground.iter().map(|g| g.point).collect();
      let flat = Self::flat_on(attitude, up, &under).unwrap_or(attitude);
      attitude = attitude.slerp(&flat, (Self::SHUTTLE_SETTLE_RATE * dt).min(1.));
    }
    let mut grip = flight.grip(attitude);
    flight.adrift &= input.is_some() || !flight.braking;
    if input.is_none() && !flight.adrift {
      // Parked: brakes on, enough to hold it on any slope it can stand on.
      grip.along = GRIP;
    }
    let kept = Self::keep_above(&ground, velocity, &grip, dt);
    // The ground's push is felt too.
    flight.felt += (kept - velocity) / dt;
    let velocity = kept;
    body.set_rotation(attitude, true);
    body.set_linvel(velocity, true);
    Some(grounded)
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::game::ThrottleMode;
  use crate::input::Event;

  fn scene_with_player(pos: Vector3<f64>) -> Scene {
    let mut scene = Scene::new();
    let body = RigidBodyBuilder::dynamic()
      .sleeping(false)
      .translation(pos)
      .additional_mass(1.)
      .linear_damping(0.)
      .lock_rotations()
      .build();
    scene
      .add_group(Group::new(Player::NODE).with_body(body).with_collider(Player::make_collider()))
      .unwrap();
    scene
  }

  #[test]
  fn pulls_toward_planet_center_and_orients_up() {
    let center = vector![0., -100., 0.];
    // Place player on the +X equator of the planet.
    let mut scene = scene_with_player(vector![100., -100., 0.]);
    let mut player = Player::new(Player::NODE, Gravity::new(center, 100.));
    let input = InputState::default();

    for _ in 0..40 {
      player
        .update_with_basis(&mut scene, -Vector3::z(), Vector3::x(), &input, Player::DT)
        .unwrap();
    }

    let body = scene.get_body(Player::NODE).unwrap();
    // Radial up is +X, so gravity pulls along -X.
    assert!(body.linvel().x < 0., "expected velocity toward center (-X), got {:?}", body.linvel());
    let body_up = body.rotation() * Vector3::y();
    assert!((body_up - Vector3::x()).norm() < 1e-2, "expected body +Y along +X, got {body_up:?}");
  }

  #[test]
  fn a_and_d_flip_nose_left_and_right() {
    let center = vector![0., -100., 0.];
    let mut scene = scene_with_player(vector![0., 0., 0.]);
    let mut player = Player::new(Player::NODE, Gravity::new(center, 100.));
    let mut input = InputState::default();

    // Press D -> nose (-Z) smoothly interpolates toward right (+X).
    input.apply([Event::KeyDown("KeyD".to_owned())]);
    for _ in 0..40 {
      player
        .update_with_basis(&mut scene, -Vector3::z(), Vector3::x(), &input, Player::DT)
        .unwrap();
    }
    let nose_right = scene.get_body(Player::NODE).unwrap().rotation() * (-Vector3::z());
    assert!((nose_right - Vector3::x()).norm() < 1e-2, "D should face +X, got {nose_right:?}");

    // Release D, press A -> nose (-Z) smoothly interpolates to left (-X).
    input.apply([Event::KeyUp("KeyD".to_owned()), Event::KeyDown("KeyA".to_owned())]);
    for _ in 0..40 {
      player
        .update_with_basis(&mut scene, -Vector3::z(), Vector3::x(), &input, Player::DT)
        .unwrap();
    }
    let nose_left = scene.get_body(Player::NODE).unwrap().rotation() * (-Vector3::z());
    assert!((nose_left - (-Vector3::x())).norm() < 1e-2, "A should face -X, got {nose_left:?}");
  }

  #[test]
  fn jump_applies_upward_velocity_when_grounded() {
    let center = vector![0., -100., 0.];
    let mut scene = scene_with_player(vector![0., 1., 0.]);
    // Add a fixed ground collider right underneath the player.
    let ground_body = RigidBodyBuilder::fixed().translation(vector![0., -0.5, 0.]).build();
    let ground_collider = ColliderBuilder::cuboid(10., 0.5, 10.).build();
    scene
      .add_group(Group::new("ground").with_body(ground_body).with_collider(ground_collider))
      .unwrap();

    let mut player = Player::new(Player::NODE, Gravity::new(center, 100.));
    let mut input = InputState::default();

    // Let gravity pull the player onto the ground until contact is established.
    for _ in 0..30 {
      player
        .update_with_basis(&mut scene, -Vector3::z(), Vector3::x(), &input, Player::DT)
        .unwrap();
      scene.physics();
    }
    let soles = scene.get_body(Player::NODE).unwrap().translation().y - Player::HEIGHT / 2.;
    assert!(soles.abs() < 0.01, "player should stand on the ground, soles at {soles}");

    // Press Space to jump.
    input.apply([Event::KeyDown("Space".to_owned())]);
    player
      .update_with_basis(&mut scene, -Vector3::z(), Vector3::x(), &input, Player::DT)
      .unwrap();
    let vel_y = scene.get_body(Player::NODE).unwrap().linvel().y;
    assert!((vel_y - Player::JUMP_SPEED).abs() < 1e-4, "expected jump velocity, got {vel_y}");
  }

  #[test]
  fn the_legs_reach_from_the_collider_to_the_ground() {
    let scene = scene_with_player(vector![0., 1., 0.]);
    let (shape, pose) = Player::legs(&scene).unwrap();
    let legs = shape.compute_aabb(&pose);
    let (body, at, _) = scene.colliders().into_iter().find(|(_, _, moves)| *moves).unwrap();
    assert!(legs.mins.y.abs() < 1e-6, "soles at {}", legs.mins.y);
    assert!((legs.maxs.y - body.compute_aabb(&at).mins.y).abs() < 1e-6);
  }

  #[test]
  fn walking_and_running_reach_the_speeds_their_animations_expect() {
    for (keys, expected) in [(&["KeyW"][..], 2.5), (&["KeyW", "ShiftLeft"], 11.2)] {
      let mut scene = scene_with_player(vector![0., 1., 0.]);
      let ground = Group::new("ground").with_collider(ColliderBuilder::cuboid(500., 1., 500.).translation(vector![0., -1., 0.]).build());
      scene.add_group(ground).unwrap();
      // A planet so big it's flat here.
      let mut player = Player::new(Player::NODE, Gravity::new(vector![0., -1e6, 0.], 1e6));
      let mut input = InputState::default();
      input.apply(keys.iter().map(|key| Event::KeyDown(key.to_string())));
      for _ in 0..180 {
        player.update_with_basis(&mut scene, -Vector3::z(), Vector3::x(), &input, Player::DT).unwrap();
        scene.physics();
      }
      let speed = scene.get_body(Player::NODE).unwrap().linvel().norm();
      assert!((speed / expected - 1.).abs() < 0.05, "{keys:?}: {speed} m/s");
    }
  }

  #[test]
  fn leaving_the_shuttle_puts_them_on_the_ground_beside_it() {
    // On the side of a planet, where up is +X, with the nose to +Y.
    let up = Vector3::x();
    let turn = UnitQuaternion::face_towards(&-Vector3::y(), &up);
    for ground in [Some(0.), Some(-4.), None] {
      let mut scene = scene_with_player(vector![6., 0., 5.]);
      let shuttle = RigidBodyBuilder::dynamic().translation(vector![5., 0., 0.]).rotation(turn.scaled_axis()).additional_mass(5.).build();
      scene.add_group(Group::new(Shuttle::NODE).with_body(shuttle).with_collider(Shuttle::test_hull().0)).unwrap();
      if let Some(height) = ground {
        let slab = ColliderBuilder::cuboid(1., 200., 200.).translation(vector![height - 1., 0., 0.]).build();
        scene.add_group(Group::new("ground").with_collider(slab)).unwrap();
      }
      scene.refresh_queries();
      let mut player = Player::new(Player::NODE, Gravity::new(vector![-1e6, 0., 0.], 1e6));
      player.aimed = Some(Craft::Shuttle);
      player.get_in_or_out(&mut scene);
      assert!(player.in_shuttle());
      player.get_in_or_out(&mut scene);
      let body = scene.get_body(Player::NODE).unwrap();
      let soles = body.translation().x - Player::HEIGHT / 2.;
      let expected = ground.map_or(6., |height| height);
      assert!((soles - expected).abs() < 0.05, "ground {ground:?}: soles at {soles}");
      let right = turn * Vector3::x();
      assert!((body.translation().dot(&right) - Craft::Shuttle.exit_offset()).abs() < 0.01, "on its right");
      assert!((body.rotation() * Vector3::y() - up).norm() < 1e-4, "upright at once");
      assert!((body.rotation() * -Vector3::z() - Vector3::y()).norm() < 1e-4, "facing as the shuttle does");
    }
  }

  #[test]
  fn what_they_leave_goes_on_without_them() {
    let mut scene = scene_with_player(vector![2.5, 1., 0.]);
    let ground = ColliderBuilder::cuboid(3000., 1., 3000.).translation(vector![0., -1., 0.]).build();
    scene.add_group(Group::new("ground").with_collider(ground)).unwrap();
    // High over the ground, in the thin of the air.
    let high = Isometry3::translation(0., 20_000., 0.);
    let shuttle = RigidBodyBuilder::dynamic().position(high).additional_mass(5.).build();
    scene.add_group(Group::new(Shuttle::NODE).with_body(shuttle).with_collider(Shuttle::test_hull().0)).unwrap();
    let mut player = Player::new(Player::NODE, Gravity::new(vector![0., -1e6, 0.], 1e6)).with_vehicle(Vehicle::new(Some(Vehicle::bare_group())));
    player.place_vehicle(&mut scene, Isometry3::translation(0., Vehicle::HEIGHT, 0.));
    scene.refresh_queries();
    let speed = |scene: &Scene, node: &str| scene.get_body(node).unwrap().linvel().norm();
    let run = |player: &mut Player, scene: &mut Scene, seconds: f64| {
      for _ in 0..(seconds / Player::DT) as usize {
        player.update_with_basis(scene, -Vector3::z(), Vector3::x(), &InputState::default(), Player::DT).unwrap();
        scene.physics();
      }
    };

    player.get_in(&mut scene, Craft::Vehicle);
    scene.get_body_mut(Vehicle::NODE).unwrap().set_linvel(vector![0., 0., -15.], true);
    player.get_out(&mut scene);
    run(&mut player, &mut scene, 5.);
    let rolling = speed(&scene, Vehicle::NODE);
    assert!((8. ..15.).contains(&rolling), "rolls on, slowing a little: {rolling}");
    run(&mut player, &mut scene, 40.);
    assert!(speed(&scene, Vehicle::NODE) < 0.1, "till it stands");

    for mode in [ThrottleMode::Auto, ThrottleMode::Hold] {
      // It has fallen meanwhile: up again.
      let body = scene.get_body_mut(Shuttle::NODE).unwrap();
      body.set_position(high, true);
      body.set_linvel(Vector3::zeros(), true);
      body.set_angvel(Vector3::zeros(), true);
      player.get_in(&mut scene, Craft::Shuttle);
      (player.flight.mode, player.flight.throttle) = (mode, 1.);
      let before = speed(&scene, Shuttle::NODE);
      player.get_out(&mut scene);
      run(&mut player, &mut scene, 5.);
      let after = speed(&scene, Shuttle::NODE);
      assert!(player.flight.throttle == 1. && after > before + 20., "{mode:?}: {before} to {after}");
    }
  }

  #[test]
  fn f_gets_into_the_car_when_its_near_and_out_beside_it() {
    let mut scene = scene_with_player(vector![2., 1., 0.]);
    let ground = ColliderBuilder::cuboid(200., 1., 200.).translation(vector![0., -1., 0.]).build();
    scene.add_group(Group::new("ground").with_collider(ground)).unwrap();
    let shuttle = RigidBodyBuilder::dynamic().translation(vector![15., 5., 0.]).lock_rotations().build();
    scene.add_group(Group::new(Shuttle::NODE).with_body(shuttle)).unwrap();
    let mut player = Player::new(Player::NODE, Gravity::new(vector![0., -1e6, 0.], 1e6)).with_vehicle(Vehicle::new(Some(Vehicle::bare_group())));
    player.aimed = Some(Craft::Vehicle);
    player.place_vehicle(&mut scene, Isometry3::translation(0., Vehicle::HEIGHT, 0.));
    scene.refresh_queries();
    player.get_in_or_out(&mut scene);
    assert_eq!((player.riding(), player.active_node()), (Some(Craft::Vehicle), Vehicle::NODE), "the car, though the shuttle's in reach");
    assert!(!player.in_shuttle() && scene.get_body(Player::NODE).is_none());
    let mut input = InputState::default();
    input.apply([Event::KeyDown("KeyW".to_owned())]);
    for _ in 0..60 {
      player.update_with_basis(&mut scene, Vector3::x(), Vector3::z(), &input, Player::DT).unwrap();
      scene.physics();
    }
    let car = *scene.get_body(Vehicle::NODE).unwrap().translation();
    assert!(car.z < -3. && car.x.abs() < 0.1, "along its nose, not the camera: {car:?}");
    player.get_in_or_out(&mut scene);
    let body = scene.get_body(Player::NODE).unwrap();
    let from = body.translation() - car;
    assert!((from.x + 1.8).abs() < 0.05 && from.z.abs() < 0.05, "at its left door: {from:?}");
    assert!((body.translation().y - Player::HEIGHT / 2.).abs() < 0.01, "on the ground");
    assert!(body.linvel().z < -5., "moving with it");
    // Walked off out of reach of the car, it's the shuttle.
    scene.get_body_mut(Player::NODE).unwrap().set_translation(vector![15., 1., 8.], true);
    player.get_in_or_out(&mut scene);
    assert!(player.riding().is_none(), "not while looking back at the car");
    player.aimed = Some(Craft::Shuttle);
    player.get_in_or_out(&mut scene);
    assert!(player.in_shuttle());
  }

  #[test]
  fn x_stows_the_car_in_the_landed_shuttle_and_puts_it_down_again() {
    let mut scene = scene_with_player(vector![14., 1., 0.]);
    let ground = ColliderBuilder::cuboid(200., 1., 200.).translation(vector![0., -1., 0.]).build();
    scene.add_group(Group::new("ground").with_collider(ground)).unwrap();
    let shuttle = RigidBodyBuilder::dynamic().translation(vector![0., 1., 0.]).lock_rotations().build();
    scene.add_group(Group::new(Shuttle::NODE).with_body(shuttle)).unwrap();
    let mut player = Player::new(Player::NODE, Gravity::new(vector![0., -1e6, 0.], 1e6)).with_vehicle(Vehicle::new(Some(Vehicle::bare_group())));
    player.shuttle_feelers = vec![vector![-2., -1., -5.], vector![2., -1., -5.], vector![0., -1., 5.]];
    player.place_vehicle(&mut scene, Isometry3::translation(12., Vehicle::HEIGHT, 3.));
    player.set_vehicle_battery(0.5);
    scene.refresh_queries();
    fn press(player: &mut Player, scene: &mut Scene, key: &str) {
      let mut input = InputState::default();
      input.apply([Event::KeyDown(key.to_owned())]);
      for i in 0..30 {
        if i == 1 {
          input = InputState::default();
        }
        player.update_with_basis(scene, Vector3::x(), Vector3::z(), &input, Player::DT).unwrap();
        scene.physics();
      }
    }
    player.aimed = Some(Craft::Shuttle);
    // The shuttle settles first.
    press(&mut player, &mut scene, "KeyP");
    press(&mut player, &mut scene, "KeyE");
    assert!(player.vehicle().stowed(), "from on foot, beside the shuttle");
    assert_eq!(player.flight().cargo, Vehicle::KERB_MASS, "which weighs that much more");
    // Standing where it would go, it goes farther on.
    scene.get_body_mut(Player::NODE).unwrap().set_translation(vector![11.5, 1., -5.], true);
    press(&mut player, &mut scene, "KeyE");
    let (car, walker) = (scene.get_body(Vehicle::NODE).unwrap().translation(), scene.get_body(Player::NODE).unwrap().translation());
    assert!((car - walker).norm() > Vehicle::REACH, "{car:?} on {walker:?}");
    player.ride(&mut scene, Some(Craft::Shuttle));
    press(&mut player, &mut scene, "KeyE");
    assert!(player.vehicle().stowed() && scene.get_body(Vehicle::NODE).is_none());

    // By the hangar's door, that's what E is for.
    player.set_by_door(Some(true));
    press(&mut player, &mut scene, "KeyE");
    assert!(player.vehicle().stowed() && player.usable(&scene) == Some(Use::Door));
    player.set_by_door(None);
    assert_eq!(player.usable(&scene), Some(Use::Hold));

    // Up in the air it stays aboard.
    scene.get_body_mut(Shuttle::NODE).unwrap().set_translation(vector![0., 500., 0.], true);
    press(&mut player, &mut scene, "KeyE");
    assert!(player.vehicle().stowed() && !player.hold(&scene).ready);

    let shuttle = scene.get_body_mut(Shuttle::NODE).unwrap();
    shuttle.set_translation(vector![50., 1., 0.], true);
    shuttle.set_linvel(Vector3::zeros(), true);
    press(&mut player, &mut scene, "KeyW");
    let shuttle = scene.get_body_mut(Shuttle::NODE).unwrap();
    shuttle.set_translation(vector![50., 1., 0.], true);
    shuttle.set_linvel(Vector3::zeros(), true);
    player.flight.throttle = 0.;
    press(&mut player, &mut scene, "Space");
    assert_eq!(player.hold(&scene), Hold { stowed: true, ready: true });
    press(&mut player, &mut scene, "KeyE");
    let car = scene.get_body(Vehicle::NODE).unwrap();
    let from = car.translation() - scene.get_body(Shuttle::NODE).unwrap().translation();
    assert!((from.x - 11.5).abs() < 0.3 && (from.z + 5.).abs() < 0.3, "ahead of its right wing: {from:?}");
    assert!((car.translation().y - Vehicle::HEIGHT).abs() < 0.1 && !player.vehicle().stowed() && player.flight().cargo == 0.);
    let charge = player.vehicle().battery();
    assert!((0.55..0.65).contains(&charge), "charged since, aboard and beside it: {charge}");
    let far = Isometry3::translation(50. + Player::STOW_DISTANCE + 5., Vehicle::HEIGHT, 0.);
    player.place_vehicle(&mut scene, far);
    press(&mut player, &mut scene, "KeyE");
    assert!(player.vehicle().battery() <= charge && !player.vehicle().stowed(), "neither from too far off");
  }

  #[test]
  fn the_overturned_car_is_flipped_from_outside_before_anyone_gets_in() {
    let mut scene = scene_with_player(vector![3., 1., 0.]);
    let mut player = Player::new(Player::NODE, Gravity::new(vector![0., -1e6, 0.], 1e6)).with_vehicle(Vehicle::new(Some(Vehicle::bare_group())));
    player.place_vehicle(&mut scene, Isometry3::translation(0., 2., 0.));
    assert!(player.stuck(&scene).is_none());
    let over = UnitQuaternion::from_axis_angle(&Vector3::z_axis(), 3.);
    scene.get_body_mut(Vehicle::NODE).unwrap().set_rotation(over, true);
    fn press(player: &mut Player, scene: &mut Scene, key: &str) -> bool {
      let mut input = InputState::default();
      input.apply([Event::KeyDown(key.to_owned())]);
      player.update_with_basis(scene, Vector3::x(), Vector3::z(), &input, Player::DT).unwrap();
      !Vehicle::overturned(scene, &player.gravity)
    }
    player.aimed = Some(Craft::Vehicle);
    press(&mut player, &mut scene, "KeyF");
    assert_eq!(player.riding(), None, "not on its roof");
    // Not while it's still tumbling.
    scene.get_body_mut(Vehicle::NODE).unwrap().set_angvel(vector![0., 0., 3.], true);
    assert!(!player.flippable(&scene) && !press(&mut player, &mut scene, "KeyE"));
    let still = |scene: &mut Scene| {
      let body = scene.get_body_mut(Vehicle::NODE).unwrap();
      body.set_linvel(Vector3::zeros(), true);
      body.set_angvel(Vector3::zeros(), true);
    };
    still(&mut scene);
    // Overturned with the driver in it, they get out first.
    player.ride(&mut scene, Some(Craft::Vehicle));
    assert!(player.stuck(&scene).is_some_and(|at| at.y > 2.5) && !press(&mut player, &mut scene, "KeyE"));
    press(&mut player, &mut scene, "KeyF");
    still(&mut scene);
    assert!(player.riding().is_none() && press(&mut player, &mut scene, "KeyE"));
    player.aimed = None;
    press(&mut player, &mut scene, "KeyF");
    assert_eq!(player.riding(), None, "not looked at");
    player.aimed = Some(Craft::Vehicle);
    press(&mut player, &mut scene, "KeyF");
    assert_eq!(player.riding(), Some(Craft::Vehicle));
  }

  #[test]
  fn what_is_in_the_middle_of_the_view_is_offered_first() {
    let mut scene = scene_with_player(vector![2.5, 1., 0.]);
    let shuttle = RigidBodyBuilder::dynamic().translation(vector![15., 5., 0.]).lock_rotations().build();
    scene.add_group(Group::new(Shuttle::NODE).with_body(shuttle).with_collider(Shuttle::test_hull().0)).unwrap();
    let mut player = Player::new(Player::NODE, Gravity::new(vector![0., -1e6, 0.], 1e6)).with_vehicle(Vehicle::new(Some(Vehicle::bare_group())));
    player.place_vehicle(&mut scene, Isometry3::translation(0., Vehicle::HEIGHT, 0.));
    scene.refresh_queries();
    let eye = Point3::new(2.5, 3., 5.);
    let crafts = |player: &Player, scene: &Scene, at: Vector3<f64>| -> Vec<(Craft, f64)> {
      player.offers(scene, eye, (at - eye.coords).normalize()).iter().map(|offer| (offer.craft, offer.off)).collect()
    };
    for (at, first) in [(vector![0., 0.6, 0.], Craft::Vehicle), (vector![15., 5., 0.], Craft::Shuttle)] {
      let offers = crafts(&player, &scene, at);
      assert_eq!((offers.len(), offers[0]), (2, (first, 0.)), "{offers:?}");
      assert!(offers[1].1 > 0.3, "{offers:?}");
      player.aimed = Some(first);
      player.get_in_or_out(&mut scene);
      assert_eq!(player.riding(), Some(first));
      assert!(crafts(&player, &scene, at).is_empty(), "none while in one");
      player.get_in_or_out(&mut scene);
      scene.get_body_mut(Player::NODE).unwrap().set_translation(vector![2.5, 1., 0.], true);
    }
    // Under the shuttle, as the camera looks down, still counts; off to the side doesn't.
    let ahead = vector![15., 5., 0.] - eye.coords;
    let right = ahead.cross(&Vector3::y()).normalize();
    let off = |axis: Vector3<f64>, angle: f64| {
      let way = UnitQuaternion::from_scaled_axis(axis * angle) * ahead;
      crafts(&player, &scene, eye.coords + way).into_iter().find(|(craft, _)| *craft == Craft::Shuttle).unwrap().1
    };
    assert!(off(right, -0.4) < Offer::AIM && off(Vector3::y(), -1.3) > Offer::AIM, "{} {}", off(right, -0.4), off(Vector3::y(), -1.3));
    // The prompts stay put as the player walks about.
    let places = |player: &Player, scene: &Scene| {
      let mut offers = player.offers(scene, eye, -Vector3::z());
      offers.sort_by(|a, b| a.at.x.total_cmp(&b.at.x));
      offers.iter().map(|offer| offer.at).collect::<Vec<_>>()
    };
    let before = places(&player, &scene);
    scene.get_body_mut(Player::NODE).unwrap().set_translation(vector![1., 1., 3.], true);
    for (a, b) in before.iter().zip(places(&player, &scene)) {
      assert!((a - b).norm() < 0.01, "{a:?} to {b:?}");
    }
    assert_eq!(before.len(), 2);
    // Too far from the car, near enough to the shuttle.
    scene.get_body_mut(Player::NODE).unwrap().set_translation(vector![6., 1., 0.], true);
    assert_eq!(crafts(&player, &scene, vector![0., 0.6, 0.]).len(), 1);
  }

  #[test]
  fn c_crouches_until_pressed_again() {
    let mut scene = scene_with_player(vector![0., 0., 0.]);
    let mut player = Player::new(Player::NODE, Gravity::new(vector![0., -100., 0.], 100.));
    let mut input = InputState::default();
    let mut step = |event: Event| {
      input.apply([event]);
      player.update_with_basis(&mut scene, -Vector3::z(), Vector3::x(), &input, Player::DT).unwrap();
      player.crouched
    };
    assert!(step(Event::KeyDown("KeyC".to_owned())));
    assert!(step(Event::KeyUp("KeyC".to_owned())), "stays down");
    assert!(!step(Event::KeyDown("KeyC".to_owned())), "up again");
    assert!(!step(Event::KeyUp("KeyC".to_owned())));
  }

  #[test]
  fn key_f_switches_to_shuttle_despawns_player_and_respawns_on_exit() {
    let center = vector![0., -100., 0.];
    let mut scene = scene_with_player(vector![0., 0., 0.]);
    let shuttle_body = RigidBodyBuilder::dynamic()
      .sleeping(false)
      .translation(vector![15., 0., 0.])
      .additional_mass(5.)
      .linear_damping(0.)
      .lock_rotations()
      .build();
    scene
      .add_group(
        Group::new(Shuttle::NODE)
          .with_body(shuttle_body)
          .with_collider(Shuttle::test_hull().0),
      )
      .unwrap();

    let mut player = Player::new(Player::NODE, Gravity::new(center, 100.));
    player.aimed = Some(Craft::Shuttle);
    let mut input = InputState::default();

    // Press F while nearby -> board shuttle, despawn player, active node becomes Shuttle::NODE.
    input.apply([Event::KeyDown("KeyF".to_owned())]);
    player
      .update_with_basis(&mut scene, -Vector3::z(), Vector3::x(), &input, Player::DT)
      .unwrap();
    assert!(player.in_shuttle());
    assert_eq!(player.active_node(), Shuttle::NODE);
    assert!(scene.get_body(Player::NODE).is_none(), "player should be despawned in shuttle");

    // Hold W while in shuttle with camera looking sideways (+X) -> shuttle still moves along its own heading (-Z), not camera!
    input.apply([Event::KeyUp("KeyF".to_owned()), Event::KeyDown("KeyW".to_owned())]);
    for _ in 0..90 {
      player
        .update_with_basis(&mut scene, Vector3::x(), Vector3::z(), &input, Player::DT)
        .unwrap();
      input.clear_edge_events();
    }
    let vel = *scene.get_body(Shuttle::NODE).unwrap().linvel();
    assert!(
      vel.z < -5. && vel.x <= 0.,
      "shuttle W must follow shuttle heading (-Z), not camera (+X), got {vel:?}"
    );

    // Press F again -> exit shuttle, respawn player next to shuttle, active node returns to Player::NODE.
    input.apply([Event::KeyUp("KeyW".to_owned()), Event::KeyDown("KeyF".to_owned())]);
    player
      .update_with_basis(&mut scene, -Vector3::z(), Vector3::x(), &input, Player::DT)
      .unwrap();
    assert!(!player.in_shuttle());
    assert_eq!(player.active_node(), Player::NODE);
    assert_eq!(player.camera_target_node(), "player_head");
    let p_pos = *scene.get_body(Player::NODE).expect("player should respawn").translation();
    let s_pos = *scene.get_body(Shuttle::NODE).unwrap().translation();
    let dist = (p_pos - s_pos).norm();
    assert!(dist > 10.0 && dist < 20.0, "player should respawn next to shuttle, dist = {dist}");
  }

  #[test]
  fn player_is_two_metres_soles_to_crown_and_camera_targets_head() {
    let collider = 2. * (Player::HALF_HEIGHT + Player::RADIUS) + Player::LEG_GAP;
    assert!((collider - Player::HEIGHT).abs() < 1e-5, "legs and collider cover the whole body");
    let clearance = (Player::LEG_GAP + Player::RADIUS) / (1. + Player::MAX_SLOPE.powi(2)).sqrt();
    assert!(clearance > Player::RADIUS, "the collider clears the steepest walkable slope");
    assert!(Player::HEAD_HEIGHT < Player::HEIGHT / 2., "the camera's head target is inside the body");
    let player = Player::new(Player::NODE, Gravity::new(Vector3::zeros(), 100.));
    assert_eq!(player.camera_target_node(), "player_head");
    let in_shuttle = player.with_shuttle_start(Group::new(Player::NODE));
    assert_eq!(in_shuttle.camera_target_node(), Shuttle::NODE);
  }

  #[test]
  fn walking_into_the_parked_shuttle_stops_beside_it() {
    let mut scene = scene_with_player(vector![12., 1., -8.]);
    let ground = RigidBodyBuilder::fixed().translation(vector![0., -0.5, 0.]).build();
    scene
      .add_group(Group::new("ground").with_body(ground).with_collider(ColliderBuilder::cuboid(50., 0.5, 50.).build()))
      .unwrap();
    let parked = RigidBodyBuilder::fixed().translation(vector![0., Shuttle::RIDE_HEIGHT, 0.]).build();
    scene
      .add_group(Group::new("parked").with_body(parked).with_collider(Shuttle::test_hull().0))
      .unwrap();
    scene.physics();
    // A big planet, so the ground is as good as flat.
    let mut player = Player::new(Player::NODE, Gravity::new(vector![0., -10_000., 0.], 10_000.));
    let mut input = InputState::default();
    input.apply([Event::KeyDown("KeyW".to_owned())]);
    for _ in 0..240 {
      player.update_with_basis(&mut scene, -Vector3::x(), -Vector3::z(), &input, Player::DT).unwrap();
      scene.physics();
      let soles = scene.get_body(Player::NODE).unwrap().translation().y - Player::HEIGHT / 2.;
      assert!(soles.abs() < 0.1, "neither climbs nor sinks: {soles}");
    }
    let x = scene.get_body(Player::NODE).unwrap().translation().x;
    // The fuselage is about 3.5 m to each side here; a ball as big as it would
    // have stopped the player sooner or later than that all along it.
    assert!((2.5..4.5).contains(&x), "stopped at its side: {x}");
  }

  #[test]
  fn the_player_can_stand_on_a_wing() {
    let mut scene = scene_with_player(vector![8., 4., 9.5]);
    let parked = RigidBodyBuilder::fixed().translation(vector![0., Shuttle::RIDE_HEIGHT, 0.]).build();
    scene.add_group(Group::new("parked").with_body(parked).with_collider(Shuttle::test_hull().0)).unwrap();
    scene.physics();
    let mut player = Player::new(Player::NODE, Gravity::new(vector![0., -10_000., 0.], 10_000.));
    for _ in 0..180 {
      player.update_with_basis(&mut scene, -Vector3::x(), -Vector3::z(), &InputState::default(), Player::DT).unwrap();
      scene.physics();
    }
    let body = scene.get_body(Player::NODE).unwrap();
    let soles = body.translation().y - Player::HEIGHT / 2.;
    assert!((1.2..1.8).contains(&soles), "on top of the wing: {soles}");
    assert!(body.linvel().norm() < 0.05 && (body.translation().x - 8.).abs() < 0.1, "stands still");
  }

  #[test]
  fn the_model_stands_in_the_capsule_facing_forward() {
    let (path, yaw) = Player::MODEL;
    let model = Model::from_gltf(&std::fs::read(path).expect("model file")).expect("valid glb");
    let fit = Player::fit_model(&model.parts, yaw);
    let placed: Vec<Vector3<f64>> = model
      .parts
      .iter()
      .flat_map(|p| p.geometry.vertices.iter().map(move |v| (fit * (p.transform * Point3::from(*v))).coords.cast()))
      .collect();
    let (lo, hi) = placed.iter().fold((Vector3::repeat(f64::MAX), Vector3::repeat(f64::MIN)), |(lo, hi), p| (lo.inf(p), hi.sup(p)));
    assert!((lo.y + Player::HEIGHT / 2.).abs() < 1e-3, "feet on the capsule's bottom: {}", lo.y);
    assert!((hi.y - Player::HEIGHT / 2.).abs() < 1e-3, "crown at its top: {}", hi.y);
    assert!(((lo.x + hi.x) / 2.).abs() < 1e-3 && ((lo.z + hi.z) / 2.).abs() < 1e-3, "centred");
    // T- or A-pose: the arms spread sideways (along X), and the toes are in front
    // of the ankles (−Z).
    assert!(hi.x - lo.x > 1.2 && hi.z - lo.z < 0.6, "arms along X: {lo:?} {hi:?}");
    let ahead = |heights: std::ops::Range<f64>| {
      let z: Vec<f64> = placed.iter().filter(|p| heights.contains(&(p.y + Player::HEIGHT / 2.))).map(|p| -p.z).collect();
      z.iter().copied().fold(f64::MIN, f64::max)
    };
    let (toes, shins) = (ahead(0.0..0.06), ahead(0.25..0.35));
    assert!(toes > shins + 0.03, "{path} faces −Z: toes {toes} vs shins {shins}");
  }

  /// The character on flat ground, played a frame at a time as the game does.
  struct Played {
    scene: Scene,
    player: Player,
    camera: Viewport,
    input: InputState,
  }

  impl Played {
    fn new() -> Self {
      let Model { parts, rig } = Model::from_gltf(&std::fs::read("gltf/Character.glb").unwrap()).unwrap();
      let head: Vec<_> = (0..parts.len()).filter(|&i| rig.hangs_from(&parts[i], Player::NECK)).collect();
      let named = |i: &usize| parts[*i].material_name.as_str();
      let on_body = ["Std_Skin_Body", "Std_Skin_Arm", "Rolled_sleeves_shirt", "Slim_fit_pants", "Sport_sneakers"];
      assert!(head.iter().map(named).all(|name| !on_body.contains(&name)) && head.len() == 20, "{:?}", head.iter().map(named).collect::<Vec<_>>());
      // The skin's cut end is closed: the piece round it, all of it no higher than the collar.
      let skin = head.iter().copied().find(|i| named(i) == "Std_Skin_Head").unwrap();
      let stump = rig.stump(&parts[skin], Player::NECK).unwrap();
      let (binding, rest) = (stump.binding.as_ref().unwrap(), rig.pose(&[]));
      let highest = stump.geometry.indices.iter().map(|&v| {
        let bones = binding.vertex_joints[v as usize].iter().zip(binding.vertex_weights[v as usize]);
        let at = Point3::from(stump.geometry.vertices[v as usize]).to_homogeneous();
        bones.map(|(&j, w)| (rest[binding.joints[j as usize]] * binding.inverse_bind[j as usize] * at).y * w).sum::<f32>()
      });
      let (highest, count) = (highest.fold(f32::MIN, f32::max), stump.geometry.indices.len() / 3);
      assert!((1.36..1.46).contains(&highest) && (20..1000).contains(&count), "{count} triangles up to {highest}");
      let fit = Player::fit_model(&parts, Player::MODEL.1);
      let mut scene = Scene::new();
      let ground = RigidBodyBuilder::fixed().translation(vector![0., -0.5, 0.]).build();
      scene.add_group(Group::new("ground").with_body(ground).with_collider(ColliderBuilder::cuboid(500., 0.5, 500.).build())).unwrap();
      let head = Similarity3::new(vector![0., Player::HEAD_HEIGHT as f32, 0.], Vector3::zeros(), 1.);
      let body = Group::new(Player::NODE)
        .with_body(Player::make_body(vector![0., 1., 0.]))
        .with_collider(Player::make_collider())
        .with_child(Group::new(format!("{}_model", Player::NODE)).with_transform(fit))
        .with_child(Group::new(format!("{}_head", Player::NODE)).with_transform(head));
      scene.add_group(body).unwrap();
      scene.physics();
      let player = Player::new(Player::NODE, Gravity::new(vector![0., -6_000., 0.], 6_000.)).with_gait(Gait::new(rig, fit.scaling()));
      let mut camera = Viewport::for_tests();
      camera.lock_axis(Some(Chase::LIMIT));
      player.fit_camera(&mut camera);
      let mut played = Self { scene, player, camera, input: InputState::default() };
      played.go(0.1, []);
      played
    }

    /// Plays on for `seconds`, with `events` in the first frame, and returns how
    /// far the eye went up and down past the body, and across it.
    fn go<const N: usize>(&mut self, seconds: f64, events: [Event; N]) -> (f64, f64) {
      let mut events = Some(events);
      let (mut low, mut high) = (Vector3::repeat(f64::MAX), Vector3::repeat(f64::MIN));
      for _ in 0..(seconds / Player::DT).round() as usize {
        self.input.apply(events.take().into_iter().flatten());
        if self.player.scroll_view(&mut self.camera, self.input.wheel()) {
          self.input.take_wheel();
        }
        self.camera.update(&self.input, false);
        self.player.update(&mut self.scene, &mut self.camera, &self.input, Player::DT);
        self.scene.physics();
        self.scene.sync_transforms();
        self.player.animate(&mut self.scene, Player::DT);
        let head = self.scene.world_transform(self.player.camera_target_node()).unwrap().isometry.translation.vector;
        self.camera.follow(head, Vector3::y());
        self.player.steer_camera(&self.scene, &mut self.camera, self.input.mouse_delta() != (0, 0), Player::DT);
        self.player.place_camera(&self.scene, &mut self.camera, Player::DT);
        let eye = self.body().inverse() * self.camera.eye_position();
        (low, high) = (low.inf(&eye.coords), high.sup(&eye.coords));
      }
      (high.y - low.y, high.x - low.x)
    }

    fn body(&self) -> Isometry3<f64> {
      *self.scene.get_body(Player::NODE).unwrap().position()
    }

    /// Whether the camera is in the head.
    fn in_head(&self) -> bool {
      self.player.eyes.in_head(self.camera.eye_position(), &self.body())
    }

    /// How far (rad) round the body faces from where the camera looks.
    fn off(&self) -> f64 {
      let turn = self.camera.angles().0 - self.camera.angles_of(self.body().rotation * -Vector3::z()).0;
      turn.sin().atan2(turn.cos()).abs()
    }
  }

  #[test]
  fn first_person_sees_from_steady_eyes_and_the_body_turns_with_them() {
    let down = |key: &str| Event::KeyDown(key.to_owned());
    let up = |key: &str| Event::KeyUp(key.to_owned());
    let mut game = Played::new();
    // Scrolled in as far as it goes, then a notch more.
    for _ in 0..32 {
      game.go(0.017, [Event::Wheel(-120.)]);
    }
    assert!(!game.player.first_person() && !game.in_head() && game.camera.distance() < 1.01);
    game.go(0.2, [Event::Wheel(-120.), Event::MouseMove(700, 0)]);
    let between = (game.camera.eye_position() - game.camera.target_position()).norm();
    assert!((0.1..0.9).contains(&between), "on its way: {between}");
    game.go(1., []);
    assert!(game.player.first_person() && game.in_head() && game.off() < 0.02, "faces the way it looks: {}", game.off());
    let eye = game.body().inverse() * game.camera.eye_position();
    assert!((eye.y - 0.8).abs() < 0.03 && (-0.3..-0.1).contains(&eye.z) && eye.x.abs() < 0.02, "in front of the face: {eye:?}");

    // The mouse turns it to the right and down, and left alone it stays.
    let before = game.camera.forward();
    let right = game.camera.right();
    game.go(5., [Event::MouseMove(200, 100)]);
    assert!(game.camera.forward().dot(&right) > 0.3 && game.camera.forward().y < before.y && game.off() < 0.02);
    game.go(0.5, [Event::MouseMove(0, 5_000)]);
    assert!((game.camera.angles().1 + Chase::LIMIT).abs() < 1e-6, "short of straight down");
    game.go(1.2, [down("KeyV")]);
    assert!(game.camera.angles().1.abs() < 0.02 && game.player.first_person(), "level again");

    // Back it goes without turning round, and a run doesn't shake it.
    let ahead = game.camera.forward();
    let from = game.body().translation.vector;
    game.go(1., [up("KeyV"), down("KeyS")]);
    assert!((game.body().translation.vector - from).dot(&ahead) < -1. && game.off() < 0.02);
    game.go(1.5, [up("KeyS"), down("KeyW"), down("ShiftLeft")]);
    let (rise, sway) = game.go(2., []);
    assert!(rise < 0.03 && sway < 0.005, "bobs {rise} m, sways {sway} m");

    // Looking back it runs on the same way.
    let from = game.body().translation.vector;
    game.go(1., [down("KeyR")]);
    assert!(game.camera.forward().dot(&ahead) < -0.99 && game.in_head());
    game.go(1., [up("KeyR")]);
    assert!(game.camera.forward().dot(&ahead) > 0.999 && (game.body().translation.vector - from).normalize().dot(&ahead) > 0.999);

    // Crouched it's lower, and jumping goes up with the body.
    game.go(1.5, [up("KeyW"), up("ShiftLeft"), down("KeyC")]);
    assert!((game.camera.eye_position().y - 0.95).abs() < 0.06, "{}", game.camera.eye_position().y);
    game.go(1.5, [up("KeyC"), down("KeyC")]);

    // X goes out to where it was before X, and scrolling out only just out.
    game.go(1., [down("KeyX")]);
    assert!(!game.player.first_person() && !game.in_head() && game.camera.distance() == 5.);
    game.camera.set_distance(7.);
    game.go(1., [up("KeyX"), down("KeyX")]);
    assert!(game.player.first_person() && game.in_head());
    game.go(1., [up("KeyX"), down("KeyX")]);
    assert!((game.camera.distance() - 7.).abs() < 1e-9);
    game.go(1., [up("KeyX"), down("KeyX")]);
    game.go(1., [Event::Wheel(120.)]);
    assert!(!game.player.first_person() && !game.in_head() && game.camera.distance() < 1.1);
  }
}
