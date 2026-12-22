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

- **UI never touches the renderer.** Buttons and sliders only write reactive
  state: the current mode, pause, and the planet parameters. The frame loop
  reads that state each frame and applies it. A click can't leave the GPU or
  physics half-updated mid-frame.
- **Input is queued, not polled.** Key and mouse events are recorded in order
  and applied once per frame. A key that goes down and up within one frame
  still registers as a press. One-shot actions (jump, board) fire at most once
  per frame.
- **Heavy planet work runs off the main thread.** Trunk compiles a dedicated Web
  Worker binary alongside the app, and the frame loop keeps a pool of workers
  busy with terrain and water leaf patches, grass tile scatter, ground color and
  usual-clouds cube maps, and the World Builder's albedo texture. The main
  thread only dispatches work and uploads the returned buffers.
  [Performance](performance.md) has the measurements. See
  [Planet LOD](planet-lod.md#streaming-without-hitches-or-holes).

## Two phases

The world is always in one of two underlying phases—**Builder** (live planet
without physics) or **Playing** (planet with colliders, player, and shuttle)—and
moves through four user-facing states:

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

- **Startup and Menu:** startup builds the planet in view from a black screen
  (skybox, water, terrain, clouds up to 8 s, then the moon), plays a 2 s opening
  camera sweep from behind the backlit globe to the front, and fades in the main
  menu over the live planet.
- **World Builder:** uses the exact same land and water quadtrees and the same
  level-of-detail rule as gameplay, without colliders or physics, plus showcase
  tabs that fly the camera to the **Moon**, **Shuttle**, or **Player**. Edits
  resample patches in place.
- **Launch and Spawn Select:** launching runs asynchronously with status lines
  over the scene. It keeps the existing planet without rebuilding it, enables
  terrain colliders and turns off the builder's ambient fill light right away,
  and loads the player and shuttle. The shuttle hovers straight below the camera
  and the camera flies down to it (1.5 s). You orbit the planet—with the shuttle
  following below—to pick a spot, or press `Esc` / **Back** to return to the
  World Builder at the same view. Confirming **Spawn on Ground** (`Enter`) sets
  the shuttle on that spot with the player on foot beside it; confirming **Spawn
  in Orbit** (`Shift + Enter`) places the shuttle in circular orbit overhead
  with the player aboard. Either choice flies the camera into gameplay over 1.5 s
  and starts the simulation.
- **Playing and returning:** choosing **Main Menu** while paused tears the game
  down and rebuilds the preview from the same settings behind the main menu,
  where **Create** edits and relaunches it. Choosing **Load** while paused (or
  from the main menu) launches the saved game's world and flies straight into
  gameplay, skipping spawn selection.

## The frame loop

Rendering follows the display's refresh rate, but physics runs at a fixed
60 Hz. Each frame adds the elapsed time to an accumulator and takes as many
1/60 s steps as fit, capped at four so a stalled tab doesn't trigger a burst of
catch-up steps.

When the game is paused or sitting on the main menu (and the Settings page isn't
open), the loop waits for any in-flight worker builds and clouds to settle,
draws for about one second (60 frames) so temporal cloud blending finishes, and
then halts rendering until something changes (a resize, a debug view toggle,
opening Settings, or resuming).

In each playing frame:

1. Refine the planet's level of detail (and grass tiles) around the player, the
   shuttle and the camera.
2. Step physics at 60 Hz: apply player walking or shuttle flight controls and
   forces (see [Movement](movement.md) and [Flight](flight.md)), hold unmounted
   bodies steady if the terrain colliders beneath them are still loading, run
   the Rapier simulation step, and rescue any body that ends up below a newly
   refined surface.
3. Advance the sun and moon (time of day), interpolate scene transforms between
   the last two physics steps for smooth motion, update character animation,
   compute flight telemetry and the predicted trajectory, and follow the active
   body with the camera (pulling it in if terrain blocks the view).
4. Render.

The order matters. The planet is refined **before** physics, so the colliders
the bodies touch always match the terrain on screen.

## Scene and physics

The scene is a tree of string-named nodes. Each node can carry a transform, a
mesh, a light, a rigid body and a collider. Content is built offline as a
**group** (a detached subtree) and inserted in one step.

Groups can also be **taken out** of the scene intact, keeping their GPU
buffers and colliders. The planet uses this constantly: terrain patches that
leave the view are detached into a cache and reattached later without
rebuilding. The player uses it too, removing the on-foot body while flying the
shuttle.

Rapier runs with **no global gravity**. On a sphere, "down" depends on where
you stand, so the simulation pulls each body toward the planet's center with
inverse-square gravity: 25 m/s² at sea level, falling off as `(R / r)²` with
distance `r` from the center (where `R` is the planet's radius). On foot,
movement happens in the plane tangent to the surface, relative to where the
camera faces (see [Movement](movement.md)); in the shuttle, thrust, wings,
drag and attitude thrusters act freely in 3D space (see [Flight](flight.md)).

## Precision: 64 bits in the world, 32 on the GPU

The planet is 63.7 km across its radius, Earth at 1:100. A 32-bit float has
only about 4 mm of resolution that far from zero, enough to make a walking
player jitter, so the world isn't kept in 32 bits:

- **The scene and the physics are 64-bit.** Every position, transform and
  collider uses 64-bit floating point (64-bit Rapier), good to a fraction of a
  micrometre anywhere on the planet, or on the moon.
- **The GPU draws relative to the eye.** Each frame the eye's position is
  subtracted from every transform in 64 bits, and only the difference is
  rounded to 32. What's near the eye is placed to a fraction of a millimetre;
  what's far, more coarsely, where it can't be seen. The view matrix holds the
  camera's rotation only.
- **Planet patches have their own origins.** A patch's vertices are relative
  to its middle, rounded to the metre, and its scene node sits there. Its
  textures and bumps are sampled from that origin less whole repeats (see
  [Rendering](rendering.md)), so no shader works with a number near 64 km.
- **Shadows snap in world space.** Cascades are fitted around the eye but
  snapped to texels from the world's origin, so they don't swim as the eye
  moves.

The planet's center is still placed just below the origin (its radius plus
10 m down), so its north pole sits just under `(0, 0, 0)`, and play still
starts there: when you confirm a spawn point elsewhere, the whole world
(planet, sun, moon, stars, shuttle and camera) is turned about the planet's
center in one go to bring that point to the top. Nothing changes on screen.

Settings saved while the planet was 1:1000 (6.4 km) are grown on load: the
land, the air and the clouds by ten, the level of detail by two levels, while
what's at a person's scale keeps its size in metres: the waves, the bumps and
the texture tiles.
