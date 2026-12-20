# World Builder

The World Builder is where a planet is designed: one screen with land and
water side by side, shown in the breadcrumb as `Main Menu / Create`
(**Main Menu** goes back to the menu). Every change appears on the globe as
you make it.

## Panels

Each side has a **Land** card above a **Water** card. Shape is on the left,
surface on the right:

| Card | Left | Right |
|---|---|---|
| Land | Displacement (strength, mountain height, rift depth, shading), Plate Boundaries (seed, edge twist, boundary size, tilt, plate count, land ratio), Boundary Noise (seed, size, details, persistence, lacunarity), Erosion (strength, gully noise, detail, ridge and crease rounding) | Albedo (biome palette), Albedo Texture (noise), Normal, Roughness, Metallic (Single, 0 by default) |
| Water | Displacement (strength, wave noise, smooth or flat shading) | Normal, Material (color, roughness, transparency) |

A third card, **Level of Detail**, sits at the top right. It isn't part of a
world: one setting covers all of them, the game included, and it has its own
**Reset Detail** (see [The settings](planet-lod.md#the-settings)). Below it,
**Atmosphere** works the same way: the time of day, and the height, amount and
haze of the air (see [Atmosphere](atmosphere.md#the-settings)).

Each card is an accordion: click its heading to fold it away. Open cards
show in full; when a side's cards don't fit, that side scrolls as one.

Every seed field (Plate Seed, and each noise group's Random Seed) has a die
button beside it that rolls a new seed for that setting alone.

The bottom bar has **Save**, which stores the whole world, **Reset**, which
restores every land and water setting, and:

- **Hide Water** (water shows by default; the button then reads **Show Water**),
  to see the seabed.
- **Show Plates**, a debug toggle that colours the tectonic plates (the button then reads **Hide Plates**).

The top bar's wireframe button (next to the frame rate) draws the land's
and water's triangle edges in white, in any mode, to show the level of detail
(the player and shuttle stay shaded): small triangles near the camera, large
ones far away, and the skirts along patch seams.

The rightmost button is **Launch**. [Terrain Generation](terrain.md) explains
what each land control does.

## The same planet as the game

The builder shows the real planet: the same land and water quadtrees as the
game (see [Planet LOD](planet-lod.md)), built at startup so the first view is
already detailed. Startup begins on a black screen and shows each piece as soon
as it's ready: the skybox, the water, the land, then the menu.

- **The same level of detail rule.** Detail gets finer as you zoom in, to about
  5 m triangles at the closest zoom, enough to see erosion gullies.
- **No colliders,** since nothing walks on the planet yet. Launching keeps
  every patch (see [Launch and return](#launch-and-return)).

Hiding the water (**Hide Water**) stashes its patches, so showing it again
is instant.

## Smooth frames first

Edits never stall a frame. A change to land or water swaps in a new terrain
function and marks that layer's on-screen patches stale; they're rebuilt in
place within a few milliseconds per frame, so the old surface stays visible
until its replacement is ready. While a slider is dragged, a layer is
resampled at most every 250 ms: each resample throws away the patches still
being built for the previous one, so resampling on every frame of a drag
would keep the surface from ever updating, which was most visible with
erosion, whose patches take 3–4× as long to build. An albedo noise change first regenerates the
albedo texture on a worker (without workers, a few rows per frame), then swaps
the land over.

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
2. **The camera moves straight in** (1.5 s) to the spawn view, 300 m above
   the shuttle, looking down through it, so the shuttle stays at the centre of
   the screen.
3. **Choose the spawn point.** A hint at the top of the screen says what to
   do. The camera holds still while dragging turns the
   planet itself like a trackball: the ground under the shuttle follows the
   cursor. Two-finger scrolling turns it too; Cmd + scroll (Ctrl + scroll off
   macOS) or a pinch zooms, from 40 m above the shuttle out to 10 km up, half
   the builder's farthest height. Press
   **↵ Enter** or **Confirm Spawn Point** to land there. The button is there
   because the mouse isn't captured by the player controls yet; confirming
   captures it.
4. **The shuttle lands** on the chosen spot, at rest, and the player steps
   out on foot beside it, facing it. **The camera moves in** to the gameplay
   camera behind the player, and the game runs straight away: the buttons
   come back. Walk up to the shuttle and press `F` to fly it (see
   [Movement](movement.md)).

The planet really turns (the sky and sun stay put): every land and water patch
hangs under one scene node rotated about the planet's centre, and the game
converts positions into the planet's frame for detail and ground height.
Colliders are moved to the final orientation when the spawn point is
confirmed. A patch's collider has no rigid body of its own: a body would pin
the patch in world space, so patches built while the planet is turned would
appear where they'd be on the unturned planet.

From the game, **Esc → Create** discards the running world and rebuilds the
builder planet from the same settings, ready to edit and relaunch.
