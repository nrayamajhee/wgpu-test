# World Builder

The World Builder is where a planet is designed, shown in the breadcrumb as `Main Menu / Create`
(**Main Menu** goes back to the menu). Every change appears on the globe as
you make it.

## Tabs

The buttons at the top of the screen choose what to look at and set. Each tab has
its own cards on the left and right:

| Tab | Left | Right |
|---|---|---|
| **Planet** | Land: Displacement (strength, mountain height, rift depth, shading), Plate Boundaries (plate seed, plate count, edge twist, boundary size, tilt, land ratio), Mountains & Rifts (ridges and rifts, roughness, warp, rift terraces). Water: Displacement (strength, waves, shore fade, smooth or flat shading) | Land: Normal, Roughness. Water: Normal, Material (color, roughness, Alpha) |
| **LOD** | — | Level of Detail: Spread, Triangle Size (see [The settings](planet-lod.md#the-settings)) |
| **Atmosphere** | Sun and Moon: time of day, day length, the moon's phase. Clouds: cover, density | Air: Height, Air, Haze, Sunset Color (see [The settings](atmosphere.md#the-settings)). Cloud Look: weather size, height, thickness, wind speed, swirl (see [The settings](clouds.md#the-settings)) |
| **Biomes** | Climate: Temperature (sun strength, axial tilt, how much colder peaks are, when the sea freezes), Rain and Snow by latitude, Variation from place to place (see [Climate](climate.md)) | Biomes by Climate (the temperature and rain each is at home in, color), Biomes by Shape (where each begins, color, drainage), Biome Borders (wander, blend, noise), Albedo Texture (Enabled, noise, Lighten/Darken) |
| **Moon** | — | — |
| **Shuttle** | — | — |
| **Player** | — | — |

Planet and Biomes settings are part of the world and saved with it. LOD
and Atmosphere settings (the clouds' included) cover all worlds, the game included, and are remembered by
themselves.

The **LOD** tab opens with the wireframe on, the clouds hidden and the biomes on
the ground, so you see the triangles you're changing. It has its own switches
for these: leaving the tab leaves them as they were everywhere else. Only **Moon**, **Shuttle** and **Player** move the camera.

### Noise settings

Each noise's settings fold away together, closed at first: a row names what
the noise makes and what kind of noise it is, and opens to its controls. What
isn't a noise setting (strengths, heights, colors) stays outside them.

| Card | Group | Kind | Controls |
|---|---|---|---|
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

On the **Moon**, **Shuttle**, and **Player** tabs, the entire builder overlay
hides—including the cards, saved worlds, and the bottom bar (**Save**,
**Reset**, layer toggles, ground views, and **Launch**)—until you return to a
planet-settings tab. On all other tabs, the left of the bottom bar holds
**Save**, which stores the whole world, and **Reset**, which restores the
settings on the open tab and no others. In the middle are two groups:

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

To the right of the frame rate, the top bar holds four buttons that work in any
mode (and hide while a world is launching):

- **Wireframe** draws the land's and water's triangle edges in white to show the
  level of detail (the player, shuttle, and moon stay shaded): small triangles
  near the camera, large ones far away, and the skirts along patch seams.
- **Ambient Occlusion** shows [ambient occlusion](rendering.md#ambient-occlusion-view)
  alone, in gray, on every mesh (land, water, player, shuttle, moon, and grass;
  water and grass show white so shade beneath them shows through). Neither
  Wireframe nor Ambient Occlusion hides the clouds.
- **Grass Level of Detail** colors each grass clump by its LOD layer and shows a
  four-layer key at the top (red for full clumps to 50 m, blue for simple clumps
  to 100 m, yellow for crossed cards to 200 m, purple for single cards to 500 m;
  see [Grass](grass.md#level-of-detail-view)).
- **Fullscreen** toggles fullscreen mode for the browser window.

The rightmost button on the bottom bar is **Launch** (or `↵ Enter`, unless a name is being typed). [Terrain Generation](terrain.md) explains
what each land control does.

## The moon

On the **Moon** tab the camera flies to the [moon](atmosphere.md#the-moon) in 4 to 8 seconds, and you can
drag and zoom around it as around the planet. The moon has no settings, so the
builder overlay hides until you return to a planet-settings tab. Switching to
**Planet**, **LOD**, **Atmosphere**, or **Biomes** flies back to the planet
view you left; switching directly to **Shuttle** or **Player** passes through
that planet view without stopping and continues straight to the new target.

The view is from between the side that faces the planet and the sunlit one, so
at least half of the moon is lit in any phase.

## The shuttle and the player

The **Shuttle** and **Player** tabs show the shuttle, with the player inside
it, where it would hover if you launched from the view you left: the default
spawn point, above the highest mountains, turned as it would be. They hang
there, still: the builder runs no physics. The camera looks at them from
behind, 15° above, 35 m from the shuttle or 5 m from the player's head; once
it's by them, going from one to the other keeps the angle it's at. You can
drag and zoom around them, about the ground's up as the game's chase camera
does: dragging across turns around, and dragging up and down goes over. The
player always shows, inside the shuttle; on the Player tab the shuttle hides,
so the player can be seen. Going there it hides as the camera zooms in through
its hull, and going back to the Shuttle tab it shows once the camera has
zoomed out clear of it, about 28 m from its middle. Neither tab has settings, so
the builder overlay hides until you return.

Every change of tab is one continuous flight from where the camera is to where
it's going, without stopping on the way, and clicking another tab midway turns
it immediately toward the new target. Each view belongs to a body: the moon, or
the planet (the planet view, the shuttle, and the player).

- **Between bodies** (between the planet and the moon): the camera first turns
  to face where it's going—keeping the horizon level if it starts low over the
  ground—and looks there all the way across. It swings around the starting body
  until it's on the destination's side, crosses over, swings around the target
  body into place, and tips from the body's centre to the final view only in the
  last stretch. Every turn is a quaternion rotation eased in and out, and the
  distance changes evenly on a log scale (fast in between, slow near both ends),
  so the camera never passes through either body, even when the moon is behind
  the planet.
- **Between the moon and the shuttle or player:** the flight passes through the
  planet view without stopping—zooming out to it and flying on to the moon, or
  flying from the moon to it and zooming straight down.
- **By the same body:** the camera turns and zooms smoothly about what it's
  looking at, keeping that target centered on screen. The planet view looks
  straight down through the spawn spot, so going to the shuttle swings round
  behind it as it zooms in, and moving between the shuttle and the player only
  zooms.

The models load the first time either tab opens, and stay loaded for next
time. Launching from either tab spawns below the view you left, not the
close-up.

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

- **Zoom.** From 96 km up (2.5 times the radius from the centre) down to the
  spawn view's height: 180 m over where the shuttle would hover there, which
  is just over the highest mountains the Strength allows (about 330 m up at
  the default Strength, putting the closest builder camera about 510 m above
  sea level). That's as far as the camera behind the shuttle zooms
  out in the game, so launching, or going to the shuttle or the player, only
  ever flies in, never out first. A higher Strength keeps it higher. Each step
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

A world (land, water, and climate settings together) is saved under a name in the
browser's local storage:

- **Save** offers the current world's name, so saving again updates it.
- **Launching** saves automatically. If the settings exactly match a saved
  world, that world is reused. If you edited a named world, it's saved as a new
  world, so launching never silently overwrites one.

The builder's saves card lists them. Each row has **Load** and a **⋮** menu
with **Delete**, which asks first. The world launched most recently is shown
behind the main menu (the defaults when there is none).

Older world saves are upgraded when they load. Presets from earlier height and warp
formats are converted, and the last world launched under the old storage
scheme comes back as **Last World**.

## Saving games

Games are saved apart from worlds, under names like `game-3f9a1c0b`, in the
browser's local storage. A game save holds:

- a copy of its world's settings and the world's name, so the game loads as it
  was even after that world is edited or deleted;
- the planet's turn (the world is turned so the spawn point is on top);
- the shuttle's position, velocity and attitude, and its fuel, throttle, gear
  and attitude hold;
- whether the player is aboard, and if not, where they are and how they're
  moving.

With a game running, `P` pauses and lets the mouse go, and paused, from any
page of the menu, `P` (or **Resume**) resumes and captures the mouse again.
The menu has **Save**, **Load** and **Settings**, each opening a page with
**Back**. The title at the top reads **Pause / Save Game**, **Pause / Load
Game** or **Pause / Settings**; **Pause** goes back too.

`Esc` works too, as far as the browser lets it:

- **Playing,** `Esc` pauses. With the mouse captured, or in fullscreen, the
  browser keeps that key press for itself, to let the mouse go or to leave
  fullscreen. The game pauses whenever either happens (it can't be steered
  without the mouse), so `Esc` pauses either way. Switching to another tab or
  window pauses the same way.
- **Paused,** `Esc` goes back to the pause menu from **Save**, **Load** or
  **Settings**. On the pause menu it closes the menu and shows **Click to
  play**, the game still paused: a key other than `P` can't capture the mouse,
  so the click that captures it starts the game. `Esc` there opens the menu
  again.
- **In fullscreen,** the first `Esc` while paused leaves fullscreen and the
  page never sees it, so going back or resuming takes one more press. `P`
  always resumes in one press and keeps fullscreen.
- **On the main menu,** `Esc` goes back from **Settings** (saved games are
  listed directly on the main menu; only the pause menu has a separate **Load**
  page).
- **Dialogs, ⋮ menus and name cards:** `Esc` closes them and does nothing else.

Chrome refuses the mouse for about a second after you let it go with `Esc`.
Resuming (`P` or **Resume**) that soon, the game waits at **Click to play**,
counting down (**Click to play in 0.8 s**) to when a click can capture it;
clicks before then do nothing. Firefox doesn't refuse, so it never counts
down.

- **Save** lists the saved games. Each row saves over that game: the running
  game's own save (marked **Current**) at once, any other after asking. The
  running game then saves there. **New**, above the list, opens a card in its place offering a
  fresh `game-…` name (type any name instead); **Save** or `Enter` saves it,
  **Cancel** (✕) or `Esc` closes it. Each save shows **Saved as** and the name for 2.5 s, in a card
  at the top, as the spawn point prompt and the stall warning do.
- **Load** lists the saved games as the main menu does, without the **⋮** menu.
  Loading asks first, as anything not saved in the running game is lost.

**Settings**, in the main menu and the pause menu alike (titled **Pause /
Settings** there), holds what's about how the game looks
rather than the world, kept in the browser. While it's open the game behind
is drawn live and clear, though still paused, so each change shows at once:

| Setting | Default | What it does |
|---|---|---|
| Field of View | 84° · 20 mm | How much the game camera sees across the screen, in degrees, and the lens that sees that on a 35 mm (full-frame, 36 × 24 mm, 3:2) camera: 10–100 mm (122° to 20° across on a window 3:2 or wider). The screen is cropped from that frame: a window wider than 3:2 keeps its whole width (54.4° across at 35 mm, 32.3° top to bottom on 16:9), a narrower one its whole height (37.8°). 20 mm, the default, is a wide view with room around the player and the shuttle (84° across, 54° top to bottom on 16:9); 35 mm is a natural, slightly wide one, 50 mm about what the eye sees sharply. Shorter is wider, longer closer. The lens is what's kept, so resizing the window keeps the view as a camera's would. The World Builder and the menu's backdrop keep their own wide view (72° top to bottom), which frames the whole planet. In the game, `Shift` + scroll changes it too, about 14 % of the lens a wheel step (up is longer), and shows it at the bottom centre for 1.5 s (the path's key moves up meanwhile). |
| Shadows | On | Shadows cast by the sun, or the moon at night ([cascaded shadow maps](rendering.md)). Off, none are drawn, which saves their passes; mountains still shade the land and clouds the ground. |
| Grass | On | Grows [grass](grass.md) on the land. Off, none is scattered or drawn, which saves time on slower machines. |
| Ambient Occlusion | On | [Contact shading](rendering.md#contact-shading), the soft shade where things touch or nearly do. Off saves two compute passes and the depth pass ahead of the frame. |

A game launched from the builder has no save until it's saved. Without a game
running, the main menu lists the saved games, the latest first, with their
world and when they were saved.

**Load** shows the loading screen at once, launches the world and skips
choosing a place: the camera flies straight down to the player or the
shuttle, as saved, and the game runs (the click captures the pointer; if the
browser refuses, it lands paused). From the main menu without a game
running, each row also has a **⋮** menu:

- **Edit** opens the game's world in the World Builder, to change and launch
  as any world. It opens as the saved world it came from while that still has
  its settings, else unsaved: nothing is saved until you **Save**. The game
  itself is untouched.
- **Delete** asks first. Deleting a game leaves its world. Games are deleted
  only here.

## Launch and return

**Launch** plays the same planet. The builder UI and every button hide, and
short status lines show over the globe:

1. **Loading Player**, then **Loading Shuttle.** The shuttle is placed
   straight into the screen, on the line from the camera to the planet's
   centre, clear of the highest terrain the Strength allows.
2. **The camera moves straight in** (1.5 s) to the spawn view, 180 m above
   the shuttle, looking down through it, so the shuttle stays at the centre of
   the screen.
3. **Choose the spawn point.** A hint at the top of the screen says what to
   do. The planet stands still in its sunlight and the camera orbits it, with
   the shuttle following in the middle of the screen. Unlike in the builder it
   goes over the poles too, and upside down, in any direction. So
   you can fly around to the night side and land in the dark. Cmd + scroll
   (Ctrl + scroll off macOS) or a pinch zooms, from 25 m above the shuttle
   (as close as the game's camera on the shuttle; the builder stops at 180 m) out to
   19 km up, well inside the builder's farthest, 96 km. The shuttle stays
   where it hovers. Past **Back** and a divider, two buttons spawn there:
   **Spawn on Ground** (`↵ Enter`) and **Spawn in Orbit** (`⇧ Shift` +
   `↵ Enter`). **Back** (`Esc`) goes back to the builder,
   at the same view, to change the world. The buttons are there because the
   mouse isn't captured by the player controls yet; confirming captures it.
4. **On the ground**, the shuttle lands on the chosen spot, at rest, and the
   player steps out on foot beside it, facing it. **The camera moves in** to
   the gameplay camera behind the player, and the game runs straight away:
   the buttons come back. Walk up to the shuttle and press `F` to fly it (see
   [Movement](movement.md)).

   **In orbit**, the shuttle goes round over the chosen spot, 250 m above
   the lowest orbit: the top of the air (4 km by default) or the highest
   mountains, whichever is higher. On the
   default world that's 4.25 km, at about 4,400 km/h, a lap in about 5.8
   minutes. It flies level the way its nose pointed, gear up, engines off,
   the player aboard and flying it, and the camera moves in behind it. With
   nothing pressed it keeps going round.

Positions are 64-bit everywhere (see
[Precision](architecture.md#precision-64-bits-in-the-world-32-on-the-gpu)), so
the planet doesn't need to stay near the origin for accuracy. Still, play always
starts at the top of the planet, just under the world's origin: when the spawn
point is confirmed, the whole world is turned about the planet's centre, once,
to bring that point there—the planet, the sun, the moon, the stars, the shuttle
and the camera. They all turn alike, so nothing moves on screen and the time of
day stays what it was. Every land and water patch hangs under one scene node
that holds this turn, and the game converts positions into the planet's frame
for detail, ground height and local time. A patch's collider has no rigid body
of its own: a body would pin the patch in world space, so patches built after
the turn would appear where they'd be on the unturned planet.

From the game, **P → Main Menu** (after asking) discards the running world
and rebuilds the builder planet from the same settings behind the main menu;
**Create** there opens it to edit and relaunch. Loading a saved game while
playing discards the running world the same way.
