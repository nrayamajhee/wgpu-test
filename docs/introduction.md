# Untethered

Untethered is a planetary sandbox that runs in the browser. You design a planet in
the **World Builder**, launch it, and explore a 63.7 km-radius world, Earth at 1:100, on foot or
by space shuttle. Everything is Rust compiled to WebAssembly, rendered with
WebGPU and simulated with Rapier.

```mermaid
flowchart LR
    Menu["Main menu (saved games)"] -- "Create / Edit" --> Builder["World Builder (land, water, climate, LOD, sky & previews)"]
    Builder -- "Main Menu" --> Menu
    Builder -- "Launch" --> Spawn["Choose spawn (ground or orbit)"]
    Spawn -- "Back" --> Builder
    Spawn -- "Spawn" --> Game["Game (quadtree planet + physics)"]
    Menu -- "Load" --> Game
    Game -- "Load" --> Game
    Game -- "P, then Main Menu" --> Menu
```

This book explains how the pieces work and why they're built this way. For
types, fields and functions, see the [API reference](api/wgpu_test/index.html).

| Chapter | What it covers |
|---|---|
| [Architecture](architecture.md) | How the UI, frame loop, workers, scene, physics and renderer cooperate |
| [Terrain Generation](terrain.md) | How a few dozen parameters become continents, mountains and coastlines |
| [Climate](climate.md) | Temperature, rainfall, sea ice and usual clouds from latitude, height and noise |
| [Planet LOD](planet-lod.md) | Streaming a whole planet at ~25 cm detail (down to ~6 cm) with a geodesic quadtree |
| [World Builder](world-builder.md) | The live preview, saving worlds and games, and the handoff to gameplay |
| [Rendering](rendering.md) | Reversed-Z, transparency ordering, shadows, ambient occlusion and planetary shading |
| [Atmosphere](atmosphere.md) | Physically based sky scattering, sunsets, time of day and the moon |
| [Clouds](clouds.md) | Climate-driven volumetric cloud layers, wind advection and level of detail |
| [Grass](grass.md) | Biome-driven instanced grass tiles, four-layer LOD and ground shading |
| [Movement](movement.md) | Walking, gravity, air and water, and terrain collisions |
| [Flight](flight.md) | The shuttle's engines, fuel, wings, controls, predicted path and instruments |
| [Performance](performance.md) | The performance overlay, native measurements and off-thread work budgets |

## Controls

| Input | On foot | In the shuttle |
|---|---|---|
| `W` `S` | Move forward / back, relative to the camera | Throttle up / down; throttle closed, `S` fires reverse thrust (on the ground it then backs up) |
| `C` | — | Wheel brakes, on the ground |
| `A` `D` | Move left / right, relative to the camera | Turn the nose left / right (yaw) |
| `↑` `↓` | — | Nose down / up (like a flight stick) |
| `←` `→` | — | Bank left / right |
| `Q` `E` / `R` `V` | — | Thrusters off the ground: strafe left / right, up / down |
| `H` / `G` / `T` / `L` | — | Attitude hold mode (Off, Hold, Prograde, Retrograde, Inertial) / gear / Auto or Hold throttle / predicted path |
| `Shift` | Sprint | — |
| `Space` | Jump | — |
| `F` | Board the shuttle when nearby | Exit beside it |
| Mouse / wheel | Orbit / zoom the camera, which stays upright. 5 s after you let go it returns behind you | Same; rolling the shuttle doesn't roll it |
| `Shift` + wheel | Field of view (the Settings' lens), shown at the bottom for a moment | Same |
| `P` | Pause (opens the menu); paused, resume | Pause (opens the menu); paused, resume |
| `Esc` | Pause; paused, back from a menu page, or **Click to play** | Same |
| `` ` `` | Performance overlay (anywhere) | Performance overlay |
| `[` / `]` | Turn back / advance the time of day | Same |

See [Flight](flight.md) for how the shuttle flies.

In the World Builder, and while choosing the spawn point:

| Input | Action |
|---|---|
| Mouse drag, one-finger swipe | Orbit |
| Touchpad two-finger scroll (both axes) | Orbit |
| `Cmd` + scroll (`Ctrl` + scroll off macOS), touchpad pinch | Zoom |
| Two-finger pinch (touch screen) | Zoom; moving both fingers orbits |
| `Enter` | Launch from the World Builder (unless typing a name); confirm **Spawn on Ground** while choosing the spawn point |
| `Shift` + `Enter` | Confirm **Spawn in Orbit** while choosing the spawn point |
| `Esc` | Return to the World Builder while choosing the spawn point (also closes dialogs, menus and name fields) |

## Building

`trunk serve` builds and serves the app. Trunk's post-build hooks require
Nushell (`nu`): `scripts/build-docs.nu` writes this book into `dist/docs/` and
the rustdoc API reference into `dist/docs/api/` (served at `/docs/` and
`/docs/api/`), and `scripts/hash-worker.nu` gives the worker files hashed names
so browsers never mix cached old copies with new ones. To work on the book
alone, run `mdbook serve docs`.
