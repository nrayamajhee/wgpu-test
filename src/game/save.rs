//! A game in progress, saved: where the player and the shuttle are and how
//! they're moving, and the shuttle's flight. See [`GameSave`].
//!
//! The world it's played on is kept with it (its settings and name), so a
//! game loads as it was even after its world is changed or deleted.

use nalgebra::{Isometry3, Quaternion, UnitQuaternion, Vector3};
use serde::{Deserialize, Serialize};

use crate::game::flight::FlightState;
use crate::game::{Airfield, Craft, Marker, Paint, Setup, Player, Shuttle, ThrottleMode, Vehicle};
use crate::renderer::{Quality, Viewport};
use crate::scene::Scene;
use crate::ui::{AppState, Units};
use crate::world::{PlanetParams, SkyParams, SkyTime};

/// Pose and velocity of a rigid body relative to the planet's centre.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BodyState {
  /// Offset from the planet's centre in the world frame (m).
  pub position: [f64; 3],
  /// Linear velocity in the world frame (m/s).
  pub velocity: [f64; 3],
  /// World-space orientation as a quaternion `[i, j, k, w]`.
  pub rotation: [f64; 4],
  /// Angular velocity in the world frame (rad/s).
  #[serde(default)]
  pub spin: [f64; 3],
}

impl BodyState {
  /// Captures `node`'s rigid-body state in `scene`, with position relative to
  /// `center` (m). Returns `None` if `node` has no rigid body.
  fn of(scene: &Scene, node: &str, center: Vector3<f64>) -> Option<Self> {
    let body = scene.get_body(node)?;
    let q = body.rotation().into_inner().coords;
    Some(Self {
      position: (body.translation() - center).into(),
      velocity: (*body.linvel()).into(),
      rotation: [q.x, q.y, q.z, q.w],
      spin: (*body.angvel()).into(),
    })
  }

  /// Writes this pose and velocity to `node`'s rigid body in `scene`,
  /// offsetting position from `center` (m), and wakes it. No-op if `node` has
  /// no rigid body.
  fn apply(&self, scene: &mut Scene, node: &str, center: Vector3<f64>) {
    let Some(body) = scene.get_body_mut(node) else { return };
    body.set_translation(center + Vector3::from(self.position), true);
    body.set_linvel(Vector3::from(self.velocity), true);
    body.set_rotation(self.attitude(), true);
    body.set_angvel(Vector3::from(self.spin), true);
  }

  /// Returns [`Self::rotation`] normalized as a [`UnitQuaternion`].
  pub fn attitude(&self) -> UnitQuaternion<f64> {
    let [i, j, k, w] = self.rotation;
    UnitQuaternion::new_normalize(Quaternion::new(w, i, j, k))
  }
}

/// Snapshot of a game in progress.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GameSave {
  /// Name of the world when saved.
  pub world: String,
  /// Snapshot of the world's [`PlanetParams`] when saved.
  pub planet: PlanetParams,
  /// Save timestamp in milliseconds since the Unix epoch (1970-01-01 UTC).
  pub saved_at: f64,
  /// Planet orientation as a quaternion `[i, j, k, w]`; `spawn::set_down`
  /// rotates the world so the landing spot sits at `+Y`.
  pub planet_rotation: [f64; 4],
  /// `true` if aboard the shuttle; otherwise [`Self::driving`], or on foot at
  /// [`Self::player`].
  pub in_shuttle: bool,
  /// On-foot player body state (`None` in the shuttle or the car).
  pub player: Option<BodyState>,
  /// Shuttle body state.
  pub shuttle: BodyState,
  /// Shuttle fuel, throttle, attitude mode, and landing gear state.
  pub flight: FlightState,
  /// Where the car is: `None` while it's stowed in the shuttle, as it is in saves
  /// from before there was one.
  #[serde(default)]
  pub vehicle: Option<BodyState>,
  #[serde(default)]
  pub paint: Paint,
  /// How the car was set up to drive.
  #[serde(default)]
  pub setup: Setup,
  /// Charge left in the car's battery (`0..=1`): full in saves without it.
  #[serde(default = "full")]
  pub battery: f64,
  /// Whether the player is in the car.
  #[serde(default)]
  pub driving: bool,
  /// Where the runway and hangar are, if there are any.
  #[serde(default)]
  pub airfield: Option<BodyState>,
  /// Whether its hangar's door is open.
  #[serde(default)]
  pub door_open: bool,
  /// Where the camera looked: `None` in saves without it, which load looking
  /// ahead.
  #[serde(default)]
  pub view: Option<View>,
  /// Whether it's played from the player's eyes on foot.
  #[serde(default)]
  pub first_person: bool,
  /// How the game was set up to play: `None` in saves without it, which load
  /// with whatever's set.
  #[serde(default)]
  pub settings: Option<Settings>,
  /// Where the sun and moon were: `None` in saves without it, which load at the
  /// World Builder's time.
  #[serde(default)]
  pub time: Option<SkyTime>,
  /// Height (m) of the top of the air: see [`Self::air_height`].
  #[serde(default)]
  pub air: Option<f32>,
}

/// The menu's **Settings** and the flight panel's switches. They belong to a
/// game: the page always opens with the defaults, and loading a game brings
/// back its own.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
  /// The gameplay camera's focal length (mm).
  pub lens: f64,
  pub quality: Quality,
  pub units: Units,
  pub throttle_mode: ThrottleMode,
  /// Whether the predicted path is drawn.
  pub path: bool,
  /// How the airfield is pointed out from the shuttle. Older saves have it as this,
  /// for its lines, and a `marker` of their own that was only for its labels.
  #[serde(rename = "landing")]
  pub marker: Marker,
  /// Whether the note on reaching orbit is open.
  pub orbit_note: bool,
  /// Whether the guide to orbit is on.
  pub orbit_guide: bool,
}

impl Default for Settings {
  fn default() -> Self {
    Self {
      lens: AppState::DEFAULT_LENS,
      quality: Quality::default(),
      units: Units::default(),
      throttle_mode: ThrottleMode::default(),
      path: false,
      marker: Marker::default(),
      orbit_note: false,
      orbit_guide: true,
    }
  }
}

/// The gameplay camera's view of the player, or of what they're in.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct View {
  /// Direction it looks in (world frame): its angles are from a frame that
  /// drifts as the camera goes round the planet.
  pub forward: [f64; 3],
  /// How far (m) it's zoomed out.
  pub distance: f64,
}

fn full() -> f64 {
  1.
}

impl GameSave {
  /// Captures the current game state for `player` and the shuttle in `scene`
  /// on `world` (`planet`, oriented by `planet_rotation` about `center`),
  /// stamped with `saved_at` (ms since Unix epoch). Returns `None` if the
  /// shuttle body is missing from `scene`.
  pub fn capture(
    scene: &Scene,
    player: &Player,
    world: &str,
    planet: &PlanetParams,
    center: Vector3<f64>,
    planet_rotation: UnitQuaternion<f64>,
    saved_at: f64,
  ) -> Option<Self> {
    let q = planet_rotation.into_inner().coords;
    Some(Self {
      world: world.to_owned(),
      planet: planet.clone(),
      saved_at,
      planet_rotation: [q.x, q.y, q.z, q.w],
      in_shuttle: player.in_shuttle(),
      player: BodyState::of(scene, Player::NODE, center),
      shuttle: BodyState::of(scene, Shuttle::NODE, center)?,
      flight: player.flight().state(),
      vehicle: BodyState::of(scene, Vehicle::NODE, center),
      paint: player.vehicle().paint(),
      setup: player.vehicle().setup,
      battery: player.vehicle().battery(),
      driving: player.riding() == Some(Craft::Vehicle),
      airfield: None,
      door_open: false,
      view: None,
      first_person: player.first_person(),
      settings: None,
      time: None,
      air: None,
    })
  }

  /// The save with `airfield` (`center` is the planet's).
  pub fn with_airfield(self, airfield: &Airfield, center: Vector3<f64>) -> Self {
    let still = |site: Isometry3<f64>| BodyState {
      position: (site.translation.vector - center).into(),
      velocity: [0.; 3],
      rotation: site.rotation.coords.into(),
      spin: [0.; 3],
    };
    Self { airfield: airfield.site().map(still), door_open: airfield.door_open(), ..self }
  }

  /// Where its airfield is, about the planet's `center`.
  pub fn airfield_site(&self, center: Vector3<f64>) -> Option<Isometry3<f64>> {
    self.airfield.map(|at| Isometry3::from_parts((center + Vector3::from(at.position)).into(), at.attitude()))
  }

  /// The save with `camera`'s [`View`].
  pub fn seen_from(self, camera: &Viewport) -> Self {
    Self { view: Some(View { forward: camera.forward().into(), distance: camera.distance() }), ..self }
  }

  /// The save at the time it is in `sky`, in its air.
  pub fn under(self, sky: &SkyParams) -> Self {
    Self { time: Some(sky.time()), air: Some(sky.height), ..self }
  }

  /// Height (m) of its air, or it could load in an orbit that's in the air now. Saves
  /// without it had what the World Builder is `set` to, or if that's the default, or the
  /// 8 km that was the default since, what it was then: 4 km.
  pub fn air_height(&self, set: f32) -> f32 {
    let old = if [8_000., SkyParams::default().height].contains(&set) { 4_000. } else { set };
    self.air.unwrap_or(old)
  }

  /// The save with the game's `settings`.
  pub fn with_settings(self, settings: Settings) -> Self {
    Self { settings: Some(settings), ..self }
  }

  /// Which way from the planet's centre the player is, in the planet's own frame.
  pub fn place(&self) -> Vector3<f64> {
    let at = match (&self.player, &self.vehicle) {
      (_, Some(vehicle)) if self.driving => vehicle,
      (Some(player), _) if !self.in_shuttle => player,
      _ => &self.shuttle,
    };
    let up = Vector3::from(at.position).try_normalize(1e-6).unwrap_or_else(Vector3::y);
    self.planet_turn().inverse() * up
  }

  /// [`Self::time`], from before the sun rose in the east too.
  pub fn sky_time(&self) -> Option<SkyTime> {
    self.time.map(|time| time.seen_from(self.place().cast()))
  }

  /// Returns [`Self::planet_rotation`] normalized as a [`UnitQuaternion`].
  pub fn planet_turn(&self) -> UnitQuaternion<f64> {
    BodyState { position: [0.; 3], velocity: [0.; 3], rotation: self.planet_rotation, spin: [0.; 3] }.attitude()
  }

  /// Restores the shuttle, the car, flight state, boarding state, and (if on foot)
  /// `player` pose and facing in `scene` relative to `center`, then syncs
  /// scene transforms. Expects the planet to already be rotated to
  /// [`Self::planet_turn`].
  pub fn restore(&self, scene: &mut Scene, player: &mut Player, center: Vector3<f64>) {
    self.shuttle.apply(scene, Shuttle::NODE, center);
    player.flight_mut().restore(&self.flight);
    player.settle_gear(scene);
    if let Some(state) = &self.vehicle {
      player.place_vehicle(scene, Default::default());
      state.apply(scene, Vehicle::NODE, center);
    }
    player.set_vehicle_battery(self.battery);
    player.set_up_vehicle(self.setup);
    let craft = if self.driving { Some(Craft::Vehicle) } else { self.in_shuttle.then_some(Craft::Shuttle) };
    player.ride(scene, craft);
    player.start_view(self.first_person, self.view.map(|view| view.distance));
    if let (None, Some(state)) = (craft, &self.player) {
      state.apply(scene, Player::NODE, center);
      player.face(state.attitude() * -Vector3::z());
    }
    scene.sync_transforms();
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_body_state_keeps_its_turn() {
    let turn = UnitQuaternion::from_euler_angles(0.3, -1.1, 2.0);
    let q = turn.into_inner().coords;
    let state = BodyState { position: [1., 2., 3.], velocity: [0.; 3], rotation: [q.x, q.y, q.z, q.w], spin: [0.1, 0.2, 0.3] };
    assert!(state.attitude().angle_to(&turn) < 1e-12);
    let json = serde_json::to_string(&state).unwrap();
    assert_eq!(serde_json::from_str::<BodyState>(&json).unwrap(), state);
  }
}
