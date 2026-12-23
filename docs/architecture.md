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
    Loop --> World["Scene + physics (planet, player, shuttle)"]
    World --> GPU["Renderer"]
```

| Subsystem | Role | Key design rule |
|---|---|---|
| **UI state** | Reactive [`AppState`](api/wgpu_test/ui/app_state/struct.AppState.html) and [`WorldGeneratorState`](api/wgpu_test/ui/world_generator/struct.WorldGeneratorState.html) signals for mode, pause, and planet parameters | Never touches the GPU or physics directly; the frame loop reads changes once per frame so clicks never cause half-updated state |
| **Input queue** | Ordered [`EventQueue`](api/wgpu_test/input/struct.EventQueue.html) buffer of keyboard and mouse events (fed into [`InputState`](api/wgpu_test/input/struct.InputState.html)) | Queued rather than polled: same-frame down+up still registers, and one-shot actions (jump, board) fire at most once per frame |
| **Frame loop + Web Worker pool** | [`run_loop`](api/wgpu_test/fn.run_loop.html) drives timing, off-thread [`LeafWorkers`](api/wgpu_test/world/planet/jobs/wasm/struct.LeafWorkers.html) builds, and GPU uploads | A dedicated worker binary computes terrain/water leaf patches, grass scatter, ground/cloud cube maps, and builder albedo off-thread; main thread only dispatches and uploads ([Performance](performance.md), [Planet LOD](planet-lod.md#streaming-without-hitches-or-holes)) |
| **Scene + Rapier physics** | 64-bit [`Scene`](api/wgpu_test/scene/struct.Scene.html) node tree, detachable patch [`Group`](api/wgpu_test/scene/group/struct.Group.html)s, 60 Hz rigid-body simulation | Runs spherical inverse-square gravity and keeps terrain colliders aligned with visible LOD patches |
| **WebGPU Renderer** | Eye-relative 32-bit [`Renderer`](api/wgpu_test/renderer/struct.Renderer.html) for planet, atmosphere, clouds, grass, and meshes | Receives eye-subtracted transforms and uploads from the frame loop |

## Two phases

Under the hood the world is always in either [`WorldPhase`](api/wgpu_test/enum.WorldPhase.html) **Builder** ([`PlanetPreview`](api/wgpu_test/world/planet/struct.PlanetPreview.html), no
physics) or **Playing** ([`Planet`](api/wgpu_test/world/planet/struct.Planet.html) with colliders, [`Player`](api/wgpu_test/game/player/struct.Player.html), and [`Shuttle`](api/wgpu_test/game/shuttle/struct.Shuttle.html)), moving
through the four states shown on the [overview](introduction.md) (tracked via [`AppMode`](api/wgpu_test/ui/app_state/enum.AppMode.html) and [`LaunchStage`](api/wgpu_test/enum.LaunchStage.html)):

| State | Active systems | Physics & colliders | Transitions |
|---|---|---|---|
| **Main Menu** | [`async_main`](api/wgpu_test/fn.async_main.html) builds skybox, water, terrain, clouds (up to 8 s), and moon from black, plays the 2 s [`OpeningShot`](api/wgpu_test/struct.OpeningShot.html) from backlit globe to front, then fades in the menu | Off | **Create / Edit** → World Builder; **Load** → Playing (skips Spawn Select) |
| **World Builder** | Same land/water quadtrees and LOD rule as gameplay; edits resample patches in place; [`Showcase`](api/wgpu_test/struct.Showcase.html) tabs fly to **Moon**, **Shuttle**, or **Player** | Off | **Main Menu** → Main Menu; **Launch** → Spawn Select |
| **Spawn Select** | Async [`launch_world`](api/wgpu_test/fn.launch_world.html) keeps existing planet, disables builder fill light, loads player & shuttle, and flies camera 1.5 s down to the hovering shuttle | Terrain colliders enabled; simulation paused | Orbit to pick spot; **Back / `Esc`** → World Builder (same view); **Spawn on Ground (`Enter`)** or **Spawn in Orbit (`Shift + Enter`)** → 1.5 s flight into Playing |
| **Playing** | Full quadtree planet, player on foot or in shuttle, atmosphere, clouds, and grass | 60 Hz Rapier physics + terrain colliders active | **`P` → Main Menu** ([`return_to_builder`](api/wgpu_test/fn.return_to_builder.html)) tears down and rebuilds preview with same settings; **`P` → Load** launches saved game directly |

<div class="shots">
<figure><a href="screenshots/01-main-menu.png"><img src="screenshots/01-main-menu.png" alt="Main menu over the planet globe" loading="lazy"></a><figcaption>The main menu, drawn over the live planet in the Builder phase.</figcaption></figure>
</div>

## The frame loop

Rendering tracks the display's refresh rate, while physics runs at a fixed
60 Hz inside [`run_loop`](api/wgpu_test/fn.run_loop.html) (owning [`WorldRuntime`](api/wgpu_test/struct.WorldRuntime.html)). Each frame adds elapsed time to an accumulator and runs up to four
1/60 s steps so a stalled tab never triggers a burst of catch-up steps.

When paused or on the main menu (with **Settings** closed), the loop waits for
in-flight worker builds and clouds to settle, renders ~1 s (60 frames) so
temporal cloud blending finishes, and then halts rendering until something
changes (resize, debug toggle, opening Settings, or resuming).

Each playing frame executes four steps in strict order so the colliders bodies
touch always match the terrain on screen:

| Step | Work performed |
|---|---|
| **1. Refine LOD** | Update planet [`QuadtreeLayer`](api/wgpu_test/world/planet/struct.QuadtreeLayer.html) patches and [`GrassField`](api/wgpu_test/world/planet/grass/struct.GrassField.html) tiles around the player, shuttle, and camera |
| **2. Step physics (60 Hz)** | Apply walking or [`Flight`](api/wgpu_test/game/flight/struct.Flight.html) controls and forces ([Movement](movement.md), [Flight](flight.md)), hold unmounted bodies while colliders underneath load, advance Rapier, and rescue any body caught below a newly refined surface |
| **3. Update world & camera** | Advance sun/moon via [`apply_sky`](api/wgpu_test/fn.apply_sky.html) (time of day), interpolate transforms between the last two physics steps, update character animation, compute flight telemetry and predicted trajectory ([`FlightWatch`](api/wgpu_test/game/flight_watch/struct.FlightWatch.html)), and follow the active body with [`Chase`](api/wgpu_test/game/chase/struct.Chase.html) (pulling the camera in if terrain blocks view) |
| **4. Render** | Submit eye-relative [`Viewport`](api/wgpu_test/renderer/viewport/struct.Viewport.html) transforms and draw the frame |

## Scene and physics

The [`Scene`](api/wgpu_test/scene/struct.Scene.html) is a tree of string-named [`SceneNode`](api/wgpu_test/scene/struct.SceneNode.html)s carrying transforms, meshes, lights,
rigid bodies, and colliders. Content builds offline as a detached [`Group`](api/wgpu_test/scene/group/struct.Group.html)
inserted in one step, and groups can be detached intact with GPU buffers and
colliders preserved—used to cache off-screen terrain patches and to remove the
on-foot player body while flying the shuttle.

Rapier runs with **no global gravity** because "down" varies across a sphere.
Instead, each body is pulled toward the planet's center with inverse-square
[`Gravity`](api/wgpu_test/game/motion/struct.Gravity.html): 25 m/s² at sea level, scaling as `(R / r)²` with center distance `r`
and planet radius `R`. On foot, motion acts in the local tangent plane relative
to the camera ([Movement](movement.md)); in flight, thrust, wings, drag, and
thrusters act freely in 3D ([Flight](flight.md)).

## Precision: 64 bits in the world, 32 on the GPU

At a 63.7 km radius (Earth at 1:100), raw 32-bit world coordinates degrade to
~4–8 mm steps—coarse enough to make walking and terrain seams visibly jitter.
Moksha avoids this by keeping simulation in 64-bit space and subtracting the
camera position before converting to 32-bit floats for the GPU:

| Layer | Precision & origin | Why it matters |
|---|---|---|
| **World & physics** | 64-bit floats (64-bit Rapier) from world origin (`< 10⁻⁹ m` step) | Sub-nanometre accuracy everywhere on the planet and moon |
| **Eye-relative GPU** | [`EyeView`](api/wgpu_test/renderer/viewport/struct.EyeView.html) computes `f32(world_64 − eye_64)` each frame; camera at `(0, 0, 0)`, view matrix holds rotation only | `< 0.0001 mm` at 1 m, `~0.01 mm` at 100 m, `~1 mm` at 10 km; coarse steps stay far away where invisible |
| **Patch-local geometry** | Vertices stored relative to patch midpoint rounded to whole metres; textures/bumps offset modulo repeats | Keeps shader coordinates small so no shader sees values near 64 km ([Rendering](rendering.md)) |
| **Shadow cascades** | [`Shadows`](api/wgpu_test/renderer/shadows/struct.Shadows.html) fits cascades around the eye via [`fit_cascades`](api/wgpu_test/renderer/shadows/fn.fit_cascades.html), snapped to texels in world space | Prevents shadow edges from swimming as the camera moves |

The planet's center sits `R + 10 m` below `(0, 0, 0)` so its north pole lies
just beneath the origin. When you confirm a spawn point elsewhere, [`set_down`](api/wgpu_test/spawn/fn.set_down.html) rotates the entire
world (planet, sun, moon, stars, shuttle, and camera) around the
planet's center in one step to bring that spot to the top—nothing changes on
screen.

Legacy [`PlanetParams`](api/wgpu_test/world/planet/struct.PlanetParams.html) saves from the earlier 1:1000 scale (6.4 km [`legacy_radius`](api/wgpu_test/world/planet/fn.legacy_radius.html)) upgrade on load:
land, atmosphere, and clouds scale up 10× and LOD gains two levels, while
human-scale details (waves, bumps, and texture tiles) keep their size in metres.
