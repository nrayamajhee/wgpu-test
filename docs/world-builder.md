# World Builder

The World Builder ([`WorldGeneratorUI`](api/wgpu_test/ui/world_generator/struct.WorldGeneratorUI.html))
is where you design a planet, shown in the breadcrumb as `Main Menu / Create`
(**Main Menu** returns to the menu). Every slider or toggle updates the live
globe as you work.

```mermaid
flowchart TD
    Globe["Planet Globe (Terrain, Ocean, Biomes, Atmosphere)"] <--> Moon["Moon (4-8 s flight)"]
    Globe <--> Garden["Vegetation (grass plots)"]
    Globe <--> Shuttle["Shuttle (50 m behind)"]
    Shuttle <--> Vehicle["Vehicle (8.5 m behind)"]
    Vehicle <--> Player["Player (3.5 m, in profile)"]
    Shuttle <--> Player
    Globe -- "Launch (Enter)" --> Spawn["Spawn Select (place the runway, then Hangar, Runway or Orbit)"]
    Spawn -- "Back (Esc)" --> Globe
    Spawn -- "Spawn (1.5 s flight)" --> Playing["Playing (quadtree + physics)"]
```

## Tabs

The top row of tabs picks what to look at: **Planet**, **Moon**, **Shuttle**,
**Vehicle** or **Player**. Under **Planet**, a second row picks what of it to
edit. The world's settings save with it, while **Atmosphere** applies to all worlds
(saved games keep their own [time of day and air height](#saving-games)). How finely the land,
grass, shadows and clouds are drawn is in [**Settings**](#settings).

| Tab | Left panel | Right panel |
|---|---|---|
| **Terrain** | Land: Source (generated or the [Real Earth](real-earth.md), with its own exaggeration, fine detail and shading in place of the rest). Shape: Displacement (strength, mountain height, rift depth, shading), Plate Boundaries (seed, count, edge twist, boundary size, tilt, land ratio), Mountains & Rifts (ridges/rifts, roughness, warp, rift terraces, ocean hills) | Surface: Normal, Roughness |
| **Ocean** | Shape: Displacement (strength, waves, shore fade, smooth/flat shading) | Surface: Normal, Material (color, roughness, Alpha) |
| **Biomes** | Climate: Temperature (sun strength, axial tilt, peak lapse rate, sea-freeze point), Rain and Snow by latitude, Variation (see [Climate](climate.md)) | Ground: Biomes by Climate (target temperature/rain, color), Biomes by Shape (start threshold, color, drainage), Biome Borders (wander, blend, noise), Albedo Texture (Enabled, noise, Lighten/Darken) |
| **Atmosphere** | Sky: Sun (time of day, day length), Moon (phase, moonlight), Stars (starlight), Clouds (cover, density) | Air and Weather: Air (Height, Air), Air Color (Haze, Sunset Color; [The settings](atmosphere.md#the-settings)), Cloud Shape (weather size, swirl, height, thickness), Wind ([The settings](clouds.md#the-settings)) |
| **Vegetation** | Grass: Blades (height, unevenness), Patches (bare patches, patch size) | Where It Grows: Thickness in each biome |

Each side has one panel, whose groups fold. The button in its corner, or `T` for the
left and `N` for the right one, slides it off the page and leaves only the button, to
bring it back. Saved worlds are at the foot of the left panel.

### Vegetation

![Grass plots by biome and distance](diagrams/wb-grass-plots.svg)

The **Vegetation** tab flies to a garden, seen from above: square tiles of ground, a
column for each biome, in its color, with its grass on them. Each tile is drawn the way grass is
from one distance, however near you are: from 10 m (full clumps), 60 m (simple
ones) and 150 m (fewer and wider, see [Grass](grass.md)). The clumps are the
same ones in all three, so you can compare them. It follows the **Grass** setting:
with less **Reach** than that, the far tiles are bare, as they'd be in the game.

The small buttons at the bottom pick one biome, or **All**. One biome gets a square
25 m wide, room enough for the widest patches, with its three tiles in a row below.
Look there while you set **Bare Patches** (the share of the ground with no grass) and
**Patch Size** (how wide the patches usually are): the patches stay where they are and
grow or shrink. The square is grown as from 10 m, and the tiles are its middle 5 m.

Changes show there at once, and on the planet when the slider rests.

The globe stays north-up with icy poles at top and bottom, and vertical
dragging stops at the poles. Every seed field has a die button to roll a fresh seed.

<div class="shots">
<figure><a href="screenshots/02-builder-planet.png"><img src="screenshots/02-builder-planet.png" alt="World Builder with land settings around the globe" loading="lazy"></a><figcaption>Editing the planet: every slider updates the globe in the middle.</figcaption></figure>
</div>

### Noise settings

Noise parameters fold inside cards of their own (closed by default) labeled by
purpose and algorithm, keeping non-noise sliders like heights and colors
outside.

| Tab: group | Noise | Kind | Controls |
|---|---|---|---|
| Terrain: Mountains & Rifts | Ridges & Rifts | Ridged Multifractal · OpenSimplex | seed, size, details, persistence, lacunarity, contrast, sharpness |
| Terrain: Mountains & Rifts | Roughness | fBm · OpenSimplex | roughness |
| Terrain: Mountains & Rifts | Warp | Domain warp · SuperSimplex fBm | warp |
| Terrain: Mountains & Rifts | Ocean Hills | Billow · OpenSimplex | size, height |
| Ocean: Displacement | Waves | fBm · OpenSimplex | seed, size, details, persistence, lacunarity |
| Terrain and Ocean: Normal | Bump Noise | Gradient fBm (Perlin) · per pixel | seed, size, details, persistence, lacunarity |
| Biomes: Variation | Variation Noise | fBm · OpenSimplex | seed, size, details, persistence, lacunarity |
| Biomes: Biome Borders | Border Noise | fBm · OpenSimplex | seed, size, details, persistence, lacunarity |
| Biomes: Albedo Texture | Albedo Noise | fBm · OpenSimplex | seed, size, details, persistence, lacunarity |
| Atmosphere: Cloud Shape | Weather | Gradient fBm (Perlin), swirled · per texel | weather size, swirl |

The noise raises mountains; rifts and trenches take their shape from the plate
boundaries instead. Roughness and warp derive their seeds from this noise and
work on both: they roughen and bend ridges, and make rifts ragged and winding.
**Rift Terraces** sets how many ledges run along each wall of a rift on land
(0–8, 0 = smooth slopes); the rift stays as deep with any number (see
[Terrain](terrain.md#rifts-and-trenches)).

**Ocean Hills** are the long, low hills on the ocean floor, which run along the
nearest [mid-ocean ridge](terrain.md#the-ocean-floor). **Size** is the distance from
one to the next, and **Height** 0 leaves the floor smooth. Hide the water to see
them, or pick the **Plates** view, which shades the ocean by depth.

### Top-bar debug & view toggles

Beside the live FPS counter, five global buttons work in every mode and hide
only while a world is launching:

| Control | What it shows | Notes |
|---|---|---|
| **FPS** | Live frame rate readout | Always shown to the left of the toggle buttons |
| **Wireframe** | White triangle edges on everything (on land: detail gradient + patch-seam skirts) | Clouds stay visible |
| **Ambient Occlusion** | Grayscale [ambient occlusion](rendering.md#ambient-occlusion-view) on all meshes | Water and grass render white so shade beneath shows through; clouds stay visible |
| **Grass Level of Detail** | Colors grass clumps by LOD tier with a top key: red full, blue simple (distances follow active Grass settings; ≤ 50 m and ≤ 250 m on High) | See [Grass](grass.md#level-of-detail-view) |
| **Collision Shapes** | Edges of the physics shapes: player/car/shuttle in orange, terrain/airfield in green ([details](rendering.md#collision-view)) | Empty over the globe (no colliders); shows in **Player**, **Vehicle**, and **Shuttle** tabs |
| **Fullscreen** | Toggles browser fullscreen mode | — |

### Bottom bar & Ground View modes

On the planet's tabs, the bottom bar groups persistence, diagnostic Ground View
modes, and launch. Three small buttons over it hide and show the layers, on every
tab: they're blue while shown. On **Moon**, **Shuttle**, **Vehicle**, and
**Player**, the rest of the bar hides until you return, and each craft has only a small panel of its own
(**Animations** on Player, **Shuttle** on Shuttle, **Car** on Vehicle).

| Control / Mode | Group | Behavior |
|---|---|---|
| **Save** | Persistence (left) | Saves the entire world under the current name |
| **Reset** | Persistence (left) | Restores defaults on the currently open tab only |
| **Land** | Layer buttons (builder-only) | Hides the land (and grass) so you see the sea and waves alone; restoring is instant |
| **Water** | Layer buttons (builder-only) | Hides the water to inspect the seabed; gameplay always shows all layers |
| **Clouds** | Layer buttons (builder-only) | Hides volumetric clouds to inspect the surface beneath |
| **Biomes** | Ground View | Standard surface biome colors |
| **Plates** | Ground View | Tectonic plates with a top color key ([Terrain](terrain.md#plate-debug-view)); not on the real Earth |
| **Temperature** | Ground View | Air temperature at ground altitude; feeds [biomes](climate.md) and [clouds](clouds.md) |
| **Rain** | Ground View | Annual rain and snow; feeds biomes and clouds |
| **Clouds** | Ground View | Typical cloud-cover fraction; feeds biomes and clouds |
| **Launch** (`Enter`) | Launch (right) | Starts the planet (disabled while editing a field) |

Switching to **Temperature**, **Rain**, or **Clouds** hides water and clouds so
the entire globe (seabed included) displays the map, shows a top legend, and
triggers workers to repaint the land.

## The moon

Selecting **Moon** flies the camera to the [`Moon`](api/wgpu_test/world/moon/struct.Moon.html)
([atmosphere](atmosphere.md#the-moon)) over 4–8 seconds, positioning it between
the planet-facing and sunlit hemispheres so at least half is illuminated in any
phase. You can orbit and zoom freely around it; returning to **Planet**
flies back to your previous planet view.

## The shuttle, the car and the player

![Showcase camera flights and zoom ladder](diagrams/wb-camera-flights.svg)

**Shuttle**, **Vehicle**, and **Player** preview each model one at a time,
hovering motionless at the default spawn point above the highest mountains—no
physics runs in the builder. Switching tabs swaps one for the other in the same
place and zooms to fit. Each loads on first visit and stays cached, and
launching from any showcase tab still spawns below the prior planet view.

| Tab | Target & default framing | Zoom range & orbit rules | Overlay / visibility | Camera flight behavior |
|---|---|---|---|---|
| **Planet Globe** (`Planet`) | Whole globe or surface spot | 96 km (2.5× radius) down to 180 m above hover height (~510 m ASL at default Strength); height-scaled steps; north-up drag stops at poles | Full builder overlay visible | Smooth orbit/zoom; returning from Moon flies back to saved view |
| **Moon** | Moon surface, between planet-facing and sunlit sides | Free orbit and zoom around moon | Builder overlay hidden | 4–8 s inter-body flight; switching directly to Shuttle/Vehicle/Player arcs through Planet Globe without stopping |
| **Shuttle** | Behind shuttle, 15° above, 50 m away | Orbit around local ground-up axis (like chase camera); free zoom | Only the **Shuttle** panel | From Planet Globe, swings behind shuttle while zooming in; from Vehicle or Player, zooms out and swaps at ~28 m once clear of the hull |
| **Vehicle** | Behind the car, 15° above, 8.5 m away | Same as Player | Only the **Car** panel (used in gameplay too) | Swaps immediately, then zooms, keeping the orbit angle from the Shuttle |
| **Player** | In profile, level with the middle of the body, 3.5 m away | Same ground-up orbit | Only the **Animations** panel | Swaps immediately, then turns to the side |

Every tab switch is a single continuous flight, and clicking another tab
mid-flight redirects immediately. Inter-body flights (Planet ↔ Moon) swing clear
of both spheres with eased quaternion turns and log-scale distance so the
camera never clips either body, even when the moon lies behind the planet.

<div class="shots grid">
<figure><a href="screenshots/11-shuttle-showcase.png"><img src="screenshots/11-shuttle-showcase.png" alt="Shuttle tab showing the shuttle hovering above land" loading="lazy"></a><figcaption>Shuttle: hovering at the default spawn point.</figcaption></figure>
<figure><a href="screenshots/12-player-showcase.png"><img src="screenshots/12-player-showcase.png" alt="Player tab showing the player above land" loading="lazy"></a><figcaption>Player: the same spot, with the shuttle hidden.</figcaption></figure>
</div>

## The same planet as the game

![Startup loading stages and 2-second opening sweep](diagrams/wb-startup-sequence.svg)

The builder's [`PlanetPreview`](api/wgpu_test/world/planet/struct.PlanetPreview.html)
renders the exact land and water quadtrees and LOD rule used in gameplay (see
[Planet LOD](planet-lod.md)), just without colliders—every patch is preserved
on launch. Startup begins on a black screen and reveals pieces as they finish:
**Initializing WebGPU Renderer**, **Loading Skybox**, **Loading Water**,
**Loading Terrain**, **Loading Clouds** (up to 8 s for climate clouds), and
**Loading Moon**.

During loading, the camera sits behind the backlit planet (a dark disc with a
glowing rim) while detail builds for the destination angle. Once ready, an
opening sweep turns to the builder view over 2 seconds: 1 second for the turn
alone, then 1 second fading in the menu and top bar.

Because the builder's closest zoom (180 m above hover altitude, ~330 m at
default Strength) matches the farthest chase-camera zoom behind the shuttle in
gameplay, launching or opening showcase tabs always flies inward without
pulling back first.

## Smooth frames first

![250 ms slider throttle and in-place patch rebuild timeline](diagrams/wb-slider-throttle.svg)

Edits never stall a frame. Changing land or water swaps in a new sampler and
marks visible patches stale; workers rebuild them in place within a few
milliseconds per frame while the previous surface stays on screen. While
dragging a slider, resampling throttles to at most once every 250 ms so
in-flight patch builds finish instead of being discarded every frame. Changing
albedo noise regenerates the albedo texture on a worker first (or a few rows
per frame without workers) before swapping the land over.

## Saving worlds

```mermaid
flowchart TD
    WB["World Builder edits (land, water, climate)"] -- "Save / Launch auto-save" --> SW["Saved Worlds (named presets in localStorage)"]
    SW -- "Launch → Play → Save" --> SG["Saved Games (world snapshot + spawn turn + airfield, craft & player state + Settings)"]
    SG -- "Main Menu: Load" --> Play["Resume exact play session (skips Spawn Select)"]
    SG -- "Main Menu: Edit" --> WB
    Set["Browser Settings (Atmosphere, car paint)"] -. "Global across all worlds & games" .-> Play
    Set -. "Global" .-> WB
```

Worlds (land, water, and climate settings) are stored by name in browser local
storage and listed at the foot of the builder's left panel (**Load** and **⋮ → Delete**,
which asks first). The most recently launched world appears behind the main
menu (or defaults when none exists).

- **Save** pre-fills the current world's name so saving again updates it in
  place.
- **Launch** auto-saves: exact matches reuse the existing saved world, while
  edits to a named world save as a new entry so launching never silently
  overwrites one.

## Saving games

Saved games live separately from worlds in browser local storage via
[`GameSaves`](api/wgpu_test/ui/game_saves/struct.GameSaves.html) (default names
like `game-3f9a1c0b`). Each [`GameSave`](api/wgpu_test/game/save/struct.GameSave.html)
snapshots the world's settings and name (so editing or deleting the world later
never breaks the save), the planet's spawn rotation, the airfield site and
hangar door state, the shuttle's pose, velocity, fuel, throttle, gear, and
attitude hold, the car's state, paint, charge, and drive setup, plus the
player's on-foot pose or which craft they occupy, camera view, and first-person
state.

A save also keeps the game's [settings](#settings) and the flight panel's
throttle mode, path, airfield marker, orbit note, and guide, its time of
day and moon phase, and the height of its air, so each game goes on at its own
hour and an orbit stays above the air it was flown in. New games, and saves from
before this, start at the time set on the **Atmosphere** tab; such saves also take
the air height set there, or 4 km (the first default) if that's still the default.
Reloading the page starts from defaults. Games launched from the builder remain
unsaved until you save them; when no game is running, the main menu lists saved
games newest first with their world name and timestamp.

<div class="shots grid">
<figure><a href="screenshots/43-game-saved.png"><img src="screenshots/43-game-saved.png" alt="Save Game page with a Saved as message" loading="lazy"></a><figcaption>Saving from the pause menu; the running game is marked Current.</figcaption></figure>
<figure><a href="screenshots/46-main-menu-saved-games.png"><img src="screenshots/46-main-menu-saved-games.png" alt="Main menu listing one saved game with a Load button" loading="lazy"></a><figcaption>The saved game listed on the main menu.</figcaption></figure>
</div>

### Menu & pause shortcuts

| Context / Action | Behavior |
|---|---|
| **`P` (playing / paused)** | Pauses and releases the mouse; while paused on any page, resumes and re-captures the mouse in one press (keeps fullscreen) |
| **`Esc` (playing)** | Pauses (browser consumes `Esc` to exit pointer lock or fullscreen, both triggering pause; tab/window switches pause too) |
| **`Esc` (paused)** | Steps back from Save/Load/Settings to Pause menu; on Pause menu closes to **Click to play** (`Esc` reopens menu). In fullscreen, the first `Esc` exits fullscreen unseen by the page, requiring a second press |
| **`Esc` (main menu / overlays)** | Backs out of **Settings** on the main menu; closes dialogs, **⋮** menus, and name cards with no other effect |
| **Chrome pointer cooldown** | Chrome blocks pointer capture for ~1.5 s after `Esc`; resuming early shows a **Click to play in 0.8 s** countdown (Firefox never counts down) |
| **Pause Menu** (`Pause / …`) | **Resume**, **Save** (overwrites **Current** immediately, asks for others; **New** opens an inline `game-…` card with `Enter`/Save and `Esc`/✕; shows **Saved as** toast for 2.5 s), **Load** (confirms before discarding unsaved state), **Settings**, **Main Menu** (confirms); clicking **Pause** in the breadcrumb also goes back |
| **Main Menu** | **Create**, **Settings**, and saved game list: **Load** skips Spawn Select and flies straight to the saved session; **⋮ → Edit** opens the game's world in the builder without touching the game; **⋮ → Delete** confirms and deletes only the game, leaving its world intact |

## Settings

**Settings** (`Main Menu / Settings`, or `Pause / Settings` in a game) are
kept in each saved game, not in the browser. While open, the paused game
renders live and clear behind it so changes preview immediately. Go back with the
breadcrumb or `Esc`; `T` and `N` hide the left and right panel.

<div class="shots">
<figure><a href="screenshots/40-pause-menu.png"><img src="screenshots/40-pause-menu.png" alt="Pause menu over a blurred orbit view" loading="lazy"></a><figcaption>The pause menu; opening Settings clears the blur so changes preview live.</figcaption></figure>
</div>

![Full-frame camera lens and aspect-ratio crop](diagrams/wb-fov-lens.svg)

The left panel holds general settings; the right panel holds **Terrain**,
**Shadows**, **Grass**, and **Clouds**. Each has Low, Medium, High, and Custom
presets (and Off, but for the terrain), with its **Detail** sliders and number boxes underneath (editing
them switches the preset to **Custom**). Hover any value for its description.

| Setting | Default | What it does |
|---|---|---|
| **Field of View** | `84° · 20 mm` | Sets camera lens on a 35 mm full-frame (36 × 24 mm, 3:2) sensor from 10–100 mm (122°–20° horizontal on ≥ 3:2 windows). Wider windows keep horizontal FOV (`84° × 54°` at 20 mm on 16:9); narrower keep vertical. Builder/menu keep a fixed 72° vertical view. In-game `Cmd`/`Ctrl` + scroll or pinch adjusts lens ~14 % per step and displays a 1.5 s readout at bottom center (while customizing the car with `G`, it zooms the car instead). |
| **Units** | Imperial | Switches readings between mph / ft / mi / lb / °F / in and **Metric** (km/h / m / km / t / °C / mm). Lens mm, motor kW, and g stay metric. Display-only; does not affect worlds or saves. This book uses metric. |
| **Render Scale** | 1x | Pixels drawn per CSS pixel along each axis (`0.5x`–`2x`). Lower is faster; `2x` matches Retina sharpness at 4× pixel count. |
| **Anti-Aliasing** | MSAA 4x | Smooth [edges](rendering.md#anti-aliasing), or Off (WebGPU offers 4x only). |
| **Ambient Occlusion** | On | [Contact shading](rendering.md#contact-shading) where surfaces meet. Off skips two compute passes and the pre-frame depth pass. |
| **Frosted Glass** | On | Panels and buttons blur what is behind them. Redoing that every frame is costly, so it can be turned off altogether, or under **Frosted Glass Detail** for **Buttons**, **Editor Panels**, **Menus**, **Flight & Car Panels**, and the **Paused Game**. Sections turned off are darker, to stay readable. **Flight & Car Panels** is off by default: the instruments are clear, and nothing else blurs either as you drive or fly. |
| **Terrain** | High | How [finely the land and sea are divided](planet-lod.md#the-settings): **Sharpness**, **Sharp Area**, **Falloff**, and **Subdivisions**. |
| **Shadows** | High | Sun and moon [cascaded shadow maps](rendering.md#shadows): **Maps**, **Resolution**, **Distance**, **Softness** (0 = sharp), and **Samples**. Off skips shadow passes; mountains and clouds still shade land. |
| **Grass** | High | [Grass](grass.md#quality) **Reach**, **Full Thickness**, **Full Detail**, **Widening**, and **Shadow Samples**. Biggest GPU saving in dense fields. |
| **Clouds** | High | [Cloud](clouds.md#quality) ray-march **Step Length**, **Most Steps**, and **Light Steps**. Off clears the sky and cloud shade. |

## Launch and return

![Launch handoff and whole-world spawn rotation](diagrams/wb-launch-and-rotation.svg)

Pressing **Launch** keeps the existing planet, hides the builder UI, and steps
through launch stages with status lines over the globe:

1. **Loading Player, Shuttle & Vehicle:** loads the player, spawns the shuttle
   along the camera-to-center line clear of the highest terrain allowed by
   Strength, and loads the car and airfield preview.
2. **Approach (1.5 s):** flies the camera straight in to 180 m above the
   shuttle, keeping it centered.
3. **Spawn Select:** a top prompt guides you while the planet stays fixed in
   sunlight and the shuttle tracks beneath the centered camera. Orbit goes
   freely over poles and upside down (so you can land on the night side), and
   `Cmd`/`Ctrl` + scroll or pinch zooms from 25 m above the shuttle out to
   19 km. It takes two steps:
   - **Place runway** (`Enter`) on [dry, level ground](airfield.md#where-it-fits-and-terrain-grading).
     Hold `R` to turn it clockwise, or `Shift` + `R` the other way.
   - Choose [where to start](airfield.md#where-to-start): **Hangar**, **Runway**,
     or **Orbit** (`Tab`), then **Spawn** (`Enter`), capturing the mouse.

   **Back** (`Esc`) steps back to runway placement, then back to the builder: the
   camera rises from where the shuttle hovers to where it was before launching.
4. **Handoff to gameplay:**
   - **Hangar:** player stands on foot facing the closed hangar door, shuttle
     and car beside them (`E` at the door opens it, `F` boards).
   - **Runway:** shuttle starts at the runway threshold with player aboard and
     car stowed.
   - **Orbit:** shuttle starts in circular orbit 250 m above the top of the air
     or highest mountains (16.25 km on default world, ~4,050 km/h, ~7.4 min lap),
     gear up, engines off, half fuel, player aboard, car stowed.

<div class="shots grid">
<figure><a href="screenshots/13-spawn-select-region.png"><img src="screenshots/13-spawn-select-region.png" alt="Spawn Select zoomed out over mountains, desert and coast" loading="lazy"></a><figcaption>Spawn Select zoomed out to choose a region.</figcaption></figure>
<figure><a href="screenshots/14-spawn-select.png"><img src="screenshots/14-spawn-select.png" alt="Spawn Select close above the shuttle" loading="lazy"></a><figcaption>Zoomed back in above the shuttle.</figcaption></figure>
</div>

Although positions are 64-bit everywhere (see
[Precision](architecture.md#precision-64-bits-in-the-world-32-on-the-gpu)),
play always begins at the north pole just below the world origin. Confirming a
spawn point (or loading a save) rotates the entire world—planet, sun, moon,
stars, airfield, craft, and camera—once around the planet's center so that spot
sits on top with no visual change and the same time of day. All patches hang
under one rotated scene node, and patch colliders have no rigid body of their
own so newly streamed patches align with the turned planet automatically.

From gameplay, **`P` → Main Menu** (after confirmation) discards the running
world and rebuilds the builder preview from the same settings behind the main
menu, where **Create** opens it for editing. Loading a saved game while playing
discards the running world the same way.
