# Architecture

The app is organized into cooperating layers, with data flowing mostly in one
direction:

```mermaid
flowchart TD
    DOM["Browser events"] --> UI["UI state (reactive signals)"]
    DOM --> Input["Input queue"]
    UI --> Loop["Frame loop"]
    Input --> Loop
    Loop <--> Workers["Web Worker pool (patches, grass, maps)"]
    Loop --> World["Scene + physics (planet, airfield, player, car, shuttle)"]
    World --> GPU["Renderer"]
```

| Subsystem | Role | Key design rule |
|---|---|---|
| **UI state** | Reactive [`AppState`](api/wgpu_test/ui/app_state/struct.AppState.html) and [`WorldGeneratorState`](api/wgpu_test/ui/world_generator/struct.WorldGeneratorState.html) signals for mode, pause, and planet parameters | Never touches the GPU or physics directly; the frame loop reads changes once per frame so clicks never cause half-updated state |
| **Input queue** | Ordered [`EventQueue`](api/wgpu_test/input/struct.EventQueue.html) buffer of keyboard and mouse events | Queued rather than polled: same-frame down+up still registers, and one-shot actions (jump, board) fire at most once per frame |
| **Frame loop + Web Workers** | [`run_loop`](api/wgpu_test/fn.run_loop.html) drives timing, off-thread [`LeafWorkers`](api/wgpu_test/world/planet/jobs/wasm/struct.LeafWorkers.html) builds, and GPU uploads | A dedicated worker binary computes patches, grass, and maps off-thread; main thread only dispatches and uploads ([Planet LOD](planet-lod.md#streaming-without-hitches-or-holes), [Performance](performance.md)) |
| **Scene + Rapier physics** | 64-bit [`Scene`](api/wgpu_test/scene/struct.Scene.html) node tree, detachable patch [`Group`](api/wgpu_test/scene/group/struct.Group.html)s, 60 Hz rigid-body simulation | Runs spherical inverse-square gravity and keeps terrain colliders aligned with visible LOD patches |
| **WebGPU Renderer** | Eye-relative 32-bit [`Renderer`](api/wgpu_test/renderer/struct.Renderer.html) for planet, atmosphere, clouds, grass, and meshes | Receives eye-subtracted transforms and uploads from the frame loop |

## Two phases

Under the hood the world is always in either **Builder**
([`PlanetPreview`](api/wgpu_test/world/planet/struct.PlanetPreview.html), no
physics) or **Playing** ([`Planet`](api/wgpu_test/world/planet/struct.Planet.html)
with colliders, [`Airfield`](api/wgpu_test/game/airfield/struct.Airfield.html),
[`Player`](api/wgpu_test/game/player/struct.Player.html),
[`Vehicle`](api/wgpu_test/game/vehicle/struct.Vehicle.html), and
[`Shuttle`](api/wgpu_test/game/shuttle/struct.Shuttle.html)), moving through
the four modes shown on the [overview](introduction.md):

| State | Active systems | Physics & colliders | Transitions |
|---|---|---|---|
| **Main Menu** | Builds skybox, water, terrain, clouds (up to 8 s), and moon from black, sweeps 2 s from backlit globe to front, fading in the menu over the second half | Off | **Create / Edit** → World Builder; **Load** → Playing (skips Spawn Select) |
| **World Builder** | Same land/water quadtrees and LOD rule as gameplay; edits resample patches in place; showcase tabs fly to **Moon**, **Shuttle**, **Vehicle**, or **Player** | Off | **Main Menu** → Main Menu; **Launch** → Spawn Select |
| **Spawn Select** | Keeps existing planet, loads player, car, shuttle, and airfield preview, and flies camera 1.5 s down to the hovering shuttle | Terrain colliders enabled; simulation paused | Orbit to pick spot, **Place runway** (`Enter`); **Hangar**, **Runway**, or **Orbit** (`Tab`), then **Spawn** (`Enter`); **Back / `Esc`** → step back, then World Builder; **Spawn** → 1.5 s flight into Playing |
| **Playing** | Full quadtree planet, airfield, player on foot, car, shuttle, atmosphere, clouds, and grass | 60 Hz Rapier physics + terrain colliders active | **`P` → Main Menu** tears down and rebuilds preview with same settings; **`P` → Load** launches saved game directly |

<div class="shots">
<figure><a href="screenshots/01-main-menu.png"><img src="screenshots/01-main-menu.png" alt="Main menu over the planet globe" loading="lazy"></a><figcaption>The main menu, drawn over the live planet in the Builder phase.</figcaption></figure>
</div>

## The frame loop

Rendering tracks the display's refresh rate, while physics runs at a fixed
60 Hz inside [`WorldRuntime`](api/wgpu_test/struct.WorldRuntime.html). Each
frame adds elapsed time to an accumulator and runs up to four 1/60 s steps so a
stalled tab never triggers a burst of catch-up steps. When paused or on the
main menu (with **Settings** closed), rendering settles temporal clouds for
~1 s and then halts until something changes ([Performance](performance.md#gpu-and-idle-savings)).

Each playing frame executes four steps in strict order so the colliders bodies
touch always match the terrain on screen:

| Step | Work performed |
|---|---|
| **1. Refine LOD** | Update planet quadtree patches and [`GrassField`](api/wgpu_test/world/planet/grass/struct.GrassField.html) tiles around the player, active craft, and camera |
| **2. Step physics (60 Hz)** | Apply walking, driving, or [`Flight`](api/wgpu_test/game/flight/struct.Flight.html) controls and forces ([Movement](movement.md), [Flight](flight.md)), move the hangar door, hold bodies while nearby colliders load, advance Rapier, and rescue any body caught below a refined surface |
| **3. Update world & camera** | Advance sun/moon (time of day), interpolate transforms between the last two physics steps, update character animation, compute flight telemetry and predicted trajectory, and follow the active body with [`Chase`](api/wgpu_test/game/chase/struct.Chase.html) |
| **4. Render** | Submit eye-relative [`Viewport`](api/wgpu_test/renderer/viewport/struct.Viewport.html) transforms and draw the frame |

## Scene and physics

The [`Scene`](api/wgpu_test/scene/struct.Scene.html) is a tree of string-named
nodes carrying transforms, meshes, lights, rigid bodies, and colliders. Content
builds offline as a detached [`Group`](api/wgpu_test/scene/group/struct.Group.html)
inserted in one step, and groups can be detached intact with GPU buffers and
colliders preserved—used to cache off-screen terrain patches and to remove the
on-foot player body while driving or flying.

Rapier runs with **no global gravity** because "down" varies across a sphere.
Instead, each body is pulled toward the planet's center with inverse-square
gravity: 25 m/s² at sea level, scaling as `(R / r)²` with center distance `r`
and planet radius `R`.

## Precision: 64 bits in the world, 32 on the GPU

At a 63.7 km radius (Earth at 1:100), raw 32-bit world coordinates degrade to
~4–8 mm steps—coarse enough to make walking and terrain seams visibly jitter.
Moksha keeps simulation in 64-bit space and subtracts the camera position
before converting to 32-bit floats for the GPU:

| Layer | Precision & origin | Why it matters |
|---|---|---|
| **World & physics** | 64-bit floats (64-bit Rapier) from world origin (`< 10⁻⁹ m` step) | Sub-nanometre accuracy everywhere on the planet and moon |
| **Eye-relative GPU** | [`EyeView`](api/wgpu_test/renderer/viewport/struct.EyeView.html) computes `f32(world_64 − eye_64)` each frame; camera at `(0, 0, 0)`, view matrix holds rotation only | `< 0.0001 mm` at 1 m, `~0.01 mm` at 100 m, `~1 mm` at 10 km; coarse steps stay far away |
| **Patch-local geometry** | Vertices stored relative to patch midpoint rounded to whole metres; textures/bumps offset modulo repeats | Keeps shader coordinates small so no shader sees values near 64 km ([Rendering](rendering.md#planet-surfaces)) |
| **Shadow cascades** | [`Shadows`](api/wgpu_test/renderer/shadows/struct.Shadows.html) fits cascades around the eye, snapped to texels in world space | Prevents shadow edges from swimming as the camera moves |

The planet's center sits `R + 10 m` below `(0, 0, 0)` so its north pole lies
just beneath the origin. When you confirm a spawn point elsewhere, the entire
world (planet, sun, moon, stars, airfield, craft, and camera) rotates around
the planet's center in one step to bring that spot to the top—nothing changes
on screen ([World Builder](world-builder.md#launch-and-return)).
