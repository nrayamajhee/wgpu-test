# Planet LOD & Procedural Generation

Implemented in [`src/world/planet.rs`](https://github.com/nrayamajhee/wgpu-test/blob/main/src/world/planet.rs)
and tuned at startup through `src/ui/world_generator.rs`, the planet is a
1,000-metre radius sphere (`Planet::CENTER = [0, -1010, 0]`) built from **two
independent 20-root Icosphere Triangle Quadtrees** (solid terrain + translucent
PBR ocean) paired with seamlessly tileable 4D-torus procedural PBR maps.

![3D wireframe overview of the 20-root geodesic triangle quadtree planet](diagrams/icosphere-lod-globe.svg)

---

## Dual-Layer Quadtree Architecture

`Planet` owns two `QuadtreeLayer<S>` instances sharing the same geodesic
quadtree engine (`QuadNode`, `LeafCache`, `LayerConfig`), each configured for
its role:

| Parameter | Terrain Layer (`planet_q_*`) | Water Layer (`water_q_*`) |
|---|---|---|
| Sampler | `TerrainSampler` (macro + detail `Fbm<Perlin>`, 6-stop biome ramp) | `WaterSampler` (`Fbm<Perlin>` swell + `Perlin` ripple, solid ocean blue) |
| `max_depth` | `5` (`~4.1 m` finest tri edge) | `3` (`~32.9 m` finest tri edge) |
| `leaf_subdivisions` | `3` (`4³ = 64` tris, `45` surface verts) | `2` (`4² = 16` tris, `15` verts) |
| Split / Merge factors | `1.4×` / `1.8×` chord edge | `1.1×` / `1.5×` chord edge |
| `max_splits_per_frame` | `4` newly built splits / frame | `2` newly built splits / frame |
| LRU `LeafCache` capacity | `256` detached leaf `Group`s | `256` detached leaf `Group`s |
| Physics & Seams | Fixed Rapier `trimesh` collider + visual skirts | Render-only (no collider, no skirts) |
| PBR Material | Opaque, back-face culled; albedo + normal + combined roughness maps | Transparent (`alpha = 0.86`), double-sided, glossy (`roughness = 0.08`), wave normal map |

### Terrain Resolution & Thresholds by Depth

Each split halves the chord edge (`edge(d) = ROOT_EDGE / 2ᵈ`, where
`ROOT_EDGE = 1051.4622 m` on `R = 1000 m`) and quadruples node count:

| Depth `d` | Max Nodes (Globe) | Leaf Edge `E` | Triangle Edge (`E / 8`) | Split Below (`1.4 E`) | Merge Above (`1.8 E`) | Skirt Drop `clamp(0.04 E, 1, 20)` |
|---:|---:|---:|---:|---:|---:|---:|
| `0` | 20 | 1051.5 m | 131.4 m | 1472.0 m | 1892.6 m | 20.0 m |
| `1` | 80 | 525.7 m | 65.7 m | 736.0 m | 946.3 m | 20.0 m |
| `2` | 320 | 262.9 m | 32.9 m | 368.0 m | 473.2 m | 10.5 m |
| `3` | 1,280 | 131.4 m | 16.4 m | 184.0 m | 236.6 m | 5.3 m |
| `4` | 5,120 | 65.7 m | 8.2 m | 92.0 m | 118.3 m | 2.6 m |
| `5` | 20,480 | 32.9 m | 4.1 m | *(max depth)* | *(merged by `d = 4`)* | 1.3 m |

> A uniform `depth = 5` globe would need `20 × 4⁵ × 64 = 1,310,720` terrain
> triangles plus colliders. Adaptive LOD covers the entire globe in **~179
> active terrain leaves (~11,456 triangles)** around a single focus point — a
> **>100× reduction** while keeping 4.1 m resolution underfoot.

---

## World Generator & 3-Subdivision Preview

All 35 noise and material sliders live in `PlanetParams` (persisted in
`localStorage` under `wgpu_test.planet_params.v1` as `key=value` lines) and are
shared identically between the startup preview and gameplay:

- **`PlanetPreview` (Startup):** Calls `build_preview_sphere` at
  `SUBDIVISIONS = 3` (`20 × 64 = 1,280` triangles each) for `"preview_land"`
  and `"preview_water"`, baking `128 × 128` procedural textures.
- **Dirty-Flag `sync()`:** Compares the incoming `PlanetParams` against the
  cached snapshot so dragging a slider only regenerates the specific texture(s)
  and sphere layer (`land` or `water`) affected.
- **Launch Transition:** Clicking **Launch World** calls
  `Planet::from_params(&params)` to bake full `256 × 256` textures, removes the
  preview nodes, and runs `preload_terrain` + `preload_water` with an uncapped
  split budget around the initial spawn focus points.

---

## Procedural Surface & 4D-Torus PBR Maps

### Elevation, Biomes, Analytic Normals & Continuous UVs

- **`TerrainSampler`:** Evaluates macro (`freq = 6.0`, `amp = ±2.2%`) and
  detail (`freq = 32.0`, `amp = ±0.4%`) 3D `Fbm<Perlin>` noise on the unit
  sphere, coloring vertices along a 6-stop altitude ramp (`seabed -4 m` →
  `beach 0.4 m` → `meadow 2.5 m` → `forest 6 m` → `highland 10 m` →
  `alpine 14 m`, jittered by `0.9 × n_detail`).
- **`WaterSampler`:** Combines `Fbm<Perlin>` swell (`freq = 42`, `amp = 0.14%`)
  and `Perlin` ripple (`freq = 68`, `amp = 0.05%`) with a uniform deep ocean
  albedo `[0.015, 0.16, 0.48]`; alpha blending over the terrain seabed creates
  shallow-to-deep coastal color variation.
- **Seam-Free Analytic Normals (`SurfaceSampler::normal`):** Computes outward
  surface normals directly from unit direction `dir` using central finite
  differences (`EPS = 1e-3`) on the local tangent plane. Because this depends
  only on `dir` (never on leaf triangles or skirts), adjacent leaves at
  different LOD depths share bit-for-bit identical normals along seams.
- **Root-Inherited UV Frame (`QuadNode::root_uv_axes`):** Each of the 20 root
  icosahedron faces defines an orthonormal `(u_axis, v_axis)` tangent basis
  inherited by every child node, keeping texture UVs and tangent vectors
  continuous across all quadtree splits.

### Seamlessly Tileable 4D-Torus Textures

All four procedural maps (`128 × 128` in preview, `256 × 256` in gameplay)
sample 4D noise on a flat torus `[r cos u, r sin u, r cos v, r sin v]` so tiles
wrap seamlessly in both `u` and `v` with zero seams:

| Map | Generator | Format | Construction |
|---|---|---|---|
| **Land Albedo** | `generate_albedo_map` | sRGB RGBA8 | Multi-octave 4D `Perlin` (`1×, 2×, 4×` base freq) producing organic luminance mottling and warm/cool soil tint multiplied with vertex biome colors |
| **Land Normal** | `generate_normal_map` | Linear RGBA8 | 3-octave 4D `Perlin` heightfield (`1×, 2×, 3.75×`) converted to tangent-space normals via wrap-around central differences `(dh/du, dh/dv)` |
| **Water Normal** | `generate_normal_map` | Linear RGBA8 | 3-octave 4D `Perlin` micro-ripple heightfield (`1×, 2.4×, 4.8×`) baked with wrap-around central differences |
| **Land Combined Roughness** | `generate_roughness_map` | Linear RGBA8 | Weighted blend of **three 4D noise functions** — **Perlin** (broad wet/dry patches), **OpenSimplex** (medium soil/mineral grain), and **Worley** (cellular rock veins) — normalized and remapped into `[land_rough_min, land_rough_max]` in channel `G`, with `B = 255` so `Material::metallic` controls metallic directly |

---

## Geodesic Quadtree Mechanics

### 1. 20 Icosahedron Roots & `1 → 4` Spherical Splitting

`QuadtreeLayer::build_roots` builds 20 `depth = 0` root `QuadNode`s from an
unsubdivided `IcoSphere::new()`. Splitting a leaf (`QuadNode::split_corners`)
normalizes the three edge midpoints `ab`, `bc`, `ca` back onto the unit sphere,
yielding 4 CCW outward child triangles (`[a, ab, ca]`, `[ab, b, bc]`,
`[ca, bc, c]`, and inverted centre `[ab, bc, ca]`).

![Wireframe diagram of 1-to-4 spherical triangle splitting and midpoint normalization](diagrams/triangle-split-wireframe.svg)

### 2. Bit-Packed `u64` Node Keys

Every node has an allocation-free deterministic `u64` key (`QuadNode::pack_key`):

```rust
key = (root_face as u64) | ((depth as u64) << 5) | (path << 9)
```

Each descent writes the 2-bit child index `c ∈ 0..4` into `path` at bit offset
`2 * parent_depth`. The key serves both as the O(1) `LeafCache` identifier and
as the scene node ID (`"planet_q_{key:x}"` / `"water_q_{key:x}"`).

![Bit-packed u64 node key layout and concrete wireframe path example](diagrams/node-key-bitlayout.svg)

### 3. Leaf Patch Grid & Visual Seam Skirts

Every active leaf runs `Planet::subdivide_leaf` over a barycentric grid with
`n = 2^leaf_subdivisions` edge segments (`n = 8` → `45` verts / `64` tris for
terrain; `n = 4` → `15` verts / `16` tris for water).

![Wireframe diagram of a single leaf patch barycentric grid and vertex/triangle split](diagrams/leaf-patch-wireframe.svg)

Because adjacent terrain leaves can differ in depth (`d` next to `d + 1`),
intermediate vertices on the finer side (**T-junctions**) can expose thin cracks
where displacement differs from the coarse edge. Terrain leaves prevent this by
appending **visual-only downward skirts** along all three perimeter edges
(`skirt_drop = (edge_length * 0.04).clamp(1.0, 20.0)`), copying each top
vertex's normal, UV, tangent, and color. Rapier `collider_vertices` (45) and
`collider_indices` (64) are captured *before* skirt generation so physics never
snags on hidden walls.

![Wireframe plan view and side elevation of T-junction cracks and visual skirts](diagrams/lod-seam-skirts-wireframe.svg)

---

## Streaming, Hysteresis, LRU Cache & Physics Coupling

### Focus Points & Hysteresis

Each frame, `focus_points` collects up to 3 world positions — **Player** (when
on foot), **Shuttle**, and **Camera eye** — and evaluates each node against its
shortest distance to any focus point:

- **Split (`should_split`):** `depth < max_depth` and `dist < edge * split_factor`
- **Merge (`should_merge`):** all 4 children are leaves, and parent + all 4
  children have `dist > parent_edge * merge_factor`

The gap between `split_factor` and `merge_factor` (`1.4..1.8` terrain,
`1.1..1.5` water) forms a hysteresis dead-band preventing split/merge thrashing.

![Concentric hysteresis zones and logarithmic split/merge distance chart across depths 0 to 4](diagrams/hysteresis-rings.svg)

```mermaid
stateDiagram-v2
    [*] --> Uncreated: Root exists at startup<br/>children created lazily
    Uncreated --> ActiveLeaf: preload or parent split<br/>cache miss builds Group
    ActiveLeaf --> SplitParent: should_split with budget left<br/>parent moved to LeafCache
    SplitParent --> ActiveLeaf: all 4 children are leaves and<br/>beyond merge threshold<br/>restored from LeafCache or rebuilt
    SplitParent --> Evicted: LeafCache exceeds 256<br/>oldest LRU entry dropped
    Evicted --> ActiveLeaf: parent merges later<br/>rebuilt via build_leaf_group
```

### Budgeted Streaming, Traversal & `LeafCache`

- **Budgeted splits:** Gameplay caps *newly built* splits to `4` / frame for
  terrain and `2` / frame for water, spreading noise evaluation and WebGPU
  buffer uploads smoothly across frames.
- **Free cache hits & uncapped merges:** Splits where all 4 children hit the
  per-layer LRU `LeafCache` (capacity `256`, backed by `Scene::take_group`
  preserving GPU buffers + Rapier colliders) consume **0 split budget**, and
  distant sibling merges are uncapped.
- **Traversal (`update_node`):** Runs **bottom-up merges** (recursing into
  children first so grandchildren collapse before parents) and **top-down
  splits** while `splits_left > 0`.

![Four-frame wireframe filmstrip showing progressive LOD refinement and trailing merges as a focus point moves](diagrams/streaming-frames-wireframe.svg)

### Atomic Swaps & `rescue_underground`

All 4 child `Group`s are constructed or pulled from `LeafCache` *before* the
parent is removed via `Scene::take_group`, so neither WebGPU nor Rapier3D ever
observes a frame with missing ground.

If refining a coarse collider raises newly sampled terrain above a resting or
fast-moving body by more than `UNDERGROUND_BUFFER = 4.0 m`,
`Planet::rescue_underground` (called after each `Scene::physics()` sub-step)
teleports the body radially outward to `surface_radius(up) + clearance` (`1.0 m`
for the player, `Shuttle::RADIUS + 1.0 = 6.0 m` for the shuttle) and zeroes any
inward radial velocity.

![Diagram of atomic parent-child swap sequence and rescue_underground cross-section](diagrams/physics-and-rescue.svg)
