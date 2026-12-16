# wgpu-test

A **WebGPU + Rapier 3D** planetary sandbox compiled to WebAssembly.

Explore a 1000-metre radius procedural planet rendered and collided with an
adaptive **Geodesic Triangle Quadtree** LOD system, physically based rendering
(glTF 2.0 metallic-roughness PBR + image-based lighting), planetary gravity, a
playable capsule character, and a pilotable Space Shuttle Discovery (`OV-103`).

---

## Documentation Modules

The documentation mirrors the Rust module layout under `src/`:

| Doc Module | Code Module | Highlights |
|---|---|---|
| [Architecture & Frame Loop](architecture.md) | `src/main.rs` | Startup flow, module dependencies, and 60 Hz fixed-timestep `run_loop` |
| [renderer](renderer/README.md) | `src/renderer/` | WebGPU `Renderer`, `Geometry`, `Mesh`, `Material`, textures, glTF, `Viewport`, plus [Shaders](renderer/shaders.md), [PBR](renderer/pbr-shader.md), and [Cube Map](renderer/cubemap-shader.md) |
| [world](world/README.md) | `src/world/` | [Planet Terrain LOD](world/planet.md) (geodesic triangle quadtree with wireframe diagrams) and [Backdrop](world/backdrop.md) |
| [scene](scene/README.md) | `src/scene/` | `Scene` ID-keyed side tables, `Group` builders, atomic `take_group`/`add_group`, Rapier3D physics & queries |
| [game](game/README.md) | `src/game/` | `Player` capsule, `Shuttle` (`OV-103`), planetary gravity, and boarding/exiting (`F`) |
| [lights](lights/README.md) | `src/lights/` | `Ambient`, `Sun`, `PointLight`, and PBR uniform limits |
| [input](input.md) | `src/input.rs` | `EventQueue → InputState` browser event pipeline |
| [ui](ui/README.md) | `src/ui/` | Reactive `AppState`, `PauseMenu`, and SVG Bézier `FpsCounter` |
| [utils](utils/README.md) | `src/utils/` | `iter_to_array` JS/WebGPU interop helper |

- **[Rust API Reference (rustdoc)](api/wgpu_test/index.html)** — Generated
  private-item rustdoc for every module and symbol (available in built/deployed
  sites).

---

## Controls

| Input | Action |
|---|---|
| `W` `A` `S` `D` | Move relative to camera on foot; throttle & steer when piloting the shuttle |
| `Shift` | Sprint / boost |
| `Space` | Jump (on foot) |
| `F` | Board or exit the Space Shuttle (within 25 m) |
| Mouse drag | Orbit camera around the active target |
| Mouse wheel | Zoom camera in / out (up to `Planet::RADIUS = 1000 m`) |
| `Esc` / `P` | Open / close the Pause Menu |

---

## Building This Book Locally

This documentation lives under `docs/` and is built with
[mdBook](https://rust-lang.github.io/mdBook/):

```bash
# Serve with live reload at http://localhost:3000
mdbook serve docs --open

# Or build static HTML into target/book/
mdbook build docs
```

During `trunk build`, `scripts/build-docs.nu` automatically builds both this
mdBook (into `dist/docs/`) and `cargo doc` (into `dist/docs/api/`).
