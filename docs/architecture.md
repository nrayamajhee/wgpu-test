# Architecture

The app is organized into cooperating layers, with data flowing mostly in one
direction:

```mermaid
flowchart LR
    DOM["Browser events"] --> UI["UI state (reactive signals)"]
    DOM --> Input["Input queue"]
    UI --> Loop["Frame loop"]
    Input --> Loop
    Loop <--> Workers["Web Worker pool (patches, grass, maps)"]
    Loop --> World["Scene + physics (planet, player, shuttle)"]
    World --> GPU["Renderer"]
```

| Subsystem | Role | Key design rule |
|---|---|---|
| **UI state** | Reactive signals for mode, pause, and planet parameters | Never touches the GPU or physics directly; the frame loop reads changes once per frame so clicks never cause half-updated state |
| **Input queue** | Ordered buffer of keyboard and mouse events | Queued rather than polled: same-frame down+up still registers, and one-shot actions (jump, board) fire at most once per frame |
| **Frame loop + Web Worker pool** | Drives timing, off-thread builds, and GPU uploads | A dedicated worker binary computes terrain/water leaf patches, grass scatter, ground/cloud cube maps, and builder albedo off-thread; main thread only dispatches and uploads ([Performance](performance.md), [Planet LOD](planet-lod.md#streaming-without-hitches-or-holes)) |
| **Scene + Rapier physics** | 64-bit node tree, detachable patch groups, 60 Hz rigid-body simulation | Runs spherical inverse-square gravity and keeps terrain colliders aligned with visible LOD patches |
| **WebGPU Renderer** | Eye-relative 32-bit rendering of planet, atmosphere, clouds, grass, and meshes | Receives eye-subtracted transforms and uploads from the frame loop |

## Two phases

Under the hood the world is always in either **Builder** (live planet, no
physics) or **Playing** (planet with colliders, player, and shuttle), moving
through four user-facing states:

```mermaid
stateDiagram-v2
    state "Main Menu (live preview)" as Menu
    state "World Builder (planet, Moon, Shuttle, Player)" as Builder
    state "Spawn Select (ground or orbit)" as Spawn
    state "Playing (quadtree planet + physics)" as Playing

    [*] --> Menu: Startup load + 2 s sweep
    Menu --> Builder: Create / Edit
    Builder --> Menu: Main Menu
    Builder --> Spawn: Launch (async)
    Spawn --> Builder: Back / Esc
    Spawn --> Playing: Spawn on Ground / Orbit (1.5 s flight)
    Menu --> Playing: Load saved game
    Playing --> Menu: P, then Main Menu
    Playing --> Playing: P, then Load saved game
```

| State | Active systems | Physics & colliders | Transitions |
|---|---|---|---|
| **Main Menu** | Builds skybox, water, terrain, clouds (up to 8 s), and moon from black, sweeps the camera 2 s from backlit globe to front, then fades in the menu | Off | **Create / Edit** → World Builder; **Load** → Playing (skips Spawn Select) |
| **World Builder** | Same land/water quadtrees and LOD rule as gameplay; edits resample patches in place; showcase tabs fly to **Moon**, **Shuttle**, or **Player** | Off | **Main Menu** → Main Menu; **Launch** → Spawn Select |
| **Spawn Select** | Async launch keeps existing planet, disables builder fill light, loads player & shuttle, and flies camera 1.5 s down to the hovering shuttle | Terrain colliders enabled; simulation paused | Orbit to pick spot; **Back / `Esc`** → World Builder (same view); **Spawn on Ground (`Enter`)** or **Spawn in Orbit (`Shift + Enter`)** → 1.5 s flight into Playing |
| **Playing** | Full quadtree planet, player on foot or in shuttle, atmosphere, clouds, and grass | 60 Hz Rapier physics + terrain colliders active | **`P` → Main Menu** tears down and rebuilds preview with same settings; **`P` → Load** launches saved game directly |

## The frame loop

Rendering tracks the display's refresh rate, while physics runs at a fixed
60 Hz. Each frame adds elapsed time to an accumulator and runs up to four
1/60 s steps so a stalled tab never triggers a burst of catch-up steps.

When paused or on the main menu (with **Settings** closed), the loop waits for
in-flight worker builds and clouds to settle, renders ~1 s (60 frames) so
temporal cloud blending finishes, and then halts rendering until something
changes (resize, debug toggle, opening Settings, or resuming).

Each playing frame executes four steps in strict order so the colliders bodies
touch always match the terrain on screen:

| Step | Work performed |
|---|---|
| **1. Refine LOD** | Update planet quadtree patches and grass tiles around the player, shuttle, and camera |
| **2. Step physics (60 Hz)** | Apply walking or flight controls and forces ([Movement](movement.md), [Flight](flight.md)), hold unmounted bodies while colliders underneath load, advance Rapier, and rescue any body caught below a newly refined surface |
| **3. Update world & camera** | Advance sun/moon (time of day), interpolate transforms between the last two physics steps, update character animation, compute flight telemetry and predicted trajectory, and follow the active body (pulling the camera in if terrain blocks view) |
| **4. Render** | Submit eye-relative transforms and draw the frame |

## Scene and physics

The scene is a tree of string-named nodes carrying transforms, meshes, lights,
rigid bodies, and colliders. Content builds offline as a detached **group**
inserted in one step, and groups can be detached intact with GPU buffers and
colliders preserved—used to cache off-screen terrain patches and to remove the
on-foot player body while flying the shuttle.

Rapier runs with **no global gravity** because "down" varies across a sphere.
Instead, each body is pulled toward the planet's center with inverse-square
gravity: 25 m/s² at sea level, scaling as `(R / r)²` with center distance `r`
and planet radius `R`. On foot, motion acts in the local tangent plane relative
to the camera ([Movement](movement.md)); in flight, thrust, wings, drag, and
thrusters act freely in 3D ([Flight](flight.md)).

## Precision: 64 bits in the world, 32 on the GPU

At a 63.7 km radius (Earth at 1:100), a 32-bit float has ~4 mm step spacing—coarse
enough to make walking visibly jitter. Untethered solves this with four
layered coordinate spaces:

![64-bit world precision and eye-relative 32-bit rendering](diagrams/eye-relative-precision.svg)

| Layer | Precision & origin | Why it matters |
|---|---|---|
| **World & physics** | 64-bit floats (64-bit Rapier) from world origin | Sub-micrometre accuracy everywhere on the planet and moon |
| **Eye-relative GPU** | `f32(world_64 − eye_64)` computed each frame; view matrix holds rotation only | Sub-millimetre precision near the camera; coarse steps occur only far away where invisible |
| **Patch-local geometry** | Vertices stored relative to patch midpoint rounded to whole metres; textures/bumps offset modulo repeats | Keeps shader coordinates small so no shader sees values near 64 km ([Rendering](rendering.md)) |
| **Shadow cascades** | Fitted around the eye, snapped to texels in world space | Prevents shadow edges from swimming as the camera moves |

The planet's center sits `R + 10 m` below `(0, 0, 0)` so its north pole lies
just beneath the origin. When you confirm a spawn point elsewhere, the entire
world (planet, sun, moon, stars, shuttle, and camera) rotates around the
planet's center in one step to bring that spot to the top—nothing changes on
screen.

Legacy saves from the earlier 1:1000 scale (6.4 km radius) upgrade on load:
land, atmosphere, and clouds scale up 10× and LOD gains two levels, while
human-scale details (waves, bumps, and texture tiles) keep their size in metres.
