# World Builder

The World Builder is where a planet is designed, shown in the breadcrumb as `Main Menu / Create`
(**Main Menu** goes back to the menu). Every change appears on the globe as
you make it.

## Tabs

The buttons at the top of the screen choose what to look at and set. Each tab has
its own cards on the left and right:

| Tab | Left | Right |
|---|---|---|
| **Planet** | Land: Displacement (strength, mountain height, rift depth, shading), Plate Boundaries (plates, edge twist, boundary size, tilt, land ratio), Mountains & Rifts (ridges and rifts, roughness, warp, rift terraces). Water: Displacement (strength, waves, shore fade, smooth or flat shading) | Land: Normal, Roughness, Metallic (Single, 0 by default). Water: Normal, Material (color, roughness, transparency) |
| **LOD** | — | Level of Detail: Spread, Triangle Size (see [The settings](planet-lod.md#the-settings)) |
| **Atmosphere** | Sun and Moon: time of day, day length, the moon's phase. Clouds: cover, density | Air: height, amount, haze, sunset color (see [The settings](atmosphere.md#the-settings)). Cloud Look: weather size, height, thickness, wind speed, swirl (see [The settings](clouds.md#the-settings)) |
| **Biomes** | Climate: Temperature (sun strength, axial tilt, how much colder peaks are, when the sea freezes), Rain and Snow by latitude, Variation from place to place (see [Climate](climate.md)) | Biomes by Climate (the temperature and rain each is at home in, color), Biomes by Shape (where each begins, color, drainage), Biome Borders (wander, blend, noise), Albedo Texture (noise) |
| **Moon** | — | — |

Planet and Biomes settings are part of the world and saved with it. LOD
and Atmosphere settings (the clouds' included) cover all worlds, the game included, and are remembered by
themselves.

The **LOD** tab opens with the wireframe on, the clouds hidden and the biomes on
the ground, so you see the triangles you're changing. It has its own switches
for these: leaving the tab leaves them as they were everywhere else. Only **Moon** moves the camera.

### Noise settings

Each noise's settings fold away together, closed at first: a row names what
the noise makes and what kind of noise it is, and opens to its controls. What
isn't a noise setting (strengths, heights, colors) stays outside them.

| Card | Group | Kind | Controls |
|---|---|---|---|
| Land: Plate Boundaries | Plates | Spherical Voronoi | plate seed, plates |
| Land: Plate Boundaries | Edge Twist | Domain warp · SuperSimplex fBm | edge twist |
| Land: Mountains & Rifts | Ridges & Rifts | Ridged Multifractal + Billow · OpenSimplex | seed, size, details, persistence, lacunarity, contrast, sharpness |
| Land: Mountains & Rifts | Roughness | fBm · OpenSimplex | roughness |
| Land: Mountains & Rifts | Warp | Domain warp · SuperSimplex fBm | warp |
| Water: Displacement | Waves | fBm · OpenSimplex | seed, size, details, persistence, lacunarity |
| Land and Water: Normal | Bump Noise | Gradient fBm (Perlin) · per pixel | seed, size, details, persistence, lacunarity |
| Climate: Variation | Variation Noise | fBm · OpenSimplex | seed, size, details, persistence, lacunarity |
| Biomes: Biome Borders | Border Noise | fBm · OpenSimplex | seed, size, details, persistence, lacunarity |
| Biomes: Albedo Texture | Albedo Noise | fBm · OpenSimplex | seed, size, details, persistence, lacunarity |
| Cloud Look: Shape | Weather | Gradient fBm (Perlin), swirled · per texel | weather size, swirl |

One noise makes both the mountains and the rifts: its ridged multifractal sum
raises the mountains and its billow sum cuts the rifts (see
[Terrain](terrain.md)), so they share one group. Roughness and warp take their
seeds from it.

The globe is shown north up: its poles, the icy ends of the climate, are at the top and
bottom, and dragging up or down stops at them.

Each card is an accordion: click its heading to fold it away. Open cards
show in full; when a side's cards don't fit, that side scrolls as one.

Every seed field (Plate Seed, and each noise group's Random Seed) has a die
button beside it that rolls a new seed for that setting alone.

On the left of the bottom bar are **Save**, which stores the whole world, and
**Reset**, which restores the settings on the open tab and no others. In the
middle, on every tab but Moon, are two groups:

- **Hide Land**, **Hide Water** and **Hide Clouds**, toggles that stay
  pressed, and read **Show Land**, **Show Water** and **Show Clouds**, while
  their layer is hidden: the land to see the sea and its waves alone (its
  grass goes with it), the water to see the seabed, the clouds to see the
  ground under them. They're for building only: the game always has its
  land, water and clouds.
- The ground view: **Biomes** (the usual colors), **Plates** (the tectonic
  plates, see [Terrain](terrain.md#plate-debug-view)), **Temperature** (of the
  air at the ground's own height), **Rain** (rain and snow a year) or
  **Clouds** (the share of the time it's usually cloudy). The last three are
  what the [biomes](climate.md) and the [clouds](clouds.md) both come from.
  A key at the top explains the plates' colors or gives a map's values. While
  a climate map is up, the water and the clouds are hidden so the whole globe
  shows it, seabed included. The workers repaint the land when you switch.

The top bar's wireframe button (next to the frame rate) draws the land's
and water's triangle edges in white, in any mode, to show the level of detail
(the player and shuttle stay shaded): small triangles near the camera, large
ones far away, and the skirts along patch seams. The button beside it shows
[ambient occlusion](rendering.md#ambient-occlusion-view) alone, in gray, on
the land and water only. Neither hides the clouds.

The rightmost button is **Launch**. [Terrain Generation](terrain.md) explains
what each land control does.

## The moon

On the **Moon** tab the camera flies to the [moon](atmosphere.md#the-moon) in 4 to 8 seconds, and you can
drag and zoom around it as around the planet. The moon has no settings, so every
card and button hides until you're back. Any other tab flies back to the view you left.

The flight (`TargetFlight`) first turns the camera to where it's going, once. From
then on it looks there all the way, both going and coming back. The camera swings around
the planet until it's on the moon's side of it, crosses over, and swings around the
moon into place. So it never passes through either, even when the moon is behind the
planet. Every turn is a quaternion rotation, eased in and out, and the distance changes
evenly on a log scale: fast in between, slow near both. Clicking
another tab midway turns it back.

The view is from between the side that faces the planet and the sunlit one, so
at least half of the moon is lit in any phase.

## The same planet as the game

The builder shows the real planet: the same land and water quadtrees as the
game (see [Planet LOD](planet-lod.md)), built at startup so the first view is
already detailed. Startup begins on a black screen and shows each piece as soon
as it's ready: **Loading Skybox**, **Loading Water**, **Loading Terrain**,
**Loading Clouds** (until the climate's usual clouds are painted, 8 s at most)
and **Loading Moon**.

Meanwhile the camera looks at the planet from behind, against the sun: a dark
disc with a glowing rim. Once everything is in, it turns round to the
builder's view in 2 seconds, at the same distance. The first second is the
turn alone; over the second, the menu and top bar fade in. Detail is built for
where the camera ends up, not where it starts.

- **Zoom.** From 96 km up (2.5 times the radius from the centre) down to as close as the
  spawn view comes: 25 m over where the shuttle hovers there, which is just
  over the highest mountains the Strength allows (about 350 m up at the
  default Strength). So both views get as close as the camera behind the
  shuttle in the game, and a higher Strength keeps them higher. Each step
  scales the height above the sea, so the steps get smaller near the ground.
- **The same level of detail rule.** Detail gets finer as you zoom in, down to
  the triangles you'd see from the shuttle at the closest zoom.
- **No colliders,** since nothing walks on the planet yet. Launching keeps
  every patch (see [Launch and return](#launch-and-return)).

Hiding the land or the water (**Hide Land**, **Hide Water**) stashes its
patches, so showing it again is instant.

## Smooth frames first

Edits never stall a frame. A change to land or water swaps in a new terrain
function and marks that layer's on-screen patches stale; they're rebuilt in
place within a few milliseconds per frame, so the old surface stays visible
until its replacement is ready. While a slider is dragged, a layer is
resampled at most every 250 ms: each resample throws away the patches still
being built for the previous one, so resampling on every frame of a drag
would keep the surface from ever updating. An albedo noise change first regenerates the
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
2. **The camera moves straight in** (1.5 s) to the spawn view, 200 m above
   the shuttle, looking down through it, so the shuttle stays at the centre of
   the screen.
3. **Choose the spawn point.** A hint at the top of the screen says what to
   do. The planet stands still in its sunlight and the camera orbits it, with
   the shuttle following in the middle of the screen. Unlike in the builder it
   goes over the poles too, and upside down, in any direction. So
   you can fly around to the night side and land in the dark. Cmd + scroll
   (Ctrl + scroll off macOS) or a pinch zooms, from 25 m above the shuttle
   (as close as the builder, and as the game's camera on the shuttle) out to
   19 km up, well inside the builder's farthest, 96 km. The shuttle stays
   where it hovers. Press **↵ Enter** or **Confirm Spawn Point** to land
   there, or **Esc** or **Back to World Builder** to go back to the builder,
   at the same view, to change the world. The buttons are there because the
   mouse isn't captured by the player controls yet; confirming captures it.
4. **The shuttle lands** on the chosen spot, at rest, and the player steps
   out on foot beside it, facing it. **The camera moves in** to the gameplay
   camera behind the player, and the game runs straight away: the buttons
   come back. Walk up to the shuttle and press `F` to fly it (see
   [Movement](movement.md)).

Positions are only precise near the [world's
origin](architecture.md#the-planet-sits-below-the-origin), just above the
planet's top. So when the spawn point is confirmed, the whole world is turned
about the planet's centre, once, to bring that point there: the planet, the sun, the moon, the
stars, the shuttle and the camera. They all turn alike, so nothing moves on
screen and the time of day stays what it was. Every land and water patch
hangs under one scene node that holds this turn, and the game converts positions
into the planet's frame for detail, ground height and local time.
A patch's collider has no rigid body of its own: a body would pin
the patch in world space, so patches built after the turn would
appear where they'd be on the unturned planet.

From the game, **Esc → Create** discards the running world and rebuilds the
builder planet from the same settings, ready to edit and relaunch.
