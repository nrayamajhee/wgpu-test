# Moksha

Moksha is a planetary sandbox that runs in the browser. You design a planet in
the **World Builder**, launch it, and explore a 10 km-radius world on foot or
by space shuttle. Everything is Rust compiled to WebAssembly, rendered with
WebGPU and simulated with Rapier.

```mermaid
flowchart LR
    Menu["Main menu<br/>saved worlds"] -- Create --> Water["Builder: Water"]
    Water --> Land["Builder: Land"]
    Land -- Launch --> Game["Game<br/>quadtree planet + physics"]
    Menu -- Load --> Game
    Game -- "Esc, then Create" --> Water
```

This book explains how the pieces work and why they're built this way. For
types, fields and functions, see the [API reference](api/wgpu_test/index.html).

| Chapter | What it covers |
|---|---|
| [Architecture](architecture.md) | How the UI, frame loop, scene, physics and renderer cooperate |
| [Terrain Generation](terrain.md) | How a few dozen parameters become continents, mountains and coastlines |
| [Planet LOD](planet-lod.md) | Streaming a whole planet at 5 m detail with a geodesic quadtree |
| [World Builder](world-builder.md) | The live preview, saving worlds, and the handoff to gameplay |
| [Rendering](rendering.md) | Reversed-Z, transparency ordering, and per-pixel planetary shading |

## Controls

| Input | On foot | In the shuttle |
|---|---|---|
| `W` `A` `S` `D` | Move relative to the camera | Thrust (`W`/`S`) and yaw (`A`/`D`) |
| `Shift` | Sprint | Boost |
| `Space` | Jump | — |
| `F` | Board the shuttle when nearby | Exit beside it |
| Mouse / wheel | Orbit / zoom the camera | Orbit / zoom the camera |
| `Esc` or `P` | Pause (opens the menu) | Pause (opens the menu) |

In the World Builder, drag the globe to orbit and scroll to zoom.

## Building

`trunk serve` builds and serves the app. Each Trunk build also runs
`scripts/build-docs.nu`, which builds this book into `docs/` and the rustdoc API
reference into `docs/api/`. To work on the book alone, run `mdbook serve docs`.
