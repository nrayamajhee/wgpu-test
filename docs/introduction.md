# Moksha

Moksha is a browser-based planetary sandbox. You design a planet in the
**World Builder**, launch it, and explore a 63.7 km-radius world (Earth at
1:100) on foot, by car or by space shuttle. Everything runs in Rust compiled to
WebAssembly, rendered with WebGPU and simulated with Rapier.

```mermaid
flowchart TD
    Menu["Main menu (saved games)"] -- "Create / Edit" --> Builder["World Builder (land, water, climate, LOD, sky & previews)"]
    Builder -- "Main Menu" --> Menu
    Builder -- "Launch" --> Spawn["Choose spawn (ground or orbit)"]
    Spawn -- "Back" --> Builder
    Spawn -- "Spawn" --> Game["Game (quadtree planet + physics)"]
    Menu -- "Load" --> Game
    Game -- "Load" --> Game
    Game -- "P, then Main Menu" --> Menu

    click Menu "api/wgpu_test/ui/menu/struct.MainMenu.html" "MainMenu API"
    click Builder "api/wgpu_test/ui/world_generator/struct.WorldGeneratorUI.html" "WorldGeneratorUI API"
    click Spawn "api/wgpu_test/ui/spawn_prompt/struct.SpawnPrompt.html" "SpawnPrompt API"
    click Game "api/wgpu_test/struct.WorldRuntime.html" "WorldRuntime API"
```

<div class="shots">
<figure><a href="screenshots/19-shuttle-from-afar.png"><img src="screenshots/19-shuttle-from-afar.png" alt="Player in tall grass with the shuttle parked ahead and hills behind" loading="lazy"></a><figcaption>On foot in a freshly launched world, with the shuttle waiting to be boarded.</figcaption></figure>
</div>

This book explains how the systems work and why they are designed this way. For
types, fields and functions, see the [API reference](api/wgpu_test/index.html)
(click any diagram box or struct link below to jump straight to its page).

| Chapter | What it covers | Key API pages |
|---|---|---|
| [Architecture](architecture.md) | How the UI, frame loop, workers, scene, physics and renderer cooperate | [`AppState`](api/wgpu_test/ui/app_state/struct.AppState.html), [`Scene`](api/wgpu_test/scene/struct.Scene.html), [`WorldRuntime`](api/wgpu_test/struct.WorldRuntime.html) |
| [Terrain Generation](terrain.md) | How a few dozen parameters become continents, mountains and coastlines | [`TerrainSampler`](api/wgpu_test/world/planet/struct.TerrainSampler.html), [`WaterSampler`](api/wgpu_test/world/planet/struct.WaterSampler.html), [`TectonicParams`](api/wgpu_test/world/planet/struct.TectonicParams.html) |
| [Climate](climate.md) | Temperature, rainfall, sea ice and usual clouds from latitude, height and noise | [`Climate`](api/wgpu_test/world/climate/struct.Climate.html), [`ClimateParams`](api/wgpu_test/world/climate/struct.ClimateParams.html) |
| [Planet LOD](planet-lod.md) | Streaming a whole planet at ~25 cm detail (down to ~6 cm) with a geodesic quadtree | [`Planet`](api/wgpu_test/world/planet/struct.Planet.html), [`LodParams`](api/wgpu_test/world/planet/lod/struct.LodParams.html) |
| [World Builder](world-builder.md) | The live preview, saving worlds and games, and the handoff to gameplay | [`MainMenu`](api/wgpu_test/ui/menu/struct.MainMenu.html), [`WorldGeneratorUI`](api/wgpu_test/ui/world_generator/struct.WorldGeneratorUI.html), [`SpawnPrompt`](api/wgpu_test/ui/spawn_prompt/struct.SpawnPrompt.html), [`PlanetPreview`](api/wgpu_test/world/planet/struct.PlanetPreview.html), [`GameSaves`](api/wgpu_test/ui/game_saves/struct.GameSaves.html) |
| [Rendering](rendering.md) | Reversed-Z, transparency ordering, shadows, ambient occlusion and planetary shading | [`Renderer`](api/wgpu_test/renderer/struct.Renderer.html), [`Viewport`](api/wgpu_test/renderer/viewport/struct.Viewport.html), [`Shadows`](api/wgpu_test/renderer/shadows/struct.Shadows.html) |
| [Atmosphere](atmosphere.md) | Physically based sky scattering, sunsets, time of day and the moon | [`Atmosphere`](api/wgpu_test/renderer/atmosphere/struct.Atmosphere.html), [`SkyParams`](api/wgpu_test/world/sky/struct.SkyParams.html), [`Moon`](api/wgpu_test/world/moon/struct.Moon.html) |
| [Clouds](clouds.md) | Climate-driven volumetric cloud layers, wind advection and level of detail | [`Clouds`](api/wgpu_test/renderer/clouds/struct.Clouds.html), [`CloudParams`](api/wgpu_test/world/sky/struct.CloudParams.html) |
| [Grass](grass.md) | Biome-driven instanced grass tiles, four-layer LOD and ground shading | [`Grass`](api/wgpu_test/renderer/grass/struct.Grass.html), [`GrassField`](api/wgpu_test/world/planet/grass/struct.GrassField.html) |
| [Movement](movement.md) | Walking, driving, gravity, air and water, and terrain collisions | [`Player`](api/wgpu_test/game/player/struct.Player.html), [`Shuttle`](api/wgpu_test/game/shuttle/struct.Shuttle.html) |
| [Flight](flight.md) | The shuttle's engines, fuel, wings, controls, predicted path and instruments | [`Flight`](api/wgpu_test/game/flight/struct.Flight.html), [`FlightPanel`](api/wgpu_test/ui/flight_panel/struct.FlightPanel.html) |
| [Performance](performance.md) | The performance overlay, native measurements and off-thread work budgets | [`PerfOverlay`](api/wgpu_test/ui/perf/struct.PerfOverlay.html), [`LeafWorkers`](api/wgpu_test/world/planet/jobs/wasm/struct.LeafWorkers.html) |

## Controls

| Input | On foot | In the shuttle |
|---|---|---|
| `W` `S` | Move forward / back, relative to camera | Throttle up / down; at zero throttle, `S` fires reverse thrust (backs up on ground) |
| `C` | Crouch / stand up | Wheel brakes (on ground) |
| `A` `D` | Move left / right, relative to camera | Yaw nose left / right |
| `↑` `↓` | — | Pitch nose down / up (flight-stick convention) |
| `←` `→` | — | Roll / bank left / right |
| `Q` `E` / `Space` `Shift` | — | Off-ground thrusters: strafe left / right, up / down |
| `H` / `G` / `T` / `L` | — | Attitude hold (Off, Hold, Prograde, Retrograde, Inertial) / gear / Auto or Hold throttle / predicted path |
| `N` / `B` | — | Note on reaching orbit / orbit guide |
| `Shift` | Sprint | — |
| `Space` | Jump | — |
| `Z` | Flip the overturned car you're looking at | — |
| `F` | Get into the car or shuttle you're looking at | Exit beside shuttle |
| `G` | [Customize the car](movement.md#customizing-the-car) while looking at it | Landing gear |
| `X` | Same, beside the shuttle | [Stow the car, or put it down](movement.md#taking-the-car-along) |
| Mouse / wheel | Orbit / zoom upright camera (returns behind you 3 s after release) | Same; rolling the shuttle does not roll the camera |
| `R` | Look behind you while held | Same |
| `V` | Reset the camera behind you | Same |
| `Cmd` / `Ctrl` + wheel, touchpad pinch | Adjust field of view (Settings lens), shown briefly at bottom | Same |
| `P` | Pause (opens menu); while paused, resume | Same |
| `Esc` | Pause; while paused, back from a menu page or **Click to play** | Same |
| `` ` `` | Toggle performance overlay (anywhere) | Same |
| `[` / `]` | Turn back / advance time of day | Same |

See [Flight](flight.md) for how the shuttle flies, and
[Movement](movement.md#driving) for the car's keys.

In the World Builder and during spawn selection:

| Input | Action |
|---|---|
| Mouse drag, one-finger swipe | Orbit |
| Touchpad two-finger scroll (both axes) | Orbit |
| `Cmd` + scroll (`Ctrl` + scroll off macOS), touchpad pinch | Zoom |
| Two-finger pinch (touch screen) | Zoom; moving both fingers orbits |
| `Enter` | Launch from World Builder (unless typing a name); confirm **Spawn on Ground** in Spawn Select |
| `Shift` + `Enter` | Confirm **Spawn in Orbit** in Spawn Select |
| `Esc` | Return to World Builder from Spawn Select (also closes dialogs, menus and name fields) |
