# Planet LOD & Quadtree Streaming

Implemented in [`src/world/planet.rs`](https://github.com/nrayamajhee/wgpu-test/blob/main/src/world/planet.rs)
and configured in the startup [World Builder](world-builder.md)
(`src/ui/world_generator.rs`), the planet is a 10,000-metre radius sphere
(`Planet::CENTER = [0, -10010, 0]`) built from **two independent 20-root
Icosphere Triangle Quadtrees** (tectonic solid terrain + translucent PBR ocean)
paired with seamlessly tileable 4D-torus triplanar procedural PBR maps.

![3D wireframe overview of the 20-root geodesic triangle quadtree planet](diagrams/icosphere-lod-globe.svg)

---

## Dual-Layer Quadtree Architecture

`Planet` owns two `QuadtreeLayer<S>` instances sharing the same geodesic
quadtree engine (`QuadNode`, `LeafCache`, `LayerConfig`), each configured for
its role:

| Parameter | Terrain Layer (`planet_q_*`) | Water Layer (`water_q_*`) |
|---|---|---|
| Sampler | `TerrainSampler` (spherical tectonics + `RidgedSimplex` + interior `Fbm<OpenSimplex>`, 6-stop biome palette & per-biome PBR) | `WaterSampler` (3D `Fbm<OpenSimplex>` ocean waves, uniform deep ocean blue) |
| `max_depth` | `8` (`~5.1 m` finest tri edge) | `6` (`~41.1 m` finest tri edge) |
| `leaf_subdivisions` | `3` (`4³ = 64` tris, `45` surface verts) | `2` (`4² = 16` tris, `15` verts) |
| Split / Merge factors | `1.4×` / `1.8×` chord edge | `1.1×` / `1.5×` chord edge |
| `max_splits_per_frame` | `4` newly built splits / frame | `2` newly built splits / frame |
| LRU `LeafCache` capacity | `256` detached leaf `Group`s | `256` detached leaf `Group`s |
| Physics & Seams | Fixed Rapier `trimesh` collider + visual skirts | Render-only (no collider, no skirts) |
| PBR Material | Opaque, back-face culled; triplanar albedo noise + normal map + per-biome vertex `[roughness, metallic]` | Transparent (`alpha = 0.95` default), double-sided, glossy (`roughness = 0.11` default, `metallic = 0`), triplanar wave normal map |

### Terrain Resolution & Thresholds by Depth

Each split halves the chord edge (`edge(d) = ROOT_EDGE / 2ᵈ`, where
`ROOT_EDGE = 10,514.622 m` on `R = 10,000 m`) and quadruples node count:

| Depth `d` | Max Nodes (Globe) | Leaf Edge `E` | Triangle Edge (`E / 8`) | Split Below (`1.4 E`) | Merge Above (`1.8 E`) | Skirt Drop `clamp(0.04 E, 1, 200)` |
|---:|---:|---:|---:|---:|---:|---:|
| `0` | 20 | 10,514.6 m | 1,314.3 m | 14,720.5 m | 18,926.3 m | 200.0 m |
| `1` | 80 | 5,257.3 m | 657.2 m | 7,360.2 m | 9,463.2 m | 200.0 m |
| `2` | 320 | 2,628.7 m | 328.6 m | 3,680.1 m | 4,731.6 m | 105.1 m |
| `3` | 1,280 | 1,314.3 m | 164.3 m | 1,840.1 m | 2,365.8 m | 52.6 m |
| `4` | 5,120 | 657.2 m | 82.1 m | 920.0 m | 1,182.9 m | 26.3 m |
| `5` | 20,480 | 328.6 m | 41.1 m | 460.0 m | 591.4 m | 13.1 m |
| `6` | 81,920 | 164.3 m | 20.5 m | 230.0 m | 295.7 m | 6.6 m |
| `7` | 327,680 | 82.1 m | 10.3 m | 115.0 m | 147.9 m | 3.3 m |
| `8` | 1,310,720 | 41.1 m | 5.1 m | *(max depth)* | *(merged by `d = 7`)* | 1.6 m |

> A uniform `depth = 8` globe would need `20 × 4⁸ × 64 = 83,886,080` terrain
> triangles plus colliders. Adaptive LOD covers the entire 10 km-radius globe in
> a few hundred active leaves around the focus points while maintaining ~5.1 m
> resolution underfoot.

---

## Procedural Surface & World Builder Coupling

Both the startup `S = 5` preview (`PlanetPreview`, `20,480` triangles per layer)
and the gameplay quadtree share the exact same `TerrainSampler`, `WaterSampler`,
and `128 × 128` 4D-torus procedural textures (`land_albedo`, `land_normal`,
`water_normal`, reused directly on launch via `PlanetPreview::into_planet`):

- **Tectonic Terrain & Water Displacement:** Terrain combines spherical Voronoi
  plates, a decoupled crustal thickness field, a 3-pair tectonic boundary matrix,
  `RidgedSimplex` seam detail, and flatness-shaped interior `Fbm<OpenSimplex>`;
  Water uses direct 3D `Fbm<OpenSimplex>` ocean waves. See
  [World Builder & Procedural Terrain](world-builder.md) for the complete
  mathematical explainer and parameter reference.
- **Seam-Free Analytic Normals (`SurfaceSampler::normal`):** Computes outward
  surface normals directly from unit direction `dir` using central finite
  differences (`EPS = 1e-3`) on the local tangent plane. Because this depends
  only on `dir` (never on leaf triangles or skirts), adjacent leaves at
  different LOD depths share bit-for-bit identical smooth normals along seams
  (or crisp faceted normals when `flat_shading` is toggled on).
- **Seamless Triplanar Mapping & Root UV Frame:** Each leaf inherits its root
  face's orthonormal `(u_axis, v_axis)` frame (`QuadNode::root_uv_axes`) and
  enables 3-axis triplanar projection (`Material::with_triplanar`) with Whiteout
  normal blending in `pbr.wgsl`, eliminating UV seams across all 20 icosahedron
  faces and both poles.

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
