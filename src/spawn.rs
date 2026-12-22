//! Choosing where to land, and setting everyone down there.
//!
//! While choosing, the camera orbits the planet like in the World Builder and
//! the [`Shuttle`] hovers under it: [`spawn_view`], [`hover_below_camera`]. Once the place is
//! chosen the whole world (planet, sky, shuttle and camera) is turned so that
//! it's at the planet's top, near the world's origin, where positions are the most precise: [`set_down`].

use nalgebra::{Point3, Unit, UnitQuaternion, Vector3};

use crate::game::save::GameSave;
use crate::game::{Chase, Player, Shuttle};
use crate::renderer::Viewport;
use crate::scene::Scene;
use crate::ui::SpawnPlace;
use crate::world::Planet;

/// Height (m) of the spawn view above the shuttle: as far as the camera
/// behind it zooms out in the game, so the ground around the place is in
/// view. Also the closest the World Builder's camera comes
/// ([`builder_closest`]), so flying from it to the spawn view never zooms out.
pub const VIEW_HEIGHT: f64 = Player::SHUTTLE_ZOOM.1;
/// Closest the spawn view's camera comes to the hovering shuttle (m): as close
/// as the camera behind it zooms in the game.
pub const CLOSEST_VIEW: f64 = Player::SHUTTLE_ZOOM.0;
/// Farthest the spawn view zooms out, from the planet's centre (m).
const VIEW_MAX_DISTANCE: f64 = Planet::RADIUS as f64 * 1.3;
/// Gap (m) between the hovering shuttle and the highest possible terrain.
const CLEARANCE: f64 = 5.0;
/// How far (m) above the lowest orbit (the top of the air or the highest
/// mountains) a shuttle spawned in orbit goes round: just clear, as low as
/// an orbit goes.
const ORBIT_MARGIN: f64 = 250.0;

/// Height (m above sea level) a shuttle spawned in orbit goes round at:
/// [`ORBIT_MARGIN`] over the lowest orbit, which clears the air (`air_top`,
/// 4 km by default) and the highest mountains the planet
/// can have: as low as orbits go (lower, the air's drag brings it down).
pub fn orbit_altitude(planet: &Planet, air_top: f64) -> f64 {
  air_top.max(planet.max_relief() as f64) + ORBIT_MARGIN
}

/// Distance (m) from the planet's centre the shuttle hovers at: clear of the
/// highest terrain possible (the planet's Strength).
fn hover_radius(planet: &Planet) -> f64 {
  (Planet::RADIUS + planet.max_relief()) as f64 + Shuttle::RIDE_HEIGHT + CLEARANCE
}

/// Closest (m from the planet's centre) the spawn view's camera comes:
/// [`CLOSEST_VIEW`] over the hovering shuttle, which is over the highest
/// mountains the planet's Strength allows, so higher for a stronger Strength.
pub fn closest_view(planet: &Planet) -> f64 {
  hover_radius(planet) + CLOSEST_VIEW
}

/// Closest (m from the planet's centre) the World Builder's camera comes:
/// the spawn view's height ([`VIEW_HEIGHT`]) over the hovering shuttle. Every
/// flight from there, to the spawn view on launch or down to the shuttle or
/// the player, only comes closer: none zooms out first.
pub fn builder_closest(planet: &Planet) -> f64 {
  hover_radius(planet) + VIEW_HEIGHT
}

/// Holds the shuttle upright and still on the line from the camera to the
/// planet's centre: the middle of the screen, its nose toward the top.
pub fn hover_below_camera(scene: &mut Scene, viewport: &Viewport, planet: &Planet) {
  let (at, turn) = hover_point(viewport, planet);
  if let Some(body) = scene.get_body_mut(Shuttle::NODE) {
    body.set_translation(at, true);
    body.set_rotation(turn, true);
    body.set_linvel(Vector3::zeros(), true);
    body.set_angvel(Vector3::zeros(), true);
  }
  scene.sync_transforms();
}

/// Where the shuttle hovers on launch, below `viewport`'s eye over the
/// highest mountains, and its turn (nose down the screen): the default spawn
/// point, before another is chosen.
pub fn hover_point(viewport: &Viewport, planet: &Planet) -> (Vector3<f64>, UnitQuaternion<f64>) {
  let center = Planet::center();
  let up = (viewport.eye_position().coords - center).normalize();
  (center + up * hover_radius(planet), UnitQuaternion::face_towards(&-viewport.up(), &up))
}

/// The view to choose a place from: what `viewport` looks at, from
/// [`VIEW_HEIGHT`] above the shuttle. It orbits the planet's centre freely, over the
/// poles and upside down too, and zooms from [`closest_view`] out to
/// [`VIEW_MAX_DISTANCE`].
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

/// Sets the shuttle down on the place below it, with the player on foot beside
/// it, or, for [`SpawnPlace::Orbit`], in orbit over it with the player
/// aboard ([`orbit_altitude`]), and returns the gameplay camera there.
///
/// The world is turned first, all at once, so nothing on screen changes: the
/// place is at the top of the planet from now on ([`Planet::rotation`]).
pub fn set_down(scene: &mut Scene, viewport: &mut Viewport, planet: &mut Planet, player: &mut Player, place: SpawnPlace) -> Viewport {
  let center = Planet::center();
  if let Some(pose) = scene.get_body(Shuttle::NODE).map(|b| *b.position()) {
    let offset = pose.translation.vector - center;
    let turn = UnitQuaternion::rotation_between(&offset, &Vector3::y())
      .unwrap_or_else(|| UnitQuaternion::from_axis_angle(&Vector3::x_axis(), std::f64::consts::PI));
    planet.rotate(scene, turn);
    scene.sync_static_colliders();
    viewport.turn_about(center.into(), turn);
    if let Some(body) = scene.get_body_mut(Shuttle::NODE) {
      body.set_translation(center + turn * offset, true);
      body.set_rotation(turn * pose.rotation, true);
    }
  }
  match place {
    SpawnPlace::Ground => player.spawn_beside_shuttle(scene, |dir| planet.surface_radius(dir)),
    SpawnPlace::Orbit => {
      let altitude = orbit_altitude(planet, player.surroundings().1.top);
      player.spawn_in_orbit(scene, altitude);
    }
  }
  game_camera(viewport, scene, player)
}

/// Puts the saved game `save` back: turns the world as it was then (the camera
/// with it, so nothing on screen jumps), puts the shuttle and the player where
/// they were, and returns the gameplay camera there.
pub fn restore(scene: &mut Scene, viewport: &mut Viewport, planet: &mut Planet, player: &mut Player, save: &GameSave) -> Viewport {
  let center = Planet::center();
  let turn = save.planet_turn() * planet.rotation().inverse();
  planet.rotate(scene, turn);
  scene.sync_static_colliders();
  viewport.turn_about(center.into(), turn);
  save.restore(scene, player, center);
  game_camera(viewport, scene, player)
}

/// The gameplay camera, from `viewport`: right behind whoever `player` plays.
fn game_camera(viewport: &Viewport, scene: &Scene, player: &Player) -> Viewport {
  let mut camera = viewport.clone();
  camera.lock_axis(Some(Chase::LIMIT));
  camera.set_surface(0.);
  player.fit_camera(&mut camera);
  follow(&mut camera, scene, player);
  player.rest_camera(scene, &mut camera);
  camera
}

/// Keeps the gameplay camera on whoever is being played, upright wherever they
/// are on the planet, and however they're turned.
pub fn follow(camera: &mut Viewport, scene: &Scene, player: &Player) {
  if let Some(target) = scene.world_transform(player.camera_target_node()) {
    let place = target.isometry.translation.vector;
    let up = Unit::try_new(place - Planet::center(), 1e-6).unwrap_or(Vector3::y_axis());
    camera.follow(place, up.into_inner());
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::game::motion::Gravity;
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
      .with_shuttle_feelers(feelers);
    let mut camera = Viewport::for_tests();
    camera.reset_orbit(CENTER.into());
    camera.set_distance(Planet::RADIUS as f64 * 2.);
    (scene, Planet::for_tests(), player, camera)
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
      hover_below_camera(&mut scene, &view, &planet);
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
    hover_below_camera(&mut scene, &view, &planet);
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
      hover_below_camera(&mut scene, &view, &planet);
      let chosen = (view.eye_position().coords - CENTER).normalize();
      let ground = planet.surface_radius(chosen);
      let heading = view.up();

      let camera = set_down(&mut scene, &mut view, &mut planet, &mut player, SpawnPlace::Ground);
      // Everything turned alike.
      let turn = planet.rotation();
      assert!((turn * chosen - Vector3::y()).norm() < 1e-3);
      assert!((planet.surface_radius(Vector3::y()) - ground).abs() < 0.2, "the same place");
      assert!(((turn * sun).dot(&Vector3::y()) - sun.dot(&chosen)).abs() < 1e-3, "the same time of day");
      assert!((view.up() - turn * heading).norm() < 1e-3 && (view.eye_position().coords - CENTER).angle(&Vector3::y()) < 1e-3);
      // Both stand on the ground, near the origin.
      for (node, height) in [(Shuttle::NODE, 12.), (Player::NODE, 2.)] {
        let pose = *scene.get_body(node).unwrap().position();
        let offset = pose.translation.vector - CENTER;
        let up = offset.normalize();
        assert!((0. ..height).contains(&(offset.norm() - planet.surface_radius(up))), "{node} on the ground");
        assert!((pose * Vector3::y()).dot(&up) > 0.7, "{node} upright");
        // Above or below it by the height of the ground there.
        assert!(pose.translation.vector.norm() < 200. + planet.max_relief() as f64, "{node} near the origin");
      }
      assert!(!player.in_shuttle());
      // The camera behind and above the player, level, looking over them at the shuttle.
      let up = (camera.target_position().coords - CENTER).normalize();
      assert!(camera.right().dot(&up).abs() < 1e-3 && camera.up().dot(&up) > 0.7);
      let shuttle = scene.get_body(Shuttle::NODE).unwrap().translation() - camera.target_position().coords;
      let level = |d: Vector3<f64>| (d - up * d.dot(&up)).normalize();
      assert!(level(camera.forward()).dot(&level(shuttle)) > 0.95);
    }
  }

  #[test]
  fn spawned_in_orbit_it_goes_round_above_the_air_and_mountains_without_thrust() {
    let (mut scene, mut planet, mut player, camera) = launched();
    let mut view = spawn_view(&camera, &planet);
    hover_below_camera(&mut scene, &view, &planet);
    let mut camera = set_down(&mut scene, &mut view, &mut planet, &mut player, SpawnPlace::Orbit);
    assert!(player.in_shuttle(), "aboard");
    assert!(!player.flight().gear && player.flight().throttle == 0., "gear up, engines off");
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
  fn the_camera_stays_level_while_the_shuttle_rolls_and_pitches() {
    let (mut scene, mut planet, mut player, camera) = launched();
    let mut view = spawn_view(&camera, &planet);
    hover_below_camera(&mut scene, &view, &planet);
    let mut camera = set_down(&mut scene, &mut view, &mut planet, &mut player, SpawnPlace::Ground);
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
