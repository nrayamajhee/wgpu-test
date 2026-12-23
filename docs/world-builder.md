# World Builder

The World Builder ([`WorldGeneratorUI`](api/wgpu_test/ui/world_generator/struct.WorldGeneratorUI.html) backed by [`WorldGeneratorState`](api/wgpu_test/ui/world_generator/struct.WorldGeneratorState.html)) is where you design a planet, shown in the [`breadcrumb`](api/wgpu_test/ui/breadcrumb/fn.breadcrumb.html) as
`Main Menu / Create` (**Main Menu** returns to the menu). Every slider or
toggle updates the live globe as you work.

```mermaid
flowchart TD
    Globe["Planet Globe (Planet, Biomes, LOD, Atmosphere)"] <--> Moon["Moon (4-8 s flight)"]
    Globe <--> Shuttle["Shuttle (50 m behind)"]
    Shuttle <--> Vehicle["Vehicle (8.5 m behind)"]
    Vehicle <--> Player["Player (5 m behind)"]
    Shuttle <--> Player
    Globe -- "Launch (Enter)" --> Spawn["Spawn Select (Ground or Orbit)"]
    Spawn -- "Back (Esc)" --> Globe
    Spawn -- "Spawn (1.5 s flight)" --> Playing["Playing (quadtree + physics)"]
```

## Tabs

Eight top-bar tabs ([`BuilderTab`](api/wgpu_test/ui/app_state/enum.BuilderTab.html)) choose what to view and edit. **Planet** ([`PlanetParams`](api/wgpu_test/world/planet/struct.PlanetParams.html)) and **Biomes**
([`ClimateParams`](api/wgpu_test/world/climate/struct.ClimateParams.html), [`Biomes`](api/wgpu_test/world/planet/struct.Biomes.html)) settings save with the world, while **LOD** ([`LodParams`](api/wgpu_test/world/planet/lod/struct.LodParams.html)) and **Atmosphere** ([`SkyParams`](api/wgpu_test/world/sky/struct.SkyParams.html), [`CloudParams`](api/wgpu_test/world/sky/struct.CloudParams.html)) apply globally across all worlds and gameplay.

| Tab | Left cards | Right cards |
|---|---|---|
| **Planet** | Land: Displacement (strength, mountain height, rift depth, shading), Plate Boundaries (seed, count, edge twist, boundary size, tilt, land ratio), Mountains & Rifts (ridges/rifts, roughness, warp, rift terraces). Water: Displacement (strength, waves, shore fade, smooth/flat shading) | Land: Normal, Roughness. Water: Normal, Material (color, roughness, Alpha) |
| **LOD** | — | Level of Detail: Spread, Triangle Size (see [The settings](planet-lod.md#the-settings)) |
| **Atmosphere** | Sun and Moon (time of day, day length, moon phase). Clouds (cover, density) | Air (Height, Air, Haze, Sunset Color; [The settings](atmosphere.md#the-settings)). Cloud Look (weather size, height, thickness, wind speed, swirl; [The settings](clouds.md#the-settings)) |
| **Biomes** | Climate: Temperature (sun strength, axial tilt, peak lapse rate, sea-freeze point), Rain & Snow by latitude, Variation (see [Climate](climate.md)) | Biomes by Climate (temperature/rain ranges, color), Biomes by Shape (start threshold, color, drainage), Biome Borders (wander, blend, noise), Albedo Texture (Enabled, noise, Lighten/Darken) |
| **Moon** | — | — |
| **Shuttle** | — | — |
| **Vehicle** | Car: five ready-made paints, or any color | — |
| **Player** | Animations | — |

The **LOD** tab automatically enables wireframe, hides clouds, and shows biomes
using tab-local switches that leave other tabs untouched. Only **Moon**,
**Shuttle**, **Vehicle**, and **Player** move the camera.

The globe stays north-up with icy poles at top and bottom, and vertical
dragging stops at the poles (configured by [`configure_builder_camera`](api/wgpu_test/fn.configure_builder_camera.html)). Cards fold as [`accordion`](api/wgpu_test/ui/components/fn.accordion.html)s, each side scrolls as one
column, and every seed field (Plate Seed plus each noise group's Random Seed)
has a die button to roll a fresh seed.

<div class="shots">
<figure><a href="screenshots/02-builder-planet.png"><img src="screenshots/02-builder-planet.png" alt="World Builder Planet tab with land settings around the globe" loading="lazy"></a><figcaption>The Planet tab: every slider updates the globe in the middle.</figcaption></figure>
</div>

### Noise settings

Noise parameters ([`NoiseParams`](api/wgpu_test/world/planet/struct.NoiseParams.html), [`Ridges`](api/wgpu_test/world/planet/struct.Ridges.html), [`BumpParams`](api/wgpu_test/world/planet/struct.BumpParams.html)) fold inside collapsible [`noise_group`](api/wgpu_test/ui/components/fn.noise_group.html) cards (closed by default) labeled by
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

Beside the [`FpsCounter`](api/wgpu_test/ui/fps_counter/struct.FpsCounter.html), five global [`AppState`](api/wgpu_test/ui/app_state/struct.AppState.html) buttons work in every mode and hide only
while a world is launching:

| Control | What it shows | What it hides / notes |
|---|---|---|
| **FPS** | Live frame rate readout | Always shown to the left of the toggle buttons |
| **Wireframe** | White triangle edges on land and water (detail gradient + patch-seam skirts) | Player, shuttle, and moon stay shaded; clouds stay visible |
| **Ambient Occlusion** | Grayscale [ambient occlusion](rendering.md#ambient-occlusion-view) on all meshes | Water and grass render white so shade beneath shows through; clouds stay visible |
| **Grass Level of Detail** | Colors grass clumps by LOD tier with a top key: red full (≤ 50 m), blue simple (≤ 100 m), yellow crossed cards (≤ 200 m), purple single cards (≤ 500 m) | See [Grass](grass.md#level-of-detail-view) |
| **Collision Shapes** | Edges of the shapes the physics uses: player and shuttle in orange, terrain in green ([details](rendering.md#collision-view)) | Empty over the globe, which has no colliders; shows in the **Player** and **Shuttle** tabs |
| **Fullscreen** | Toggles browser fullscreen mode | — |

### Bottom bar & Ground View modes

On the four planet-settings tabs, the bottom bar groups persistence, layer
visibility, diagnostic [`GroundView`](api/wgpu_test/world/planet/enum.GroundView.html) modes, and launch (see
[Terrain Generation](terrain.md) for land parameters). On **Moon**,
**Shuttle**, **Vehicle**, and **Player**, the entire builder overlay—cards, saved worlds,
and bottom bar—hides until you return. The **Player** tab has a card of its own,
**Animations**: it plays any of the character's in place, a row for each action
(see [Movement](movement.md#the-body) for when each plays). Hover a button for
its full name.

| Control / Mode | Group | Behavior |
|---|---|---|
| **Save** | Persistence (left) | Saves the entire world under the current name |
| **Reset** | Persistence (left) | Restores defaults on the currently open tab only |
| **Hide Land** / **Show Land** | Layer toggles (builder-only) | Stashes land patches (and grass) so you see the sea and waves alone; restoring is instant |
| **Hide Water** / **Show Water** | Layer toggles (builder-only) | Stashes water patches to inspect the seabed; gameplay always shows all layers |
| **Hide Clouds** / **Show Clouds** | Layer toggles (builder-only) | Hides volumetric clouds to inspect the surface beneath |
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

Selecting **Moon** flies the camera via [`TargetFlight`](api/wgpu_test/renderer/target_flight/struct.TargetFlight.html) to the [`Moon`](api/wgpu_test/world/moon/struct.Moon.html) ([atmosphere](atmosphere.md#the-moon)) over
4–8 seconds, positioning it between the planet-facing and sunlit hemispheres so
at least half is illuminated in any phase. You can orbit and zoom freely around
it; returning to a planet-settings tab flies back to your previous planet view.

## The shuttle, the car and the player

![Showcase camera flights and zoom ladder](diagrams/wb-camera-flights.svg)

**Shuttle**, **Vehicle** and **Player** use [`Showcase`](api/wgpu_test/struct.Showcase.html) to preview the [`Shuttle`](api/wgpu_test/game/shuttle/struct.Shuttle.html), the car ([`Vehicle`](api/wgpu_test/game/vehicle/struct.Vehicle.html)) or the [`Player`](api/wgpu_test/game/player/struct.Player.html), one at a time,
hovering motionless at the default spawn point above the highest mountains—no
physics runs in the builder. Switching tabs swaps one for the other in the same
place and zooms to fit. Each loads on first visit and stays cached,
and launching from any of these tabs still spawns below the prior planet view rather
than the close-up.

| Tab | Target & default framing | Zoom range & orbit rules | Overlay / visibility | Camera flight behavior |
|---|---|---|---|---|
| **Planet Globe** (`Planet`, `LOD`, `Atmosphere`, `Biomes`) | Whole globe or surface spot | 96 km (2.5× radius) down to 180 m above shuttle hover height (~510 m ASL at default Strength; higher Strength raises floor); height-scaled steps; north-up drag stops at poles | Full builder overlay visible | Smooth orbit/zoom; returning from Moon flies back to saved view |
| **Moon** | Moon surface, between planet-facing and sunlit sides | Free orbit and zoom around moon | Builder overlay hidden | 4–8 s inter-body flight; switching directly to Shuttle/Player arcs through Planet Globe without stopping |
| **Shuttle** | Behind shuttle, 15° above, 50 m away | Orbit around local ground-up axis (like chase camera); free zoom | Builder overlay hidden | From Planet Globe, swings behind shuttle while zooming in; from Vehicle or Player, zooms out, the shuttle taking over at ~28 m, once the camera is clear of its hull |
| **Vehicle** | Behind the car, 15° above, 8.5 m away | Same as Player | Builder overlay hidden but for the car's **Paint**, which the game uses too | Takes over at once, then zooms in or out keeping orbit angle |
| **Player** | Behind player's head, 15° above, 5 m away | Same ground-up orbit | Builder overlay hidden but for the **Animations** card | As Vehicle |

Every tab switch is a single continuous [`Visit`](api/wgpu_test/struct.Visit.html) flight ([`Leg`](api/wgpu_test/enum.Leg.html)), and clicking another tab
mid-flight redirects immediately. Flights **between bodies** (Planet ↔ Moon) use [`TargetFlight`](api/wgpu_test/renderer/target_flight/struct.TargetFlight.html) to
turn toward the destination (keeping the horizon level near the ground), swing
around the starting body, cross over, swing around the target body, and tip
from body center to the final framing at the end. Near the planet, [`OrbitFlight`](api/wgpu_test/struct.OrbitFlight.html) uses eased quaternion turns and
log-scale distance so the camera never clips either body, even when the
moon lies behind the planet.

<div class="shots grid">
<figure><a href="screenshots/11-shuttle-showcase.png"><img src="screenshots/11-shuttle-showcase.png" alt="Shuttle tab showing the shuttle hovering above land" loading="lazy"></a><figcaption>Shuttle: hovering at the default spawn point.</figcaption></figure>
<figure><a href="screenshots/12-player-showcase.png"><img src="screenshots/12-player-showcase.png" alt="Player tab showing the player above land" loading="lazy"></a><figcaption>Player: the same spot, with the shuttle hidden.</figcaption></figure>
</div>

## The same planet as the game

![Startup loading stages and 2-second opening sweep](diagrams/wb-startup-sequence.svg)

The builder's [`PlanetPreview`](api/wgpu_test/world/planet/struct.PlanetPreview.html) renders the exact land and water [`QuadtreeLayer`](api/wgpu_test/world/planet/struct.QuadtreeLayer.html)s and [`LodRule`](api/wgpu_test/world/planet/lod/struct.LodRule.html) used in
gameplay (see [Planet LOD](planet-lod.md)), just without colliders—every patch
is preserved on launch (see [Launch and return](#launch-and-return)). Startup
([`async_main`](api/wgpu_test/fn.async_main.html) with [`LoadingScreen`](api/wgpu_test/ui/loading/struct.LoadingScreen.html)) begins on a black screen and reveals pieces as they finish: **Loading Skybox**,
**Loading Water**, **Loading Terrain**, **Loading Clouds** (up to [`CLOUDS_WAIT_MS`](api/wgpu_test/constant.CLOUDS_WAIT_MS.html) / 8 s for
climate clouds), and **Loading Moon**.

During loading, the camera sits behind the backlit planet (a dark disc with a
glowing rim) while detail builds for the destination angle. Once ready, [`OpeningShot`](api/wgpu_test/struct.OpeningShot.html)
sweeps to the builder view at constant distance over 2 seconds: 1 second for
the turn alone, then 1 second fading in the menu and top bar.

Because the builder's closest zoom ([`builder_closest`](api/wgpu_test/spawn/fn.builder_closest.html), 180 m above the shuttle's hover altitude,
~330 m at default Strength) matches the farthest chase-camera zoom behind the
shuttle in gameplay, launching or opening **Shuttle**/**Player** always flies
inward without pulling back first.

## Smooth frames first

![250 ms slider throttle and in-place patch rebuild timeline](diagrams/wb-slider-throttle.svg)

Edits never stall a frame. Changing land or water swaps in a new [`TerrainSampler`](api/wgpu_test/world/planet/struct.TerrainSampler.html) or [`WaterSampler`](api/wgpu_test/world/planet/struct.WaterSampler.html) and marks visible patches stale; workers rebuild them in place within
a few milliseconds per frame while the previous surface stays on screen.

While dragging a slider, resampling is throttled to at most once every 250 ms
so in-flight patch builds finish instead of being discarded every frame.
Changing albedo noise regenerates the albedo texture via [`AlbedoBuild`](api/wgpu_test/world/planet/enum.AlbedoBuild.html) on a worker first (or a
few rows per frame via [`AlbedoJob`](api/wgpu_test/world/planet/struct.AlbedoJob.html) without workers) before swapping the land over.

## Saving worlds

```mermaid
flowchart TD
    WB["World Builder edits (land, water, climate)"] -- "Save / Launch auto-save" --> SW["Saved Worlds (named presets in localStorage)"]
    SW -- "Launch → Play → Save" --> SG["Saved Games (world snapshot + spawn turn + shuttle & player state + Settings)"]
    SG -- "Main Menu: Load" --> Play["Resume exact play session (skips Spawn Select)"]
    SG -- "Main Menu: Edit" --> WB
    Set["Browser Settings (LOD, Atmosphere)"] -. "Global across all worlds & games" .-> Play
    Set -. "Global" .-> WB
```

Worlds (land, water, and climate settings) are stored by name in browser local
storage by [`WorldGeneratorState`](api/wgpu_test/ui/world_generator/struct.WorldGeneratorState.html) ([`WORLDS_STORAGE_KEY`](api/wgpu_test/ui/world_generator/constant.WORLDS_STORAGE_KEY.html)) and listed in the builder's saves card (**Load** and **⋮ → Delete**,
which asks first via [`ConfirmDialog`](api/wgpu_test/ui/dialog/struct.ConfirmDialog.html)). The most recently launched world appears behind the main
menu (or defaults when none exists).

- **Save** pre-fills the current world's name so saving again updates it in
  place.
- **Launch** auto-saves: exact matches reuse the existing saved world, while
  edits to a named world save as a new entry so launching never silently
  overwrites one.

Older saves upgrade automatically on load: legacy height and warp presets
convert to the current format, and the last launched world from the old storage
scheme appears as **Last World**.

## Saving games

Saved games live separately from worlds in browser local storage via [`GameSaves`](api/wgpu_test/ui/game_saves/struct.GameSaves.html) (default names
like `game-3f9a1c0b`). Each [`GameSave`](api/wgpu_test/game/save/struct.GameSave.html) snapshots the world's settings and name (so
editing or deleting the world later never breaks the save), the planet's spawn
rotation, the shuttle's pose, velocity, fuel, throttle, gear, and attitude
hold, where the car is, its paint, charge and drive mode, plus whether the player is in either or
their on-foot position and velocity.

A save also keeps the game's [settings](#settings) and the flight panel's throttle
mode, path, orbit note and guide. Loading it brings them back; a save from before
they were kept leaves them as they are. Reloading the page starts from the
defaults.

Games launched from the builder remain unsaved until you save them. When no
game is running, [`MainMenu`](api/wgpu_test/ui/menu/struct.MainMenu.html) lists saved games (newest first) with their
world name and timestamp.

<div class="shots grid">
<figure><a href="screenshots/43-game-saved.png"><img src="screenshots/43-game-saved.png" alt="Save Game page with a Saved as message" loading="lazy"></a><figcaption>Saving from the pause menu; the running game is marked Current.</figcaption></figure>
<figure><a href="screenshots/46-main-menu-saved-games.png"><img src="screenshots/46-main-menu-saved-games.png" alt="Main menu listing one saved game with a Load button" loading="lazy"></a><figcaption>The saved game listed on the main menu.</figcaption></figure>
</div>

### Menu & pause shortcuts

| Context / Action | Behavior |
|---|---|
| **`P` (playing / paused)** | Pauses and releases the mouse; while paused on any page, resumes and re-captures the mouse in one press (keeps fullscreen) |
| **`Esc` (playing)** | Pauses (browser consumes `Esc` to exit pointer lock or fullscreen, both of which trigger pause; tab/window switches pause too) |
| **`Esc` (paused)** | Steps back from Save/Load/Settings to Pause menu; on Pause menu closes to **Click to play** (`Esc` reopens menu). In fullscreen, the first `Esc` leaves fullscreen unseen by the page, requiring a second press |
| **`Esc` (main menu / overlays)** | Backs out of **Settings** on the main menu; closes dialogs, **⋮** menus, and name cards with no other effect |
| **Chrome pointer cooldown** | Chrome blocks pointer capture for ~1 s after `Esc` ([`GRAB_COOLDOWN_MS`](api/wgpu_test/ui/app_state/constant.GRAB_COOLDOWN_MS.html)); resuming early shows a **Click to play in 0.8 s** countdown (Firefox never counts down) |
| **Pause Menu** (`Pause / …`) | **Resume**, **Save** (overwrites **Current** immediately, asks for others; **New** opens an inline `game-…` card with `Enter`/Save and `Esc`/✕; shows **Saved as** toast for 2.5 s), **Load** (no **⋮** menu; confirms before discarding unsaved state), **Settings**, **Main Menu** (confirms); clicking **Pause** in the breadcrumb also goes back |
| **Main Menu** | **Create**, **Settings**, and saved game list: **Load** skips Spawn Select and flies straight to the saved player/shuttle (lands paused if pointer capture is refused); **⋮ → Edit** opens the game's world in the builder (as its original world if unchanged, else unsaved) without touching the game; **⋮ → Delete** confirms and deletes only the game, leaving its world intact |
| **Saved Worlds vs Saved Games** | **Worlds** store reusable planet presets (edited in World Builder); **Games** store full play sessions with an independent world snapshot |

**Settings** (accessible from both the main menu and `Pause / Settings`) are kept in
each saved game, not in the browser. While open, the paused game renders live and
clear behind it so changes preview immediately:

<div class="shots grid">
<figure><a href="screenshots/40-pause-menu.png"><img src="screenshots/40-pause-menu.png" alt="Pause menu over a blurred orbit view" loading="lazy"></a><figcaption>The pause menu.</figcaption></figure>
<figure><a href="screenshots/41-settings.png"><img src="screenshots/41-settings.png" alt="Settings page with the game clear behind it" loading="lazy"></a><figcaption>Settings, with the game clear behind it.</figcaption></figure>
</div>

![Full-frame camera lens and aspect-ratio crop](diagrams/wb-fov-lens.svg)

The panel at the left of the screen holds what takes one choice. The one at the
right holds **Shadows**,
**Grass** and **Clouds**: each is Off, Low, Medium or High, and its **Details** below
show the values that level comes to, each with a slider and a number box. Pick
another level to see them move; change one yourself and the level becomes
**Custom**. Hover over a value for what it does.

| Setting | Default | What it does |
|---|---|---|
| **Field of View** | `84° · 20 mm` | Sets [`Viewport`](api/wgpu_test/renderer/viewport/struct.Viewport.html) lens on a 35 mm full-frame (36 × 24 mm, 3:2) sensor from 10–100 mm (122°–20° horizontal on ≥ 3:2 windows). Wider windows keep horizontal FOV (`84° × 54°` at 20 mm, `54.4° × 32.3°` at 35 mm on 16:9); narrower keep vertical (`37.8°` at 35 mm). 20 mm is wide, 35 mm natural-wide, 50 mm eye-like; saving the lens makes window resizes behave like a camera crop. Builder/menu keep a fixed 72° vertical view. In-game `Cmd`/`Ctrl` + scroll adjusts lens ~14% per step (up = longer) and shows it at bottom center for 1.5 s (shifting the path key up). |
| **Units** | Imperial | What readings are in: mph, feet, miles, pounds, °F and inches of rain, or **Metric**: km/h, metres, km, tonnes, °C and mm. What the USA measures in metric too stays so (a lens's mm, the motor's kW, g). Only what's shown changes, not worlds or saves. This book is in metric. |
| **Render Scale** | 1x | Pixels drawn for each of the page's, each way: 0.5x to 2x. Under 1x is faster and blurrier; 2x is a Retina screen's own sharpness, for four times the pixels. |
| **Anti-Aliasing** | MSAA 4x | Smooth [edges](rendering.md#anti-aliasing), or Off. Browsers offer 4x only, not 2x. |
| **Ambient Occlusion** | On | [Contact shading](rendering.md#contact-shading) ([`ContactShading`](api/wgpu_test/renderer/contact/struct.ContactShading.html)) where surfaces meet. Off skips two compute passes and the pre-frame depth pass. |
| **Shadows** | High | Sun and night-moon [cascaded shadow maps](rendering.md#shadows): **Maps** (how many the distance is cut into; fewer is faster and coarser), **Resolution** (how fine), **Distance** (how far off), **Softness** (how fast they widen away from what casts them; 0 is sharp) and **Samples** (fewer are grainier). Off skips shadow passes; mountains still shade land and clouds still shade ground. |
| **Grass** | High | How far off [grass](grass.md#quality) is drawn (**Reach**), has every clump (**Full Thickness**) and has every blade (**Full Detail**), how much wider far clumps get to cover for those left out (**Widening**), and its **Shadow Samples**. The biggest saving there is in a field. |
| **Clouds** | High | How [clouds](clouds.md#quality) are marched through: **Step Length**, **Most Steps** along each ray, and **Light Steps** towards the sun from each. Off clears the sky. |

## Launch and return

![Launch handoff and whole-world spawn rotation](diagrams/wb-launch-and-rotation.svg)

Pressing **Launch** runs [`launch_world`](api/wgpu_test/fn.launch_world.html), keeping the existing planet, hiding the builder UI, and stepping through
[`LaunchStage`](api/wgpu_test/enum.LaunchStage.html) with status lines over the globe:

1. **Loading Player & Shuttle:** [`hover_below_camera`](api/wgpu_test/spawn/fn.hover_below_camera.html) spawns the shuttle along the camera-to-center
   line, clear of the highest terrain allowed by Strength.
2. **Approach (1.5 s):** flies the camera via [`ViewportFlight`](api/wgpu_test/renderer/viewport/struct.ViewportFlight.html) straight in to the [`spawn_view`](api/wgpu_test/spawn/fn.spawn_view.html) 180 m
   above the shuttle, keeping it centered.
3. **Spawn Select:** a top [`SpawnPrompt`](api/wgpu_test/ui/spawn_prompt/struct.SpawnPrompt.html) guides you while the planet stays fixed in
   sunlight and the shuttle tracks beneath the centered camera. Orbit goes
   freely over poles and upside down (so you can land on the night side), and
   `Cmd`/`Ctrl` + scroll or pinch zooms from 25 m above the shuttle (matching
   gameplay close-up) out to 19 km (inside the builder's 96 km limit). Choose
   **Back** (`Esc`, returns to the builder at the same view) or a [`SpawnPlace`](api/wgpu_test/ui/app_state/enum.SpawnPlace.html): **Spawn on
   Ground** (`↵ Enter`), or **Spawn in Orbit** (`⇧ Shift` + `↵ Enter`);
   confirming captures the mouse.
4. **Handoff to gameplay:**
   - **On the ground:** the shuttle rests on the chosen spot, the player stands
     beside facing it with the car to their right, and the camera flies behind the player (`F` boards; see
     [Movement](movement.md)).
   - **In orbit:** the shuttle starts in circular orbit at [`orbit_altitude`](api/wgpu_test/spawn/fn.orbit_altitude.html)—250 m above the lowest
     safe altitude—the top of the air (4 km default) or highest mountains,
     whichever is higher (4.25 km on the default world, ~4,400 km/h, ~5.8 min
     lap)—flying level along its nose with gear up, engines off, and the player
     aboard. Hands off, it stays in orbit.

<div class="shots grid">
<figure><a href="screenshots/13-spawn-select-region.png"><img src="screenshots/13-spawn-select-region.png" alt="Spawn Select zoomed out over mountains, desert and coast" loading="lazy"></a><figcaption>Spawn Select zoomed out to choose a region.</figcaption></figure>
<figure><a href="screenshots/14-spawn-select.png"><img src="screenshots/14-spawn-select.png" alt="Spawn Select close above the shuttle" loading="lazy"></a><figcaption>Zoomed back in above the shuttle.</figcaption></figure>
<figure><a href="screenshots/15-spawned-on-ground.png"><img src="screenshots/15-spawned-on-ground.png" alt="Player standing in grass beside the shuttle" loading="lazy"></a><figcaption>Spawn on Ground: standing beside the shuttle, facing it.</figcaption></figure>
</div>

Although positions are 64-bit everywhere (see
[Precision](architecture.md#precision-64-bits-in-the-world-32-on-the-gpu)),
play always begins at the north pole just below the world origin. Confirming a
spawn point calls [`set_down`](api/wgpu_test/spawn/fn.set_down.html) (or [`restore`](api/wgpu_test/spawn/fn.restore.html) for saved games), rotating the entire world—planet, sun, moon, stars, shuttle, and
camera—once around the planet's center so that spot sits on top with no visual
change and the same time of day. All patches hang under one rotated scene node
(detail, ground height, and local time transform into the planet's frame), and
patch colliders have no rigid body of their own so patches streamed after the
rotation align with the turned planet rather than pinning in world space.

From gameplay, **`P` → Main Menu** (after confirmation) calls [`return_to_builder`](api/wgpu_test/fn.return_to_builder.html), discarding the running
world and rebuilding the builder preview from the same settings behind the main
menu, where **Create** opens it for editing. Loading a saved game while playing
discards the running world the same way.
