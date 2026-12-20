//! Orbit camera. See [`Viewport`].

use nalgebra::{Isometry3, Matrix4, Point3, Unit, UnitQuaternion, Vector2, Vector3};
use std::f32::consts::PI;
use web_sys::HtmlCanvasElement;

use crate::input::InputState;
use crate::scene::Scene;

/// Perspective camera orbiting a target.
///
/// The final view is `proj * view * target⁻¹`: `target` places the orbit
/// center in the world and `view` is the eye's offset/orientation around it.
/// Uses an infinite-far **Reversed-Z** projection (`near = 0.1 m → z = 1.0`,
/// `∞ → z = 0.0`) paired with a `Depth32Float` depth buffer so millimeter-scale
/// precision holds from `0.1 m` out past planetary orbit distances.
/// Owned by the frame loop and driven by [`Viewport::update`].
#[derive(Clone)]
pub struct Viewport {
  /// Eye transform relative to the target; its translation length is the effective orbit distance.
  view: Isometry3<f32>,
  /// World-space orbit center, updated by [`Viewport::follow`].
  target: Isometry3<f32>,
  /// Reversed-Z infinite perspective projection (`[0, 1]` WebGPU NDC).
  proj: Matrix4<f32>,
  /// User's chosen orbit distance before terrain-collision zoom-in.
  desired_distance: f32,
  /// Closest allowed manual zoom distance.
  min_distance: f32,
  /// Farthest allowed orbit distance.
  max_distance: f32,
  /// Minimum distance terrain-collision zoom-in will pull to; if the surface is
  /// closer than this, the camera stops zooming in and may dip below the surface.
  collision_min_distance: f32,
  /// Size the projection was built for; see [`Viewport::fit`].
  size: (u32, u32),
}

impl Viewport {
  /// Vertical field of view: 72°.
  const FOV: f32 = PI * 0.4;
  /// Near clip plane distance in metres (far plane is at infinity via Reversed-Z).
  const NEAR: f32 = 0.1;
  /// Radius of the sphere swept for camera terrain-collision avoidance,
  /// keeping the near plane well clear of the ground surface.
  const COLLISION_RADIUS: f32 = 0.45;
  /// Upward offset from the target centre where the collision sweep starts,
  /// so the sweep sphere clears the ground under the player's feet.
  const COLLISION_ORIGIN_UP: f32 = 0.4;
  /// Default closest distance terrain-collision avoidance will zoom in to.
  const DEFAULT_COLLISION_MIN_DISTANCE: f32 = 1.5;

  /// Right-handed infinite-far Reversed-Z perspective projection for WebGPU
  /// `[0, 1]` NDC (`z_ndc = NEAR / (-z_view)`): maps `NEAR → 1.0` and `∞ → 0.0`.
  fn projection((width, height): (u32, u32)) -> Matrix4<f32> {
    let aspect = width.max(1) as f32 / height.max(1) as f32;
    let f = 1.0 / (Self::FOV * 0.5).tan();
    Matrix4::new(
      f / aspect, 0., 0., 0.,
      0.,         f,  0., 0.,
      0.,         0., 0., Self::NEAR,
      0.,         0., -1., 0.,
    )
  }

  /// Camera positioned slightly above and behind the origin, with no distance limits.
  pub fn new(canvas: &HtmlCanvasElement) -> Self {
    let target = Isometry3::identity();
    let size = (canvas.width(), canvas.height());
    let proj = Self::projection(size);
    let eye: Point3<f32> = [0., 1.8, 5.].into();
    let view = Isometry3::look_at_rh(&eye, &target.translation.vector.into(), &Vector3::y());
    let desired_distance = eye.coords.norm();
    Self {
      view,
      target,
      proj,
      desired_distance,
      min_distance: 0.,
      max_distance: f32::INFINITY,
      collision_min_distance: Self::DEFAULT_COLLISION_MIN_DISTANCE,
      size,
    }
  }

  /// Tracks `target`'s position and aligns the orbit frame's up axis (`+Y`)
  /// with `target`'s up axis via minimal-twist parallel transport (ignoring
  /// target yaw so turning/flipping the character doesn't spin the camera).
  pub fn follow(&mut self, target: Isometry3<f32>) {
    self.target.translation = target.translation;
    let current_up = self.target.rotation * Vector3::y();
    let desired_up = target.rotation * Vector3::y();
    if let Some(delta) = UnitQuaternion::rotation_between(&current_up, &desired_up) {
      self.target.rotation = delta * self.target.rotation;
    } else if current_up.dot(&desired_up) < 0. {
      let axis = Unit::new_normalize(self.target.rotation * Vector3::x());
      self.target.rotation = UnitQuaternion::from_axis_angle(&axis, PI) * self.target.rotation;
    }
  }

  /// World-to-camera rotation (combines target orientation and orbit rotation).
  fn camera_rotation(&self) -> UnitQuaternion<f32> {
    self.view.rotation * self.target.rotation.inverse()
  }

  /// Projection × camera rotation only, for the skybox (no translation).
  pub fn view_cube(&self) -> Matrix4<f32> {
    self.proj * self.camera_rotation().to_homogeneous()
  }

  /// Camera position in world space (for view-dependent shading).
  pub fn eye_position(&self) -> Point3<f32> {
    (self.target * self.view.inverse()).translation.vector.into()
  }

  /// Full world → clip-space matrix.
  pub fn view_proj(&self) -> Matrix4<f32> {
    self.proj * self.view.to_homogeneous() * self.target.inverse().to_homogeneous()
  }

  /// Rebuilds the projection if `size` differs from the last one. Call every
  /// frame with [`AppState::size`](crate::ui::AppState::size).
  pub fn fit(&mut self, size: (u32, u32)) {
    if size != self.size {
      self.size = size;
      self.proj = Self::projection(size);
    }
  }

  /// Caps how close the camera can zoom in to its target.
  pub fn set_min_distance(&mut self, min_distance: f32) {
    self.min_distance = min_distance;
    self.clamp_distance();
  }

  /// Caps how far the camera can zoom out from its target.
  pub fn set_max_distance(&mut self, max_distance: f32) {
    self.max_distance = max_distance;
    self.clamp_distance();
  }

  /// Sets the desired orbit distance (clamped to `min_distance..=max_distance`).
  pub fn set_distance(&mut self, distance: f32) {
    self.desired_distance = distance;
    self.clamp_distance();
  }

  /// Sets the closest distance terrain-collision avoidance will zoom in to.
  pub fn set_collision_min_distance(&mut self, distance: f32) {
    self.collision_min_distance = distance;
  }

  /// Re-centers the orbit on `center` with a world-up frame and the default
  /// viewing angle, restoring default terrain-collision behavior (used when
  /// returning from gameplay to the World Builder). Keeps the current distance
  /// limits; set them afterwards as needed.
  pub fn reset_orbit(&mut self, center: Point3<f32>) {
    self.target = Isometry3::translation(center.x, center.y, center.z);
    let eye: Point3<f32> = [0., 1.8, 5.].into();
    self.view = Isometry3::look_at_rh(&eye, &Point3::origin(), &Vector3::y());
    self.collision_min_distance = Self::DEFAULT_COLLISION_MIN_DISTANCE;
    self.clamp_distance();
  }

  /// Returns to the default viewing angle (slightly above and behind the
  /// target, in the target's frame) at the current distance.
  pub fn reset_view_angle(&mut self) {
    let eye: Point3<f32> = [0., 1.8, 5.].into();
    self.view = Isometry3::look_at_rh(&eye, &Point3::origin(), &Vector3::y());
    self.clamp_distance();
  }

  /// Applies this frame's mouse input: movement orbits, wheel zooms.
  /// Ignored while `paused`.
  pub fn update(&mut self, input: &InputState, paused: bool) {
    if paused {
      return;
    }
    let (dx, dy) = input.mouse_delta();
    if dx != 0 || dy != 0 {
      self.orbit(dx, dy);
    }
    let wheel = input.wheel();
    if wheel != 0. {
      self.zoom(wheel);
    }
  }

  /// Directly orbits by pixel-equivalent deltas `(dx, dy)` (e.g. preview drag or auto-spin).
  pub fn orbit_by(&mut self, dx: f32, dy: f32) {
    let pitch = dy * 0.002;
    let yaw = dx * 0.002;
    let axis = Unit::new_normalize(self.view.rotation.conjugate() * Vector3::x());
    let q_ver = UnitQuaternion::from_axis_angle(&axis, pitch);
    let q_hor = UnitQuaternion::from_axis_angle(&Vector3::y_axis(), yaw);
    self.view.rotation *= q_ver * q_hor;
  }

  /// Scales the orbit distance by `exp(amount)` (`> 0` out, `< 0` in),
  /// clamped to the min/max distance.
  pub fn zoom_log(&mut self, amount: f32) {
    self.desired_distance *= amount.exp();
    self.clamp_distance();
  }

  /// Zooms 5% per frame with scroll: `wheel > 0` out, `< 0` in. Clamped to
  /// the min/max distance.
  fn zoom(&mut self, wheel: f32) {
    let factor = if wheel > 0. { 1.05 } else { 0.95 };
    self.desired_distance *= factor;
    self.clamp_distance();
  }

  /// Clamps `desired_distance` into `min_distance..=max_distance` and updates
  /// the rendered eye distance. Never panics while the limits are being changed
  /// one at a time and briefly cross (`min > max`): the minimum then wins.
  fn clamp_distance(&mut self) {
    self.desired_distance = self.desired_distance.min(self.max_distance).max(self.min_distance);
    self.set_effective_distance(self.desired_distance);
  }

  /// Sets the rendered eye distance from the target without altering `desired_distance`.
  fn set_effective_distance(&mut self, distance: f32) {
    let offset = &mut self.view.translation.vector;
    let current = offset.norm();
    if current <= f32::EPSILON {
      return;
    }
    *offset *= distance / current;
  }

  /// Sweeps a sphere of [`Self::COLLISION_RADIUS`] from slightly above the
  /// target toward the desired camera position and zooms in if the Earth's
  /// terrain comes too close (preventing near-plane surface clipping). Stops
  /// zooming in at `collision_min_distance` so the camera doesn't crowd the
  /// target (allowing it to dip below the surface at very small distances).
  pub fn resolve_collision(&mut self, scene: &Scene, exclude_node: Option<&str>) {
    let up = self.target.rotation * Vector3::y();
    let origin = Point3::from(self.target.translation.vector + up * Self::COLLISION_ORIGIN_UP);
    let ray_dir = -self.forward();
    let effective = match scene.cast_sphere(
      origin,
      ray_dir,
      Self::COLLISION_RADIUS,
      self.desired_distance,
      exclude_node,
    ) {
      Some(hit) => hit
        .max(self.collision_min_distance)
        .min(self.desired_distance),
      None => self.desired_distance,
    };
    self.set_effective_distance(effective);
  }

  /// Orbits by mouse movement in pixels: `dy` pitches about the camera's
  /// X axis, `dx` yaws about the target's up (`+Y`) axis.
  fn orbit(&mut self, dx: i32, dy: i32) {
    let pitch = dy as f32 * 0.002;
    let yaw = dx as f32 * 0.002;
    let axis = Unit::new_normalize(self.view.rotation.conjugate() * Vector3::x());
    let q_ver = UnitQuaternion::from_axis_angle(&axis, pitch);
    let q_hor = UnitQuaternion::from_axis_angle(&Vector3::y_axis(), yaw);
    self.view.rotation *= q_ver * q_hor;
  }

  /// World-space length covered by one screen pixel at `distance` from the eye.
  pub fn metres_per_pixel(&self, distance: f32) -> f32 {
    distance * 2.0 * (Self::FOV * 0.5).tan() / self.size.1.max(1) as f32
  }

  /// Camera up direction in world space (unit vector).
  pub fn up(&self) -> Vector3<f32> {
    self.camera_rotation().inverse() * Vector3::y()
  }

  /// World-space point the camera orbits and looks at.
  pub fn target_position(&self) -> Point3<f32> {
    self.target.translation.vector.into()
  }

  /// Places the eye at `eye` looking at `look_at` with `up` roughly up,
  /// orbiting `look_at` with a world-aligned frame.
  pub fn set_look_at(&mut self, eye: Point3<f32>, look_at: Point3<f32>, up: Vector3<f32>) {
    self.target = Isometry3::translation(look_at.x, look_at.y, look_at.z);
    self.view = Isometry3::look_at_rh(&Point3::from(eye - look_at), &Point3::origin(), &up);
    self.desired_distance = (eye - look_at).norm();
  }

  /// The view frustum's shape and placement, for fitting shadow cascades.
  pub(crate) fn frustum(&self) -> super::shadows::CameraFrustum {
    super::shadows::CameraFrustum {
      eye: self.eye_position(),
      forward: self.forward(),
      right: self.right(),
      tan_half_fov: (Self::FOV * 0.5).tan(),
      aspect: self.size.0.max(1) as f32 / self.size.1.max(1) as f32,
    }
  }

  /// Camera forward direction in world space (unit vector).
  pub fn forward(&self) -> Vector3<f32> {
    self.camera_rotation().inverse() * (-Vector3::z())
  }

  /// Camera right direction in world space (unit vector).
  pub fn right(&self) -> Vector3<f32> {
    self.camera_rotation().inverse() * Vector3::x()
  }

  /// Camera forward direction projected onto the XZ plane, normalized.
  /// Falls back to `(0, -1)` when looking straight up/down.
  pub fn facing_xz(&self) -> Vector2<f32> {
    let forward_world = self.forward();
    let xz = Vector2::new(forward_world.x, forward_world.z);
    if xz.norm() < 1e-6 {
      Vector2::new(0., -1.)
    } else {
      xz.normalize()
    }
  }
}

/// A camera flight between two viewport states around a planet: the eye swings
/// around the planet `center` to above the destination while descending (on a
/// logarithmic altitude scale, so the approach slows as it nears the ground),
/// and the look target slides from the start target to the end target.
pub struct ViewportFlight {
  start: Viewport,
  end: Viewport,
  center: Point3<f32>,
  radius: f32,
  duration: f32,
  elapsed: f32,
}

impl ViewportFlight {
  /// Share of the flight spent swinging around the planet; descent spans all of it.
  const SWING_SHARE: f32 = 0.6;

  /// Flight from `start` to `end` over `duration` seconds around a planet of
  /// `radius` at `center`.
  pub fn new(start: Viewport, end: Viewport, center: Point3<f32>, radius: f32, duration: f32) -> Self {
    Self { start, end, center, radius, duration, elapsed: 0. }
  }

  /// Advances the flight by `dt` seconds.
  pub fn advance(&mut self, dt: f32) {
    self.elapsed = (self.elapsed + dt).min(self.duration);
  }

  /// Whether the flight has reached its end.
  pub fn done(&self) -> bool {
    self.elapsed >= self.duration
  }

  /// The destination viewport.
  pub fn into_end(self) -> Viewport {
    self.end
  }

  /// Moves `viewport` to the flight's current position.
  pub fn apply(&mut self, viewport: &mut Viewport) {
    let smooth = |x: f32| {
      let x = x.clamp(0., 1.);
      x * x * x * (x * (x * 6. - 15.) + 10.)
    };
    let t = self.elapsed / self.duration.max(f32::EPSILON);
    let (swing, descent) = (smooth(t / Self::SWING_SHARE), smooth(t));

    let rel0 = self.start.eye_position() - self.center;
    let rel1 = self.end.eye_position() - self.center;
    let (dir0, dir1) = (Unit::new_normalize(rel0), Unit::new_normalize(rel1));
    let dir = dir0.try_slerp(&dir1, swing, 1e-6).unwrap_or(if swing < 0.5 { dir0 } else { dir1 });
    let alt0 = (rel0.norm() - self.radius).max(1.);
    let alt1 = (rel1.norm() - self.radius).max(1.);
    let altitude = alt0 * (alt1 / alt0).powf(descent);
    let eye = self.center + dir.into_inner() * (self.radius + altitude);

    // Turn the camera's orientation at the same pace as the descent, so it
    // rotates and zooms together (aiming at a sliding look point instead would
    // keep the view on the far start target until the very end).
    let orientation = |v: &Viewport| {
      let forward = v.target_position() - v.eye_position();
      UnitQuaternion::face_towards(&forward, &v.up())
    };
    let rotation = orientation(&self.start).slerp(&orientation(&self.end), descent);
    let (forward, up) = (rotation * Vector3::z(), rotation * Vector3::y());
    let dist0 = (self.start.target_position() - self.start.eye_position()).norm().max(1e-3);
    let dist1 = (self.end.target_position() - self.end.eye_position()).norm().max(1e-3);
    let look_distance = dist0 * (dist1 / dist0).powf(descent);
    viewport.set_look_at(eye, eye + forward * look_distance, up);
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use nalgebra::Translation3;

  fn test_viewport() -> Viewport {
    let target = Isometry3::identity();
    let size = (800, 600);
    let proj = Viewport::projection(size);
    let eye = [0., 0., 10.].into();
    let view = Isometry3::look_at_rh(&eye, &target.translation.vector.into(), &Vector3::y());
    Viewport {
      view,
      target,
      proj,
      desired_distance: 10.,
      min_distance: 0.,
      max_distance: f32::INFINITY,
      collision_min_distance: Viewport::DEFAULT_COLLISION_MIN_DISTANCE,
      size,
    }
  }

  #[test]
  fn crossing_distance_limits_do_not_panic() {
    // Gameplay leaves max at 10 km; the builder then raises min above it before
    // raising max (or in either order): clamping must not panic.
    let mut v = test_viewport();
    v.set_max_distance(10_000.);
    v.set_distance(4.);
    v.set_min_distance(11_800.);
    assert_eq!(v.desired_distance, 11_800.);
    v.set_max_distance(30_000.);
    v.set_distance(25_500.);
    assert_eq!(v.desired_distance, 25_500.);
  }

  #[test]
  fn reversed_z_projection_maps_near_to_one_and_far_toward_zero() {
    use nalgebra::Vector4;

    let proj = Viewport::projection((800, 600));
    let ndc_z = |dist: f32| {
      let clip = proj * Vector4::new(0., 0., -dist, 1.);
      clip.z / clip.w
    };

    let z_near = ndc_z(Viewport::NEAR);
    let z_mid = ndc_z(100.);
    let z_planet = ndc_z(10_000.);
    let z_far = ndc_z(100_000.);

    assert!((z_near - 1.0).abs() < 1e-6, "expected near → 1.0, got {z_near}");
    assert!(
      (z_planet - Viewport::NEAR / 10_000.).abs() < 1e-8,
      "expected 10km → NEAR/10000, got {z_planet}"
    );
    assert!(
      z_near > z_mid && z_mid > z_planet && z_planet > z_far && z_far > 0.,
      "expected monotonic reversed-Z ordering: {z_near} > {z_mid} > {z_planet} > {z_far} > 0"
    );
  }

  #[test]
  fn follow_tracks_target_up_without_spinning_on_target_yaw() {
    let mut vp = test_viewport();
    // Tilt target so its up (+Y) points along +X (equator of the planet).
    let tilt = UnitQuaternion::rotation_between(&Vector3::y(), &Vector3::x()).unwrap();
    vp.follow(Isometry3::from_parts(Translation3::new(100., 0., 0.), tilt));

    // Camera's screen-up in world space should now match +X.
    let cam_up = vp.camera_rotation().inverse() * Vector3::y();
    assert!((cam_up - Vector3::x()).norm() < 1e-5, "expected cam_up +X, got {cam_up:?}");

    // Flipping the target 180° around its own up (+X) should not spin the camera.
    let forward_before = vp.forward();
    let flipped = UnitQuaternion::from_axis_angle(&Vector3::x_axis(), PI) * tilt;
    vp.follow(Isometry3::from_parts(Translation3::new(100., 0., 0.), flipped));
    assert!(
      (vp.forward() - forward_before).norm() < 1e-5,
      "camera should not spin when target yaws"
    );
  }

  #[test]
  fn orbit_yaws_around_target_up() {
    let mut vp = test_viewport();
    let tilt = UnitQuaternion::rotation_between(&Vector3::y(), &Vector3::x()).unwrap();
    vp.follow(Isometry3::from_parts(Translation3::new(100., 0., 0.), tilt));

    vp.orbit(500, 0);
    // Pure horizontal orbit must keep camera up aligned with target up (+X).
    let cam_up = vp.camera_rotation().inverse() * Vector3::y();
    assert!((cam_up - Vector3::x()).norm() < 1e-5, "orbit tilted cam_up to {cam_up:?}");
  }

  #[test]
  fn collision_zooms_in_but_respects_min_distance_limit() {
    use crate::scene::Group;
    use nalgebra::vector;
    use rapier3d::{dynamics::RigidBodyBuilder, geometry::ColliderBuilder};

    let mut scene = Scene::new();
    // Flat ground at y = -1.0 (top surface at y = 0.0, center at y = -0.5 with half-height 0.5).
    let ground = Group::new("ground")
      .with_body(RigidBodyBuilder::fixed().translation(vector![0., -0.5, 0.]).build())
      .with_collider(ColliderBuilder::cuboid(50., 0.5, 50.).build());
    scene.add_group(ground).unwrap();
    scene.physics();

    let mut vp = test_viewport();
    // Place target at y = 3.0 above the ground and pitch camera down so ray hits ground.
    vp.follow(Isometry3::translation(0., 3., 0.));
    vp.orbit(0, -300); // pitch down: eye goes below target toward ground
    vp.resolve_collision(&scene, None);

    let dist = vp.view.translation.vector.norm();
    assert!(
      dist < vp.desired_distance && dist >= vp.collision_min_distance,
      "expected camera to zoom in above ground (between {} and {}), got {dist}",
      vp.collision_min_distance,
      vp.desired_distance
    );

    // Move target very close to ground (y = 0.5) so hit distance < collision_min_distance:
    // camera must stop zooming in at collision_min_distance (allowing it below ground).
    vp.follow(Isometry3::translation(0., 0.5, 0.));
    vp.resolve_collision(&scene, None);
    let clamped_dist = vp.view.translation.vector.norm();
    assert!(
      (clamped_dist - vp.collision_min_distance).abs() < 1e-4,
      "expected camera to stop zooming at {}, got {clamped_dist}",
      vp.collision_min_distance
    );
  }
}
