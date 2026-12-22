# Untethered

Untethered is a browser-based planetary sandbox. You design a planet in the
**World Builder**, launch it, and explore a 63.7 km-radius world (Earth at
1:100) on foot or by space shuttle. Everything runs in Rust compiled to
WebAssembly, rendered with WebGPU and simulated with Rapier.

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

This book explains how the systems work and why they are designed this way. For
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
| `W` `S` | Move forward / back, relative to camera | Throttle up / down; at zero throttle, `S` fires reverse thrust (backs up on ground) |
| `C` | — | Wheel brakes (on ground) |
| `A` `D` | Move left / right, relative to camera | Yaw nose left / right |
| `↑` `↓` | — | Pitch nose down / up (flight-stick convention) |
| `←` `→` | — | Roll / bank left / right |
| `Q` `E` / `R` `V` | — | Off-ground thrusters: strafe left / right, up / down |
| `H` / `G` / `T` / `L` | — | Attitude hold (Off, Hold, Prograde, Retrograde, Inertial) / gear / Auto or Hold throttle / predicted path |
| `Shift` | Sprint | — |
| `Space` | Jump | — |
| `F` | Board nearby shuttle | Exit beside shuttle |
| Mouse / wheel | Orbit / zoom upright camera (returns behind you 5 s after release) | Same; rolling the shuttle does not roll the camera |
| `Shift` + wheel | Adjust field of view (Settings lens), shown briefly at bottom | Same |
| `P` | Pause (opens menu); while paused, resume | Same |
| `Esc` | Pause; while paused, back from a menu page or **Click to play** | Same |
| `` ` `` | Toggle performance overlay (anywhere) | Same |
| `[` / `]` | Turn back / advance time of day | Same |

See [Flight](flight.md) for how the shuttle flies.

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

## Building

Run `trunk serve` to build and serve the app (post-build hooks require Nushell,
`nu`). The hooks publish this book to `/docs/`, rustdoc to `/docs/api/`, and
content-hash worker files so browsers never mix stale caches. To preview only
this book, run `mdbook serve docs`.
