//! Choosing where to land, and setting everyone down there.
//!
//! While choosing, the camera orbits the planet like in the World Builder and
//! the [`Shuttle`] hovers under it: [`spawn_view`], [`hover_below_camera`]. Once the place is
//! chosen the whole world (planet, sky, shuttle and camera) is turned so that
//! it's at the planet's top, near the world's origin, where positions are the most precise: [`set_down`].

use nalgebra::{Isometry3, Point3, Translation3, Unit, UnitQuaternion, Vector3};

use crate::game::{Airfield, Chase, GameSave, Player, Shuttle, Unfit};
use crate::renderer::Viewport;
use crate::scene::Scene;
use crate::ui::SpawnPlace;
use crate::world::Planet;

/// Height (m) of the spawn view above the shuttle: as far as the camera
/// behind it zooms out in the game, so the ground around the place is in
/// view. Also the closest the World Builder's camera comes
/// ([`builder_closest`]), so flying from it to the spawn view never zooms out.
pub const VIEW_HEIGHT: f64 = Player::SHUTTLE_ZOOM.1;
/// How fast (rad/s) the shuttle, and the runway with it, turns while R is held.
pub const TURN_RATE: f64 = std::f64::consts::FRAC_PI_4;
/// Closest the spawn view's camera comes to the hovering shuttle (m): as close
/// as the camera behind it zooms in the game.
pub const CLOSEST_VIEW: f64 = Player::SHUTTLE_ZOOM.0;
/// Farthest the spawn view zooms out, from the planet's centre (m).
const VIEW_MAX_DISTANCE: f64 = Planet::RADIUS as f64 * 1.3;
/// Gap (m) between the lowest point of the hovering shuttle's hull and the
/// highest possible terrain (`Planet::RADIUS + max_relief`).
const CLEARANCE: f64 = 5.0;
/// Margin (m) above the lowest safe orbit (the higher of atmosphere top and
/// max terrain relief) used when spawning in orbit.
const ORBIT_MARGIN: f64 = 250.0;

/// Altitude (m above sea level) for a shuttle spawned in orbit:
/// [`ORBIT_MARGIN`] above the higher of `air_top` (16 km by default) and
/// [`Planet::max_relief`], just clear of both drag and mountains.
fn orbit_altitude(planet: &Planet, air_top: f64) -> f64 {
  air_top.max(planet.max_relief() as f64) + ORBIT_MARGIN
}

/// Radius (m from the planet's centre) at which the shuttle hovers during
/// spawn selection, clearing [`Planet::max_relief`] (set by terrain Strength)
/// by [`Shuttle::RIDE_HEIGHT`] + [`CLEARANCE`].
fn hover_radius(planet: &Planet) -> f64 {
  (Planet::RADIUS + planet.max_relief()) as f64 + Shuttle::RIDE_HEIGHT + CLEARANCE
}

/// Minimum camera radius (m from the planet's centre) in the spawn view:
/// [`CLOSEST_VIEW`] above [`hover_radius`].
pub fn closest_view(planet: &Planet) -> f64 {
  hover_radius(planet) + CLOSEST_VIEW
}

/// Minimum camera radius (m from the planet's centre) in the World Builder:
/// [`VIEW_HEIGHT`] above [`hover_radius`], so transitioning to the spawn view
/// or down to the shuttle/player never has to zoom out first.
pub fn builder_closest(planet: &Planet) -> f64 {
  hover_radius(planet) + VIEW_HEIGHT
}

/// Places the shuttle upright and at rest on the line from `viewport`'s eye to
/// the planet's centre (screen centre, nose pointing `clockwise` (rad) of the top of
/// the screen) and syncs scene transforms.
pub fn hover_below_camera(scene: &mut Scene, viewport: &Viewport, planet: &Planet, clockwise: f64) {
  let (at, turn) = hover_point(viewport, planet);
  // Seen from above, a turn about up goes the other way.
  let turn = turn * UnitQuaternion::from_axis_angle(&Vector3::y_axis(), -clockwise);
  if let Some(body) = scene.get_body_mut(Shuttle::NODE) {
    body.set_translation(at, true);
    body.set_rotation(turn, true);
    body.set_linvel(Vector3::zeros(), true);
    body.set_angvel(Vector3::zeros(), true);
  }
  scene.sync_transforms();
}

/// Returns the shuttle's hover position (m) and orientation below `viewport`'s
/// eye at [`hover_radius`], upright with its nose (`-Z`) toward the top of the
/// screen (`+viewport.up()`).
pub fn hover_point(viewport: &Viewport, planet: &Planet) -> (Vector3<f64>, UnitQuaternion<f64>) {
  let center = Planet::center();
  let up = (viewport.eye_position().coords - center).normalize();
  (center + up * hover_radius(planet), UnitQuaternion::face_towards(&-viewport.up(), &up))
}

/// Builds the spawn-selection [`Viewport`] from `viewport`, positioned
/// [`VIEW_HEIGHT`] above [`hover_radius`] looking at the planet's centre.
/// Orbits freely (axis unlocked) with zoom clamped to
/// [`closest_view`]..=[`VIEW_MAX_DISTANCE`].
pub fn spawn_view(viewport: &Viewport, planet: &Planet) -> Viewport {
  let center = Point3::from(Planet::center());
  let dir = (viewport.eye_position() - center).normalize();
  let up = (viewport.up() - dir * viewport.up().dot(&dir))
    .try_normalize(1e-3)
    .unwrap_or_else(|| dir.cross(&Vector3::x()).normalize());
  let hover = hover_radius(planet);
  let mut view = viewport.clone();
  view.set_min_distance(closest_view(planet));
  view.set_max_distance(VIEW_MAX_DISTANCE);
  view.set_surface(Planet::RADIUS as f64);
  view.lock_axis(None);
  view.set_look_at(center + dir * (hover + VIEW_HEIGHT), center, up);
  view
}

/// How far (m) from the hovering shuttle an airfield reaches, however it lies.
pub const AIRFIELD_REACH: f32 = 1_500.;

/// Whether more has become known of the land under the hovering shuttle since `known` was
/// ([`Planet::ground_version`]), which it notes: an airfield's to be planned anew then.
pub fn land_changed(scene: &Scene, planet: &Planet, known: &mut Option<(bool, usize)>) -> bool {
  let Some(up) = scene.get_body(Shuttle::NODE).and_then(|body| (body.translation() - Planet::center()).try_normalize(1e-6)) else {
    return false;
  };
  let now = Some((planet.ground_known(up, AIRFIELD_REACH), planet.ground_version(up, AIRFIELD_REACH)));
  std::mem::replace(known, now) != now
}

/// Shows `airfield` on the land under the hovering shuttle, its hangar right there,
/// running as near to the way it points as fits ([`Airfield::around`], `chosen` if the
/// player turned it), or takes it away if there can't be one there. Returns why there can't be. It's shown as high as it clears the land, till
/// [`lay_airfield`].
pub fn plan_airfield(scene: &mut Scene, planet: &mut Planet, airfield: &mut Airfield, chosen: bool) -> Result<Isometry3<f64>, Unfit> {
  planet.grade(None);
  // As it's built: shut.
  airfield.set_door(false);
  airfield.work_door(scene, f64::MAX);
  let shuttle = scene.get_body(Shuttle::NODE).map(|body| *body.position()).unwrap_or_default();
  let known = planet.ground_known((shuttle.translation.vector - Planet::center()).normalize(), AIRFIELD_REACH);
  let fit = if known {
    Airfield::around(planet, shuttle.translation.vector, shuttle.rotation * -Vector3::z(), chosen)
  } else {
    Err(Unfit::Unknown)
  };
  let clear = fit.ok().map(|fit| fit.site * Translation3::new(0., fit.over, 0.));
  airfield.place(scene, clear, planet.rotation() * Vector3::y());
  fit.map(|fit| fit.site)
}

/// Puts `airfield` where it was planned, `at`, and levels the land for it.
pub fn lay_airfield(scene: &mut Scene, planet: &mut Planet, airfield: &mut Airfield, at: Isometry3<f64>) {
  airfield.place(scene, Some(at), planet.rotation() * Vector3::y());
  planet.grade(airfield.grading());
  planet.clear_land(airfield.clearing(planet));
}

/// Rotates the world so the shuttle's chosen spot sits at `+Y`, spawns the
/// shuttle and `player` according to `place`, and returns the destination
/// gameplay [`Viewport`].
///
/// For [`SpawnPlace::Hangar`], the shuttle stands in `airfield`'s hangar where
/// [`plan_airfield`] put it (on the bare land without one), the door shut, with the
/// player on foot and the car beside it. For [`SpawnPlace::Runway`] it stands at the
/// runway's start, and for [`SpawnPlace::Orbit`] it's in a circular orbit at
/// [`orbit_altitude`] over it, both with the player aboard and the car stowed. `planet`, its
/// static colliders, the shuttle, and `viewport` are rotated together about
/// the planet's centre so the current view does not jump before the arrival
/// camera flight.
pub fn set_down(scene: &mut Scene, viewport: &mut Viewport, planet: &mut Planet, player: &mut Player, airfield: &mut Airfield, place: SpawnPlace) -> Viewport {
  let center = Planet::center();
  if let Some(pose) = scene.get_body(Shuttle::NODE).map(|b| *b.position()) {
    let offset = pose.translation.vector - center;
    let turn = UnitQuaternion::rotation_between(&offset, &Vector3::y())
      .unwrap_or_else(|| UnitQuaternion::from_axis_angle(&Vector3::x_axis(), std::f64::consts::PI));
    planet.rotate(scene, turn);
    airfield.turn(scene, turn, planet.rotation() * Vector3::y());
    planet.clear_land(airfield.clearing(planet));
    scene.sync_static_colliders();
    viewport.turn_about(center.into(), turn);
    if let Some(body) = scene.get_body_mut(Shuttle::NODE) {
      body.set_translation(center + turn * offset, true);
      body.set_rotation(turn * pose.rotation, true);
    }
  }
  player.start_view(false, None);
  match place {
    SpawnPlace::Hangar | SpawnPlace::Runway => {
      let stand = if place == SpawnPlace::Hangar { airfield.stand() } else { airfield.start() };
      if let (Some(stand), Some(body)) = (stand, scene.get_body_mut(Shuttle::NODE)) {
        body.set_position(stand, true);
      }
      player.spawn_beside_shuttle(scene, |dir| airfield.surface_radius(dir).unwrap_or_else(|| planet.surface_radius(dir)));
      if place == SpawnPlace::Runway {
        player.board_with_car(scene);
      } else if let Some(door) = airfield.door_at() {
        player.turn_to(scene, door);
      }
    }
    SpawnPlace::Orbit => {
      let altitude = orbit_altitude(planet, player.surroundings().1.top);
      player.spawn_in_orbit(scene, altitude);
    }
  }
  game_camera(viewport, scene, player)
}

/// Restores `save`: rotates `planet`, static colliders, and `viewport` to the
/// saved orientation (keeping the screen seamless before the arrival flight),
/// restores shuttle and `player` state, and returns the destination gameplay
/// [`Viewport`].
pub fn restore(scene: &mut Scene, viewport: &mut Viewport, planet: &mut Planet, player: &mut Player, airfield: &mut Airfield, save: &GameSave) -> Viewport {
  let center = Planet::center();
  let turn = save.planet_turn() * planet.rotation().inverse();
  planet.rotate(scene, turn);
  airfield.place(scene, save.airfield_site(center), planet.rotation() * Vector3::y());
  planet.grade(airfield.grading());
  viewport.turn_about(center.into(), turn);
  save.restore(scene, player, center);
  planet.clear_land(airfield.clearing(planet));
  scene.sync_static_colliders();
  airfield.set_door(save.door_open);
  airfield.work_door(scene, f64::MAX);
  let mut camera = game_camera(viewport, scene, player);
  if let Some(view) = save.view {
    let (around, elevation) = camera.angles_of(view.forward.into());
    camera.set_angles(around, elevation);
    camera.set_distance(view.distance);
  }
  camera
}

/// Clones `viewport` into a gameplay chase camera locked to [`Chase::LIMIT`],
/// fitted and rested behind `player`'s active target.
fn game_camera(viewport: &Viewport, scene: &Scene, player: &Player) -> Viewport {
  let mut camera = viewport.clone();
  camera.lock_axis(Some(Chase::LIMIT));
  camera.set_surface(0.);
  player.fit_camera(&mut camera);
  follow(&mut camera, scene, player);
  player.rest_camera(scene, &mut camera);
  camera
}

/// Moves `camera`'s orbit target to `player`'s active camera target node and
/// sets its up axis radially outward from the planet's centre, keeping the
/// horizon level regardless of the shuttle's roll or pitch.
pub fn follow(camera: &mut Viewport, scene: &Scene, player: &Player) {
  follow_node(camera, scene, player.camera_target_node());
}

/// [`follow`] for any `node`.
pub fn follow_node(camera: &mut Viewport, scene: &Scene, node: &str) {
  if let Some(target) = scene.world_transform(node) {
    let place = target.isometry.translation.vector;
    let up = Unit::try_new(place - Planet::center(), 1e-6).unwrap_or(Vector3::y_axis());
    camera.follow(place, up.into_inner());
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::game::{Setup, Wheels};
  use crate::game::{Craft, Gravity, Vehicle};
  use crate::input::{Event, InputState};
  use crate::scene::Group;
  use crate::world::SkyParams;

  const CENTER: Vector3<f64> = Vector3::new(Planet::CENTER[0] as f64, Planet::CENTER[1] as f64, Planet::CENTER[2] as f64);

  /// A planet, the player aboard the shuttle, and the builder's camera.
  fn launched() -> (Scene, Planet, Player, Viewport) {
    let mut scene = Scene::new();
    let (hull, _, feelers) = Shuttle::test_hull();
    let body = rapier3d::dynamics::RigidBodyBuilder::dynamic().sleeping(false).lock_rotations().build();
    scene.add_group(Group::new(Shuttle::NODE).with_body(body).with_collider(hull)).unwrap();
    let on_foot = Group::new(Player::NODE)
      .with_body(Player::make_body(Vector3::zeros()))
      .with_collider(Player::make_collider())
      .with_child(Group::new(format!("{}_head", Player::NODE)));
    let player = Player::new(Player::NODE, Gravity::new(CENTER, Planet::RADIUS as f64))
      .with_shuttle_start(on_foot)
      .with_shuttle_feelers(feelers)
      .with_landing_gear(Some(Shuttle::test_gear()))
      .with_vehicle(Vehicle::new(Some(Vehicle::bare_group())));
    let mut camera = Viewport::for_tests();
    camera.reset_orbit(CENTER.into());
    camera.set_distance(Planet::RADIUS as f64 * 2.);
    (scene, Planet::for_tests(), player, camera)
  }

  fn body_speed(scene: &Scene) -> f64 {
    scene.get_body(Shuttle::NODE).unwrap().linvel().norm()
  }

  /// Drags `view` until it's above `place` (a direction from the centre).
  fn orbit_to(view: &mut Viewport, place: Vector3<f64>) {
    let above = |v: &Viewport| (v.eye_position().coords - CENTER).normalize();
    for _ in 0..20_000 {
      let at = above(view);
      if at.angle(&place) < 2e-3 {
        return;
      }
      let away = place - at;
      view.orbit_by(-(away.dot(&view.right()) * 2_000.).clamp(-100., 100.), (away.dot(&view.up()) * 2_000.).clamp(-100., 100.));
    }
    panic!("didn't get to {place:?}: {:?}", above(view));
  }

  #[test]
  fn the_shuttle_stays_under_the_orbiting_camera() {
    let (mut scene, planet, _, camera) = launched();
    let mut view = spawn_view(&camera, &planet);
    for drag in [(0., 0.), (300., 0.), (-40., 900.), (5_000., -300.), (0., 40_000.)] {
      view.orbit_by(drag.0, drag.1);
      hover_below_camera(&mut scene, &view, &planet, 0.);
      let pose = scene.world_transform(Shuttle::NODE).unwrap().isometry;
      let offset = pose.translation.vector - CENTER;
      assert!(offset.angle(&(view.eye_position().coords - CENTER)) < 1e-3, "in the middle of the screen");
      assert!((offset.norm() - hover_radius(&planet)).abs() < 0.1);
      assert!((pose * Vector3::y()).angle(&offset) < 1e-3, "upright");
      assert!((pose * -Vector3::z()).angle(&view.up()) < 1e-2, "nose to the top of the screen");
      assert_eq!(planet.rotation(), UnitQuaternion::identity(), "the planet stands still");
    }
  }

  #[test]
  fn zoomed_all_the_way_in_the_shuttle_is_as_close_as_in_the_game_and_over_every_mountain() {
    let (mut scene, planet, _, camera) = launched();
    let mut view = spawn_view(&camera, &planet);
    for _ in 0..400 {
      view.zoom_log(-0.1);
    }
    hover_below_camera(&mut scene, &view, &planet, 0.);
    let shuttle = scene.world_transform(Shuttle::NODE).unwrap().isometry.translation.vector - CENTER;
    let eye = view.eye_position().coords - CENTER;
    assert!((eye.norm() - shuttle.norm() - Player::SHUTTLE_ZOOM.0).abs() < 1e-6, "{} m over the shuttle", eye.norm() - shuttle.norm());
    assert!((eye.norm() - closest_view(&planet)).abs() < 1e-6);
    // Over the highest the land can reach, and so over every mountain.
    let highest = (0..2_000).map(|k| {
      let y = 1. - 2. * (k as f64 + 0.5) / 2_000.;
      let (r, turn) = ((1. - y * y).sqrt(), k as f64 * 2.399_963);
      planet.surface_radius(Vector3::new(r * turn.cos(), y, r * turn.sin()))
    }).fold(0., f64::max);
    assert!(shuttle.norm() > highest + Shuttle::RIDE_HEIGHT, "{} over the highest ground at {highest}", shuttle.norm());
    assert!(shuttle.norm() >= (Planet::RADIUS + planet.max_relief()) as f64 + Shuttle::RIDE_HEIGHT);
  }

  #[test]
  fn anywhere_can_be_landed_on_even_in_the_dark() {
    let sun = SkyParams::default().toward_sun().cast::<f64>();
    let side = sun.cross(&Vector3::y()).normalize();
    let south = Vector3::new(0.3, -0.9, 0.2).normalize();
    for place in [sun, -sun, (side - sun).normalize(), south] {
      let (mut scene, mut planet, mut player, camera) = launched();
      let mut view = spawn_view(&camera, &planet);
      orbit_to(&mut view, place);
      hover_below_camera(&mut scene, &view, &planet, 0.);
      let chosen = (view.eye_position().coords - CENTER).normalize();
      let ground = planet.surface_radius(chosen);
      let heading = view.up();

      let camera = set_down(&mut scene, &mut view, &mut planet, &mut player, &mut Airfield::default(), SpawnPlace::Hangar);
      // Everything turned alike.
      let turn = planet.rotation();
      assert!((turn * chosen - Vector3::y()).norm() < 1e-3);
      assert!((planet.surface_radius(Vector3::y()) - ground).abs() < 0.2, "the same place");
      assert!(((turn * sun).dot(&Vector3::y()) - sun.dot(&chosen)).abs() < 1e-3, "the same time of day");
      assert!((view.up() - turn * heading).norm() < 1e-3 && (view.eye_position().coords - CENTER).angle(&Vector3::y()) < 1e-3);
      // Both stand on the ground, near the origin.
      for (node, height) in [(Shuttle::NODE, 12.), (Vehicle::NODE, 1.2), (Player::NODE, 2.)] {
        let pose = *scene.get_body(node).unwrap().position();
        let offset = pose.translation.vector - CENTER;
        let up = offset.normalize();
        assert!((0. ..height).contains(&(offset.norm() - planet.surface_radius(up))), "{node} on the ground");
        assert!((pose * Vector3::y()).dot(&up) > 0.7, "{node} upright");
        // Above or below it by the height of the ground there.
        assert!(pose.translation.vector.norm() < 200. + planet.max_relief() as f64, "{node} near the origin");
      }
      assert!(!player.in_shuttle());
      // The car within a few steps, clear of the player, the camera and the shuttle.
      let car = *scene.get_body(Vehicle::NODE).unwrap().position();
      let shape = |node: &str| {
        let at = scene.get_body(node).unwrap().position().translation.vector;
        scene.colliders().into_iter().min_by(|a, b| (a.1.translation.vector - at).norm().total_cmp(&(b.1.translation.vector - at).norm())).unwrap()
      };
      let hull = shape(Vehicle::NODE).0;
      let from_car = |p: Vector3<f64>| hull.distance_to_point(&car, &p.into(), true);
      let walk = from_car(scene.get_body(Player::NODE).unwrap().translation().to_owned());
      assert!((1. ..5.).contains(&walk), "{walk} m to the car");
      assert!(from_car(camera.eye_position().coords) > 0.5, "the camera isn't in it");
      let (ship, at, _) = shape(Shuttle::NODE);
      let gap = rapier3d::parry::query::distance(&car, &*hull, &at, &*ship).unwrap();
      assert!(gap > 1., "{gap} m from the shuttle");
      // The camera behind and above the player, level, looking over them at the shuttle.
      let up = (camera.target_position().coords - CENTER).normalize();
      assert!(camera.right().dot(&up).abs() < 1e-3 && camera.up().dot(&up) > 0.7);
      let shuttle = scene.get_body(Shuttle::NODE).unwrap().translation() - camera.target_position().coords;
      let level = |d: Vector3<f64>| (d - up * d.dot(&up)).normalize();
      assert!(level(camera.forward()).dot(&level(shuttle)) > 0.95);
    }
  }

  #[test]
  fn on_the_ground_it_starts_from_a_runway_wherever_the_land_is_dry_and_flat() {
    let (_, planet, ..) = launched();
    // One place of each kind: good, wet and steep.
    let mut found = [None; 3];
    for k in 0..500 {
      let y = 1. - 2. * (k as f64 + 0.5) / 500.;
      let (r, turn) = ((1. - y * y).sqrt(), k as f64 * 2.399_963);
      let up = Vector3::new(r * turn.cos(), y, r * turn.sin());
      let kind = match Airfield::around(&planet, CENTER + up * Planet::RADIUS as f64, up.cross(&Vector3::x()), false) {
        Ok(_) => 0,
        Err(Unfit::Water) => 1,
        Err(Unfit::Steep) => 2,
        Err(Unfit::Unknown) => unreachable!("made up land is always known"),
      };
      found[kind].get_or_insert(up);
    }
    let [good, wet, steep] = found.map(|place| place.expect("some of each"));

    let (mut scene, mut planet, mut player, camera) = launched();
    let mut airfield = Airfield::bare();
    let mut view = spawn_view(&camera, &planet);
    for (place, why) in [(wet, Unfit::Water), (steep, Unfit::Steep)] {
      orbit_to(&mut view, place);
      hover_below_camera(&mut scene, &view, &planet, 0.);
      // The nose may point another way than when looked for: only what's found
      // there has to agree with what's shown.
      let blocked = plan_airfield(&mut scene, &mut planet, &mut airfield, false).err();
      assert_eq!(blocked.is_none(), scene.contains(Airfield::NODE));
      assert!(why == Unfit::Steep || blocked == Some(why));
    }
    orbit_to(&mut view, good);
    // Turned by the player, it runs nearer to the way the shuttle points.
    let mut off = [0.; 2];
    for clockwise in (0..8).map(|i| i as f64 * 0.7) {
      hover_below_camera(&mut scene, &view, &planet, clockwise);
      let nose = *scene.get_body(Shuttle::NODE).unwrap().rotation() * -Vector3::z();
      let by = [false, true].map(|chosen| {
        let site = plan_airfield(&mut scene, &mut planet, &mut airfield, chosen).unwrap();
        (site * -Vector3::z()).dot(&nose).abs().min(1.).acos()
      });
      assert!(by[1] < by[0] + 0.02, "{by:?}");
      off = [off[0] + by[0], off[1] + by[1]];
    }
    assert!(off[1] < off[0] * 0.7, "{off:?}");
    hover_below_camera(&mut scene, &view, &planet, 0.);
    let at = plan_airfield(&mut scene, &mut planet, &mut airfield, false).unwrap();
    let natural = [40., 90., 500.].map(|x| { let up = ((at * Point3::new(x, 0., -1_500.)).coords - CENTER).normalize(); planet.surface_radius(up) });
    lay_airfield(&mut scene, &mut planet, &mut airfield, at);
    set_down(&mut scene, &mut view, &mut planet, &mut player, &mut airfield, SpawnPlace::Hangar);

    // Past its edges the land's gently back to how it was, with no wall or ditch.
    let ground = |x: f64| planet.surface_radius(((airfield.site().unwrap() * Point3::new(x, 0., -1_500.)).coords - CENTER).normalize());
    assert!((ground(500.) - natural[2]).abs() < 0.01, "as it was farther off");
    let steps: Vec<_> = (31..400).map(|x| ground(x as f64 + 1.) - ground(x as f64)).collect();
    assert!(steps[..8].iter().all(|step| step.abs() < 0.03), "flat first: {:?}", &steps[..8]);
    assert!(steps.iter().all(|step| step.abs() < 0.8), "{steps:?}");
    // Nor a crease, even across where the slopes from the taxiway and from the hangar's
    // concrete meet.
    let across = |t: f64| planet.surface_radius(((airfield.site().unwrap() * Point3::new(-164. + t, 0., -1_072. - t)).coords - CENTER).normalize());
    for t in (-30..30).map(f64::from) {
      let bend = across(t + 4.) - 2. * across(t) + across(t - 4.);
      assert!(bend.abs() < 0.4, "{bend} m at {t}");
    }

    // From the runway or orbit it starts aboard with the car stowed, and the runway's
    // where it was put.
    for (place, height) in [(SpawnPlace::Runway, 0. ..12.), (SpawnPlace::Orbit, 16_000. ..16_500.)] {
      let (mut scene, mut planet, mut player, camera) = launched();
      let mut airfield = Airfield::bare();
      let mut view = spawn_view(&camera, &planet);
      orbit_to(&mut view, good);
      hover_below_camera(&mut scene, &view, &planet, 0.);
      let at = plan_airfield(&mut scene, &mut planet, &mut airfield, false).unwrap();
      lay_airfield(&mut scene, &mut planet, &mut airfield, at);
      let put = airfield.site().unwrap().translation.vector - CENTER;
      set_down(&mut scene, &mut view, &mut planet, &mut player, &mut airfield, place);
      let site = airfield.site().unwrap();
      assert!((site.translation.vector - CENTER - planet.rotation() * put).norm() < 1e-3);
      assert!(player.in_shuttle() && player.vehicle().stowed() && scene.get_body(Vehicle::NODE).is_none(), "{place:?}");
      let at = site.inverse() * scene.get_body(Shuttle::NODE).unwrap().position();
      assert!(height.contains(&at.translation.y), "{place:?} {at:?}");
      if place == SpawnPlace::Runway {
        assert!(at.translation.x.abs() < 1. && (at.rotation * -Vector3::z()).z < -0.99, "ready to roll");
      }
    }

    // Clear of the land all over, but not standing far off it.
    let site = airfield.site().unwrap();
    let on = |x: f64, z: f64| {
      let up = ((site * Point3::new(x, 0., z)).coords - CENTER).normalize();
      up * airfield.surface_radius(up).unwrap_or(1e9)
    };
    for (x, z) in [(0., 0.), (-29., 39.), (29., 39.), (29., -759.), (-29., -2022.), (29., -2022.), (0., -1400.), (0., -300.), (-90., -1_500.), (-50., -953.), (-40., 25.), (-40., -1_930.), (-95., 20.), (-217., -970.), (-217., -936.), (-181., -880.), (-115., -1_021.)] {
      let over = on(x, z).norm() - planet.surface_radius(on(x, z).normalize());
      assert!((0.2..0.4).contains(&over), "{over} m over the land at {x}, {z}");
    }
    assert!(airfield.surface_radius(on(31., 0.).normalize()).is_none() && airfield.surface_radius(-on(0., 0.).normalize()).is_none());

    // All three stand in the hangar, still there after a few seconds, the shuttle facing
    // the shut door, and the car's out of its hold.
    let mut camera = Viewport::for_tests();
    for _ in 0..240 {
      player.update(&mut scene, &mut camera, &InputState::default(), 1. / 60.);
      scene.physics();
    }
    for (node, height) in [(Shuttle::NODE, 12.), (Vehicle::NODE, 1.2), (Player::NODE, 2.)] {
      let at = site.inverse() * scene.get_body(node).unwrap().position();
      assert!((0. ..height).contains(&(at.translation.y + 7.1)), "{node} {} m over the floor", at.translation.y + 7.1);
      assert!((at.rotation * Vector3::y()).y > 0.99, "{node}");
      assert!((-209. ..-157.).contains(&at.translation.x) && (at.translation.z + 953.).abs() < 20., "{node} {at:?}");
    }
    // Aboard, E is for the door, though the car's right there.
    assert!(airfield.door_offered(&scene, Player::NODE).is_none() && airfield.door_offered(&scene, Shuttle::NODE).is_some());
    player.set_by_door(Some(airfield.door_open()));
    assert_eq!(player.usable(&scene), Some(crate::game::Use::Door));
    assert!(!airfield.door_open() && !player.hold(&scene).stowed);
    let inside = site.inverse() * scene.get_body(Shuttle::NODE).unwrap().position();
    assert!((inside.translation.z + 953.).abs() < 1. && (inside.rotation * -Vector3::z()).x > 0.99, "ready to roll out");

    // Down the runway's middle, on its wheels.
    let shuttle = nalgebra::Isometry3::translation(0., inside.translation.y + 7.1, 0.);
    scene.get_body_mut(Shuttle::NODE).unwrap().set_position(site * shuttle, true);
    let soles: Vec<_> = Shuttle::test_gear().soles().iter().map(|p| (shuttle * Point3::from(*p)).y).collect();
    assert!(soles.iter().all(|y| y.abs() < 0.1), "on its wheels: {soles:?}");

    // There's fuel all along it and in the hangar, but not off in the fields or flying over.
    for (at, fuel) in [([0., 7., 0.], true), ([0., -20., -1_900.], true), ([-190., 0., -953.], true), ([100., 5., -600.], true), ([400., 5., -600.], false), ([0., 300., 0.], false)] {
      assert_eq!(airfield.serves((site * Point3::from(at)).coords), fuel, "{at:?}");
    }

    // It's kept in a saved game.
    let save = GameSave::capture(&scene, &player, "w", &Default::default(), CENTER, planet.rotation(), 0.).unwrap().with_airfield(&airfield, CENTER);
    let save = serde_json::from_str(&serde_json::to_string(&save).unwrap()).unwrap();
    let (mut scene, mut planet, mut player, mut builder) = launched();
    let mut airfield = Airfield::bare();
    restore(&mut scene, &mut builder, &mut planet, &mut player, &mut airfield, &save);
    let kept = airfield.site().unwrap();
    assert!(scene.contains(Airfield::NODE) && (kept.translation.vector - site.translation.vector).norm() < 1e-6 && kept.rotation.angle_to(&site.rotation) < 1e-6);

    // At full throttle the shuttle's fast enough to fly long before the runway ends, still
    // down its middle, and nothing on the way holds it up.
    scene.sync_static_colliders();
    player.ride(&mut scene, Some(Craft::Shuttle));
    let mut input = InputState::default();
    input.apply([Event::KeyDown("KeyW".to_owned())]);
    let mut speed = 0.;
    for _ in 0..1_200 {
      player.update(&mut scene, &mut camera, &input, 1. / 60.);
      scene.physics();
      let body = scene.get_body(Shuttle::NODE).unwrap();
      let at = site.inverse() * body.position();
      if at.translation.z < -1_900. {
        break;
      }
      let (was, up) = (speed, (body.translation() - CENTER).normalize());
      speed = body.linvel().norm();
      assert!(speed > was - 3., "from {was} to {speed} m/s at {at:?}");
      assert!(at.translation.z > -740. || speed > 172., "lifts off at 620 km/h, but at {speed} m/s by {at:?}");
      let over = (body.translation() - CENTER).norm() - airfield.surface_radius(up).unwrap();
      assert!(at.translation.x.abs() < 2. && over > 0., "{over} m over it, {at:?}");
    }

    // From the taxiway it rolls into the hangar, whose door is opened from the seat, and never leaves the ground for the roof.
    let nose_in = UnitQuaternion::from_axis_angle(&Vector3::y_axis(), std::f64::consts::FRAC_PI_2);
    let body = scene.get_body_mut(Shuttle::NODE).unwrap();
    body.set_position(site * nalgebra::Isometry3::from_parts(Vector3::new(-100., -7.1 - soles[0] + shuttle.translation.y, -953.).into(), nose_in), true);
    body.set_linvel(Vector3::zeros(), true);
    let mut inside = false;
    for _ in 0..2_400 {
      let body = scene.get_body(Shuttle::NODE).unwrap();
      let at = site.inverse() * body.position();
      assert!((6. ..7.5).contains(&(at.translation.y + 7.1)) && (at.translation.z + 953.).abs() < 2., "{at:?}");
      // The throttle, or the brakes, to keep to a taxiing speed till it's in.
      let key = if at.translation.x > -178. && body.linvel().norm() < 8. { "KeyW" } else { "Space" };
      let mut input = InputState::default();
      input.apply([Event::KeyDown(key.to_owned())]);
      player.update(&mut scene, &mut camera, &input, 1. / 60.);
      if airfield.door_offered(&scene, player.active_node()).is_some() {
        airfield.set_door(true);
      }
      airfield.work_door(&mut scene, 1. / 60.);
      scene.physics();
      inside = at.translation.x < -174. && body_speed(&scene) < 0.5;
      if inside {
        break;
      }
    }
    assert!(inside, "{:?}", site.inverse() * scene.get_body(Shuttle::NODE).unwrap().position());
  }

  #[test]
  fn spawned_in_orbit_it_goes_round_above_the_air_and_mountains_without_thrust() {
    let (mut scene, mut planet, mut player, camera) = launched();
    let mut view = spawn_view(&camera, &planet);
    hover_below_camera(&mut scene, &view, &planet, 0.);
    let mut camera = set_down(&mut scene, &mut view, &mut planet, &mut player, &mut Airfield::default(), SpawnPlace::Orbit);
    assert!(player.in_shuttle(), "aboard");
    assert!(!player.flight().gear && player.flight().throttle == 0., "gear up, engines off");
    assert_eq!(player.flight().fuel_share(), 0.5);
    let (gravity, air_top) = (*player.surroundings().0, player.surroundings().1.top);
    let altitude = orbit_altitude(&planet, air_top);
    assert!(altitude > air_top && altitude > planet.max_relief() as f64, "above the air and the mountains: {altitude}");
    let height = |scene: &Scene| (scene.get_body(Shuttle::NODE).unwrap().translation() - CENTER).norm() - Planet::RADIUS as f64;
    assert!((height(&scene) - altitude).abs() < 1., "at {altitude} m: {}", height(&scene));
    let body = scene.get_body(Shuttle::NODE).unwrap();
    let up = (body.translation() - CENTER).normalize();
    let (v, nose) = (*body.linvel(), body.rotation() * -Vector3::z());
    let circular = gravity.circular_speed(Planet::RADIUS as f64 + altitude);
    assert!((v.norm() - circular).abs() < 1e-6 && v.dot(&up).abs() < 1e-6, "level at the orbit's speed: {v:?}");
    assert!(nose.angle(&v) < 1e-6, "nose along it");
    // A minute on, with nothing pressed, it's still going round at that height.
    let input = InputState::default();
    for _ in 0..3_600 {
      player.update(&mut scene, &mut camera, &input, 1. / 60.);
      scene.physics();
    }
    let drift = height(&scene) - altitude;
    assert!(drift.abs() < 0.01 * altitude, "still at its height a minute on: {drift:.0} m off");
  }

  #[test]
  fn a_saved_game_faces_and_looks_the_way_it_did() {
    let (mut scene, mut planet, mut player, camera) = launched();
    let mut view = spawn_view(&camera, &planet);
    hover_below_camera(&mut scene, &view, &planet, 0.);
    let mut camera = set_down(&mut scene, &mut view, &mut planet, &mut player, &mut Airfield::default(), SpawnPlace::Hangar);
    let turn = |scene: &mut Scene, node: &str, angle: f64| {
      let body = scene.get_body_mut(node).unwrap();
      let turned = body.rotation() * UnitQuaternion::from_axis_angle(&Vector3::y_axis(), angle);
      body.set_rotation(turned, true);
      body.set_angvel(Vector3::new(0., angle, 0.1), true);
      turned
    };
    let nodes = [(Player::NODE, 1.1), (Shuttle::NODE, -0.7), (Vehicle::NODE, 2.3)];
    let turned = nodes.map(|(node, angle)| turn(&mut scene, node, angle));
    camera.orbit_by(400., -120.);
    camera.set_distance(camera.distance() * 0.8);
    player.start_view(true, None);
    let save = GameSave::capture(&scene, &player, "w", &Default::default(), CENTER, planet.rotation(), 0.).unwrap().seen_from(&camera);
    let mut json = serde_json::to_value(&save).unwrap();
    let save = serde_json::from_value(json.clone()).unwrap();
    // Saves from before first person open outside.
    json.as_object_mut().unwrap().remove("first_person").unwrap();
    let before: GameSave = serde_json::from_value(json).unwrap();
    assert!(!before.first_person);

    let (mut scene, mut planet, mut player, mut builder) = launched();
    let loaded = restore(&mut scene, &mut builder, &mut planet, &mut player, &mut Airfield::default(), &save);
    for ((node, angle), turned) in nodes.into_iter().zip(turned) {
      let body = scene.get_body(node).unwrap();
      assert!(body.rotation().angle_to(&turned) < 1e-6, "{node}");
      assert!(node == Player::NODE || (body.angvel().y - angle).abs() < 1e-9, "{node} turns on");
    }
    assert!(player.first_person());
    assert!(loaded.forward().angle(&camera.forward()) < 1e-6 && (loaded.distance() - camera.distance()).abs() < 1e-9);
    // Seen from outside, the player stays facing that way.
    player.start_view(false, None);
    let mut loaded = loaded;
    for _ in 0..30 {
      player.update(&mut scene, &mut loaded, &InputState::default(), 1. / 60.);
      scene.physics();
    }
    let nose = |q: &UnitQuaternion<f64>| q * -Vector3::z();
    assert!(nose(scene.get_body(Player::NODE).unwrap().rotation()).angle(&nose(&turned[0])) < 0.05);
  }

  #[test]
  fn a_saved_drive_goes_on_from_where_it_was() {
    let (mut scene, mut planet, mut player, camera) = launched();
    let mut view = spawn_view(&camera, &planet);
    hover_below_camera(&mut scene, &view, &planet, 0.);
    set_down(&mut scene, &mut view, &mut planet, &mut player, &mut Airfield::default(), SpawnPlace::Hangar);
    player.ride(&mut scene, Some(Craft::Vehicle));
    player.set_vehicle_battery(0.25);
    let setup = Setup { wheels: Wheels::Rear, traction_control: false, regen: false, lights: false };
    player.set_up_vehicle(setup);
    let body = scene.get_body_mut(Vehicle::NODE).unwrap();
    body.set_linvel(Vector3::new(3., 0., 4.), true);
    let pose = *body.position();
    let save = GameSave::capture(&scene, &player, "w", &Default::default(), CENTER, planet.rotation(), 0.).unwrap();
    assert!(save.driving && !save.in_shuttle && save.player.is_none());

    let (mut scene, mut planet, mut player, mut camera) = launched();
    restore(&mut scene, &mut camera, &mut planet, &mut player, &mut Airfield::default(), &save);
    assert_eq!(player.riding(), Some(Craft::Vehicle));
    assert!((player.vehicle().battery() - 0.25).abs() < 1e-9);
    assert_eq!(player.vehicle().setup, setup);
    let body = scene.get_body(Vehicle::NODE).unwrap();
    assert!((body.translation() - pose.translation.vector).norm() < 1e-6 && body.rotation().angle_to(&pose.rotation) < 1e-6);
    assert!((body.linvel() - Vector3::new(3., 0., 4.)).norm() < 1e-9);
    // Spawned in orbit, the car's in the shuttle, and stays there.
    let (mut scene, mut planet, mut player, camera) = launched();
    let mut view = spawn_view(&camera, &planet);
    set_down(&mut scene, &mut view, &mut planet, &mut player, &mut Airfield::default(), SpawnPlace::Orbit);
    let save = GameSave::capture(&scene, &player, "w", &Default::default(), CENTER, planet.rotation(), 0.).unwrap();
    assert!(save.vehicle.is_none() && save.in_shuttle && player.vehicle().stowed());
    let (mut scene, mut planet, mut player, mut camera) = launched();
    restore(&mut scene, &mut camera, &mut planet, &mut player, &mut Airfield::default(), &save);
    assert!(player.vehicle().stowed());
  }

  #[test]
  fn the_camera_stays_level_while_the_shuttle_rolls_and_pitches() {
    let (mut scene, mut planet, mut player, camera) = launched();
    let mut view = spawn_view(&camera, &planet);
    hover_below_camera(&mut scene, &view, &planet, 0.);
    let mut camera = set_down(&mut scene, &mut view, &mut planet, &mut player, &mut Airfield::default(), SpawnPlace::Hangar);
    let mut input = InputState::default();
    input.apply([Event::KeyDown("KeyF".to_owned())]);
    player.update(&mut scene, &mut camera, &input, 1. / 60.);
    assert!(player.in_shuttle());
    // Well clear of the ground.
    let body = scene.get_body_mut(Shuttle::NODE).unwrap();
    body.set_translation(Vector3::y() * 500., true);
    input.clear_edge_events();
    follow(&mut camera, &scene, &player);
    let before = camera.forward();
    for (key, other) in [("ArrowLeft", "ArrowDown"), ("ArrowDown", "ArrowLeft")] {
      input.apply([Event::KeyUp(other.to_owned()), Event::KeyDown(key.to_owned())]);
      let mut turned = 0f64;
      for _ in 0..240 {
        player.update(&mut scene, &mut camera, &input, 1. / 60.);
        scene.physics();
        follow(&mut camera, &scene, &player);
        let up = (camera.target_position().coords - CENTER).normalize();
        assert!(camera.right().dot(&up).abs() < 1e-3, "level");
        assert!(camera.up().dot(&up) > 0.7, "upright");
        assert!(camera.forward().angle(&before) < 0.1, "still looking the same way");
        turned = turned.max((scene.get_body(Shuttle::NODE).unwrap().rotation() * Vector3::y()).angle(&up));
      }
      assert!(turned > 2., "the shuttle did go upside down: {turned}");
    }
  }
}
