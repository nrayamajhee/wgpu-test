//! Playable character and the shuttle it pilots. See [`Player`].
//!
//! On foot it moves through the shared [`motion`] physics (thrust, gravity
//! and resistance) with camera-relative WASD. Aboard, `F` hands the keys to the
//! shuttle's own [`Flight`]: engines, fuel, wings and wheels.


use nalgebra::{vector, Isometry3, Point3, Similarity3, Translation3, UnitQuaternion, Vector3};
use rapier3d::{
  dynamics::{CoefficientCombineRule, RigidBodyBuilder},
  geometry::ColliderBuilder,
};
use wasm_bindgen::JsValue;

use crate::game::chase::Chase;
use crate::game::flight::{Controls, Flight, Grip, Pose, GRIP};
use crate::game::motion::{self, Body, Environment, Gravity, Handling};
use crate::game::{Gait, Shuttle};
use crate::input::InputState;
use crate::renderer::{Mesh, Model, Part, Renderer, Viewport};
use crate::scene::{Group, Scene};

/// Movement speed level: Shift held = fast.
#[derive(Clone, Copy, PartialEq)]
pub enum MovementSpeed {
  /// Standard walk speed (world units / second).
  Normal,
  /// Sprint speed (Shift held).
  Fast,
}

impl MovementSpeed {
  /// Speed selected by `input` (Shift → fast).
  fn from_input(input: &InputState) -> Self {
    if input.shift() {
      MovementSpeed::Fast
    } else {
      MovementSpeed::Normal
    }
  }

  /// Thrust multiplier (and so top-speed multiplier).
  fn factor(self) -> f64 {
    match self {
      MovementSpeed::Normal => 1.0,
      MovementSpeed::Fast => 1.5,
    }
  }
}

/// The ground under a point of the shuttle's hull.
struct Felt {
  /// The ground straight below (or above, if it's buried).
  point: Vector3<f64>,
  /// The ground's unit normal there.
  normal: Vector3<f64>,
  /// Distance (m) from the hull to the ground's surface; negative if buried.
  gap: f64,
}

/// Drives the player capsule, or the [`Shuttle`] when inside it, and steps
/// the parked shuttle. `F` boards or leaves the nearby shuttle.
///
/// - **On foot:** WASD relative to the camera, Shift to run, Space to jump.
///   Ground friction stops the capsule when the keys are released.
/// - **Flying:** W/S thrust forward/back along the nose, A/D turn left/right,
///   ↑/↓ tilt the nose down/up (like a stick), ←/→ bank, Shift for more
///   thrust. Nothing stops the shuttle but the air: in space it coasts, so it stays in orbit, and the
///   attitude is held relative to the horizon.
///
/// While piloting, the player capsule is despawned from the [`Scene`] and
/// stashed until `F` respawns it next to the ship.
///
/// Use [`Player::group`] to build the character's scene [`Group`], then call
/// [`Player::update`] every frame.
pub struct Player {
  /// Id of the player body scene node.
  node: String,
  /// Id of the eye-level head node targeted by the camera on foot.
  head_node: String,
  /// The planet's pull.
  gravity: Gravity,
  /// Air and water around the planet; may change at any time.
  environment: Environment,
  /// Last world-space facing direction of the player capsule.
  facing: Vector3<f64>,
  /// The shuttle's throttle, fuel, turning and switches: its own controls,
  /// worked only while piloting it.
  flight: Flight,
  /// Points of the shuttle's hull that feel for the ground ([`Shuttle::new`]).
  shuttle_feelers: Vec<Vector3<f64>>,
  /// Despawned player [`Group`] held while piloting the shuttle.
  stashed_player: Option<Group>,
  /// Animates the character, if its model can be.
  gait: Option<Gait>,
  /// Brings the camera back behind.
  chase: Chase,
}

impl Player {
  /// Default scene node id for the player capsule.
  pub const NODE: &'static str = "player";
  /// Height (m) from soles to crown; the node origin is halfway up.
  pub const HEIGHT: f64 = 2.0;
  /// Physics capsule radius.
  const RADIUS: f64 = 0.32;
  /// Gap (m) between the soles and the bottom of the physics capsule. On
  /// walkable ground the legs carry the body ([`Self::walk_on`]), so the
  /// capsule never drags over the terrain's triangle edges; it only meets
  /// walls and steep slopes. Wide enough to clear a [`Self::MAX_SLOPE`] slope.
  const LEG_GAP: f64 = 0.25;
  /// Half-height of the physics capsule's cylindrical midsection: from
  /// [`Self::LEG_GAP`] above the soles up to the crown.
  const HALF_HEIGHT: f64 = (Self::HEIGHT - Self::LEG_GAP) / 2. - Self::RADIUS;
  /// Steepest ground that can be walked on, as rise over run (50°). Anything
  /// steeper is a wall going up and a slide coming down.
  const MAX_SLOPE: f64 = 1.19;
  /// How far (m) the soles may be off the ground and still stand on it.
  const FOOTING: f64 = 0.05;
  /// Largest bump (m) within a step that the feet glide over.
  const EVEN_GROUND: f64 = 0.01;
  /// How fast (1 / s) the body settles onto ground that moved under it, e.g.
  /// when a terrain patch changes detail.
  const SETTLE_RATE: f64 = 15.;

  /// The character model, scaled to fill the body by [`Self::fit_model`], and
  /// the turn about +Y that brings it round to face the player's forward (−Z).
  /// Its `Idle`, `Walk` and `Run` clips animate it ([`Gait`]); without them it
  /// stands as modelled.
  const MODEL: (&'static str, f32) = ("gltf/Character.glb", std::f32::consts::PI);
  /// Strength of its ambient occlusion maps. They were baked with the legs
  /// together, so at full strength a stride shows black inner thighs.
  const OCCLUSION: f32 = 0.4;
  /// Height of `"{node}_head"`, the camera's target on foot, above the node
  /// origin (the capsule's centre): about eye level.
  const HEAD_HEIGHT: f64 = 0.82;

  /// Fixed timestep matching Rapier's default `IntegrationParameters` (60 Hz).
  #[cfg(test)]
  const DT: f64 = 1. / 60.;
  /// Upward velocity imparted on jump (units / s).
  const JUMP_SPEED: f64 = 12.;
  /// Walking: strong legs on the ground (top speed 7.5 m/s in sea-level air,
  /// friction stopping you within ~0.3 s), little control in the air; air
  /// drag caps falls at ~60 m/s.
  const WALKER: Handling = Handling {
    thrust: 78.,
    air_control: 0.1,
    drag: 0.42,
    ground_friction: 10.,
    lift: 0.,
  };
  /// How fast a landed shuttle tips over to lie flat on the ground (1 / s).
  const SHUTTLE_SETTLE_RATE: f64 = 1.5;
  /// Maximum distance from the shuttle to board it with F.
  const BOARD_DISTANCE: f64 = 25.;
  /// Sideways distance from the shuttle where the player respawns on exit.
  const EXIT_OFFSET: f64 = 14.;
  /// Slerp responsiveness for player capsule rotation (1 / s).
  const PLAYER_ROT_SMOOTH: f64 = 12.;
  /// Camera zoom on foot (m): closest, farthest, default, and the closest
  /// terrain collision may pull it in to.
  const PLAYER_ZOOM: (f64, f64, f64, f64) = (1., 15., 5., 1.5);
  /// Camera zoom in the shuttle (m), as [`Self::PLAYER_ZOOM`].
  pub(crate) const SHUTTLE_ZOOM: (f64, f64, f64, f64) = (25., 180., 35., 10.);

  /// Controls node `node` under `gravity`, in the default [`Environment`].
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
      stashed_player: None,
      gait: None,
      chase: Chase::default(),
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
  #[allow(dead_code)]
  pub fn environment_mut(&mut self) -> &mut Environment {
    &mut self.environment
  }

  /// Sets the shuttle down at rest on the ground below it, and steps the
  /// player out beside it, facing it, on foot. `surface` gives the ground's
  /// distance from the planet's centre along a world direction.
  pub fn spawn_beside_shuttle(&mut self, scene: &mut Scene, surface: impl Fn(Vector3<f64>) -> f64) {
    let gravity = self.gravity;
    let ground = |pos: Vector3<f64>, height: f64| {
      let up = gravity.up(pos);
      let center = gravity.center;
      center + up * (surface(up) + height)
    };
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
      let under: Vec<_> = self.shuttle_feelers.iter().map(|p| ground(shuttle_pos + attitude * p, 0.)).collect();
      attitude = Self::flat_on(attitude, up, &under).unwrap_or(attitude);
    }
    let buried = |p: &Vector3<f64>| {
      let p = shuttle_pos + attitude * p;
      (ground(p, 0.) - p).dot(&up)
    };
    let lift = self.shuttle_feelers.iter().map(buried).fold(f64::MIN, f64::max);
    if lift.is_finite() {
      shuttle_pos += up * (lift + 0.1);
    }
    shuttle.set_translation(shuttle_pos, true);
    shuttle.set_rotation(attitude, true);
    shuttle.set_linvel(Vector3::zeros(), true);
    self.flight.rates = Vector3::zeros();
    self.flight.throttle = 0.;
    if self.in_shuttle() {
      self.toggle_vehicle(scene);
    }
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
    }
    scene.sync_transforms();
  }

  /// Puts the shuttle in a circular orbit `altitude` metres above sea level,
  /// over where it is: flying the way its nose points (made level) at the
  /// speed that keeps it going round without thrust, wings level, gear up,
  /// throttle closed, and the player aboard.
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
    self.flight.braking = false;
    if !self.in_shuttle() {
      self.stashed_player = scene.take_group(&self.node);
    }
    scene.sync_transforms();
  }

  /// Starts the session inside the [`Shuttle`], stashing `player_group` until
  /// the user presses `F` to disembark next to the ship.
  pub fn with_shuttle_start(mut self, player_group: Group) -> Self {
    self.stashed_player = Some(player_group);
    self
  }

  /// Keeps these points of the shuttle's hull, from [`Shuttle::new`], out of the
  /// ground. Without any it falls through.
  pub fn with_shuttle_feelers(mut self, feelers: Vec<Vector3<f64>>) -> Self {
    self.shuttle_feelers = feelers;
    self
  }

  /// The shuttle's flight: throttle, fuel, turning and switches.
  pub fn flight(&self) -> &Flight {
    &self.flight
  }

  /// See [`Self::flight`].
  pub fn flight_mut(&mut self) -> &mut Flight {
    &mut self.flight
  }

  /// The planet's pull, and the air and water around it.
  pub fn surroundings(&self) -> (&Gravity, &Environment) {
    (&self.gravity, &self.environment)
  }

  /// Where the shuttle is and how it's moving; `grounded` if any of its hull
  /// is on the ground.
  pub fn shuttle_pose(&self, scene: &Scene) -> Option<Pose> {
    let body = scene.get_body(Shuttle::NODE)?;
    let ground = Self::feel_ground(scene, &self.gravity, body.position(), &self.shuttle_feelers);
    Some(Pose {
      position: *body.translation(),
      velocity: *body.linvel(),
      attitude: *body.rotation(),
      grounded: ground.iter().any(|g| g.gap < Self::FOOTING),
    })
  }

  /// Puts the player aboard the shuttle (wherever they are), or out beside
  /// it.
  pub fn set_aboard(&mut self, scene: &mut Scene, aboard: bool) {
    match (aboard, self.in_shuttle()) {
      (true, false) => self.stashed_player = scene.take_group(&self.node),
      (false, true) => self.toggle_vehicle(scene),
      _ => {}
    }
  }

  /// Turns the player on foot to face `direction` (along the ground).
  pub fn face(&mut self, direction: Vector3<f64>) {
    self.facing = direction;
  }

  /// Whether the player is currently inside the [`Shuttle`].
  pub fn in_shuttle(&self) -> bool {
    self.stashed_player.is_some()
  }

  /// Scene node id of the active rigid body ([`Shuttle::NODE`] while piloting,
  /// otherwise the player body node).
  pub fn active_node(&self) -> &str {
    if self.in_shuttle() {
      Shuttle::NODE
    } else {
      &self.node
    }
  }

  /// Scene node id followed by the orbit camera: [`Shuttle::NODE`] while
  /// piloting, otherwise the eye-level head node (`"{node}_head"`).
  pub fn camera_target_node(&self) -> &str {
    if self.in_shuttle() {
      Shuttle::NODE
    } else {
      &self.head_node
    }
  }

  /// Builds a fresh dynamic rigid body for the player at `position`.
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

  /// Builds a fresh, frictionless capsule collider for the player.
  pub(crate) fn make_collider() -> rapier3d::geometry::Collider {
    ColliderBuilder::capsule_y(Self::HALF_HEIGHT, Self::RADIUS)
      .translation(vector![0., Self::LEG_GAP / 2., 0.])
      // [`Self::WALKER`] has the legs' friction. The solver's own would pin
      // the body to whatever it touches.
      .friction(0.)
      .friction_combine_rule(CoefficientCombineRule::Min)
      .build()
  }

  /// Returns the [`Player::NODE`] group and what animates it: a dynamic body
  /// and its collider, the character model ([`Self::MODEL`]) standing 2 m
  /// tall, and an empty `"{node}_head"` at eye level for the camera.
  ///
  /// # Errors
  /// If the model fails to fetch or parse, or a mesh fails to upload.
  pub async fn group(renderer: &Renderer) -> Result<(Group, Option<Gait>), JsValue> {
    let bytes = Renderer::fetch_bytes(Self::MODEL.0).await?;
    let Model { parts, rig } = Model::from_gltf(&bytes).map_err(|e| JsValue::from_str(&e.to_string()))?;
    let fit = Self::fit_model(&parts, Self::MODEL.1);
    let gait = Gait::new(rig, fit.scaling());
    let pose = gait.as_ref().map(Gait::pose);
    let mut model = Group::new(format!("{}_model", Self::NODE)).with_transform(fit);
    for (i, mut part) in parts.into_iter().enumerate() {
      let mut transform = part.transform;
      if pose.is_none() {
        part.binding = None;
      }
      part.material.occlusion_strength = Self::OCCLUSION;
      let mesh = Mesh::new_skinned(renderer, part).await?;
      if let (Some(skin), Some(pose)) = (&mesh.skin, &pose) {
        // The bones place it.
        skin.set_pose(pose);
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

  /// Node of the model's part `i`.
  fn part_node(i: usize) -> String {
    format!("{}_model_{i}", Self::NODE)
  }

  /// Plays the character's animation on for a frame of `dt` seconds, to match
  /// how it's moving. Call once a frame, after the physics steps.
  pub fn animate(&mut self, scene: &mut Scene, dt: f64) {
    /// Soles this close (m) to the ground are on it.
    const ON_GROUND: f64 = 0.3;
    if self.in_shuttle() {
      return;
    }
    let (Some(gait), Some(body)) = (&mut self.gait, scene.get_body(&self.node)) else {
      return;
    };
    let (position, velocity) = (*body.translation(), *body.linvel());
    let grounded = Self::ground_at(scene, &self.node, &self.gravity, position).is_some_and(|(gap, _)| gap < ON_GROUND);
    let up = self.gravity.up(position);
    // Falling doesn't move the legs.
    let speed = if grounded { velocity } else { velocity - up * velocity.dot(&up) }.norm();
    gait.advance(speed as f32, grounded, dt as f32);
    let pose = gait.pose();
    for i in 0.. {
      let Some(mesh) = scene.get_mesh_mut(&Self::part_node(i)) else {
        break;
      };
      if let Some(skin) = &mesh.skin {
        skin.set_pose(&pose);
      }
    }
  }

  /// Places the model's `parts` on the body: turned by `yaw` to face −Z,
  /// scaled to [`Self::HEIGHT`], feet at the soles, centred on its axis.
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

  /// Handles `F` to board/exit the nearby shuttle (adjusting
  /// camera zoom to match), then applies planetary gravity, movement, jump and
  /// smoothly interpolated upright orientation for a timestep of `dt` seconds.
  /// Returns `None` if the active node has no rigid body.
  pub fn update(
    &mut self,
    scene: &mut Scene,
    viewport: &mut Viewport,
    input: &InputState,
    dt: f64,
  ) -> Option<()> {
    let was_in_shuttle = self.in_shuttle();
    let (forward, right) = if was_in_shuttle {
      (viewport.forward(), viewport.right())
    } else {
      self.chase.walking_directions(viewport, Self::direction_keys(input))
    };
    let result = self.update_with_basis(scene, forward, right, input, dt);
    if self.in_shuttle() != was_in_shuttle {
      self.chase.restart();
      self.fit_camera(viewport);
    }
    result
  }

  /// The direction keys held: right (`D`, or `A` for left) and ahead (`W`, or
  /// `S` for back).
  fn direction_keys(input: &InputState) -> (f64, f64) {
    let axis = |plus, minus| (input.is_held(plus) as i8 - input.is_held(minus) as i8) as f64;
    (axis("KeyD", "KeyA"), axis("KeyW", "KeyS"))
  }

  /// Which way whoever is being played faces: the player, or the shuttle's nose.
  fn ahead(&self, scene: &Scene) -> Vector3<f64> {
    match scene.world_transform(Shuttle::NODE) {
      Some(shuttle) if self.in_shuttle() => shuttle.isometry.rotation * -Vector3::z(),
      _ => self.facing,
    }
  }

  /// Puts `camera` right behind and above whoever is being played.
  pub fn rest_camera(&self, scene: &Scene, camera: &mut Viewport) {
    Chase::rest(camera, self.ahead(scene));
  }

  /// Lets `camera` glide back there once it wasn't `moved` by hand for a while.
  /// Call once a frame of `dt` seconds.
  pub fn steer_camera(&mut self, scene: &Scene, camera: &mut Viewport, moved: bool, dt: f64) {
    let ahead = self.ahead(scene);
    self.chase.steer(camera, ahead, moved, dt);
  }

  /// Sets `viewport`'s zoom for what's being controlled: close behind the
  /// player on foot, farther out (but still near) in the shuttle.
  pub fn fit_camera(&self, viewport: &mut Viewport) {
    let (min, max, distance, collision) = if self.in_shuttle() {
      Self::SHUTTLE_ZOOM
    } else {
      Self::PLAYER_ZOOM
    };
    // Min first, so a lower max can't be clamped up by the old min.
    viewport.set_min_distance(min);
    viewport.set_max_distance(max);
    viewport.set_distance(distance);
    viewport.set_collision_min_distance(collision);
  }

  /// Core per-step update using explicit camera `cam_forward` and `cam_right`
  /// basis vectors (used only in player mode; shuttle mode steers and thrusts
  /// along the shuttle's own heading) over timestep `dt` (seconds).
  pub(crate) fn update_with_basis(
    &mut self,
    scene: &mut Scene,
    cam_forward: Vector3<f64>,
    cam_right: Vector3<f64>,
    input: &InputState,
    dt: f64,
  ) -> Option<()> {
    if input.just_pressed("KeyF") {
      self.toggle_vehicle(scene);
    }

    let (gravity, environment) = (self.gravity, self.environment);
    if self.in_shuttle() {
      Self::step_shuttle_body(scene, &gravity, &environment, &self.shuttle_feelers, &mut self.flight, Some(input), dt)
    } else {
      // The parked shuttle still falls, coasts and slows like anything else.
      let _ = Self::step_shuttle_body(scene, &gravity, &environment, &self.shuttle_feelers, &mut self.flight, None, dt);
      Self::step_player_body(
        scene,
        &self.node,
        &gravity,
        &environment,
        &mut self.facing,
        cam_forward,
        cam_right,
        input,
        dt,
      )
    }
  }

  /// Whether a body with a collider of `radius` moves so far in a step of `dt`
  /// that it could pass through the thin terrain, and so has to be swept along
  /// its path. Sweeping costs a search of every collider each step, so it's
  /// only for falls and fast flight.
  fn needs_sweep(velocity: Vector3<f64>, radius: f64, dt: f64) -> bool {
    velocity.norm() * dt > 0.75 * radius
  }

  /// Boards the shuttle if the player is within [`Self::BOARD_DISTANCE`], or
  /// exits the shuttle and respawns the player capsule next to it.
  fn toggle_vehicle(&mut self, scene: &mut Scene) {
    if let Some(mut player_group) = self.stashed_player.take() {
      // Step out beside the ship, moving with it.
      let (spawn_pos, spawn_vel) = if let Some(shuttle_body) = scene.get_body(Shuttle::NODE) {
        let shuttle_pos = *shuttle_body.translation();
        let up = self.gravity.up(shuttle_pos);
        let wing = shuttle_body.rotation() * Vector3::x();
        let right = (wing - up * wing.dot(&up))
          .try_normalize(1e-6)
          .unwrap_or_else(|| up.cross(&Vector3::z()).try_normalize(1e-6).unwrap_or_else(Vector3::x));
        (shuttle_pos + right * Self::EXIT_OFFSET + up * 2., *shuttle_body.linvel())
      } else {
        (vector![0., 25., 0.], Vector3::zeros())
      };
      let mut body = Self::make_body(spawn_pos);
      body.set_linvel(spawn_vel, true);
      player_group.body = Some(body);
      player_group.collider = Some(Self::make_collider());
      let _ = scene.add_group(player_group);
    } else {
      let near_shuttle = match (scene.get_body(&self.node), scene.get_body(Shuttle::NODE)) {
        (Some(p), Some(s)) => (*p.translation() - *s.translation()).norm() <= Self::BOARD_DISTANCE,
        _ => false,
      };
      if near_shuttle {
        self.stashed_player = scene.take_group(&self.node);
      }
    }
  }

  /// The ground at `position` (a body centre): how far the soles are above it
  /// (negative: below) and its slope as the height gained per metre along each
  /// world axis. `None` if there's none within reach.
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
  /// turns smoothly to face where it walks, upright.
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
      push = dir * MovementSpeed::from_input(input).factor();
      *facing_state = dir;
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
      .slerp(&target_rot, (Self::PLAYER_ROT_SMOOTH * dt).min(1.));
    body.set_rotation(smooth_rot, true);
    body.set_linvel(velocity, true);
    body.enable_ccd(Self::needs_sweep(velocity, Self::RADIUS, dt));
    Some(())
  }

  /// The ground under each of the shuttle's `feelers` at `pose`. The ground never
  /// overhangs, so straight down is enough. Empty high above it.
  fn feel_ground(scene: &Scene, gravity: &Gravity, pose: &Isometry3<f64>, feelers: &[Vector3<f64>]) -> Vec<Felt> {
    /// How far (m) above and below a point to look: more than it can move in a
    /// step.
    const REACH: f64 = 15.;
    /// Feelers higher than this (m) over the node, like the tail fin's when
    /// upright, can't be the first to touch the ground.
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

  /// The smallest turn of `attitude` that lays a hull flat along the points
  /// `under` it: on the plane closest to them. `None` if that's steeper than 45°.
  fn flat_on(attitude: UnitQuaternion<f64>, up: Vector3<f64>, under: &[Vector3<f64>]) -> Option<UnitQuaternion<f64>> {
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

  /// `velocity` changed just enough that none of the points felt over the
  /// `ground` is in it after `dt`, with friction along it: `grip` along the
  /// nose and sideways, over the ground's push.
  fn keep_above(ground: &[Felt], velocity: Vector3<f64>, grip: &Grip, dt: f64) -> Vector3<f64> {
    /// Part of the depth of a buried point to lift it by in a step, and the
    /// fastest to do so (m/s).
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

  /// Advances the shuttle by `dt` with its [`Flight`]: the keys in `input`
  /// work its throttle and turn it (see [`Controls::from_input`]); `None`
  /// (parked) cuts the engines and sets the brakes.
  ///
  /// The hull is kept out of the ground here ([`Self::keep_above`]), not by the
  /// physics engine. Touching the ground it tips over to lie flat on it, unless
  /// its nose is being pulled up or it's being rolled.
  fn step_shuttle_body(
    scene: &mut Scene,
    gravity: &Gravity,
    environment: &Environment,
    feelers: &[Vector3<f64>],
    flight: &mut Flight,
    input: Option<&InputState>,
    dt: f64,
  ) -> Option<()> {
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
      None => {
        (flight.throttle, flight.reverse) = (0., 0.);
        Controls::default()
      }
    };
    let pose = Pose { position, velocity, attitude, grounded };
    let (velocity, mut attitude) = flight.step(&pose, &controls, gravity, environment, dt);
    if grounded && controls.turn.x <= 0. && controls.turn.z == 0. {
      let under: Vec<_> = ground.iter().map(|g| g.point).collect();
      let flat = Self::flat_on(attitude, up, &under).unwrap_or(attitude);
      attitude = attitude.slerp(&flat, (Self::SHUTTLE_SETTLE_RATE * dt).min(1.));
    }
    let mut grip = flight.grip(attitude);
    if input.is_none() {
      // Parked: brakes on, enough to hold it on any slope it can stand on.
      grip.along = GRIP;
    }
    let kept = Self::keep_above(&ground, velocity, &grip, dt);
    // The ground's push is felt too.
    flight.felt += (kept - velocity) / dt;
    let velocity = kept;
    body.set_rotation(attitude, true);
    body.set_linvel(velocity, true);
    Some(())
  }
}

#[cfg(test)]
mod tests {
  use super::*;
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

}
