# Moksha

Moksha is a browser-based planetary sandbox. You design a planet in the
**World Builder**, launch it, and explore a 63.7 km-radius world (Earth at
1:100) on foot, by car, or by space shuttle. Everything runs in Rust compiled
to WebAssembly, rendered with WebGPU and simulated with Rapier.

```mermaid
flowchart TD
    Menu["Main menu (saved games)"] -- "Create / Edit" --> Builder["World Builder (land, water, climate, LOD, sky & previews)"]
    Builder -- "Main Menu" --> Menu
    Builder -- "Launch" --> Spawn["Place the runway, then choose where to start"]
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
types, fields, and functions, see the [API reference](api/wgpu_test/index.html).

| Chapter | What it covers | Key API pages |
|---|---|---|
| [Architecture](architecture.md) | How the UI, frame loop, workers, scene, physics, and renderer cooperate | [`AppState`](api/wgpu_test/ui/app_state/struct.AppState.html), [`Scene`](api/wgpu_test/scene/struct.Scene.html), [`WorldRuntime`](api/wgpu_test/struct.WorldRuntime.html) |
| [Terrain Generation](terrain.md) | How a few dozen parameters become continents, mountains, coastlines, and graded airfields | [`TerrainSampler`](api/wgpu_test/world/planet/struct.TerrainSampler.html), [`WaterSampler`](api/wgpu_test/world/planet/struct.WaterSampler.html), [`TectonicParams`](api/wgpu_test/world/planet/struct.TectonicParams.html) |
| [Climate](climate.md) | Temperature, rainfall, sea ice, and usual clouds from latitude, height, and noise | [`Climate`](api/wgpu_test/world/climate/struct.Climate.html), [`ClimateParams`](api/wgpu_test/world/climate/struct.ClimateParams.html) |
| [Planet LOD](planet-lod.md) | Streaming a whole planet at ~25 cm detail (down to ~6 cm) with a geodesic quadtree | [`Planet`](api/wgpu_test/world/planet/struct.Planet.html), [`LodParams`](api/wgpu_test/world/planet/lod/struct.LodParams.html) |
| [World Builder](world-builder.md) | The live preview, saving worlds and games, settings, and the handoff to gameplay | [`WorldGeneratorUI`](api/wgpu_test/ui/world_generator/struct.WorldGeneratorUI.html), [`PlanetPreview`](api/wgpu_test/world/planet/struct.PlanetPreview.html), [`GameSaves`](api/wgpu_test/ui/game_saves/struct.GameSaves.html) |
| [Rendering](rendering.md) | Reversed-Z, transparency ordering, exposure, shadows, contact AO, and planetary shading | [`Renderer`](api/wgpu_test/renderer/struct.Renderer.html), [`Viewport`](api/wgpu_test/renderer/viewport/struct.Viewport.html), [`Shadows`](api/wgpu_test/renderer/shadows/struct.Shadows.html) |
| [Atmosphere](atmosphere.md) | Physically based sky scattering, sunsets, time of day, and the moon | [`Atmosphere`](api/wgpu_test/renderer/atmosphere/struct.Atmosphere.html), [`SkyParams`](api/wgpu_test/world/sky/struct.SkyParams.html), [`Moon`](api/wgpu_test/world/moon/struct.Moon.html) |
| [Clouds](clouds.md) | Climate-driven volumetric cloud layers, wind advection, and level of detail | [`Clouds`](api/wgpu_test/renderer/clouds/struct.Clouds.html), [`CloudParams`](api/wgpu_test/world/sky/struct.CloudParams.html) |
| [Grass](grass.md) | Biome-driven instanced grass tiles, two-layer LOD, clearings, and ground shading | [`Grass`](api/wgpu_test/renderer/grass/struct.Grass.html), [`GrassField`](api/wgpu_test/world/planet/grass/struct.GrassField.html) |
| [Movement](movement.md) | Walking, driving, animation, gravity, air and water, and terrain collisions | [`Player`](api/wgpu_test/game/player/struct.Player.html), [`Vehicle`](api/wgpu_test/game/vehicle/struct.Vehicle.html), [`Shuttle`](api/wgpu_test/game/shuttle/struct.Shuttle.html) |
| [Airfield](airfield.md) | Placing the runway, hangar door, refueling, runway markings, and landing guidance | [`Airfield`](api/wgpu_test/game/airfield/struct.Airfield.html) |
| [Flight](flight.md) | The shuttle's engines, fuel, wings, controls, orbit guide, predicted path, and instruments | [`Flight`](api/wgpu_test/game/flight/struct.Flight.html), [`FlightPanel`](api/wgpu_test/ui/flight_panel/struct.FlightPanel.html) |
| [Performance](performance.md) | The performance overlay, native measurements, and off-thread work budgets | [`PerfOverlay`](api/wgpu_test/ui/perf/struct.PerfOverlay.html), [`LeafWorkers`](api/wgpu_test/world/planet/jobs/wasm/struct.LeafWorkers.html) |

## Controls

| Input | On foot | In the car | In the shuttle |
|---|---|---|---|
| `W` `S` | Move forward / back, relative to camera | Drive forward / brake, then reverse once stopped | Throttle up / down; at zero throttle, `S` fires reverse thrust |
| `A` `D` | Move left / right, relative to camera | Steer left / right (rocks upright if on its side) | Yaw nose left / right |
| `↑` `↓` / `←` `→` | — | — | Pitch nose down / up; roll left / right |
| `Shift` | Sprint | — | RCS strafe down (`Left Shift`, off ground) |
| `Space` | Jump | Handbrake (locks rear wheels) | Wheel brakes (ground) / RCS strafe up (off ground) |
| `Q` `E` | `E`: flip car, [stow/drop car](movement.md#taking-the-car-along), or [hangar door](airfield.md#the-hangar-door) | `E`: [hangar door](airfield.md#the-hangar-door) | `Q` `E`: RCS strafe left / right (off ground); `E`: [hangar door](airfield.md#the-hangar-door) (within 150 m) or parked car stow/drop |
| `C` | Crouch / stand up | Regen / Coast mode | — |
| `F` | Enter car or shuttle you're looking at | Exit left door | Exit beside shuttle (EVA in flight) |
| `G` | [Customize car](movement.md#customizing-the-car) while looking at an upright car (or exit) | — | Landing gear down / up |
| `H` / `T` | — | Drive mode (`FWD`/`RWD`/`AWD`) / Traction control | Attitude hold / Auto or Hold throttle |
| `L` / `M` | — | — | Predicted path / [airfield marker](airfield.md#lines-to-fly-along): Off, Orbit, Air |
| `N` / `B` | — | — | [Orbit note](flight.md#reaching-orbit) / [orbit guide](flight.md#the-guide) |
| Mouse / wheel | Orbit / zoom upright camera (auto-centers after 3 s) | Same | Same; rolling the shuttle does not roll the camera |
| `X`, or scroll all the way in | [First person](movement.md#first-person) in / out; scrolling out also leaves it | — | — |
| `R` / `V` | Look behind (hold) / Reset camera behind (first person: level the view) | Look behind (hold) / Reset camera behind | Same |
| `Cmd`/`Ctrl` + wheel, pinch | Adjust gameplay lens (field of view) | Same | Same |
| `P` / `Esc` | Pause or resume / Step back in menus | Same | Same |
| `` ` `` / `[` `]` | Toggle performance overlay / Turn time of day back or forward | Same | Same |

In the World Builder and during spawn selection:

| Input | Action |
|---|---|
| Mouse drag, one-finger swipe, two-finger scroll | Orbit |
| `Cmd`/`Ctrl` + scroll, pinch | Zoom |
| `Enter` | Launch from World Builder (unless typing a name); **Place runway**, then **Spawn**, in Spawn Select |
| `Tab` | Cycle **Hangar**, **Runway**, and **Orbit** in Spawn Select once the runway is placed |
| `Esc` | Step back in Spawn Select (to runway placement, then World Builder), or close dialogs and menus |
