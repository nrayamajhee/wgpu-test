# World Builder

The World Builder is where a planet is designed. It runs in two stages,
**Water** then **Land**, shown in the breadcrumb as
`Main Menu / Create / Water | Land` (**Main Menu** goes back to the menu). Every change
appears on the globe as you make it.

## Panels

| Stage | Left | Right |
|---|---|---|
| Water | Displacement (wave noise, strength, smooth or flat shading), Normal | Material (color, roughness, transparency) |
| Land | Displacement (mountain height, rift depth, strength, shading), Plate Boundaries (seed, edge twist, boundary size, tilt, plate count, land ratio), Boundary Noise (seed, size, details, persistence, lacunarity), Erosion (strength, gully noise, detail, ridge and crease rounding) | Albedo (biome palette), Albedo Texture (noise), Normal, Roughness, Metallic (Single, 0 by default) |

The bottom bar has **Save**, which stores the whole world, and **Randomize**
and **Reset**, which apply to the current stage only. In the Land stage it
also has **Hide Water** (water shows by default; the button then reads
**Show Water**) and the **Plates** debug toggle. The rightmost button is **Next** in the Water stage
and **Launch** in the Land stage. [Terrain Generation](terrain.md) explains
what each land control does.

## One planet, two tunings

The builder shows the real planet: the same land and water quadtrees as the
game (see [Planet LOD](planet-lod.md)), built at startup so the first view is
already detailed. Startup begins on a black screen and shows each piece as soon
as it's ready: the skybox, the water, the land, then the menu. In the builder they're tuned for an
orbit view:

- **A zoom-aware split rule** (see [Orbit view](planet-lod.md#orbit-view)).
  Zoomed out, detail is low but even across the globe; zoomed in, the ground
  beneath the camera reaches full detail (about 5 m triangles, enough to see
  erosion gullies) and falls off sharply around it.
- **Horizon culling.** Patches behind the planet's horizon never split.
- **No colliders,** since nothing walks on the planet yet. Launching keeps
  every patch (see [Launch and return](#launch-and-return)).

Hiding water or land (stages, **Hide Water**) stashes their patches, so
switching back is instant.

## Smooth frames first

Edits never stall a frame. A change to land or water swaps in a new terrain
function and marks that layer's on-screen patches stale; they're rebuilt in
place within a few milliseconds per frame, so the old surface stays visible
until its replacement is ready. While a slider is dragged, a layer is
resampled at most every 250 ms: each resample throws away the patches still
being built for the previous one, so resampling on every frame of a drag
would keep the surface from ever updating, which was most visible with
erosion, whose patches take 3–4× as long to build. An albedo noise change first regenerates the
albedo texture a few rows per frame, then swaps the land over.

## Saving worlds

A world (water and land settings together) is saved under a name in the
browser's local storage:

- **Save** offers the current world's name, so saving again updates it.
- **Launching** saves automatically. If the settings exactly match a saved
  world, that world is reused. If you edited a named world, it's saved as a new
  world, so launching never silently overwrites one.

The main menu lists saved worlds with **Load**, which launches straight into
the game, and **Delete**. The world launched most recently is highlighted and
shown behind the menu (the defaults when there is none).

Older saves are upgraded when they load. Presets from earlier height and warp
formats are converted, and the last world launched under the old storage
scheme comes back as **Last World**.

## Launch and return

**Launch** plays the same planet. The builder UI and every button hide, and
short status lines show over the globe:

1. **Loading Player**, then **Loading Shuttle.** The shuttle is placed
   straight into the screen, on the line from the camera to the planet's
   centre, clear of the highest terrain the Strength allows.
2. **The camera moves straight in** (1.5 s) to the spawn view, 150 m above
   the shuttle, looking down through it, so the shuttle stays at the centre of
   the screen.
3. **Choose the spawn point.** The camera holds still while dragging turns the
   planet itself like a trackball: the ground under the shuttle follows the
   cursor. Two-finger scrolling turns it too; Cmd + scroll (Ctrl + scroll off
   macOS) or a pinch zooms, from 40 m above the shuttle out to orbit. Press
   **Return** or **Confirm Spawn Point** to land there. The button is there
   because the mouse isn't captured by the player controls yet; confirming
   captures it.
4. **The camera moves in** to the gameplay camera behind the shuttle, and the
   game runs straight away: the buttons come back and the shuttle is in
   orbit, moving along its nose at exactly the speed that keeps it circling
   just above the highest peaks (see [Movement](movement.md)).

The planet really turns (the sky and sun stay put): every land and water patch
hangs under one scene node rotated about the planet's centre, and the game
converts positions into the planet's frame for detail and ground height.
Colliders are moved to the final orientation when the spawn point is
confirmed. A patch's collider has no rigid body of its own: a body would pin
the patch in world space, so patches built while the planet is turned would
appear where they'd be on the unturned planet.

From the game, **Esc → Create** discards the running world and rebuilds the
builder planet from the same settings, ready to edit and relaunch.
