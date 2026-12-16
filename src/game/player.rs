//! Playable capsule character with planetary gravity, jump, and camera-relative
//! WASD movement. See [`Player`].

use std::f32::consts::FRAC_PI_4;

use nalgebra::{vector, Similarity3, Translation3, UnitQuaternion, Vector3};
use rapier3d::{dynamics::RigidBodyBuilder, geometry::ColliderBuilder};
use wasm_bindgen::JsValue;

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

  /// Target tangential speed in world units per second.
  fn speed(self) -> f32 {
    match self {
      MovementSpeed::Normal => 30.,
      MovementSpeed::Fast => 80.,
    }
  }
}

/// Drives the player capsule (or the [`Shuttle`] when inside it) with planetary
/// gravity toward `planet_center`, Space to jump on foot, WASD relative to the
/// camera, and Return (`Enter`) to enter/exit the nearby shuttle.
///
/// While piloting the shuttle, the player capsule is despawned from the [`Scene`]
/// and stashed until the user presses Return again to respawn next to it.
///
/// Use [`Player::group`] to build the character's scene [`Group`], then call
/// [`Player::update`] every frame.
pub struct Player {
  /// Id of the player scene node.
  node: String,
  /// World-space centre of the planet pulling bodies down.
  planet_center: Vector3<f32>,
  /// Last world-space facing direction of the player capsule.
  facing: Vector3<f32>,
  /// Last world-space facing direction of the shuttle.
  shuttle_facing: Vector3<f32>,
  /// Despawned player [`Group`] held while piloting the shuttle.
  stashed_player: Option<Group>,
}

impl Player {
  /// Default scene node id for the player capsule.
  pub const NODE: &'static str = "player";
  /// Body capsule radius (~1×1×1 total character footprint on a 1000-unit planet).
  const RADIUS: f32 = 0.22;
  /// Half-height of the body capsule's cylindrical midsection (body height = 0.70).
  const HALF_HEIGHT: f32 = 0.13;
  /// Head capsule radius.
  const HEAD_RADIUS: f32 = 0.15;
  /// Half-height of the head capsule's cylindrical midsection (head height = 0.34).
  const HEAD_HALF_HEIGHT: f32 = 0.02;
  /// Nose cuboid `[width, height, depth]`.
  const NOSE_SIZE: [f32; 3] = [0.06, 0.06, 0.18];

  /// Body albedo (linear).
  const BODY_COLOR: Color = Color::rgb(0.85, 0.35, 0.2);
  /// Head albedo (linear).
  const HEAD_COLOR: Color = Color::rgb(0.92, 0.86, 0.78);
  /// Nose albedo (linear).
  const NOSE_COLOR: Color = Color::rgb(0.95, 0.72, 0.12);
  /// Surface roughness for the character meshes.
  const ROUGHNESS: f32 = 0.35;

  /// Fixed timestep matching Rapier's default `IntegrationParameters` (60 Hz).
  const DT: f32 = 1. / 60.;
  /// Radial gravitational acceleration toward `planet_center` (units / s²).
  const GRAVITY: f32 = 25.;
  /// Upward velocity imparted on jump (units / s).
  const JUMP_SPEED: f32 = 12.;
  /// Maximum downward fall speed toward the planet centre (units / s).
  const MAX_FALL_SPEED: f32 = 60.;
  /// Tangential velocity blend/damping rate (1 / s).
  const HORIZ_DAMPING: f32 = 10.;
  /// Maximum distance from the shuttle to board it with Return.
  const BOARD_DISTANCE: f32 = 25.;
  /// Sideways distance from the shuttle where the player respawns on exit.
  const EXIT_OFFSET: f32 = 14.;
  /// Speed multiplier when piloting the shuttle compared to walking.
  const SHUTTLE_SPEED_MULTIPLIER: f32 = 3.;

  /// Controls node `node` under gravity pulling toward `planet_center`.
  pub fn new(node: impl Into<String>, planet_center: Vector3<f32>) -> Self {
    Self {
      node: node.into(),
      planet_center,
      facing: -Vector3::z(),
      shuttle_facing: -Vector3::z(),
      stashed_player: None,
    }
  }

  /// Whether the player is currently inside the [`Shuttle`].
  pub fn in_shuttle(&self) -> bool {
    self.stashed_player.is_some()
  }

  /// Scene node id currently controlled and followed by the camera
  /// ([`Shuttle::NODE`] while piloting, otherwise the player node).
  pub fn active_node(&self) -> &str {
    if self.in_shuttle() {
      Shuttle::NODE
    } else {
      &self.node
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

    let nose_z = -(Self::HEAD_RADIUS + Self::NOSE_SIZE[2] / 2. - 0.02);
    let nose = Group::new(format!("{}_nose", Self::NODE))
      .with_mesh(nose_mesh)
      .with_transform(Similarity3::from_parts(
        Translation3::new(0., 0., nose_z),
        UnitQuaternion::from_axis_angle(&Vector3::z_axis(), FRAC_PI_4),
        1.,
      ));

    let head_y = Self::HALF_HEIGHT + Self::RADIUS + Self::HEAD_HALF_HEIGHT + Self::HEAD_RADIUS - 0.04;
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

  /// Handles Return (`Enter`) to board/exit the nearby shuttle, then applies
  /// planetary gravity, movement, jump and upright orientation.
  /// Returns `None` if the active node has no rigid body.
  pub fn update(&mut self, scene: &mut Scene, viewport: &Viewport, input: &InputState) -> Option<()> {
    self.update_with_basis(scene, viewport.forward(), viewport.right(), input)
  }

  /// Core per-frame update using explicit camera `cam_forward` and `cam_right`
  /// basis vectors.
  fn update_with_basis(
    &mut self,
    scene: &mut Scene,
    cam_forward: Vector3<f32>,
    cam_right: Vector3<f32>,
    input: &InputState,
  ) -> Option<()> {
    if input.just_pressed("Enter") || input.just_pressed("NumpadEnter") {
      self.toggle_vehicle(scene);
    }

    if self.in_shuttle() {
      Self::step_body(
        scene,
        Shuttle::NODE,
        self.planet_center,
        &mut self.shuttle_facing,
        cam_forward,
        cam_right,
        Some(input),
        Self::SHUTTLE_SPEED_MULTIPLIER,
        false,
      )
    } else {
      // Keep the parked shuttle grounded on the planet with damping.
      let _ = Self::step_body(
        scene,
        Shuttle::NODE,
        self.planet_center,
        &mut self.shuttle_facing,
        cam_forward,
        cam_right,
        None,
        1.,
        false,
      );
      Self::step_body(
        scene,
        &self.node,
        self.planet_center,
        &mut self.facing,
        cam_forward,
        cam_right,
        Some(input),
        1.,
        true,
      )
    }
  }

  /// Boards the shuttle if the player is within [`Self::BOARD_DISTANCE`], or
  /// exits the shuttle and respawns the player capsule next to it.
  fn toggle_vehicle(&mut self, scene: &mut Scene) {
    if let Some(mut player_group) = self.stashed_player.take() {
      let spawn_pos = if let Some(shuttle_body) = scene.get_body(Shuttle::NODE) {
        let shuttle_pos = *shuttle_body.translation();
        let up = (shuttle_pos - self.planet_center)
          .try_normalize(1e-6)
          .unwrap_or_else(Vector3::y);
        let shuttle_facing = (self.shuttle_facing - up * self.shuttle_facing.dot(&up))
          .try_normalize(1e-6)
          .unwrap_or_else(|| {
            let fb = if up.z.abs() < 0.9 { -Vector3::z() } else { Vector3::x() };
            (fb - up * fb.dot(&up)).normalize()
          });
        let right = shuttle_facing.cross(&up).normalize();
        shuttle_pos + right * Self::EXIT_OFFSET + up * 2.
      } else {
        vector![0., 25., 0.]
      };
      player_group.body = Some(Self::make_body(spawn_pos));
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

  /// Advances one planetary rigid body: gravity toward `planet_center`,
  /// optional camera-relative WASD + jump, and upright orientation.
  #[allow(clippy::too_many_arguments)]
  fn step_body(
    scene: &mut Scene,
    node: &str,
    planet_center: Vector3<f32>,
    facing_state: &mut Vector3<f32>,
    cam_forward: Vector3<f32>,
    cam_right: Vector3<f32>,
    input: Option<&InputState>,
    speed_mult: f32,
    can_jump: bool,
  ) -> Option<()> {
    let grounded = scene.has_contact(node);
    let body = scene.get_body_mut(node)?;

    // Local up points radially outward from the planet's centre.
    let up = (*body.translation() - planet_center)
      .try_normalize(1e-6)
      .unwrap_or_else(Vector3::y);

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

    // Split current velocity into radial (gravity/jump) and tangential (movement).
    let vel = *body.linvel();
    let mut v_up = vel.dot(&up);
    let mut v_horiz = vel - up * v_up;

    // Pull toward the Earth's centre every update.
    v_up = (v_up - Self::GRAVITY * Self::DT).max(-Self::MAX_FALL_SPEED);

    if let Some(input) = input {
      if can_jump && grounded && input.just_pressed("Space") {
        v_up = Self::JUMP_SPEED;
      }
      let axis = |plus, minus| (input.is_held(plus) as i8 - input.is_held(minus) as i8) as f32;
      let (dx, dy) = (axis("KeyD", "KeyA"), axis("KeyW", "KeyS"));
      let move_dir = forward * dy + right * dx;

      if let Some(dir) = move_dir.try_normalize(1e-6) {
        let target_horiz = dir * (MovementSpeed::from_input(input).speed() * speed_mult);
        let blend = (Self::HORIZ_DAMPING * Self::DT).min(1.);
        v_horiz += (target_horiz - v_horiz) * blend;
        *facing_state = dir;
      } else {
        v_horiz *= (1. - Self::HORIZ_DAMPING * Self::DT).max(0.);
      }
    } else {
      v_horiz *= (1. - Self::HORIZ_DAMPING * Self::DT).max(0.);
    }

    // Keep facing tangent to the planet and orient +Y along `up`, -Z along `facing`.
    let facing = (*facing_state - up * facing_state.dot(&up))
      .try_normalize(1e-6)
      .unwrap_or(forward);
    *facing_state = facing;
    body.set_rotation(UnitQuaternion::face_towards(&-facing, &up), true);
    body.set_linvel(v_horiz + up * v_up, true);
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
    let mut player = Player::new(Player::NODE, center);
    let input = InputState::default();

    player
      .update_with_basis(&mut scene, -Vector3::z(), Vector3::x(), &input)
      .unwrap();

    let body = scene.get_body(Player::NODE).unwrap();
    // Radial up is +X, so gravity pulls along -X.
    assert!(body.linvel().x < 0., "expected velocity toward center (-X), got {:?}", body.linvel());
    let body_up = body.rotation() * Vector3::y();
    assert!((body_up - Vector3::x()).norm() < 1e-5, "expected body +Y along +X, got {body_up:?}");
  }

  #[test]
  fn a_and_d_flip_nose_left_and_right() {
    let center = vector![0., -100., 0.];
    let mut scene = scene_with_player(vector![0., 0., 0.]);
    let mut player = Player::new(Player::NODE, center);
    let mut input = InputState::default();

    // Press D -> nose (-Z) should point right (+X).
    input.apply([Event::KeyDown("KeyD".to_owned())]);
    player
      .update_with_basis(&mut scene, -Vector3::z(), Vector3::x(), &input)
      .unwrap();
    let nose_right = scene.get_body(Player::NODE).unwrap().rotation() * (-Vector3::z());
    assert!((nose_right - Vector3::x()).norm() < 1e-5, "D should face +X, got {nose_right:?}");

    // Release D, press A -> nose (-Z) should flip to left (-X).
    input.apply([Event::KeyUp("KeyD".to_owned()), Event::KeyDown("KeyA".to_owned())]);
    player
      .update_with_basis(&mut scene, -Vector3::z(), Vector3::x(), &input)
      .unwrap();
    let nose_left = scene.get_body(Player::NODE).unwrap().rotation() * (-Vector3::z());
    assert!((nose_left - (-Vector3::x())).norm() < 1e-5, "A should face -X, got {nose_left:?}");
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

    let mut player = Player::new(Player::NODE, center);
    let mut input = InputState::default();

    // Let gravity pull the player onto the ground until contact is established.
    for _ in 0..30 {
      player
        .update_with_basis(&mut scene, -Vector3::z(), Vector3::x(), &input)
        .unwrap();
      scene.physics();
    }
    assert!(scene.has_contact(Player::NODE), "player should be grounded");

    // Press Space to jump.
    input.apply([Event::KeyDown("Space".to_owned())]);
    player
      .update_with_basis(&mut scene, -Vector3::z(), Vector3::x(), &input)
      .unwrap();
    let vel_y = scene.get_body(Player::NODE).unwrap().linvel().y;
    assert!((vel_y - Player::JUMP_SPEED).abs() < 1e-4, "expected jump velocity, got {vel_y}");
  }

  #[test]
  fn enter_switches_to_shuttle_despawns_player_and_respawns_on_exit() {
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

    let mut player = Player::new(Player::NODE, center);
    let mut input = InputState::default();

    // Press Enter while nearby -> board shuttle, despawn player, active node becomes Shuttle::NODE.
    input.apply([Event::KeyDown("Enter".to_owned())]);
    player
      .update_with_basis(&mut scene, -Vector3::z(), Vector3::x(), &input)
      .unwrap();
    assert!(player.in_shuttle());
    assert_eq!(player.active_node(), Shuttle::NODE);
    assert!(scene.get_body(Player::NODE).is_none(), "player should be despawned in shuttle");

    // Hold W while in shuttle -> shuttle moves forward (-Z).
    input.apply([Event::KeyUp("Enter".to_owned()), Event::KeyDown("KeyW".to_owned())]);
    player
      .update_with_basis(&mut scene, -Vector3::z(), Vector3::x(), &input)
      .unwrap();
    assert!(scene.get_body(Shuttle::NODE).unwrap().linvel().z < 0., "shuttle should move forward");

    // Press Enter again -> exit shuttle, respawn player next to shuttle, active node returns to Player::NODE.
    input.apply([Event::KeyUp("KeyW".to_owned()), Event::KeyDown("Enter".to_owned())]);
    player
      .update_with_basis(&mut scene, -Vector3::z(), Vector3::x(), &input)
      .unwrap();
    assert!(!player.in_shuttle());
    assert_eq!(player.active_node(), Player::NODE);
    let p_pos = *scene.get_body(Player::NODE).expect("player should respawn").translation();
    let s_pos = *scene.get_body(Shuttle::NODE).unwrap().translation();
    let dist = (p_pos - s_pos).norm();
    assert!(dist > 10.0 && dist < 20.0, "player should respawn next to shuttle, dist = {dist}");
  }
}
