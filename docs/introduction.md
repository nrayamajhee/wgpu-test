# wgpu-test

A **WebGPU + Rapier 3D** planetary sandbox compiled to WebAssembly (`wasm32-unknown-unknown`).

Design a procedural planet in the live two-stage **World Builder** (`Water → Terrain`),
then launch onto a 10,000-metre radius globe powered by dual **Geodesic Triangle
Quadtree** LOD layers (tectonic solid terrain with Rapier `trimesh` colliders +
translucent PBR ocean), glTF 2.0 metallic-roughness PBR with Milky Way
image-based lighting, radial planetary gravity, a 2 m playable capsule
character, and a pilotable Space Shuttle Discovery (`OV-103`).

---

## Documentation

| Page | Topics |
|---|---|
| [Architecture & Frame Loop](architecture.md) | Module layout, `WorldPhase` & `AppMode` lifecycle, `EventQueue` input, reactive `fluid` UI, `Scene` + Rapier3D physics, `Player` / `Shuttle`, and the 60 Hz fixed-timestep loop |
| [World Builder & Procedural Terrain](world-builder.md) | Two-stage `Water → Terrain` studio, `S=5` live preview, spherical tectonic plates & 3-pair boundary matrix, shared `NoiseParams` engine, terrain & water displacement, 4D-torus normal & albedo noise maps, biome PBR, and seamless triplanar blending |
| [Planet LOD & Quadtree Streaming](planet-lod.md) | Dual-layer terrain & water geodesic quadtrees (`R = 10,000 m`), bit-packed `u64` keys, T-junction seam skirts, hysteresis rings, LRU caching, and `rescue_underground` |
| [Rendering & Shaders](rendering.md) | WebGPU pipelines (opaque, double-sided, transparent PBR, cubemap, mipmap), `pbr.wgsl` (triplanar + Whiteout normal blending + vertex PBR), `shader_cube.wgsl`, scene lights, texture caching, and collision-aware orbit camera |

- **[Rust API Reference (rustdoc)](api/wgpu_test/index.html)** — Generated private-item rustdoc for every module and symbol (available in built/deployed sites).

---

## Controls

### Startup World Builder (`Water` → `Terrain`)

The app opens in the **World Builder** over a live **`S = 5` dual-icosphere
preview** (`PlanetPreview`, `20,480` triangles per layer), starting on the
**Water** stage before stepping into **Terrain** via **Next**:

| Input | Action |
|---|---|
| Drag globe | Orbit camera around the preview planet (canvas-only; UI overlays ignore drag) |
| Mouse wheel | Zoom preview camera (`1.18×` to `3.0×` planet radius) |
| **Water** accordions | Tune ocean displacement (`NoiseParams`, `Strength`, `Smooth`/`Flat`), normal map (`NoiseParams`, `Strength`), and material (`Roughness`, `Alpha`) |
| **Terrain** accordions | Tune spherical **Tectonics** (10 sliders), **Displacement** (`NoiseParams`, `Strength`, `Smooth`/`Flat`), **Normal**, 6-band **Albedo** palette, **Albedo Noise**, and per-biome **Roughness** / **Metallic** + `Blend` |
| **Save** / **Load** / **Delete** | Independently save, load, or delete presets in browser `localStorage` (`world.water` and `world.terrain`) |
| **Randomize** / **Reset** | Roll fresh deterministic seeds or restore defaults for the active stage only |
| **Hide / Show Water** *(Terrain)* | Toggle the water sphere to inspect submerged trenches, rifts, and abyssal plains |
| **Plates: Off / On** *(Terrain)* | Toggle the matte tectonic plate & seam debug overlay (Red = convergent, Cyan = divergent, Yellow = transform) |
| **Next** / **Back** / **Launch** | Step between `Water` and `Terrain`, or save presets, reuse the baked `128 × 128` textures, preload both quadtrees, and enter gameplay |

### Gameplay (`Game` Mode)

You spawn piloting the Space Shuttle Discovery (`OV-103`) and can switch freely
between piloting and exploring on foot as a 2.0 m capsule character:

| Input | Action |
|---|---|
| `W` `A` `S` `D` | Camera-relative movement on foot (`7.5 m/s`); shuttle forward/reverse thrust (`W`/`S`) and yaw steering (`A`/`D`) while piloting |
| `Shift` | Sprint on foot (`11.25 m/s`) / boost shuttle (`12×` base speed) |
| `Space` | Jump on foot (`12 m/s` radial impulse when grounded) |
| `F` | Board or exit the Space Shuttle (within `25 m`; exits `14 m` laterally) |
| Mouse move | Orbit camera around `player_head` (`5 m` default) or `shuttle` (`35 m` default) while pointer-locked |
| Mouse wheel | Zoom camera in / out (`0.5 m` up to `Planet::RADIUS = 10,000 m`) |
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
