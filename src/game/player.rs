//! Playable character and the shuttle it pilots. See [`Player`].
//!
//! Both move through the shared [`motion`] physics (thrust, gravity and
//! resistance); only their controls differ: walking is camera-relative WASD,
//! flying is thrust along the nose with pitch, yaw and roll.

use std::f32::consts::FRAC_PI_2;

use nalgebra::{vector, Similarity3, Translation3, UnitQuaternion, Vector3};
use rapier3d::{dynamics::RigidBodyBuilder, geometry::ColliderBuilder};
use wasm_bindgen::JsValue;

use crate::game::motion::{self, Body, Environment, Gravity, Handling};
use crate::game::Shuttle;
use crate::input::InputState;
use crate::renderer::{Geometry, Material, Mesh, Renderer, Viewport};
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
  fn factor(self) -> f32 {
    match self {
      MovementSpeed::Normal => 1.0,
      MovementSpeed::Fast => 1.5,
    }
  }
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
  facing: Vector3<f32>,
  /// Shuttle turn rates (rad/s) about its own right, up and back axes:
  /// pitch, yaw, roll.
  shuttle_rates: Vector3<f32>,
  /// Despawned player [`Group`] held while piloting the shuttle.
  stashed_player: Option<Group>,
}

impl Player {
  /// Default scene node id for the player capsule.
  pub const NODE: &'static str = "player";
  /// Height (m) from soles to crown; the node origin is halfway up.
  pub const HEIGHT: f32 = 2.0;
  /// Physics capsule radius: it covers the whole body, soles to crown.
  const RADIUS: f32 = 0.32;
  /// Half-height of the physics capsule's cylindrical midsection.
  const HALF_HEIGHT: f32 = Self::HEIGHT / 2. - Self::RADIUS;

  /// The character model: a textured static mesh standing in a T-pose (no
  /// skeleton or animations yet), scaled to fill the capsule by
  /// [`Self::fit_model`].
  const MODEL: &'static str = "gltf/woman_01.glb";
  /// Turn about +Y that brings the model, which faces +X, round to face the
  /// player's forward (−Z).
  const MODEL_YAW: f32 = FRAC_PI_2;
  /// Height of `"{node}_head"`, the camera's target on foot, above the node
  /// origin (the capsule's centre): about eye level.
  const HEAD_HEIGHT: f32 = 0.82;

  /// Fixed timestep matching Rapier's default `IntegrationParameters` (60 Hz).
  #[cfg(test)]
  const DT: f32 = 1. / 60.;
  /// Upward velocity imparted on jump (units / s).
  const JUMP_SPEED: f32 = 12.;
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
  /// Flying: engines push the same anywhere (top speed ~130 m/s in sea-level
  /// air, unlimited in space), wings turn the path toward the nose in air.
  const SHUTTLE: Handling = Handling {
    thrust: 40.,
    air_control: 1.,
    drag: 0.3,
    ground_friction: 1.5,
    lift: 1.2,
  };
  /// Shuttle top turn rates (rad/s): pitch, yaw, roll.
  const SHUTTLE_TURN_RATES: Vector3<f32> = Vector3::new(1.0, 1.6, 1.8);
  /// How fast the shuttle's turn rates follow the keys (1 / s).
  const SHUTTLE_TURN_RESPONSE: f32 = 5.;
  /// Maximum distance from the shuttle to board it with F.
  const BOARD_DISTANCE: f32 = 25.;
  /// Sideways distance from the shuttle where the player respawns on exit.
  const EXIT_OFFSET: f32 = 14.;
  /// Slerp responsiveness for player capsule rotation (1 / s).
  const PLAYER_ROT_SMOOTH: f32 = 12.;
  /// Camera zoom on foot (m): closest, farthest, default, and the closest
  /// terrain collision may pull it in to.
  const PLAYER_ZOOM: (f32, f32, f32, f32) = (1., 15., 5., 1.5);
  /// Camera zoom in the shuttle (m), as [`Self::PLAYER_ZOOM`].
  const SHUTTLE_ZOOM: (f32, f32, f32, f32) = (25., 180., 35., 10.);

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
      shuttle_rates: Vector3::zeros(),
      stashed_player: None,
    }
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
  pub fn spawn_beside_shuttle(&mut self, scene: &mut Scene, surface: impl Fn(Vector3<f32>) -> f32) {
    let gravity = self.gravity;
    let ground = |pos: Vector3<f32>, height: f32| {
      let up = gravity.up(pos);
      let center = gravity.center;
      center + up * (surface(up) + height)
    };
    let Some(shuttle) = scene.get_body_mut(Shuttle::NODE) else {
      return;
    };
    // Its collider is a ball: rest it on the ground, plus a little to settle.
    let shuttle_pos = ground(*shuttle.translation(), Shuttle::RADIUS + 0.5);
    shuttle.set_translation(shuttle_pos, true);
    shuttle.set_linvel(Vector3::zeros(), true);
    self.shuttle_rates = Vector3::zeros();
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

  /// Starts the session inside the [`Shuttle`], stashing `player_group` until
  /// the user presses `F` to disembark next to the ship.
  pub fn with_shuttle_start(mut self, player_group: Group) -> Self {
    self.stashed_player = Some(player_group);
    self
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
  fn make_body(position: Vector3<f32>) -> rapier3d::dynamics::RigidBody {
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

  /// Builds a fresh capsule collider for the player.
  fn make_collider() -> rapier3d::geometry::Collider {
    ColliderBuilder::capsule_y(Self::HALF_HEIGHT, Self::RADIUS).build()
  }

  /// Returns the [`Player::NODE`] group: a dynamic body with a capsule
  /// collider over the whole 2 m, the character model ([`Self::MODEL`])
  /// filling it, and an empty `"{node}_head"` at eye level for the camera.
  ///
  /// # Errors
  /// If the model fails to fetch or parse, or a mesh fails to upload.
  pub async fn group(renderer: &Renderer) -> Result<Group, JsValue> {
    let bytes = Renderer::fetch_bytes(Self::MODEL).await?;
    let parts = Geometry::from_gltf(&bytes).map_err(|e| JsValue::from_str(&e.to_string()))?;
    let mut model = Group::new(format!("{}_model", Self::NODE)).with_transform(Self::fit_model(&parts));
    for (i, (geometry, material, local)) in parts.into_iter().enumerate() {
      let mesh = Mesh::new(renderer, &geometry, &material).await?;
      model.add_child(
        Group::new(format!("{}_model_{i}", Self::NODE))
          .with_mesh(mesh)
          .with_transform(local),
      );
    }
    let head = Group::new(format!("{}_head", Self::NODE)).with_transform(Similarity3::from_parts(
      Translation3::new(0., Self::HEAD_HEIGHT, 0.),
      UnitQuaternion::identity(),
      1.,
    ));
    Ok(
      Group::new(Self::NODE)
        .with_body(Self::make_body(vector![0., 25., 0.]))
        .with_collider(Self::make_collider())
        .with_child(model)
        .with_child(head),
    )
  }

  /// Places the model's parts (as [`Geometry::from_gltf`] returns them) in
  /// the capsule: turned to face −Z, scaled to [`Self::HEIGHT`], feet on the
  /// capsule's bottom, centred on its axis.
  fn fit_model(parts: &[(Geometry, Material, Similarity3<f32>)]) -> Similarity3<f32> {
    let turn = UnitQuaternion::from_axis_angle(&Vector3::y_axis(), Self::MODEL_YAW);
    let (mut lo, mut hi) = (Vector3::repeat(f32::MAX), Vector3::repeat(f32::MIN));
    for (geometry, _, local) in parts {
      for v in &geometry.vertices {
        let p = turn * (local * nalgebra::Point3::from(*v)).coords;
        lo = lo.inf(&p);
        hi = hi.sup(&p);
      }
    }
    if lo.x > hi.x {
      return Similarity3::identity();
    }
    let scale = Self::HEIGHT / (hi.y - lo.y).max(1e-6);
    let center = (lo + hi) / 2.;
    Similarity3::from_parts(
      Translation3::new(-center.x * scale, -Self::HEIGHT / 2. - lo.y * scale, -center.z * scale),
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
    dt: f32,
  ) -> Option<()> {
    let was_in_shuttle = self.in_shuttle();
    let result = self.update_with_basis(scene, viewport.forward(), viewport.right(), input, dt);
    if self.in_shuttle() != was_in_shuttle {
      self.fit_camera(viewport);
    }
    result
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
  fn update_with_basis(
    &mut self,
    scene: &mut Scene,
    cam_forward: Vector3<f32>,
    cam_right: Vector3<f32>,
    input: &InputState,
    dt: f32,
  ) -> Option<()> {
    if input.just_pressed("KeyF") {
      self.toggle_vehicle(scene);
    }

    let (gravity, environment) = (self.gravity, self.environment);
    if self.in_shuttle() {
      Self::step_shuttle_body(scene, &gravity, &environment, &mut self.shuttle_rates, Some(input), dt)
    } else {
      // The parked shuttle still falls, coasts and slows like anything else.
      let _ = Self::step_shuttle_body(scene, &gravity, &environment, &mut self.shuttle_rates, None, dt);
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

  /// Advances the player capsule: camera-relative WASD pushes it along the
  /// ground, Space jumps, and [`motion::step`] adds gravity and resistance.
  /// The capsule turns smoothly to face where it walks, upright.
  #[allow(clippy::too_many_arguments)]
  fn step_player_body(
    scene: &mut Scene,
    node: &str,
    gravity: &Gravity,
    environment: &Environment,
    facing_state: &mut Vector3<f32>,
    cam_forward: Vector3<f32>,
    cam_right: Vector3<f32>,
    input: &InputState,
    dt: f32,
  ) -> Option<()> {
    let grounded = scene.has_contact(node);
    let body = scene.get_body_mut(node)?;
    let position = *body.translation();
    let up = gravity.up(position);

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

    let axis = |plus, minus| (input.is_held(plus) as i8 - input.is_held(minus) as i8) as f32;
    let (dx, dy) = (axis("KeyD", "KeyA"), axis("KeyW", "KeyS"));
    let mut push = Vector3::zeros();
    if let Some(dir) = (forward * dy + right * dx).try_normalize(1e-6) {
      push = dir * MovementSpeed::from_input(input).factor();
      *facing_state = dir;
    }

    let state = Body {
      position,
      velocity: *body.linvel(),
      grounded,
      nose: None,
    };
    let mut velocity = motion::step(&state, push, &Self::WALKER, gravity, environment, dt);
    if grounded && input.just_pressed("Space") {
      velocity += up * (Self::JUMP_SPEED - velocity.dot(&up));
    }

    let facing = (*facing_state - up * facing_state.dot(&up))
      .try_normalize(1e-6)
      .unwrap_or(forward);
    *facing_state = facing;
    let target_rot = UnitQuaternion::face_towards(&-facing, &up);
    let smooth_rot = body
      .rotation()
      .slerp(&target_rot, (Self::PLAYER_ROT_SMOOTH * dt).min(1.));
    body.set_rotation(smooth_rot, true);
    body.set_linvel(velocity, true);
    Some(())
  }

  /// Advances the shuttle. Its attitude is carried around the planet with it
  /// (held relative to the horizon), then turned by the keys: ↑/↓ pitch the
  /// nose down/up, ←/→ roll and A/D turn (yaw), each easing toward its top
  /// rate. W/S thrust along the nose; [`motion::step`] adds gravity, lift and resistance. With
  /// `input` `None` (parked) it only coasts and settles.
  fn step_shuttle_body(
    scene: &mut Scene,
    gravity: &Gravity,
    environment: &Environment,
    rates: &mut Vector3<f32>,
    input: Option<&InputState>,
    dt: f32,
  ) -> Option<()> {
    let grounded = scene.has_contact(Shuttle::NODE);
    let body = scene.get_body_mut(Shuttle::NODE)?;
    let position = *body.translation();
    let velocity = *body.linvel();
    let up = gravity.up(position);

    // Moving over the curved planet turns the local horizon: turn with it, so
    // a nose pointed along an orbit stays along it.
    let radius = (position - gravity.center).norm().max(1.);
    let across = velocity - up * velocity.dot(&up);
    let mut attitude = motion::turn(*body.rotation(), up.cross(&across), across.norm() / radius, dt);

    let mut push = Vector3::zeros();
    let mut target = Vector3::zeros();
    if let Some(input) = input {
      let axis = |plus, minus| (input.is_held(plus) as i8 - input.is_held(minus) as i8) as f32;
      target = Self::SHUTTLE_TURN_RATES.component_mul(&Vector3::new(
        axis("ArrowDown", "ArrowUp"),    // like a stick: ↓ pulls the nose up, ↑ pushes it down (about +X)
        axis("KeyA", "KeyD"),            // turn the nose left / right: about the ship's up (+Y)
        axis("ArrowLeft", "ArrowRight"), // bank left / right: about the tail (+Z)
      ));
      push = attitude * -Vector3::z() * axis("KeyW", "KeyS") * MovementSpeed::from_input(input).factor();
    }
    *rates += (target - *rates) * (Self::SHUTTLE_TURN_RESPONSE * dt).min(1.);
    attitude *= UnitQuaternion::from_scaled_axis(*rates * dt);

    let state = Body {
      position,
      velocity,
      grounded,
      nose: Some(attitude * -Vector3::z()),
    };
    let velocity = motion::step(&state, push, &Self::SHUTTLE, gravity, environment, dt);
    body.set_rotation(attitude, true);
    body.set_linvel(velocity, true);
    Some(())
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::input::Event;

  fn scene_with_player(pos: Vector3<f32>) -> Scene {
    let mut scene = Scene::new();
    let body = RigidBodyBuilder::dynamic()
      .sleeping(false)
      .translation(pos)
      .additional_mass(1.)
      .linear_damping(0.)
      .lock_rotations()
      .build();
    let collider = ColliderBuilder::capsule_y(Player::HALF_HEIGHT, Player::RADIUS).build();
    scene
      .add_group(Group::new(Player::NODE).with_body(body).with_collider(collider))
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
    assert!(scene.has_contact(Player::NODE), "player should be grounded");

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
          .with_collider(ColliderBuilder::ball(Shuttle::RADIUS).build()),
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
    for _ in 0..30 {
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
    let collider = 2. * (Player::HALF_HEIGHT + Player::RADIUS);
    assert!((collider - Player::HEIGHT).abs() < 1e-5, "collider covers the whole body");
    assert!(Player::HEAD_HEIGHT < Player::HEIGHT / 2., "the camera's head target is inside the body");
    let player = Player::new(Player::NODE, Gravity::new(Vector3::zeros(), 100.));
    assert_eq!(player.camera_target_node(), "player_head");
    let in_shuttle = player.with_shuttle_start(Group::new(Player::NODE));
    assert_eq!(in_shuttle.camera_target_node(), Shuttle::NODE);
  }

  #[test]
  fn the_model_stands_in_the_capsule_facing_forward() {
    let bytes = std::fs::read(Player::MODEL).expect("model file");
    let parts = Geometry::from_gltf(&bytes).expect("valid glb");
    let fit = Player::fit_model(&parts);
    let placed: Vec<Vector3<f32>> = parts
      .iter()
      .flat_map(|(g, _, local)| g.vertices.iter().map(move |v| (fit * (local * nalgebra::Point3::from(*v))).coords))
      .collect();
    let (lo, hi) = placed.iter().fold((Vector3::repeat(f32::MAX), Vector3::repeat(f32::MIN)), |(lo, hi), p| (lo.inf(p), hi.sup(p)));
    assert!((lo.y + Player::HEIGHT / 2.).abs() < 1e-3, "feet on the capsule's bottom: {}", lo.y);
    assert!((hi.y - Player::HEIGHT / 2.).abs() < 1e-3, "crown at its top: {}", hi.y);
    assert!(((lo.x + hi.x) / 2.).abs() < 1e-3 && ((lo.z + hi.z) / 2.).abs() < 1e-3, "centred");
    // T-pose: the arms spread sideways (along X), and the chest sticks out
    // forward (−Z) more than the back does.
    assert!(hi.x - lo.x > 1.2 && hi.z - lo.z < 0.5, "arms along X: {lo:?} {hi:?}");
    let chest: Vec<&Vector3<f32>> = placed.iter().filter(|p| (0.35..0.50).contains(&p.y) && p.x.abs() < 0.2).collect();
    let front = chest.iter().map(|p| -p.z).fold(f32::MIN, f32::max);
    let back = chest.iter().map(|p| p.z).fold(f32::MIN, f32::max);
    assert!(front > back, "faces −Z: chest front {front} vs back {back}");
  }

}
