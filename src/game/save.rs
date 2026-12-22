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

/// Where a body is (from the planet's centre, in the world's frame), how it's
/// moving, and how it's turned.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BodyState {
  pub position: [f64; 3],
  pub velocity: [f64; 3],
  /// Quaternion `[i, j, k, w]`.
  pub rotation: [f64; 4],
}

impl BodyState {
  /// Node `node`'s body in `scene`, its position from `center`.
  fn of(scene: &Scene, node: &str, center: Vector3<f64>) -> Option<Self> {
    let body = scene.get_body(node)?;
    let q = body.rotation().into_inner().coords;
    Some(Self {
      position: (body.translation() - center).into(),
      velocity: (*body.linvel()).into(),
      rotation: [q.x, q.y, q.z, q.w],
    })
  }

  /// Puts node `node`'s body in `scene` here, at rest relative to `center`
  /// plus this velocity.
  fn apply(&self, scene: &mut Scene, node: &str, center: Vector3<f64>) {
    let Some(body) = scene.get_body_mut(node) else { return };
    body.set_translation(center + Vector3::from(self.position), true);
    body.set_linvel(Vector3::from(self.velocity), true);
    body.set_rotation(self.attitude(), true);
  }

  /// How it's turned.
  pub fn attitude(&self) -> UnitQuaternion<f64> {
    let [i, j, k, w] = self.rotation;
    UnitQuaternion::new_normalize(Quaternion::new(w, i, j, k))
  }
}

/// A saved game.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GameSave {
  /// The world's name when it was saved, and its settings.
  pub world: String,
  pub planet: PlanetParams,
  /// When it was saved (ms since 1970).
  pub saved_at: f64,
  /// The planet's turn (quaternion `[i, j, k, w]`): the world is turned so the
  /// spawn point is on top ([`crate::spawn::set_down`]).
  pub planet_rotation: [f64; 4],
  /// Aboard the shuttle; else on foot at [`Self::player`].
  pub in_shuttle: bool,
  pub player: Option<BodyState>,
  pub shuttle: BodyState,
  pub flight: FlightState,
}

impl GameSave {
  /// The game as it is now: `player` and the shuttle in `scene`, on the world
  /// `world` with settings `planet`, turned by `planet_rotation` about
  /// `center`. `None` without a shuttle.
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

  /// The planet's turn.
  pub fn planet_turn(&self) -> UnitQuaternion<f64> {
    BodyState { position: [0.; 3], velocity: [0.; 3], rotation: self.planet_rotation }.attitude()
  }

  /// Puts the shuttle and `player` in `scene` back as saved, about the planet's
  /// `center`, the planet already turned ([`Self::planet_turn`]): aboard, or on
  /// foot where they were.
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
