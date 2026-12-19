//! Playable capsule character and the shuttle it pilots. See [`Player`].
//!
//! Both move through the shared [`motion`] physics (thrust, gravity and
//! resistance); only their controls differ: walking is camera-relative WASD,
//! flying is thrust along the nose with pitch, yaw and roll.

use std::f32::consts::FRAC_PI_4;

use nalgebra::{vector, Similarity3, Translation3, UnitQuaternion, Vector3};
use rapier3d::{dynamics::RigidBodyBuilder, geometry::ColliderBuilder};
use wasm_bindgen::JsValue;

use crate::game::motion::{self, Body, Environment, Gravity, Handling};
use crate::game::Shuttle;
use crate::input::InputState;
use crate::renderer::{Color, Geometry, Material, Mesh, Renderer, Viewport};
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
  /// Id of the upper white head capsule node targeted by the camera on foot.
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
  /// Body capsule radius (total combined body + head height = 2.0 m).
  const RADIUS: f32 = 0.44;
  /// Half-height of the body capsule's cylindrical midsection (body height = 1.40 m).
  const HALF_HEIGHT: f32 = 0.26;
  /// Head capsule radius.
  const HEAD_RADIUS: f32 = 0.30;
  /// Half-height of the head capsule's cylindrical midsection (head height = 0.68 m).
  const HEAD_HALF_HEIGHT: f32 = 0.04;
  /// Vertical overlap where the head meets the body (`1.40 + 0.68 - 0.08 = 2.00 m`).
  const HEAD_OVERLAP: f32 = 0.08;
  /// Nose cuboid `[width, height, depth]`.
  const NOSE_SIZE: [f32; 3] = [0.12, 0.12, 0.36];

  /// Body albedo (linear).
  const BODY_COLOR: Color = Color::rgb(0.85, 0.35, 0.2);
  /// Head albedo (linear).
  const HEAD_COLOR: Color = Color::rgb(0.92, 0.86, 0.78);
  /// Nose albedo (linear).
  const NOSE_COLOR: Color = Color::rgb(0.95, 0.72, 0.12);
  /// Surface roughness for the character meshes.
  const ROUGHNESS: f32 = 0.35;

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
  /// Default orbit camera distance when walking as the player.
  pub const PLAYER_CAMERA_DISTANCE: f32 = 5.;
  /// Default orbit camera distance when piloting the shuttle.
  pub const SHUTTLE_CAMERA_DISTANCE: f32 = 35.;
  /// Camera collision zoom-in floor when walking as the player.
  pub const PLAYER_COLLISION_MIN_DISTANCE: f32 = 1.5;
  /// Camera collision zoom-in floor when piloting the shuttle.
  pub const SHUTTLE_COLLISION_MIN_DISTANCE: f32 = 10.;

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

  /// Sends the shuttle along its nose at the speed of a circular orbit at its
  /// height, so it circles the planet on gravity alone.
  pub fn enter_orbit(&self, scene: &mut Scene) {
    let Some(body) = scene.get_body_mut(Shuttle::NODE) else {
      return;
    };
    let pos = *body.translation();
    let up = self.gravity.up(pos);
    let nose = body.rotation() * -Vector3::z();
    let Some(along) = (nose - up * nose.dot(&up)).try_normalize(1e-6) else {
      return;
    };
    let speed = self.gravity.circular_speed((pos - self.gravity.center).norm());
    body.set_linvel(along * speed, true);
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
  /// piloting, otherwise the upper white head capsule (`"{node}_head"`).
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

  /// Returns the [`Player::NODE`] group:
  /// - body capsule with a dynamic rigid body and matching capsule collider
  /// - `"player_head"`: a smaller capsule mounted on top of the body
  /// - `"player_nose"`: a small rotated rectangle protruding in front (`-Z`)
  ///   of the head to show orientation.
  ///
  /// # Errors
  /// If mesh creation fails.
  pub async fn group(renderer: &Renderer) -> Result<Group, JsValue> {
    let body_geo = Geometry::capsule(Self::RADIUS, Self::HALF_HEIGHT);
    let body_mat = Material::new(Self::BODY_COLOR).with_roughness(Self::ROUGHNESS);
    let body_mesh = Mesh::new(renderer, &body_geo, &body_mat).await?;

    let head_geo = Geometry::capsule(Self::HEAD_RADIUS, Self::HEAD_HALF_HEIGHT);
    let head_mat = Material::new(Self::HEAD_COLOR).with_roughness(Self::ROUGHNESS);
    let head_mesh = Mesh::new(renderer, &head_geo, &head_mat).await?;

    let nose_geo = Geometry::cuboid(Self::NOSE_SIZE);
    let nose_mat = Material::new(Self::NOSE_COLOR).with_roughness(Self::ROUGHNESS);
    let nose_mesh = Mesh::new(renderer, &nose_geo, &nose_mat).await?;

    let nose_z = -(Self::HEAD_RADIUS + Self::NOSE_SIZE[2] / 2. - 0.04);
    let nose = Group::new(format!("{}_nose", Self::NODE))
      .with_mesh(nose_mesh)
      .with_transform(Similarity3::from_parts(
        Translation3::new(0., 0., nose_z),
        UnitQuaternion::from_axis_angle(&Vector3::z_axis(), FRAC_PI_4),
        1.,
      ));

    let head_y =
      Self::HALF_HEIGHT + Self::RADIUS + Self::HEAD_HALF_HEIGHT + Self::HEAD_RADIUS - Self::HEAD_OVERLAP;
    let head = Group::new(format!("{}_head", Self::NODE))
      .with_mesh(head_mesh)
      .with_transform(Similarity3::from_parts(
        Translation3::new(0., head_y, 0.),
        UnitQuaternion::identity(),
        1.,
      ))
      .with_child(nose);

    let body = Self::make_body(vector![0., 25., 0.]);
    let collider = Self::make_collider();
    Ok(
      Group::new(Self::NODE)
        .with_mesh(body_mesh)
        .with_body(body)
        .with_collider(collider)
        .with_child(head),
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
      if self.in_shuttle() {
        viewport.set_distance(Self::SHUTTLE_CAMERA_DISTANCE);
        viewport.set_collision_min_distance(Self::SHUTTLE_COLLISION_MIN_DISTANCE);
      } else {
        viewport.set_distance(Self::PLAYER_CAMERA_DISTANCE);
        viewport.set_collision_min_distance(Self::PLAYER_COLLISION_MIN_DISTANCE);
      }
    }
    result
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
  fn player_capsules_total_two_meters_and_camera_targets_head() {
    let body_height = 2. * (Player::HALF_HEIGHT + Player::RADIUS);
    let head_height = 2. * (Player::HEAD_HALF_HEIGHT + Player::HEAD_RADIUS);
    let total_height = body_height + head_height - Player::HEAD_OVERLAP;
    assert!(
      (total_height - 2.0).abs() < 1e-5,
      "expected 2.0 m combined player height, got {total_height}"
    );
    let player = Player::new(Player::NODE, Gravity::new(Vector3::zeros(), 100.));
    assert_eq!(player.camera_target_node(), "player_head");
    let in_shuttle = player.with_shuttle_start(Group::new(Player::NODE));
    assert_eq!(in_shuttle.camera_target_node(), Shuttle::NODE);
  }
}
