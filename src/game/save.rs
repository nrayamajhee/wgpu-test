//! A game in progress, saved: where the player and the shuttle are and how
//! they're moving, and the shuttle's flight. See [`GameSave`].
//!
//! The world it's played on is kept with it (its settings and name), so a
//! game loads as it was even after its world is changed or deleted.

use nalgebra::{Quaternion, UnitQuaternion, Vector3};
use serde::{Deserialize, Serialize};

use crate::game::flight::FlightState;
use crate::game::{Player, Shuttle};
use crate::scene::Scene;
use crate::world::PlanetParams;

/// Pose and linear velocity of a rigid body relative to the planet's centre.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BodyState {
  /// Offset from the planet's centre in the world frame (m).
  pub position: [f64; 3],
  /// Linear velocity in the world frame (m/s).
  pub velocity: [f64; 3],
  /// World-space orientation as a quaternion `[i, j, k, w]`.
  pub rotation: [f64; 4],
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
    })
  }

  /// Writes this pose and linear velocity to `node`'s rigid body in `scene`,
  /// offsetting position from `center` (m), and wakes it. No-op if `node` has
  /// no rigid body.
  fn apply(&self, scene: &mut Scene, node: &str, center: Vector3<f64>) {
    let Some(body) = scene.get_body_mut(node) else { return };
    body.set_translation(center + Vector3::from(self.position), true);
    body.set_linvel(Vector3::from(self.velocity), true);
    body.set_rotation(self.attitude(), true);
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
  /// `true` if aboard the shuttle; `false` if on foot at [`Self::player`].
  pub in_shuttle: bool,
  /// On-foot player body state (`None` while [`Self::in_shuttle`] is `true`).
  pub player: Option<BodyState>,
  /// Shuttle body state.
  pub shuttle: BodyState,
  /// Shuttle fuel, throttle, attitude mode, and landing gear state.
  pub flight: FlightState,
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
      player: if player.in_shuttle() { None } else { BodyState::of(scene, Player::NODE, center) },
      shuttle: BodyState::of(scene, Shuttle::NODE, center)?,
      flight: player.flight().state(),
    })
  }

  /// Returns [`Self::planet_rotation`] normalized as a [`UnitQuaternion`].
  pub fn planet_turn(&self) -> UnitQuaternion<f64> {
    BodyState { position: [0.; 3], velocity: [0.; 3], rotation: self.planet_rotation }.attitude()
  }

  /// Restores the shuttle, flight state, boarding state, and (if on foot)
  /// `player` pose and facing in `scene` relative to `center`, then syncs
  /// scene transforms. Expects the planet to already be rotated to
  /// [`Self::planet_turn`].
  pub fn restore(&self, scene: &mut Scene, player: &mut Player, center: Vector3<f64>) {
    self.shuttle.apply(scene, Shuttle::NODE, center);
    player.flight_mut().restore(&self.flight);
    player.set_aboard(scene, self.in_shuttle);
    if let (false, Some(state)) = (self.in_shuttle, &self.player) {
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
    let state = BodyState { position: [1., 2., 3.], velocity: [0.; 3], rotation: [q.x, q.y, q.z, q.w] };
    assert!(state.attitude().angle_to(&turn) < 1e-12);
    let json = serde_json::to_string(&state).unwrap();
    assert_eq!(serde_json::from_str::<BodyState>(&json).unwrap(), state);
  }
}
