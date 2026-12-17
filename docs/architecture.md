# Architecture & Frame Loop

`wgpu-test` separates **reactive DOM UI**, **queued browser input**, **world &
gameplay simulation**, and **WebGPU rendering** into independent Rust modules
compiled to `wasm32-unknown-unknown`.

---

## Module Overview

```mermaid
flowchart LR
    main["main.rs<br/>async_main + launch_world + run_loop"]
    input["input.rs<br/>EventQueue and InputState"]
    ui["ui/<br/>AppState, WorldGeneratorUI,<br/>PauseMenu, LoadingScreen, FpsCounter"]
    world["world/<br/>Planet, PlanetPreview,<br/>PlanetParams, Backdrop"]
    game["game/<br/>Player, Shuttle"]
    scene["scene/<br/>Scene, Group, Rapier3D"]
    lights["lights/<br/>Ambient, Sun, PointLight"]
    renderer["renderer/<br/>Renderer, Mesh, Geometry,<br/>Material, Viewport, glTF"]

    main --> input
    main --> ui
    main --> world
    main --> game
    main --> scene
    main --> renderer

    world --> scene
    world --> lights
    world --> renderer
    game --> scene
    game --> renderer
    scene --> renderer
    scene --> lights
```

| Module | Key Types | Responsibility |
|---|---|---|
| `src/main.rs` | `WorldPhase`, `WorldRuntime`, `async_main`, `launch_world`, `run_loop` | Initializes WebGPU, drives the `Builder` → `Playing` transition, and runs the 60 Hz fixed-timestep loop |
| `src/input.rs` | `Event`, `EventQueue`, `InputState` | Captures `keydown`, `keyup`, `mousemove`, `wheel`, and `blur` into a per-frame ordered snapshot |
| `src/ui/` | `AppState`, `AppMode`, `WorldGeneratorState`, `WorldGeneratorUI`, `PauseMenu`, `LoadingScreen`, `FpsCounter` | Reactive `fluid` DOM overlays; writes only to state signals and never touches `Renderer` directly |
| `src/world/` | `Planet`, `PlanetPreview`, `PlanetParams`, `TectonicParams`, `Backdrop` | `S=5` dual-icosphere preview globe, spherical tectonics, dual-layer terrain & water geodesic quadtrees, 4D-torus procedural maps, lights, and Milky Way skybox |
| `src/game/` | `Player`, `Shuttle`, `MovementSpeed` | Radial planetary gravity, 2.0 m capsule character, glTF Space Shuttle, and `F` boarding/exiting |
| `src/scene/` | `Scene`, `Group` | ID-keyed component side tables, atomic subtree insertion/extraction, and Rapier3D physics + spatial queries |
| `src/lights/` | `Light`, `Ambient`, `Sun`, `PointLight` | Scene lights gathered each frame into the PBR `Frame` uniform block |
| `src/renderer/` | `Renderer`, `Mesh`, `Geometry`, `Material`, `TextureCache`, `Viewport` | WebGPU pipelines (opaque/double-sided/transparent PBR, cubemap, mipmap), glTF loader, and collision-aware orbit camera |

---

## Runtime Phases (`WorldPhase` & `AppMode`)

`async_main` mounts `LoadingScreen`, initializes WebGPU and the static
`"planet"` environment group (`Backdrop`, `Sun`, `Ambient` with elevated World
Builder fill light), builds an `S = 5` `PlanetPreview` starting in
`AppMode::Water`, and starts `run_loop` in `WorldPhase::Builder`. Stepping to
`AppMode::Terrain` lazily builds the terrain sphere and textures, and clicking
**Launch** spawns `launch_world` asynchronously to hand the baked `128 × 128`
textures to `Planet` (`PlanetPreview::into_planet`), load the shuttle and
player, preload terrain and water quadtrees, and enter `WorldPhase::Playing`
(`AppMode::Game`).

```mermaid
stateDiagram-v2
    [*] --> WaterStage: Startup builds S=5 water<br/>PlanetPreview and Water UI
    WaterStage --> TerrainStage: Click Next<br/>lazily build S=5 terrain
    TerrainStage --> WaterStage: Click Back<br/>stash terrain Group
    TerrainStage --> Launching: Click Launch<br/>auto-save water & terrain presets
    Launching --> PlayingPaused: Reuse 128×128 textures, load Shuttle<br/>preload terrain and water quadtrees
    PlayingPaused --> PlayingActive: Click Resume or press P<br/>pointer lock acquired
    PlayingActive --> PlayingPaused: Press Esc or P<br/>pointer lock exited
```

---

## Input & Reactive UI

- **`EventQueue` → `InputState` (`src/input.rs`):** Window listeners push
  `KeyDown` (auto-repeats filtered), `KeyUp`, `MouseMove`, `Wheel`, and `Blur`
  (clears all held keys on focus loss) into a shared `Rc<RefCell<Vec<Event>>>`.
  - `InputState::apply` runs even while paused so keys released during a pause
    never stick down when resuming.
  - Within-frame tap order is preserved (`just_pressed` still fires if a key
    went down and up before the next frame).
  - `InputState::clear_edge_events()` runs after each physics sub-step so
    one-shot triggers (`Space`, `F`) fire at most once per rendered frame.
- **Reactive UI (`src/ui/`):**
  - `AppState` owns `fluid` signals for `mode` (`AppMode::Water` →
    `AppMode::Terrain` → `AppMode::Game`; `generating()` is `mode != Game`),
    `paused` (starts `true`, synced to `pointerlockchange`), `fullscreen`, and
    window `size`. Pressing `P` toggles pointer lock once in `AppMode::Game`.
  - `WorldGeneratorUI` binds the two-stage **Water** and **Terrain** accordions
    to `WorldGeneratorState` with independent `localStorage` JSON preset maps
    (`world.water` and `world.terrain`), `Hide Water` / `Plates: On` toggles,
    and canvas-only drag orbit + scroll zoom. See
    [World Builder & Procedural Terrain](world-builder.md).
  - `PauseMenu` shows while `paused && !generating` with **Resume**,
    **Fullscreen**, **Docs** (`docs/`), and **API Docs** (`docs/api/`).
  - `FpsCounter` displays instantaneous display-synced FPS (capped at `240`)
    with a 60-frame rolling SVG cubic Bézier chart.

---

## Scene Graph & Rapier3D Physics (`src/scene/`)

`Scene` stores node topology (`nodes: HashMap<String, SceneNode>`) separately
from component side tables keyed by string ID (`transforms`, `meshes`,
`lights`, `r_handles`, `c_handles`). Content builders assemble detached trees
with `Group` and hand them to `Scene`:

- **`Scene::add_group` / `add_group_to`**: inserts a `Group` subtree, registers
  its `RigidBody` and `Collider` with Rapier3D, and derives local transforms
  from world-space bodies.
- **`Scene::take_group`**: atomically extracts a node and its descendants
  (preserving GPU `Mesh` buffers and physics objects) and refreshes the Rapier
  `QueryPipeline` — used by `Planet`'s LRU `LeafCache` and by `Player` when
  stashing the capsule while piloting the shuttle.
- **`Scene::physics()`**: steps Rapier3D with **zero global gravity** (radial
  gravity is applied per dynamic body by `Player`) and updates `QueryPipeline`
  for `has_contact`, `cast_ray`, and `cast_sphere`.
- **`Scene::sync_transforms()`**: copies rigid body poses back into `transforms`
  in parent-before-child depth order.

---

## Player & Space Shuttle (`src/game/`)

- **Player (`src/game/player.rs`):** A **2.0 m** tall articulated capsule
  character (`"player"` body `1.40 m` + `"player_head"` `0.68 m` with `0.08 m`
  overlap + rotated `"player_nose"`). On foot, the orbit camera targets
  `"player_head"` at `5.0 m` (`PLAYER_COLLISION_MIN_DISTANCE = 1.5 m`).
- **Shuttle (`src/game/shuttle.rs`):** Loads Space Shuttle Discovery
  (`gltf/orbiter_space_shuttle_ov-103_discovery.glb`) under `"shuttle"` with a
  dynamic rigid body, `RADIUS = 5.0 m` ball collider, and `"shuttle_visuals"`
  pivot. While piloting, the orbit camera targets `"shuttle"` at `35.0 m`
  (`SHUTTLE_COLLISION_MIN_DISTANCE = 10.0 m`).
- **Boarding / Exiting (`F`):** Starting in the shuttle stashes the `"player"`
  `Group`. Pressing `F` respawns the player `EXIT_OFFSET = 14.0 m` laterally
  beside the shuttle; pressing `F` again within `BOARD_DISTANCE = 25.0 m`
  stashes `"player"` and returns control to the shuttle. While on foot, the
  parked shuttle still receives planetary gravity and horizontal damping so it
  stays grounded on slopes.

| Constant | Value | Meaning |
|---|---|---|
| `GRAVITY` | `25.0 m/s²` | Radial pull toward `Planet::CENTER` |
| `MAX_FALL_SPEED` | `60.0 m/s` | Clamped inward radial speed |
| `MovementSpeed::Normal` / `Fast` | `7.5` / `11.25 m/s` | On-foot walk and `Shift` sprint |
| `JUMP_SPEED` | `12.0 m/s` | Outward impulse on `Space` when `Scene::has_contact` is true |
| `SHUTTLE_SPEED_MULTIPLIER` | `12×` | Shuttle cruise/boost multiplier over walk speed |
| `SHUTTLE_TURN_SPEED` | `1.6 rad/s` | Local yaw steering rate (`A`/`D`) around radial up |

---

## Fixed-Timestep Frame Loop (`run_loop`)

`run_loop` (`src/main.rs`) decouples physics from display refresh rate using a
60 Hz accumulator (`FIXED_DT = 1 / 60 s`), clamped to `MAX_FRAME_DT = 0.1 s`
and at most `MAX_STEPS_PER_FRAME = 4` catch-up sub-steps:

```mermaid
flowchart TD
    Frame([on_animation_frame]) --> Prep["1. Drain EventQueue to InputState<br/>2. Fit Renderer and Viewport to AppState.size"]
    Prep --> Phase{"WorldPhase?"}

    Phase -- "Builder" --> PrevSync["3a. PlanetPreview visibility + sync(params, plates)<br/>3b. Canvas orbit drag &amp; scroll zoom<br/>3c. Check Launch request"]
    PrevSync --> Render

    Phase -- "Playing" --> Cam["3. Viewport.update(input, paused)"]
    Cam --> Paused{"app_state.paused?"}
    Paused -- "Yes" --> ResetAcc["accumulator = 0"] --> Render
    Paused -- "No" --> LOD["4. Collect focus_points (Player, Shuttle, Eye)<br/>5. Planet.update (terrain + water quadtrees)"]
    LOD --> Acc["accumulator += clamp(frame_dt, 0..0.1)"]
    Acc --> SubLoop{"accumulator at least 1/60 s?"}
    SubLoop -- "Yes" --> Step["6a. Player.update(FIXED_DT)<br/>6b. Scene.physics()<br/>6c. Planet.rescue_underground(Player, Shuttle)<br/>6d. InputState.clear_edge_events()<br/>accumulator -= 1/60 s"]
    Step --> SubLoop
    SubLoop -- "No" --> Sync["7. Scene.sync_transforms (if stepped)<br/>8. Viewport.follow(camera_target_node)<br/>9. Viewport.resolve_collision(scene)"]
    Sync --> Render["10. Renderer.render(scene, viewport)<br/>11. FpsCounter.tick()"]
```

Updating `Planet` LOD **before** physics guarantees that rendered terrain
patches and Rapier `trimesh` colliders always match on the same frame. See
[World Builder & Procedural Terrain](world-builder.md) for the tectonic and
noise generation studio, and [Planet LOD & Quadtree Streaming](planet-lod.md)
for the geodesic quadtree engine.
