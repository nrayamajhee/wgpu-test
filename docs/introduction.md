# wgpu-test

A **WebGPU + Rapier 3D** planetary sandbox compiled to WebAssembly (`wasm32-unknown-unknown`).

Design a procedural planet in the live **World Generator**, then launch onto a
1,000-metre radius globe powered by dual **Geodesic Triangle Quadtree** LOD
layers (solid terrain with Rapier `trimesh` colliders + translucent PBR ocean),
glTF 2.0 metallic-roughness PBR with Milky Way image-based lighting, radial
planetary gravity, a 2 m playable capsule character, and a pilotable Space
Shuttle Discovery (`OV-103`).

---

## Documentation

| Page | Topics |
|---|---|
| [Architecture & Frame Loop](architecture.md) | Module layout, `WorldPhase` lifecycle, `EventQueue` input, reactive `fluid` UI, `Scene` + Rapier3D physics, `Player` / `Shuttle`, and the 60 Hz fixed-timestep loop |
| [Planet LOD & Procedural Generation](planet-lod.md) | Dual-layer terrain & water geodesic quadtrees, 3-subdivision preview, seamless 4D-torus normal/albedo/combined-roughness maps, LRU caching, and wireframe diagrams |
| [Rendering & Shaders](rendering.md) | WebGPU pipelines (opaque, double-sided, transparent PBR, cubemap, mipmap), `pbr.wgsl`, `shader_cube.wgsl`, scene lights, texture caching, and collision-aware orbit camera |

- **[Rust API Reference (rustdoc)](api/wgpu_test/index.html)** — Generated private-item rustdoc for every module and symbol (available in built/deployed sites).

---

## Controls

### Startup World Generator (`Preview` Phase)

The app opens directly in the **World Generator** over a live **3-subdivision**
land + water preview globe (`PlanetPreview`, `1,280` triangles per layer):

| Input | Action |
|---|---|
| Drag globe | Orbit camera around the preview planet (gently auto-rotates when idle) |
| Mouse wheel | Zoom preview camera (`1.25×` to `4.5×` planet radius) |
| Sidebar sliders | Tune land displacement, albedo mottling, normal maps, combined Perlin + OpenSimplex + Worley roughness, and water displacement/PBR live |
| **Save** / **Load Local Save** | Persist or restore `PlanetParams` in browser `localStorage` |
| **Randomize** / **Reset** | Roll fresh seeds across all maps or restore defaults |
| **Launch World** | Save params, bake full `256 × 256` textures, preload the quadtree globe, and enter gameplay |

### Gameplay (`Playing` Phase)

You spawn piloting the Space Shuttle Discovery (`OV-103`) and can switch freely
between piloting and exploring on foot as a 2.0 m capsule character:

| Input | Action |
|---|---|
| `W` `A` `S` `D` | Camera-relative movement on foot (`7.5 m/s`); shuttle forward/reverse thrust (`W`/`S`) and yaw steering (`A`/`D`) while piloting |
| `Shift` | Sprint on foot (`11.25 m/s`) / boost shuttle (`12×` base speed) |
| `Space` | Jump on foot (`12 m/s` radial impulse when grounded) |
| `F` | Board or exit the Space Shuttle (within `25 m`; exits `14 m` laterally) |
| Mouse move | Orbit camera around `player_head` (`5 m` default) or `shuttle` (`35 m` default) while pointer-locked |
| Mouse wheel | Zoom camera in / out (`0.5 m` up to `Planet::RADIUS = 1000 m`) |
| `P` / `Esc` | Open / close the **Pause Menu** (releases/requests pointer lock; Resume, Fullscreen, Docs, API Docs) |

---

## Building Locally

```bash
# Serve documentation with live reload at http://localhost:3000
mdbook serve docs --open

# Build static HTML into target/book/
mdbook build docs
```

During `trunk build`, `scripts/build-docs.nu` automatically builds both this
mdBook (into `dist/docs/`) and `cargo doc` (into `dist/docs/api/`).
