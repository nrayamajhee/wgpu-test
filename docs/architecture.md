# Architecture

The app has four parts, and data flows between them in one direction:

```mermaid
flowchart LR
    DOM["Browser events"] --> UI["UI state<br/>(reactive signals)"]
    DOM --> Input["Input queue"]
    UI --> Loop["Frame loop"]
    Input --> Loop
    Loop --> World["Scene + physics<br/>planet, player, shuttle"]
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
- **Planet patches are built off the main thread.** Trunk builds two
  binaries from the same crate: the app (`wgpu-test`) and `leaf-worker`, a Web
  Worker target. The frame loop sends patch jobs to a pool of these workers
  and only uploads the returned geometry. The World Builder's albedo map is
  made there too. [Performance](performance.md) has the measurements. See
  [Planet LOD](planet-lod.md#streaming-without-hitches-or-holes).

## Two phases

The world is always in one of two phases:

```mermaid
stateDiagram-v2
    Builder: Builder (planet quadtrees, builder tuning)
    Playing: Playing (quadtree planet + physics)
    [*] --> Builder
    Builder --> Playing: Launch (async, with loading screen)
    Playing --> Builder: Main Menu, or Load, from the pause menu
```

- **Builder:** the same land and water quadtrees as the game, tuned for an
  orbit view and without colliders, built in view at startup (skybox, water,
  then land) before the menu appears.
  Edits resample them in place. There's no physics.
- **Playing:** the planet is a streamed quadtree with colliders, plus the
  player and shuttle.

Launching runs asynchronously with status lines over the scene. It keeps the
same planet without rebuilding it and loads the player and shuttle, which
hovers straight below the camera. The camera flies from orbit down to the
shuttle, the player orbits the planet, with the shuttle following below, to
pick the spawn point, and confirming switches the planet to gameplay tuning (colliders, gameplay split
rule), sets the shuttle down on that spot with the player on foot beside it,
and starts the simulation. Choosing **Main Menu** while paused tears the game down and rebuilds
the preview from the same settings behind the main menu, where **Create** edits
and relaunches it. **Load** while paused does the same, then launches the saved
game's world and puts the game back (skipping the spawn choice).

## The frame loop

Rendering follows the display's refresh rate, but physics runs at a fixed
60 Hz. Each frame adds the elapsed time to an accumulator and takes as many
1/60 s steps as fit. It takes at most four, so a stalled tab doesn't trigger a
burst of catch-up steps.

In each playing frame:

1. Refine the planet's level of detail around the player, the shuttle and the
   camera.
2. Step physics: player and shuttle movement (see [Movement](movement.md)), then the Rapier simulation.
3. Follow the active body with the camera and pull the camera in if terrain
   blocks the view.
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
you stand, so the player code pulls each body toward the planet's center
(25 m/s²). Movement happens in the plane tangent to the surface, relative to
where the camera faces.

## Precision: 64 bits in the world, 32 on the GPU

The planet is 63.7 km across its radius, Earth at 1:100. A 32-bit float has
only about 4 mm of resolution that far from zero, enough to make a walking
player jitter, so the world isn't kept in 32 bits:

- **The scene and the physics are 64-bit.** Every position, transform and
  collider is `f64` (Rapier's `rapier3d-f64`), good to a fraction of a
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
