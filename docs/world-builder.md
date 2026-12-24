# World Builder

The World Builder ([`WorldGeneratorUI`](api/wgpu_test/ui/world_generator/struct.WorldGeneratorUI.html))
is where you design a planet, shown in the breadcrumb as `Main Menu / Create`
(**Main Menu** returns to the menu). Every slider or toggle updates the live
globe as you work.

```mermaid
flowchart TD
    Globe["Planet Globe (Planet, Biomes, LOD, Atmosphere)"] <--> Moon["Moon (4-8 s flight)"]
    Globe <--> Shuttle["Shuttle (50 m behind)"]
    Shuttle <--> Vehicle["Vehicle (8.5 m behind)"]
    Vehicle <--> Player["Player (5 m behind)"]
    Shuttle <--> Player
    Globe -- "Launch (Enter)" --> Spawn["Spawn Select (place the runway, then Hangar, Runway or Orbit)"]
    Spawn -- "Back (Esc)" --> Globe
    Spawn -- "Spawn (1.5 s flight)" --> Playing["Playing (quadtree + physics)"]
```

## Tabs

Eight top-bar tabs choose what to view and edit. **Planet** and **Biomes**
settings save with the world, while **LOD** and **Atmosphere** apply globally
across all worlds and gameplay.

| Tab | Left cards | Right cards |
|---|---|---|
| **Planet** | Land: Displacement (strength, mountain height, rift depth, shading), Plate Boundaries (seed, count, edge twist, boundary size, tilt, land ratio), Mountains & Rifts (ridges/rifts, roughness, warp, rift terraces). Water: Displacement (strength, waves, shore fade, smooth/flat shading) | Land: Normal, Roughness. Water: Normal, Material (color, roughness, Alpha) |
| **LOD** | — | Level of Detail: Spread, Triangle Size (see [The settings](planet-lod.md#the-settings)) |
| **Atmosphere** | Sun and Moon (time of day, day length, moon phase). Clouds (cover, density) | Air (Height, Air, Haze, Sunset Color; [The settings](atmosphere.md#the-settings)). Cloud Look (weather size, height, thickness, wind speed, swirl; [The settings](clouds.md#the-settings)) |
| **Biomes** | Climate: Temperature (sun strength, axial tilt, peak lapse rate, sea-freeze point), Rain & Snow by latitude, Variation (see [Climate](climate.md)) | Biomes by Climate (temperature/rain ranges, color), Biomes by Shape (start threshold, color, drainage), Biome Borders (wander, blend, noise), Albedo Texture (Enabled, noise, Lighten/Darken) |
| **Moon** | — | — |
| **Shuttle** | Shuttle: landing gear **Up** or **Down** | — |
| **Vehicle** | Car: five ready-made paints, or any color | — |
| **Player** | Animations | — |

The **LOD** tab automatically enables wireframe, hides clouds, and shows biomes
using tab-local switches that leave other tabs untouched. Only **Moon**,
**Shuttle**, **Vehicle**, and **Player** move the camera.

The globe stays north-up with icy poles at top and bottom, and vertical
dragging stops at the poles. Cards fold as accordions, each side scrolls as one
column, and every seed field has a die button to roll a fresh seed.

<div class="shots">
<figure><a href="screenshots/02-builder-planet.png"><img src="screenshots/02-builder-planet.png" alt="World Builder Planet tab with land settings around the globe" loading="lazy"></a><figcaption>The Planet tab: every slider updates the globe in the middle.</figcaption></figure>
</div>

### Noise settings

Noise parameters fold inside collapsible cards (closed by default) labeled by
purpose and algorithm, keeping non-noise sliders like heights and colors
outside.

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

One noise drives both mountains and rifts: its ridged multifractal sum raises
peaks while its billow sum carves rifts (see [Terrain](terrain.md)). Roughness
and warp derive their seeds from it.

### Top-bar debug & view toggles

Beside the live FPS counter, five global buttons work in every mode and hide
only while a world is launching:

| Control | What it shows | Notes |
|---|---|---|
| **FPS** | Live frame rate readout | Always shown to the left of the toggle buttons |
| **Wireframe** | White triangle edges on everything (on land: detail gradient + patch-seam skirts) | Clouds stay visible |
| **Ambient Occlusion** | Grayscale [ambient occlusion](rendering.md#ambient-occlusion-view) on all meshes | Water and grass render white so shade beneath shows through; clouds stay visible |
| **Grass Level of Detail** | Colors grass clumps by LOD tier with a top key: red full (≤ 50 m), blue simple (≤ 250 m) | See [Grass](grass.md#level-of-detail-view) |
| **Collision Shapes** | Edges of the physics shapes: player/car/shuttle in orange, terrain/airfield in green ([details](rendering.md#collision-view)) | Empty over the globe (no colliders); shows in **Player**, **Vehicle**, and **Shuttle** tabs |
| **Fullscreen** | Toggles browser fullscreen mode | — |

### Bottom bar & Ground View modes

On the four planet-settings tabs, the bottom bar groups persistence, layer
visibility, diagnostic Ground View modes, and launch. On **Moon**, **Shuttle**,
**Vehicle**, and **Player**, the builder overlay hides until you return—each
craft tab keeps only its own small card (**Animations** on Player, **Landing
Gear** on Shuttle, **Paint** on Vehicle). Hover any button for its full name.

| Control / Mode | Group | Behavior |
|---|---|---|
| **Save** | Persistence (left) | Saves the entire world under the current name |
| **Reset** | Persistence (left) | Restores defaults on the currently open tab only |
| **Hide / Show Land** | Layer toggles (builder-only) | Stashes land patches (and grass) so you see the sea and waves alone; restoring is instant |
| **Hide / Show Water** | Layer toggles (builder-only) | Stashes water patches to inspect the seabed; gameplay always shows all layers |
| **Hide / Show Clouds** | Layer toggles (builder-only) | Hides volumetric clouds to inspect the surface beneath |
| **Biomes** | Ground View | Standard surface biome colors |
| **Plates** | Ground View | Tectonic plates with a top color key ([Terrain](terrain.md#plate-debug-view)) |
| **Temperature** | Ground View | Air temperature at ground altitude; feeds [biomes](climate.md) and [clouds](clouds.md) |
| **Rain** | Ground View | Annual rain and snow; feeds biomes and clouds |
| **Clouds** | Ground View | Typical cloud-cover fraction; feeds biomes and clouds |
| **Launch** (`Enter`) | Launch (right) | Starts the planet (disabled while typing a name) |

Switching to **Temperature**, **Rain**, or **Clouds** hides water and clouds so
the entire globe (seabed included) displays the map, shows a top legend, and
triggers workers to repaint the land.

## The moon

Selecting **Moon** flies the camera to the [`Moon`](api/wgpu_test/world/moon/struct.Moon.html)
([atmosphere](atmosphere.md#the-moon)) over 4–8 seconds, positioning it between
the planet-facing and sunlit hemispheres so at least half is illuminated in any
phase. You can orbit and zoom freely around it; returning to a planet-settings
tab flies back to your previous planet view.

## The shuttle, the car and the player

![Showcase camera flights and zoom ladder](diagrams/wb-camera-flights.svg)

**Shuttle**, **Vehicle**, and **Player** preview each model one at a time,
hovering motionless at the default spawn point above the highest mountains—no
physics runs in the builder. Switching tabs swaps one for the other in the same
place and zooms to fit. Each loads on first visit and stays cached, and
launching from any showcase tab still spawns below the prior planet view.

| Tab | Target & default framing | Zoom range & orbit rules | Overlay / visibility | Camera flight behavior |
|---|---|---|---|---|
| **Planet Globe** (`Planet`, `LOD`, `Atmosphere`, `Biomes`) | Whole globe or surface spot | 96 km (2.5× radius) down to 180 m above hover height (~510 m ASL at default Strength); height-scaled steps; north-up drag stops at poles | Full builder overlay visible | Smooth orbit/zoom; returning from Moon flies back to saved view |
| **Moon** | Moon surface, between planet-facing and sunlit sides | Free orbit and zoom around moon | Builder overlay hidden | 4–8 s inter-body flight; switching directly to Shuttle/Vehicle/Player arcs through Planet Globe without stopping |
| **Shuttle** | Behind shuttle, 15° above, 50 m away | Orbit around local ground-up axis (like chase camera); free zoom | Only the **Shuttle** card | From Planet Globe, swings behind shuttle while zooming in; from Vehicle or Player, zooms out and swaps at ~28 m once clear of the hull |
| **Vehicle** | Behind the car, 15° above, 8.5 m away | Same as Player | Only the car's **Paint** card (used in gameplay too) | Swaps immediately, then zooms keeping orbit angle |
| **Player** | Behind player's head, 15° above, 5 m away | Same ground-up orbit | Only the **Animations** card | Same as Vehicle |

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
**Loading Skybox**, **Loading Water**, **Loading Terrain**, **Loading Clouds**
(up to 8 s for climate clouds), and **Loading Moon**.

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
    Set["Browser Settings (LOD, Atmosphere)"] -. "Global across all worlds & games" .-> Play
    Set -. "Global" .-> WB
```

Worlds (land, water, and climate settings) are stored by name in browser local
storage and listed in the builder's saves card (**Load** and **⋮ → Delete**,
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
never breaks the save), the planet's spawn rotation, the airfield site, the
shuttle's pose, velocity, fuel, throttle, gear, and attitude hold, the car's
state, paint, charge, and drive setup, plus whether the player is in either
craft or on foot.

A save also keeps the game's [settings](#settings) and the flight panel's
throttle mode, path, airfield marker, orbit note, and guide.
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
| **Chrome pointer cooldown** | Chrome blocks pointer capture for ~1 s after `Esc`; resuming early shows a **Click to play in 0.8 s** countdown (Firefox never counts down) |
| **Pause Menu** (`Pause / …`) | **Resume**, **Save** (overwrites **Current** immediately, asks for others; **New** opens an inline `game-…` card with `Enter`/Save and `Esc`/✕; shows **Saved as** toast for 2.5 s), **Load** (confirms before discarding unsaved state), **Settings**, **Main Menu** (confirms); clicking **Pause** in the breadcrumb also goes back |
| **Main Menu** | **Create**, **Settings**, and saved game list: **Load** skips Spawn Select and flies straight to the saved session; **⋮ → Edit** opens the game's world in the builder without touching the game; **⋮ → Delete** confirms and deletes only the game, leaving its world intact |

## Settings

**Settings** (accessible from both the main menu and `Pause / Settings`) are
kept in each saved game, not in the browser. While open, the paused game
renders live and clear behind it so changes preview immediately.

<div class="shots">
<figure><a href="screenshots/40-pause-menu.png"><img src="screenshots/40-pause-menu.png" alt="Pause menu over a blurred orbit view" loading="lazy"></a><figcaption>The pause menu; opening Settings clears the blur so changes preview live.</figcaption></figure>
</div>

![Full-frame camera lens and aspect-ratio crop](diagrams/wb-fov-lens.svg)

The left panel holds single-choice settings; the right panel holds **Shadows**,
**Grass**, and **Clouds**. Each quality group has Off, Low, Medium, or High
presets, with **Details** sliders and number boxes underneath that switch the
preset to **Custom** when edited directly. Hover any value for its description.

| Setting | Default | What it does |
|---|---|---|
| **Field of View** | `84° · 20 mm` | Sets camera lens on a 35 mm full-frame (36 × 24 mm, 3:2) sensor from 10–100 mm (122°–20° horizontal on ≥ 3:2 windows). Wider windows keep horizontal FOV (`84° × 54°` at 20 mm on 16:9); narrower keep vertical. Builder/menu keep a fixed 72° vertical view. In-game `Cmd`/`Ctrl` + scroll adjusts lens ~14 % per step and displays a 1.5 s readout at bottom center. |
| **Units** | Imperial | Switches readings between mph / ft / mi / lb / °F / in and **Metric** (km/h / m / km / t / °C / mm). Lens mm, motor kW, and g stay metric. Display-only; does not affect worlds or saves. This book uses metric. |
| **Render Scale** | 1x | Pixels drawn per CSS pixel along each axis (`0.5x`–`2x`). Lower is faster; `2x` matches Retina sharpness at 4× pixel count. |
| **Anti-Aliasing** | MSAA 4x | Smooth [edges](rendering.md#anti-aliasing), or Off (WebGPU offers 4x only). |
| **Ambient Occlusion** | On | [Contact shading](rendering.md#contact-shading) where surfaces meet. Off skips two compute passes and the pre-frame depth pass. |
| **Shadows** | High | Sun and moon [cascaded shadow maps](rendering.md#shadows): **Maps**, **Resolution**, **Distance**, **Softness** (0 = sharp), and **Samples**. Off skips shadow passes; mountains and clouds still shade land. |
| **Grass** | High | [Grass](grass.md#quality) **Reach**, **Full Thickness**, **Full Detail**, **Widening**, and **Shadow Samples**. Biggest GPU saving in dense fields. |
| **Clouds** | High | [Cloud](clouds.md#quality) ray-march **Step Length**, **Most Steps**, and **Light Steps**. Off clears the sky and cloud shade. |

## Launch and return

![Launch handoff and whole-world spawn rotation](diagrams/wb-launch-and-rotation.svg)

Pressing **Launch** keeps the existing planet, hides the builder UI, and steps
through launch stages with status lines over the globe:

1. **Loading Player & Shuttle:** spawns the shuttle along the camera-to-center
   line, clear of the highest terrain allowed by Strength.
2. **Approach (1.5 s):** flies the camera straight in to 180 m above the
   shuttle, keeping it centered.
3. **Spawn Select:** a top prompt guides you while the planet stays fixed in
   sunlight and the shuttle tracks beneath the centered camera. Orbit goes
   freely over poles and upside down (so you can land on the night side), and
   `Cmd`/`Ctrl` + scroll or pinch zooms from 25 m above the shuttle out to
   19 km. It takes two steps:
   - **Place runway** (`Enter`) on [dry, level ground](airfield.md#where-it-fits-and-terrain-grading).
   - Choose [where to start](airfield.md#where-to-start): **Hangar**, **Runway**,
     or **Orbit** (`Tab`), then **Spawn** (`Enter`), capturing the mouse.

   **Back** (`Esc`) steps back to runway placement, then back to the builder at
   the same view.
4. **Handoff to gameplay:**
   - **Hangar:** player stands on foot facing the closed hangar door, shuttle
     and car beside them (`E` at the door opens it, `F` boards).
   - **Runway:** shuttle starts at the runway threshold with player aboard and
     car stowed.
   - **Orbit:** shuttle starts in circular orbit 250 m above the top of the air
     or highest mountains (4.25 km on default world, ~4,400 km/h, ~5.8 min lap),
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
