# Architecture & Frame Loop

`wgpu-test` separates **browser/DOM UI state**, **scene input**, **world/scene
simulation**, and **WebGPU rendering** into clean Rust modules compiled to
`wasm32-unknown-unknown`.

---

## Module Overview

```mermaid
flowchart LR
    main["main.rs\nasync_main + run_loop"]
    input["input.rs\nEventQueue -> InputState"]
    ui["ui/\nAppState, PauseMenu, FpsCounter"]
    world["world/\nPlanet (LOD), Backdrop"]
    game["game/\nPlayer, Shuttle"]
    scene["scene/\nScene, Group, Rapier3D"]
    lights["lights/\nAmbient, Sun, PointLight"]
    renderer["renderer/\nRenderer, Mesh, Geometry,\nMaterial, Viewport, glTF"]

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
| `src/main.rs` | `async_main`, `run_loop`, `focus_points` | Initializes WebGPU, builds the initial scene, preloads `Planet` LOD around spawn, and drives the fixed-timestep animation loop |
| [`src/input.rs`](input.md) | `EventQueue`, `InputState` | Captures browser keyboard/mouse/wheel/blur events and folds them into per-frame input state |
| [`src/ui/`](ui/README.md) | `AppState`, `PauseMenu`, `FpsCounter` | Reactive DOM overlays (`fluid`); writes only to `AppState` (paused, fullscreen, viewport size) and never touches WebGPU directly |
| [`src/world/`](world/README.md) | `Planet`, `Backdrop` | Procedural geodesic quadtree planet terrain, hydrosphere, lighting, and Milky Way skybox |
| [`src/game/`](game/README.md) | `Player`, `Shuttle` | Planetary gravity, camera-relative movement, jumping, shuttle boarding/exiting (`F`), and glTF shuttle loading |
| [`src/scene/`](scene/README.md) | `Scene`, `Group` | Hierarchical scene graph stored in ID-keyed side tables coupled with Rapier3D rigid bodies, colliders, and ray/sphere queries |
| [`src/lights/`](lights/README.md) | `Ambient`, `Sun`, `PointLight` | Scene light sources gathered into the PBR frame uniform block |
| [`src/renderer/`](renderer/README.md) | `Renderer`, `Mesh`, `Geometry`, `Material`, `Viewport` | WebGPU pipelines (PBR, cubemap, mipmap), glTF loader, texture cache, and collision-aware orbit camera |
| [`src/utils/`](utils/README.md) | `iter_to_array` | Small shared JS/WebGPU interop helpers |

---

## Input & UI Data Flow

Browser events are decoupled from simulation stepping so that rapid key presses
or pauses never drop edge events or leave keys stuck down:

```mermaid
flowchart TD
    Browser["Browser Events\nkeydown, keyup, mousemove, wheel, blur"] --> Queue["EventQueue\nRc&lt;RefCell&lt;Vec&lt;Event&gt;&gt;&gt;"]
    Queue -- "drained once per frame" --> Input["InputState\nheld / pressed / released / mouse_delta / wheel"]
    Input --> Viewport["Viewport::update (orbit & zoom)"]
    Input --> Player["Player::update (WASD, Shift, Space, F)"]

    DOM["DOM UI (fluid)\nPauseMenu / resize / fullscreen"] --> AppState["AppState\npaused, fullscreen, canvas size"]
    AppState -- "read once per frame" --> Fit["Renderer::fit & Viewport::fit"]
    AppState -- "gates simulation" --> Loop["run_loop pause check"]
```

- `InputState::apply` runs even while paused, so keys released while the Pause
  Menu is open are never stuck down upon resuming.
- Inside the fixed-timestep loop, `InputState::clear_edge_events()` runs after
  each physics sub-step so one-shot triggers (`Space` jump, `F` board/exit)
  fire at most once per rendered frame.

---

## Scene Graph & Rapier3D Physics

`Scene` ([`scene/`](scene/README.md)) stores node hierarchy (`nodes`) separately
from component tables (`transforms`, `meshes`, `lights`, `r_handles`,
`c_handles`). Content builders construct detached trees with `Group` and insert
or extract them atomically:

- **`Scene::add_group` / `add_group_to`**: inserts a `Group` subtree, registers
  any `RigidBody` and `Collider` with Rapier3D, and derives local transforms
  from world-space rigid bodies.
- **`Scene::take_group`**: cleanly removes a node and its subtree (including
  GPU `Mesh`, `RigidBody`, and `Collider`), updates the Rapier `QueryPipeline`,
  and returns the detached `Group` for reuse — used both by `Planet`'s LRU
  `LeafCache` and by `Player` when stashing the capsule body while piloting the
  shuttle.
- **`Scene::physics`**: steps Rapier3D with **zero global gravity** (planetary
  radial gravity toward `Planet::CENTER` is applied per dynamic body by
  `Player` at `25 m/s²`) and refreshes `QueryPipeline` for camera collision
  sphere-casts (`Viewport::resolve_collision`).

---

## Fixed-Timestep Frame Loop

`run_loop` in `src/main.rs` decouples rendering from physics using a 60 Hz
fixed-timestep accumulator (`FIXED_DT = 1 / 60 s`), clamped to `MAX_FRAME_DT =
0.1 s` and at most `MAX_STEPS_PER_FRAME = 4` catch-up sub-steps:

```mermaid
flowchart TD
    Frame([on_animation_frame]) --> Drain["1. Drain EventQueue -> InputState\n2. Fit Renderer & Viewport to AppState\n3. Viewport::update(input, paused)"]
    Drain --> Paused{"app_state.paused()?"}
    Paused -- "Yes" --> ResetAcc["accumulator = 0"] --> Render
    Paused -- "No" --> LOD["4. focus_points(Player, Shuttle, Eye)\n5. Planet::update(&mut scene, &renderer, &focus)"]
    LOD --> Acc["accumulator += clamp(frame_dt, 0..0.1)"]
    Acc --> SubLoop{"accumulator >= 1/60s?"}
    SubLoop -- "Yes" --> PhysStep["6a. Player::update(dt = 1/60s)\n6b. Scene::physics()\n6c. Planet::rescue_underground(Player, Shuttle)\n6d. InputState::clear_edge_events()\naccumulator -= 1/60s"]
    PhysStep --> SubLoop
    SubLoop -- "No" --> Sync["7. Scene::sync_transforms() (if stepped)\n8. Viewport::follow(active_node)\n9. Viewport::resolve_collision(&scene)"]
    Sync --> Render["10. Renderer::render(&scene, &viewport)\n11. FpsCounter::tick()"]
```

Updating `Planet` LOD **before** stepping physics guarantees that terrain render
meshes and Rapier `trimesh` colliders always match on the same frame. See
[Planet Terrain LOD](world/planet.md) for the full quadtree and streaming
details.
