# Game (`src/game/`)

Implements the playable capsule character (`Player`) and Space Shuttle
Discovery (`Shuttle`), including radial planetary gravity, movement, jumping,
and vehicle boarding/exiting.

## Submodules

| File | Key Types | Role |
|---|---|---|
| `src/game/player.rs` | `Player`, `MovementSpeed` | Drives the active dynamic body (capsule on foot or shuttle while piloting), planetary gravity, orientation smoothing, jump, and `F` board/exit transitions |
| `src/game/shuttle.rs` | `Shuttle` | Loads `gltf/orbiter_space_shuttle_ov-103_discovery.glb` into a dynamic Rapier rigid body with a `RADIUS = 5.0 m` ball collider and `"shuttle_visuals"` child pivot |

## On-Foot vs. Piloting State Machine

```mermaid
stateDiagram-v2
    [*] --> PilotingShuttle: Player::with_shuttle_start()\n(player Group stashed)

    PilotingShuttle --> OnFoot: Press F\nRe-insert stashed player Group\nat EXIT_OFFSET (14 m) beside shuttle\nCamera distance -> 5 m
    OnFoot --> PilotingShuttle: Press F within BOARD_DISTANCE (25 m)\nscene.take_group("player") -> stashed_player\nCamera distance -> 35 m
```

- **Active node (`Player::active_node`):** returns `"shuttle"` while piloting
  or `"player"` on foot, telling `Viewport::follow` which body to track.
- **Parked shuttle stability:** even while the player is on foot, the parked
  shuttle still receives planetary gravity and horizontal damping so it stays
  grounded on slopes.

## Planetary Gravity & Movement Constants

Every dynamic body computes local radial `up = normalize(pos - Planet::CENTER)`
and decomposes linear velocity into radial (gravity/jump) and tangent-plane
(locomotion) components:

| Constant | Value | Meaning |
|---|---|---|
| `GRAVITY` | `25.0 m/s²` | Radial pull toward `Planet::CENTER` |
| `MAX_FALL_SPEED` | `60.0 m/s` | Clamped inward radial velocity |
| `MovementSpeed::Normal` / `Fast` | `7.5` / `11.25 m/s` | On-foot walk and `Shift` sprint speed |
| `JUMP_SPEED` | `12.0 m/s` | Outward radial impulse on `Space` when `Scene::has_contact` is true |
| `SHUTTLE_SPEED_MULTIPLIER` | `12×` | Shuttle cruise/boost multiplier relative to walk speed |
| `SHUTTLE_TURN_SPEED` | `1.6 rad/s` | Local yaw steering rate (`A` / `D`) when piloting the shuttle |
| `BOARD_DISTANCE` / `EXIT_OFFSET` | `25.0 m` / `14.0 m` | Max distance to board (`F`) and lateral spawn offset on exit |
| `PLAYER_CAMERA_DISTANCE` / `SHUTTLE_CAMERA_DISTANCE` | `5.0 m` / `35.0 m` | Orbit camera distances set automatically on mode switch |
