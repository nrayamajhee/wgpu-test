//! Orbit camera ([`Viewport`]), eye-relative GPU view ([`EyeView`]) and
//! camera flights ([`ViewportFlight`]).

use nalgebra::{Isometry3, Matrix4, Point3, Unit, UnitQuaternion, Vector2, Vector3};
use rapier3d::geometry::Ray;
use std::f64::consts::PI;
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
  view: Isometry3<f64>,
  /// World-space orbit center, updated by [`Viewport::follow`].
  target: Isometry3<f64>,
  /// Reversed-Z infinite perspective projection (`[0, 1]` WebGPU NDC).
  proj: Matrix4<f64>,
  /// Vertical field of view (radians); see [`Viewport::set_fov`].
  fov: f64,
  /// User's chosen orbit distance (m) before terrain-collision zoom-in.
  desired_distance: f64,
  /// Closest allowed manual zoom distance (m).
  min_distance: f64,
  /// Farthest allowed orbit distance (m).
  max_distance: f64,
  /// Minimum distance (m) terrain-collision zoom-in will pull to; if the
  /// surface is closer than this, the sweep stops here and
  /// [`Viewport::keep_off_ground`] lifts the eye to
  /// [`Viewport::GROUND_CLEARANCE`] above the ground instead.
  collision_min_distance: f64,
  /// Max elevation above/below the horizon (radians) when axis-locked; see
  /// [`Viewport::lock_axis`].
  axis_limit: Option<f64>,
  /// Planet radius (m) for surface-proportional orbiting/zooming (`0` when
  /// unused); see [`Viewport::set_surface`].
  surface_radius: f64,
  /// Size the projection was built for; see [`Viewport::fit`].
  size: (u32, u32),
}

impl Viewport {
  /// Vertical field of view (72°) of the wide view that frames the whole
  /// planet, the World Builder's: a 16.5 mm lens on a full-frame camera.
  pub const WIDE_FOV: f64 = PI * 0.4;
  /// Most the view turns (radians) for each pixel dragged.
  const ORBIT_RATE: f64 = 0.002;
  /// Near clip plane distance in metres (far plane is at infinity via Reversed-Z).
  pub(super) const NEAR: f64 = 0.1;
  /// Radius of the sphere swept for camera terrain-collision avoidance,
  /// keeping the near plane well clear of the ground surface.
  const COLLISION_RADIUS: f64 = 0.45;
  /// Upward offset from the target centre where the collision sweep starts,
  /// so the sweep sphere clears the ground under the player's feet.
  const COLLISION_ORIGIN_UP: f64 = 0.4;
  /// Least height (m) of the eye over the ground below it. The sweep keeps the
  /// line to the target clear, but not the eye's own footing: on a slope, or
  /// zoomed in past `collision_min_distance`, it could still sink in.
  const GROUND_CLEARANCE: f64 = 0.6;
  /// How far above the eye (m) the look for the ground under it starts, so
  /// ground the eye has already sunk into is found too.
  const GROUND_LOOK_ABOVE: f64 = 5.;
  /// Default closest distance terrain-collision avoidance will zoom in to.
  const DEFAULT_COLLISION_MIN_DISTANCE: f64 = 1.5;

  /// Right-handed infinite-far Reversed-Z perspective projection for WebGPU
  /// `[0, 1]` NDC (`z_ndc = NEAR / (-z_view)`): maps `NEAR → 1.0` and `∞ → 0.0`.
  fn projection((width, height): (u32, u32), fov: f64) -> Matrix4<f64> {
    let aspect = width.max(1) as f64 / height.max(1) as f64;
    let f = 1.0 / (fov * 0.5).tan();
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
    let proj = Self::projection(size, Self::WIDE_FOV);
    let eye: Point3<f64> = [0., 1.8, 5.].into();
    let view = Isometry3::look_at_rh(&eye, &target.translation.vector.into(), &Vector3::y());
    let desired_distance = eye.coords.norm();
    Self {
      view,
      target,
      proj,
      fov: Self::WIDE_FOV,
      desired_distance,
      min_distance: 0.,
      max_distance: f64::INFINITY,
      collision_min_distance: Self::DEFAULT_COLLISION_MIN_DISTANCE,
      axis_limit: None,
      surface_radius: 0.,
      size,
    }
  }

  /// Moves the orbit center to `target` and aligns the orbit frame's up axis
  /// (`+Y`) with `up`, the way away from the planet there, by the smallest turn
  /// (parallel transport). How the target itself is turned doesn't matter: the
  /// camera neither spins with a character nor rolls with the shuttle.
  pub fn follow(&mut self, target: Vector3<f64>, up: Vector3<f64>) {
    self.target.translation = target.into();
    let current_up = self.target.rotation * Vector3::y();
    let desired_up = up;
    if let Some(delta) = UnitQuaternion::rotation_between(&current_up, &desired_up) {
      self.target.rotation = delta * self.target.rotation;
    } else if current_up.dot(&desired_up) < 0. {
      let axis = Unit::new_normalize(self.target.rotation * Vector3::x());
      self.target.rotation = UnitQuaternion::from_axis_angle(&axis, PI) * self.target.rotation;
    }
  }

  /// Keeps the target's up axis up: the camera looks at most `limit` radians up or
  /// down, so it can't pass over the zenith (or a planet's pole) and end up upside
  /// down, nor tilt sideways. `None` frees it: it then turns about its own axes,
  /// like a trackball, and no direction is special.
  pub fn lock_axis(&mut self, limit: Option<f64>) {
    self.axis_limit = limit;
  }

  /// Says the target is a ball of `radius` metres, whose ground should move with
  /// the cursor when dragged from close up. 0 for anything else.
  pub fn set_surface(&mut self, radius: f64) {
    self.surface_radius = radius;
  }

  /// Which way is up for the target, in the world.
  pub fn up_axis(&self) -> Vector3<f64> {
    self.target.rotation * Vector3::y()
  }

  /// Where the camera looks, as angles (radians) in the target's frame: around
  /// its up axis, and above the horizon.
  pub fn angles(&self) -> (f64, f64) {
    self.angles_of(self.forward())
  }

  /// The [angles](Self::angles) of the world direction `d`.
  pub fn angles_of(&self, d: Vector3<f64>) -> (f64, f64) {
    let d = self.target.rotation.inverse() * d.normalize();
    (f64::atan2(-d.x, -d.z), d.y.clamp(-1., 1.).asin())
  }

  /// Looks at the target from where the camera's [angles](Self::angles) are
  /// `around` and `elevation`, from as far as now.
  pub fn set_angles(&mut self, around: f64, elevation: f64) {
    let looking = UnitQuaternion::from_axis_angle(&Vector3::y_axis(), around)
      * UnitQuaternion::from_axis_angle(&Vector3::x_axis(), elevation);
    self.view.rotation = looking.inverse();
  }

  /// Turns the whole camera, orbit center and all, about the world-space point
  /// `center`, e.g. along with a world turned the same way.
  pub fn turn_about(&mut self, center: Point3<f64>, turn: UnitQuaternion<f64>) {
    let offset = self.target.translation.vector - center.coords;
    self.target = Isometry3::from_parts((center.coords + turn * offset).into(), turn * self.target.rotation);
  }

  /// World-to-camera rotation (combines target orientation and orbit rotation).
  fn camera_rotation(&self) -> UnitQuaternion<f64> {
    self.view.rotation * self.target.rotation.inverse()
  }

  /// Camera position in world space (for view-dependent shading).
  pub fn eye_position(&self) -> Point3<f64> {
    (self.target * self.view.inverse()).translation.vector.into()
  }

  /// Full world → clip-space matrix, in 64 bits. The GPU gets
  /// [`Self::eye_view`]'s instead, relative to the eye.
  #[cfg(test)]
  pub fn view_proj(&self) -> Matrix4<f64> {
    self.proj * self.view.to_homogeneous() * self.target.inverse().to_homogeneous()
  }

  /// Rebuilds the projection if `size` differs from the last one. Call every
  /// frame with [`AppState::size`](crate::ui::AppState::size).
  pub fn fit(&mut self, size: (u32, u32)) {
    if size != self.size {
      self.size = size;
      self.proj = Self::projection(size, self.fov);
    }
  }

  /// Half the width and height (mm) of what a window `aspect` (width over
  /// height) wide shows of a full-frame camera's 36 × 24 mm frame: cropped
  /// from it, keeping its whole width when wider than its 3:2, else its
  /// whole height.
  fn crop(aspect: f64) -> (f64, f64) {
    let aspect = aspect.max(0.01);
    if aspect >= 1.5 { (18., 18. / aspect) } else { (12. * aspect, 12.) }
  }

  /// Vertical field of view (radians) of a window `aspect` wide seeing
  /// through a lens of `mm` focal length on a full-frame camera, cropped from
  /// its frame (see [`Self::crop`]): 32.3° at 35 mm on a 16:9 window, the
  /// frame's 37.8° on one 3:2 or narrower.
  pub fn lens_fov(mm: f64, aspect: f64) -> f64 {
    2. * (Self::crop(aspect).1 / mm.max(1.)).atan()
  }

  /// The same across: the frame's 54.4° at 35 mm on any window 3:2 or wider.
  pub fn lens_fov_across(mm: f64, aspect: f64) -> f64 {
    2. * (Self::crop(aspect).0 / mm.max(1.)).atan()
  }

  /// The lens (mm on a full-frame camera) that shows a window `aspect` wide
  /// `across` (radians) from side to side.
  pub fn lens_for_fov_across(across: f64, aspect: f64) -> f64 {
    Self::crop(aspect).0 / (across.clamp(0.01, 3.1) * 0.5).tan()
  }

  /// Sees `fov` (radians) top to bottom from now on.
  pub fn set_fov(&mut self, fov: f64) {
    if fov != self.fov {
      self.fov = fov;
      self.proj = Self::projection(self.size, fov);
    }
  }

  /// Caps how close the camera can zoom in to its target (m).
  pub fn set_min_distance(&mut self, min_distance: f64) {
    self.min_distance = min_distance;
    self.clamp_distance();
  }

  /// Caps how far the camera can zoom out from its target (m).
  pub fn set_max_distance(&mut self, max_distance: f64) {
    self.max_distance = max_distance;
    self.clamp_distance();
  }

  /// Sets the desired orbit distance in metres (clamped to
  /// `min_distance..=max_distance`).
  pub fn set_distance(&mut self, distance: f64) {
    self.desired_distance = distance;
    self.clamp_distance();
  }

  /// How far (m) it's zoomed out, whatever is in the way.
  pub fn distance(&self) -> f64 {
    self.desired_distance
  }

  /// Sets the closest distance (m) terrain-collision avoidance will zoom in to.
  pub fn set_collision_min_distance(&mut self, distance: f64) {
    self.collision_min_distance = distance;
  }

  /// Re-centers the orbit on `center` with a world-up frame, unlocked axis,
  /// cleared surface radius, default viewing angle and default collision
  /// minimum distance (used when returning from gameplay to the World Builder).
  /// Keeps the current distance limits; set them afterwards as needed.
  pub fn reset_orbit(&mut self, center: Point3<f64>) {
    self.target = Isometry3::translation(center.x, center.y, center.z);
    let eye: Point3<f64> = [0., 1.8, 5.].into();
    self.view = Isometry3::look_at_rh(&eye, &Point3::origin(), &Vector3::y());
    self.collision_min_distance = Self::DEFAULT_COLLISION_MIN_DISTANCE;
    self.axis_limit = None;
    self.surface_radius = 0.;
    self.clamp_distance();
  }

  /// Applies this frame's mouse input: movement orbits, wheel zooms. Ignored while `paused`.
  pub fn update(&mut self, input: &InputState, paused: bool) {
    if paused {
      return;
    }
    let (dx, dy) = input.mouse_delta();
    if dx != 0 || dy != 0 {
      self.orbit_by(dx as f64, dy as f64);
    }
    let wheel = input.wheel() as f64;
    if wheel != 0. {
      self.zoom(wheel);
    }
  }

  /// Orbits by a drag of `(dx, dy)` pixels: what's under the cursor follows it.
  /// With the [axis locked](Self::lock_axis), `dx` turns around the target's up axis
  /// and `dy` goes over it, up to the limit. Else both turn about the camera's own.
  pub fn orbit_by(&mut self, dx: f64, dy: f64) {
    let (yaw_rate, pitch_rate) = self.orbit_rates();
    let (yaw, pitch) = (dx * yaw_rate, dy * pitch_rate);
    if let Some(limit) = self.axis_limit {
      let (around, elevation) = self.angles();
      // Pitching lowers the gaze.
      self.set_angles(around - yaw, (elevation - pitch).clamp(-limit, limit));
    } else {
      let turn = UnitQuaternion::from_axis_angle(&Vector3::x_axis(), pitch)
        * UnitQuaternion::from_axis_angle(&Vector3::y_axis(), yaw);
      self.view.rotation = UnitQuaternion::new_normalize((turn * self.view.rotation).into_inner());
    }
  }

  /// Radians per pixel around the target and over it. Close above a
  /// [surface](Self::set_surface) the ground moves with the cursor, not faster.
  fn orbit_rates(&self) -> (f64, f64) {
    if self.surface_radius <= 0. {
      return (Self::ORBIT_RATE, Self::ORBIT_RATE);
    }
    let height = (self.desired_distance - self.surface_radius).max(1.);
    let rate = self.metres_per_pixel(height) / self.surface_radius;
    // Near the poles of a locked axis it takes a larger turn to move the ground as far.
    let across = if self.axis_limit.is_some() { self.angles().1.cos().max(1e-3) } else { 1. };
    ((rate / across).min(Self::ORBIT_RATE), rate.min(Self::ORBIT_RATE))
  }

  /// Scales the orbit distance by `exp(amount)` (`> 0` out, `< 0` in),
  /// clamped to the min/max distance. Over a [surface](Self::set_surface) it's
  /// the height above it that scales, so each step near the ground is as
  /// small, in proportion, as one far out.
  pub fn zoom_log(&mut self, amount: f64) {
    self.scale_distance(amount.exp());
  }

  /// Zooms 5% per frame with scroll: `wheel > 0` out, `< 0` in. Clamped to
  /// the min/max distance.
  fn zoom(&mut self, wheel: f64) {
    self.scale_distance(if wheel > 0. { 1.05 } else { 0.95 });
  }

  /// Scales the distance, or the height above the surface if there is one, by
  /// `factor`, then clamps it.
  fn scale_distance(&mut self, factor: f64) {
    if self.surface_radius > 0. {
      let height = (self.desired_distance - self.surface_radius).max(1.);
      self.desired_distance = self.surface_radius + height * factor;
    } else {
      self.desired_distance *= factor;
    }
    self.clamp_distance();
  }

  /// Raises the closest the camera may come to `min_distance`, moving it out
  /// if it's nearer, as when the ground under it rises.
  pub fn keep_above(&mut self, min_distance: f64) {
    self.min_distance = min_distance;
    if self.desired_distance < min_distance {
      self.clamp_distance();
    }
  }

  /// Clamps `desired_distance` into `min_distance..=max_distance` and updates
  /// the rendered eye distance. Never panics while the limits are being changed
  /// one at a time and briefly cross (`min > max`): the minimum then wins.
  fn clamp_distance(&mut self) {
    self.desired_distance = self.desired_distance.min(self.max_distance).max(self.min_distance);
    self.set_effective_distance(self.desired_distance);
  }

  /// Sets the rendered eye distance from the target without altering `desired_distance`.
  /// The target is always straight ahead of the eye.
  fn set_effective_distance(&mut self, distance: f64) {
    self.view.translation.vector = Vector3::new(0., 0., -distance);
  }

  /// Goes `share` of the way (`0.0..=1.0`) from where it is into `eye`, looking
  /// the same way as before: all the way in, it turns on the spot.
  /// [`Self::distance`] stays what it was.
  pub fn come_in(&mut self, eye: Point3<f64>, share: f64) {
    self.target.translation.vector = self.target.translation.vector.lerp(&eye.coords, share);
    self.set_effective_distance(self.view.translation.vector.norm() * (1. - share));
  }

  /// Sweeps a sphere of [`Self::COLLISION_RADIUS`] from slightly above the
  /// target toward the desired camera position and zooms in if terrain or
  /// another collider comes too close (skipping `exclude_nodes`). Stops
  /// zooming in at `collision_min_distance` so the camera doesn't crowd the
  /// target, then lifts the eye clear of the ground under it. `low_node` is
  /// something low enough to look over: it counts as ground, not as in the way.
  pub fn resolve_collision(&mut self, scene: &Scene, exclude_nodes: &[&str], low_node: Option<&str>) {
    let up = self.target.rotation * Vector3::y();
    let origin = Point3::from(self.target.translation.vector + up * Self::COLLISION_ORIGIN_UP);
    let ray_dir = -self.forward();
    let ignored: Vec<&str> = exclude_nodes.iter().copied().chain(low_node).collect();
    let effective = match scene.cast_sphere(
      origin,
      ray_dir,
      Self::COLLISION_RADIUS,
      self.desired_distance,
      &ignored,
    ) {
      Some(hit) => hit
        .max(self.collision_min_distance)
        .min(self.desired_distance),
      None => self.desired_distance,
    };
    self.set_effective_distance(effective);
    self.keep_inside(scene, origin, up);
    self.keep_off_ground(scene, up, low_node);
  }

  /// Keeps the eye on the target's side of any wall nearer than
  /// `collision_min_distance`, which would otherwise put it through: swings it up over
  /// the target as far as it takes to fit, or where it never does, brings it closer
  /// than that where there's most room.
  fn keep_inside(&mut self, scene: &Scene, origin: Point3<f64>, up: Vector3<f64>) {
    /// Radius (m) of what has to fit: less than the sweep's, as a player can stand
    /// closer to a wall than that.
    const RADIUS: f64 = 0.2;
    /// Between two ways tried (rad), and how many times the last step is halved, for it
    /// not to jump.
    const STEP: f64 = 0.06;
    const HALVED: usize = 6;
    /// Highest it swings (rad).
    const HIGHEST: f64 = 1.45;
    let (distance, back) = (self.view.translation.vector.norm(), -self.forward());
    let free = |way: Vector3<f64>| scene.cast_sphere_to_walls(origin, way, RADIUS, distance).unwrap_or(distance);
    if free(back) >= distance {
      return;
    }
    let Some(level) = (back - up * back.dot(&up)).try_normalize(1e-6) else { return self.set_effective_distance(free(back)) };
    let way = |elevation: f64| level * elevation.cos() + up * elevation.sin();
    let mut low = back.dot(&up).clamp(-1., 1.).asin();
    let (mut most, mut best) = (free(back), low);
    while most < distance && low + STEP <= HIGHEST {
      let next = low + STEP;
      let room = free(way(next));
      if room >= distance {
        let mut high = next;
        for _ in 0..HALVED {
          let middle = (low + high) / 2.;
          if free(way(middle)) >= distance { high = middle } else { low = middle }
        }
        (most, best) = (distance, high);
      } else if room > most {
        (most, best) = (room, next);
      }
      low = next;
    }
    let offset = self.target.rotation.inverse() * way(best) * most.max(RADIUS);
    self.view = Isometry3::look_at_rh(&Point3::from(offset), &Point3::origin(), &Vector3::y());
  }

  /// Lifts the eye along `up` to [`Self::GROUND_CLEARANCE`] over the terrain
  /// (or anything else fixed, or `low_node`) under it, still looking at the target.
  fn keep_off_ground(&mut self, scene: &Scene, up: Vector3<f64>, low_node: Option<&str>) {
    let eye = self.eye_position();
    let above = eye + up * Self::GROUND_LOOK_ABOVE;
    let reach = Self::GROUND_LOOK_ABOVE + Self::GROUND_CLEARANCE;
    let ground = scene.cast_ray_to_fixed(above, -up, reach).map(|(hit, _)| hit);
    let low = low_node.and_then(|id| scene.shape_of(id)).and_then(|(shape, pose)| shape.cast_ray(pose, &Ray::new(above, -up), reach, true));
    let Some(hit) = ground.into_iter().chain(low).reduce(f64::min) else {
      return;
    };
    let height = hit - Self::GROUND_LOOK_ABOVE;
    if height >= Self::GROUND_CLEARANCE {
      return;
    }
    let lifted = eye + up * (Self::GROUND_CLEARANCE - height);
    let offset = self.target.rotation.inverse() * (lifted - self.target_position());
    if offset.norm() > f64::EPSILON && offset.normalize().y.abs() < 0.999 {
      self.view = Isometry3::look_at_rh(&Point3::from(offset), &Point3::origin(), &Vector3::y());
    }
  }

  /// World-space length covered by one screen pixel at `distance` from the eye.
  pub fn metres_per_pixel(&self, distance: f64) -> f64 {
    distance * 2.0 * (self.fov * 0.5).tan() / self.size.1.max(1) as f64
  }

  /// Camera up direction in world space (unit vector).
  pub fn up(&self) -> Vector3<f64> {
    self.camera_rotation().inverse() * Vector3::y()
  }

  /// World-space point the camera orbits and looks at.
  pub fn target_position(&self) -> Point3<f64> {
    self.target.translation.vector.into()
  }

  /// Places the eye at `eye` looking at `look_at`, orbiting it with `up` as the
  /// target's up axis.
  pub fn set_look_at(&mut self, eye: Point3<f64>, look_at: Point3<f64>, up: Vector3<f64>) {
    self.target = Isometry3::translation(look_at.x, look_at.y, look_at.z);
    self.follow(look_at.coords, up.normalize());
    let offset = self.target.rotation.inverse() * (eye - look_at);
    self.view = Isometry3::look_at_rh(&Point3::from(offset), &Point3::origin(), &Vector3::y());
    self.desired_distance = (eye - look_at).norm();
  }

  /// What the renderer draws from: everything relative to the eye, in 32 bits.
  pub fn eye_view(&self) -> EyeView {
    let view_proj = (self.proj * self.camera_rotation().to_homogeneous()).cast();
    EyeView {
      origin: self.eye_position().coords,
      view_proj,
      forward: self.forward().cast(),
      frustum: super::shadows::CameraFrustum {
        eye: Point3::origin(),
        forward: self.forward().cast(),
        right: self.right().cast(),
        tan_half_fov: (self.fov * 0.5).tan() as f32,
        aspect: self.size.0.max(1) as f32 / self.size.1.max(1) as f32,
      },
    }
  }

  /// Camera forward direction in world space (unit vector).
  pub fn forward(&self) -> Vector3<f64> {
    self.camera_rotation().inverse() * (-Vector3::z())
  }

  /// Camera right direction in world space (unit vector).
  pub fn right(&self) -> Vector3<f64> {
    self.camera_rotation().inverse() * Vector3::x()
  }

  /// Camera forward direction projected onto the XZ plane, normalized.
  /// Falls back to `(0, -1)` when looking straight up/down.
  pub fn facing_xz(&self) -> Vector2<f64> {
    let forward_world = self.forward();
    let xz = Vector2::new(forward_world.x, forward_world.z);
    if xz.norm() < 1e-6 {
      Vector2::new(0., -1.)
    } else {
      xz.normalize()
    }
  }
}

/// The camera as the renderer sees it: at the origin, with everything else
/// placed relative to it in 32 bits.
///
/// The world is 64-bit ([`Scene`]), but the GPU only has 32-bit
/// floats, which 64 km from the world's origin keep about 4 mm. Subtracting
/// the eye first, in 64 bits, leaves small numbers wherever the camera is:
/// what's near it is placed to a fraction of a millimetre, and what's far is
/// off by as little as it looks.
#[derive(Clone, Debug)]
pub struct EyeView {
  /// Where the eye is in the world.
  pub origin: Vector3<f64>,
  /// Eye-relative position → clip space: projection × camera rotation.
  pub view_proj: Matrix4<f32>,
  /// Unit view direction.
  pub forward: Vector3<f32>,
  /// The view's shape, with the eye at the origin, for shadow cascades.
  pub frustum: super::shadows::CameraFrustum,
}

impl EyeView {
  /// The eye, at the origin.
  pub fn eye_position(&self) -> Point3<f32> {
    Point3::origin()
  }

  /// World point `p` relative to the eye.
  pub fn point(&self, p: Point3<f64>) -> Point3<f32> {
    (p.coords - self.origin).cast::<f32>().into()
  }

  /// World transform `t` relative to the eye.
  pub fn pose(&self, t: &nalgebra::Similarity3<f64>) -> nalgebra::Similarity3<f32> {
    let mut relative = *t;
    relative.isometry.translation.vector -= self.origin;
    relative.cast()
  }
}

/// A camera flight between two viewport states around a planet: the eye swings
/// around the planet `center` to above the destination while descending on a
/// logarithmic altitude scale (so the approach slows near the ground), slerping
/// the camera's orientation toward `end` and logarithmically interpolating the
/// look distance.
pub struct ViewportFlight {
  /// Starting viewport state.
  start: Viewport,
  /// Destination viewport state.
  end: Viewport,
  /// World-space planet centre (m).
  center: Point3<f64>,
  /// Planet sea-level radius (m).
  radius: f64,
  /// Total flight duration (s).
  duration: f64,
  /// Time elapsed since flight start (s).
  elapsed: f64,
}

impl ViewportFlight {
  /// Share of the flight spent swinging around the planet; descent spans all of it.
  const SWING_SHARE: f64 = 0.6;

  /// Flight from `start` to `end` over `duration` seconds around a planet of
  /// `radius` at `center`.
  pub fn new(start: Viewport, end: Viewport, center: Point3<f64>, radius: f64, duration: f64) -> Self {
    Self { start, end, center, radius, duration, elapsed: 0. }
  }

  /// Advances the flight by `dt` seconds.
  pub fn advance(&mut self, dt: f64) {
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
    let smooth = |x: f64| {
      let x = x.clamp(0., 1.);
      x * x * x * (x * (x * 6. - 15.) + 10.)
    };
    let t = self.elapsed / self.duration.max(f64::EPSILON);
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
impl Viewport {
  /// A viewport without a canvas.
  pub(crate) fn for_tests() -> Self {
    let target = Isometry3::identity();
    let size = (800, 600);
    let proj = Viewport::projection(size, Viewport::WIDE_FOV);
    let eye = [0., 0., 10.].into();
    let view = Isometry3::look_at_rh(&eye, &target.translation.vector.into(), &Vector3::y());
    Viewport {
      view,
      target,
      proj,
      fov: Viewport::WIDE_FOV,
      desired_distance: 10.,
      min_distance: 0.,
      max_distance: f64::INFINITY,
      collision_min_distance: Viewport::DEFAULT_COLLISION_MIN_DISTANCE,
      axis_limit: None,
      surface_radius: 0.,
      size,
    }
  }
}

#[cfg(test)]
mod tests {
  #[test]
  fn a_35mm_lens_sees_as_a_full_frame_camera_does_and_the_view_follows() {
    use super::Viewport;
    let deg = |f: f64| f.to_degrees();
    let wide = 16. / 9.;
    // A window wider than 3:2 keeps the frame's width, one narrower its height.
    assert!((deg(Viewport::lens_fov_across(35., wide)) - 54.43).abs() < 0.05);
    assert!((deg(Viewport::lens_fov(35., wide)) - 32.28).abs() < 0.05, "{}", deg(Viewport::lens_fov(35., wide)));
    assert!((deg(Viewport::lens_fov(35., 1.5)) - 37.85).abs() < 0.05 && (deg(Viewport::lens_fov(35., 1.)) - 37.85).abs() < 0.05);
    assert!((deg(Viewport::lens_fov_across(35., 1.)) - 37.85).abs() < 0.05, "square: as wide as tall");
    // Degrees across back to the lens, on any window.
    for aspect in [0.6, 1., 1.5, wide, 2.4] {
      let across = Viewport::lens_fov_across(50., aspect);
      assert!((Viewport::lens_for_fov_across(across, aspect) - 50.).abs() < 1e-9, "{aspect}");
    }
    let mut view = Viewport::for_tests();
    let before = view.metres_per_pixel(100.);
    view.set_fov(Viewport::lens_fov(35., 800. / 600.));
    let ratio = before / view.metres_per_pixel(100.);
    assert!((ratio - 2.12).abs() < 0.02, "35 mm shows things {ratio:.2}× as big as the wide view");
  }

  use super::*;

  fn test_viewport() -> Viewport {
    Viewport::for_tests()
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

    let proj = Viewport::projection((800, 600), Viewport::WIDE_FOV);
    let ndc_z = |dist: f64| {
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

  /// The camera's up and how far the gaze is above the horizon (radians).
  fn pose(vp: &Viewport, up: Vector3<f64>) -> (f64, f64) {
    (vp.up().dot(&up), vp.forward().dot(&up).clamp(-1., 1.).asin())
  }

  #[test]
  fn follow_matches_up_by_the_smallest_turn() {
    let mut vp = test_viewport();
    let (forward, right) = (vp.forward(), vp.right());
    // Up points along +X, as on the equator of the planet.
    vp.follow(Vector3::new(100., 0., 0.), Vector3::x());
    assert!((vp.up() - Vector3::x()).norm() < 1e-5, "{:?}", vp.up());
    assert!((vp.forward() - forward).norm() < 1e-5, "no spin: {:?}", vp.forward());
    assert!((vp.right() - right).norm() > 1.);
    // And straight to the opposite side.
    vp.follow(Vector3::new(-100., 0., 0.), -Vector3::x());
    assert!((vp.up() + Vector3::x()).norm() < 1e-5, "{:?}", vp.up());
  }

  #[test]
  fn dragging_sideways_keeps_up_up() {
    let mut vp = test_viewport();
    vp.lock_axis(Some(1.5));
    vp.follow(Vector3::new(100., 0., 0.), Vector3::x());
    vp.orbit_by(500., 0.);
    assert!((vp.up() - Vector3::x()).norm() < 1e-5, "{:?}", vp.up());
  }

  #[test]
  fn a_locked_axis_stops_short_of_the_zenith_and_stays_level() {
    const LIMIT: f64 = PI * 85. / 180.;
    for up in [Vector3::y(), Vector3::x(), -Vector3::y(), Vector3::new(0.3, -0.8, 0.5).normalize()] {
      let mut vp = test_viewport();
      vp.lock_axis(Some(LIMIT));
      vp.follow(up * 100., up);
      // Straight on past the top, in one go and bit by bit, then past the bottom.
      for (drag, steps, sign) in [(5_000., 1, -1.), (30., 300, -1.), (-5_000., 1, 1.), (-30., 300, 1.)] {
        for _ in 0..steps {
          vp.orbit_by(17., drag);
          let (upright, elevation) = pose(&vp, up);
          assert!(upright > 0.08, "never upside down: {upright}");
          assert!(elevation.abs() < LIMIT + 1e-3, "{elevation}");
          assert!(vp.right().dot(&up).abs() < 1e-4, "level");
        }
        let (_, elevation) = pose(&vp, up);
        assert!((elevation - sign * LIMIT).abs() < 1e-2, "{elevation}");
      }
      // It comes straight back from the end.
      vp.orbit_by(0., 100.);
      assert!((pose(&vp, up).1 - LIMIT + 0.2).abs() < 1e-2);
    }
  }

  #[test]
  fn a_free_camera_goes_over_the_top_and_turns_alike_everywhere() {
    let mut vp = test_viewport();
    vp.orbit_by(0., 1_000.);
    assert!(vp.up().y < 0.);
    // Over the pole and upside down too, a drag moves the view the way it went.
    for _ in 0..200 {
      let (right, up, eye) = (vp.right(), vp.up(), vp.eye_position());
      let mut sideways = vp.clone();
      sideways.orbit_by(10., 0.);
      let moved = (sideways.eye_position() - eye).normalize();
      assert!(moved.dot(&right) < -0.99, "{moved:?}");
      vp.orbit_by(0., 20.);
      let moved = (vp.eye_position() - eye).normalize();
      assert!(moved.dot(&up) > 0.99, "{moved:?}");
      assert!((vp.right() - right).norm() < 1e-3, "no spin");
    }
  }

  #[test]
  fn looking_at_something_makes_up_its_axis() {
    let (mut vp, up) = (test_viewport(), Vector3::new(0.3, 0.5, -0.8).normalize());
    let (eye, center) = (Point3::new(3., 20., 5.), Point3::new(1., -2., 0.));
    vp.set_look_at(eye, center, up);
    assert!((vp.eye_position() - eye).norm() < 1e-3 && (vp.up_axis() - up).norm() < 1e-5);
    assert!(vp.forward().angle(&(center - eye)) < 1e-3 && vp.right().dot(&up).abs() < 1e-5);
  }

  #[test]
  fn the_ground_follows_the_cursor_from_close_up() {
    let radius = 6_000.;
    let views = [(200., 0.), (200., 1.2), (3_000., -0.5)].into_iter().flat_map(|(h, l)| [(h, l, None), (h, l, Some(1.5))]);
    for (height, latitude, limit) in views {
      let mut vp = test_viewport();
      vp.reset_orbit(Point3::origin());
      vp.set_surface(radius);
      let (s, c) = f64::sin_cos(latitude);
      vp.set_look_at(Point3::new(0., s, c) * (radius + height), Point3::origin(), Vector3::y());
      vp.lock_axis(limit);
      for drag in [(10., 0.), (0., 10.)] {
        let mut moved = vp.clone();
        moved.orbit_by(drag.0, drag.1);
        let metres = (vp.eye_position().coords.normalize() - moved.eye_position().coords.normalize()).norm() * radius;
        let cursor = 10. * vp.metres_per_pixel(height);
        assert!((metres / cursor - 1.).abs() < 0.02, "{height} m up: {metres} m for {cursor} m");
      }
    }
  }

  #[test]
  fn zooming_over_a_surface_steps_by_the_height_above_it() {
    let radius = 60_000.;
    let mut vp = test_viewport();
    vp.reset_orbit(Point3::origin());
    vp.set_surface(radius);
    vp.set_max_distance(radius * 2.5);
    vp.set_min_distance(radius + 180.);
    vp.set_look_at(Point3::new(0., 0., radius + 3_000.), Point3::origin(), Vector3::y());
    // In 5 % steps from 3 km up: about 60 to get down to 180 m, not one.
    let mut steps = 0;
    while vp.eye_position().coords.norm() > radius + 181. {
      let before = vp.eye_position().coords.norm() - radius;
      vp.zoom_log(-0.05);
      let after = vp.eye_position().coords.norm() - radius;
      assert!(after >= before * 0.94 && after < before, "{before} m to {after} m");
      steps += 1;
    }
    assert!(steps > 40, "{steps} steps");
    assert!((vp.eye_position().coords.norm() - radius - 180.).abs() < 1e-6, "stops at the closest");
    // Rising ground under it lifts it.
    vp.keep_above(radius + 400.);
    assert!((vp.eye_position().coords.norm() - radius - 400.).abs() < 1e-6);
  }

  #[test]
  fn turning_the_camera_with_the_world_keeps_the_picture() {
    let mut vp = test_viewport();
    let center = Point3::new(0., -50., 0.);
    vp.follow(Vector3::new(3., 40., 8.), Vector3::new(0.2, 1., 0.1).normalize());
    let turn = UnitQuaternion::from_euler_angles(0.4, 2., -0.7);
    let thing = Point3::new(4., 38., 1.);
    let on_screen = |vp: &Viewport, p: Point3<f64>| vp.view_proj().transform_point(&p);
    let before = on_screen(&vp, thing);
    vp.turn_about(center, turn);
    assert!((on_screen(&vp, center + turn * (thing - center)) - before).norm() < 1e-3);
  }

  #[test]
  fn the_camera_goes_over_something_low_rather_than_into_it() {
    use crate::scene::Group;
    use rapier3d::{dynamics::RigidBodyBuilder, geometry::ColliderBuilder};
    let mut scene = Scene::new();
    let car = ColliderBuilder::cuboid(1., 0.8, 2.5).build();
    let body = RigidBodyBuilder::fixed().translation(Vector3::new(0., 0.8, 0.)).build();
    scene.add_group(Group::new("car").with_body(body).with_collider(car)).unwrap();
    scene.physics();
    // Someone just beside it, seen from every side, near and far.
    for around in 0..36 {
      for distance in [1., 1.5, 3., 5.] {
        let mut vp = test_viewport();
        vp.set_min_distance(1.);
        vp.follow(Vector3::new(1.5, 1.7, 0.), Vector3::y());
        vp.set_angles(around as f64 * 10f64.to_radians(), -0.1);
        vp.set_distance(distance);
        vp.resolve_collision(&scene, &[], Some("car"));
        let eye = vp.eye_position();
        let over = eye.x.abs() < 1. && eye.z.abs() < 2.5;
        assert!(!over || eye.y > 1.6 + 0.9 * Viewport::GROUND_CLEARANCE, "{around}, {distance} m: {eye:?}");
      }
    }
  }

  #[test]
  fn what_is_excluded_does_not_bring_the_camera_nearer() {
    use crate::scene::Group;
    use rapier3d::{dynamics::RigidBodyBuilder, geometry::ColliderBuilder};
    let mut scene = Scene::new();
    let mut vp = test_viewport();
    vp.follow(Vector3::zeros(), Vector3::y());
    // Two things on the way from the target to the eye.
    for (id, share) in [("car", 0.1), ("player", 0.5)] {
      let at = vp.eye_position().coords * share;
      let body = RigidBodyBuilder::fixed().translation(at).build();
      scene.add_group(Group::new(id).with_body(body).with_collider(ColliderBuilder::ball(0.3).build())).unwrap();
    }
    scene.physics();
    let mut distance = |excluded: &[&str]| {
      vp.resolve_collision(&scene, excluded, None);
      vp.view.translation.vector.norm() / vp.desired_distance
    };
    assert!(distance(&["car"]) < 0.6);
    assert!((distance(&["car", "player"]) - 1.).abs() < 1e-9);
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
    vp.follow(Vector3::new(0., 3., 0.), Vector3::y());
    vp.orbit_by(0., -300.); // pitch down: eye goes below target toward ground
    vp.resolve_collision(&scene, &[], None);

    let dist = vp.view.translation.vector.norm();
    assert!(
      dist < vp.desired_distance && dist >= vp.collision_min_distance,
      "expected camera to zoom in above ground (between {} and {}), got {dist}",
      vp.collision_min_distance,
      vp.desired_distance
    );

    // Move target very close to ground (y = 0.5) so hit distance < collision_min_distance:
    // camera stops zooming in at collision_min_distance, and rises to stay
    // above the ground rather than sink into it.
    vp.follow(Vector3::new(0., 0.5, 0.), Vector3::y());
    for _ in 0..3 {
      vp.resolve_collision(&scene, &[], None);
      let clamped_dist = vp.view.translation.vector.norm();
      let eye = vp.eye_position();
      // Rising may bring it a little nearer: out of the ground comes first.
      assert!(clamped_dist >= 0.8 * vp.collision_min_distance, "got {clamped_dist}");
      assert!(eye.y >= Viewport::GROUND_CLEARANCE - 1e-3, "eye sank to {}", eye.y);
      // Still looking at the target.
      let toward = (vp.target_position() - eye).normalize();
      assert!((vp.forward() - toward).norm() < 1e-4, "{:?} vs {toward:?}", vp.forward());
    }
  }

  #[test]
  fn the_eye_rises_over_a_slope_behind_the_target() {
    use crate::scene::Group;
    use nalgebra::vector;
    use rapier3d::{dynamics::RigidBodyBuilder, geometry::ColliderBuilder};

    let mut scene = Scene::new();
    // A slab whose top is 1 m high, only behind the target (z > 2): the line
    // from the target to the eye passes over its edge, but the eye is over it.
    let ground = Group::new("slope")
      .with_body(RigidBodyBuilder::fixed().translation(vector![0., 0.5, 12.]).build())
      .with_collider(ColliderBuilder::cuboid(50., 0.5, 10.).build());
    scene.add_group(ground).unwrap();
    scene.physics();
    let mut vp = test_viewport();
    vp.follow(Vector3::new(0., 1.2, 0.), Vector3::y());
    vp.resolve_collision(&scene, &[], None);
    let eye = vp.eye_position();
    assert!(eye.z > 2., "{eye:?}");
    assert!(eye.y >= 1. + Viewport::GROUND_CLEARANCE - 1e-3, "{eye:?}");
  }
}
