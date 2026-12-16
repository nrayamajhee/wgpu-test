# Planet Terrain LOD (Geodesic Triangle Quadtree)

This document explains the planet Level-of-Detail (LOD) system implemented in
[`src/world/planet.rs`](https://github.com/nrayamajhee/wgpu-test/blob/main/src/world/planet.rs) and driven each frame from
[`src/main.rs`](https://github.com/nrayamajhee/wgpu-test/blob/main/src/main.rs).

The planet is a 1000-metre radius sphere rendered and collided using a **20-root
Icosphere Triangle Quadtree** (a geodesic quadtree):

- **Far side of the globe:** coarse `depth = 0` leaves (~131.4 m triangle edges).
- **Directly under the player, shuttle, and camera:** dynamically refined
  `depth = 5` leaves (~4.1 m triangle edges).
- **Every active leaf** builds a fixed `4³ = 64`-triangle surface mesh (plus
  visual-only downward skirts to hide LOD seams) paired with a matching Rapier
  `trimesh` physics collider.

![3D wireframe overview of the 20-root geodesic triangle quadtree planet](diagrams/icosphere-lod-globe.svg)

---

## Quick Reference: LOD Parameters

All constants live on `Planet` and `TerrainSampler` in
[`src/world/planet.rs`](https://github.com/nrayamajhee/wgpu-test/blob/main/src/world/planet.rs):

| Constant | Value | Role |
|---|---|---|
| `Planet::RADIUS` | `1000.0` m | Base planet radius (also caps camera zoom-out) |
| `Planet::CENTER` | `[0, -1010, 0]` | Planet world-space centre (north pole sits near `y = -10`) |
| `Planet::ROOT_EDGE` | `1051.4622` m | Chord edge length of a `depth = 0` icosahedron face on `R = 1000` |
| `Planet::MAX_DEPTH` | `5` | Maximum quadtree recursion depth (`0..=5`) |
| `Planet::LEAF_SUBDIVISIONS` | `3` | Fixed grid inside every leaf: `n = 2³ = 8` edge segments (`64` surface tris) |
| `Planet::SPLIT_FACTOR` | `1.4` | Split a leaf when `dist < edge_length * 1.4` |
| `Planet::MERGE_FACTOR` | `1.8` | Merge 4 leaf siblings when parent + all 4 children have `dist > parent_edge * 1.8` |
| `Planet::MAX_SPLITS_PER_FRAME` | `4` | Budget cap on newly built (uncached) splits per frame during gameplay |
| `Planet::CACHE_CAPACITY` | `256` | Maximum detached leaf `Group`s retained in the LRU `LeafCache` |
| `Planet::UNDERGROUND_BUFFER` | `4.0` m | Penetration threshold before `rescue_underground` pops a body back above terrain |

### Resolution & Thresholds by Quadtree Depth

Each split halves the chord edge length (`edge(d) = ROOT_EDGE / 2ᵈ`) and
quadruples node count (`4ᵈ` per root face):

| Depth `d` | Max Nodes (Globe) | Leaf Edge `E` | Triangle Edge (`E / 8`) | Split Below (`1.4 E`) | Merge Above (`1.8 E`) | Skirt Drop `clamp(0.04 E, 1, 20)` |
|---:|---:|---:|---:|---:|---:|---:|
| `0` | 20 | 1051.5 m | 131.4 m | 1472.0 m | 1892.6 m | 20.0 m |
| `1` | 80 | 525.7 m | 65.7 m | 736.0 m | 946.3 m | 20.0 m |
| `2` | 320 | 262.9 m | 32.9 m | 368.0 m | 473.2 m | 10.5 m |
| `3` | 1,280 | 131.4 m | 16.4 m | 184.0 m | 236.6 m | 5.3 m |
| `4` | 5,120 | 65.7 m | 8.2 m | 92.0 m | 118.3 m | 2.6 m |
| `5` | 20,480 | 32.9 m | 4.1 m | *(max depth)* | *(merged by `d = 4`)* | 1.3 m |

> **Why adaptive LOD matters:** A uniform `depth = 5` globe would require
> `20 × 4⁵ × 64 = 1,310,720` surface triangles (plus physics colliders). With
> the geodesic quadtree, a single surface focus point covers the entire globe in
> **~179 active leaves (~11,456 surface triangles)** — a **>100× reduction**
> while keeping 4.1 m detail directly underfoot.

---

## Part 1 — How the Geodesic Triangle Quadtree Works

### 1.1 From 20 Icosahedron Faces to a Forest of 20 Quadtrees

A classic 2D terrain quadtree subdivides a flat square into 4 quadrants. A
planet has no flat edges — projecting a single square onto a sphere causes
severe polar pinching (UV sphere) or noticeable corner distortion (cube sphere).

Instead, `Planet::new` builds an unsubdivided regular icosahedron via
`IcoSphere::new()`, which has **20 identical equilateral triangular faces**.
`Planet::build_roots` turns each face into a `depth = 0` root `QuadNode`, stored
in `Planet::roots: Vec<QuadNode>`:

- Every `QuadNode` stores its 3 unit-sphere corner directions
  `corners: [Vector3<f32>; 3]` in **counter-clockwise (CCW) outward winding
  order**.
- Every node also precomputes an approximate world-space `center`:
  ```rust
  let avg_dir = (corners[0] + corners[1] + corners[2]).normalize();
  let (r, _) = sampler.sample(avg_dir);
  center = Planet::CENTER + avg_dir * r;
  ```
- Each of the 20 roots independently grows and shrinks as a 4-way tree
  (`children: Option<Box<[QuadNode; 4]>>`).

### 1.2 Splitting a Triangle (`1 → 4`) and Spherical Projection

When a leaf needs higher detail, `QuadNode::split_corners` computes the three
edge midpoints and **normalizes them back onto the unit sphere**:

```rust
let ab = (a + b).normalize();
let bc = (b + c).normalize();
let ca = (c + a).normalize();
```

Normalizing the midpoint pushes the flat chord radially outward onto the curved
sphere surface. It then constructs 4 child triangles — three corner triangles
and one inverted centre triangle — all preserving **CCW outward winding**:

| Child Index | 2-bit Code | Corner Triple (CCW) | Region |
|---:|---|---|---|
| `0` | `00₂` | `[a, ab, ca]` | Corner `a` |
| `1` | `01₂` | `[ab, b, bc]` | Corner `b` |
| `2` | `10₂` | `[ca, bc, c]` | Corner `c` |
| `3` | `11₂` | `[ab, bc, ca]` | Central inverted triangle |

![Wireframe diagram of 1-to-4 spherical triangle splitting and midpoint normalization](diagrams/triangle-split-wireframe.svg)

### 1.3 Bit-Packed `u64` Node Keys

Every possible node across all 20 trees and all depths has a deterministic,
allocation-free `u64` identifier computed by `QuadNode::pack_key`:

```rust
key = (root_face as u64) | ((depth as u64) << 5) | (path << 9)
```

When `QuadNode::make_children` creates child `c ∈ {0, 1, 2, 3}` from a parent at
`self.depth`, it writes `c` into the 2-bit slot at `shift = 2 * self.depth`:

```rust
child_path = self.path | ((c as u64) << (2 * self.depth))
```

This single `u64` serves two roles simultaneously:
1. **Cache key** in `LeafCache` so detached GPU meshes + colliders can be
   matched in O(1) equality checks when the player returns to a region.
2. **Scene graph node ID** via `QuadNode::node_name()` → `"planet_q_{key:x}"`.

![Bit-packed u64 node key layout and concrete wireframe path example](diagrams/node-key-bitlayout.svg)

### 1.4 Inside a Leaf Patch: Fixed `4³ = 64`-Triangle Wireframe

Rather than rendering one giant triangle per quadtree leaf (which would produce
huge flat facets and require far deeper trees), **every active leaf runs
`Planet::subdivide_leaf` with a fixed `LEAF_SUBDIVISIONS = 3`**:

- Each edge is divided into `n = 2³ = 8` barycentric segments.
- Row `i ∈ 0..=8` contains `n - i + 1` vertices (9 vertices on the base row down
  to 1 vertex at corner `c`), totaling `(n + 1)(n + 2) / 2 = 45` surface
  vertices.
- Every grid vertex `(i, j)` computes barycentric weights:
  `wc = i / n`, `wb = j / n`, `wa = (n - i - j) / n`, projects onto the unit
  sphere via `dir = (a * wa + b * wb + c * wc).normalize()`, and evaluates
  `TerrainSampler::sample(dir)`:
  - **Macro continents:** `Fbm<Perlin>` at frequency `6.0`, amplitude `±2.2%` of
    `Planet::RADIUS` (`±22 m`).
  - **Fine ridges:** `Fbm<Perlin>` at frequency `32.0`, amplitude `±0.4%` of
    `Planet::RADIUS` (`±4 m`).
  - **Vertex albedo:** linear interpolation between `LOWLAND = [0.12, 0.28, 0.09]`
    and `HIGHLAND = [0.45, 0.38, 0.28]` based on normalized displacement `t ∈ [0, 1]`.
- Between adjacent rows `r0 = row_starts[i]` and `r1 = row_starts[i + 1]`, each
  step `j` emits:
  - 1 **upright** CCW triangle: `[v00, v01, v10]`
  - 1 **inverted** CCW triangle (when `j + 1 < n - i`): `[v01, v11, v10]`
  - Total: `n² = 64` surface triangles per leaf.

![Wireframe diagram of a single leaf patch barycentric grid and vertex/triangle split](diagrams/leaf-patch-wireframe.svg)

### 1.5 T-Junctions, LOD Seams, and Downward Visual Skirts

Because adjacent quadtree leaves can differ in depth (`depth d` next to
`depth d + 1`), the fine side evaluates `TerrainSampler::sample` at intermediate
edge vertices (**T-junctions**) that do not exist on the coarse side. Where the
procedural terrain rises or dips between coarse vertices, a sliver opens between
the two patches — letting the skybox or inner hydrosphere bleed through.

Instead of maintaining a combinatorial table of edge-stitched index buffers
(which also complicates physics colliders), `Planet::subdivide_leaf` appends
**visual-only downward skirts** along all three CCW perimeter edges (`edge_ab`,
`edge_bc`, `edge_ca`):

1. Compute depth-scaled skirt height:
   ```rust
   let skirt_drop = (node.edge_length() * 0.04).clamp(1.0, 20.0);
   ```
2. For each of the 3 edges (`n + 1 = 9` perimeter vertices), duplicate each top
   vertex radially inward toward `Planet::CENTER`:
   ```rust
   let bot = top - dirs[top_idx] * skirt_drop;
   ```
   copying the exact top vertex color so the seam blends seamlessly under PBR
   lighting.
3. Stitch each edge segment `(t0, t1)` to `(b0, b1)` with two outward-facing
   triangles: `[t0, b0, t1]` and `[t1, b0, b1]` (`3 × 8 × 2 = 48` skirt
   triangles, `3 × 9 = 27` skirt vertices).
4. **Surface-only physics:** `collider_vertices` (45) and `collider_indices`
   (64) are recorded *before* skirt generation, so rigid bodies never snag on
   hidden underground skirt walls.

![Wireframe plan view and side elevation of T-junction cracks and visual skirts](diagrams/lod-seam-skirts-wireframe.svg)

---

## Part 2 — How LOD Is Loaded, Streamed, Cached & Swapped

### 2.1 Focus Points & Split/Merge Hysteresis

Every frame (and once before frame 0), `focus_points(&scene, &viewport)` in
[`src/main.rs`](https://github.com/nrayamajhee/wgpu-test/blob/main/src/main.rs) gathers up to **three world-space points** that
require high terrain detail:

1. **Player** position (`Player::NODE`), when on foot outside the shuttle.
2. **Shuttle** position (`Shuttle::NODE`), so the parked or piloted shuttle
   always rests on high-resolution colliders.
3. **Camera eye** position (`viewport.eye_position()`), so zoomed-out or orbital
   camera views still keep visible terrain crisp.

For any quadtree node, `Planet::min_dist(node.center, focus_points)` computes
the shortest Euclidean distance to any of those focus points and tests two
asymmetric rules:

- **Split condition (`Planet::should_split`):**
  `depth < MAX_DEPTH` **and** `dist < edge_length * 1.4`
- **Merge condition (`Planet::should_merge`):**
  All 4 children must themselves be leaves, **and** `parent_dist > parent_edge * 1.8`,
  **and** every child's `dist > parent_edge * 1.8`.

The `[1.4 × edge, 1.8 × edge]` gap creates a **hysteresis dead-band**: hovering
near a boundary cannot cause a node to thrash between split and merged on
consecutive frames.

![Concentric hysteresis zones and logarithmic split/merge distance chart across depths 0 to 4](diagrams/hysteresis-rings.svg)

#### Node Lifecycle State Machine

```mermaid
stateDiagram-v2
    [*] --> Uncreated: Root exists at startup;\nchildren created lazily on split

    Uncreated --> ActiveLeaf: preload() root init\nor parent split (cache miss)
    ActiveLeaf --> SplitParent: should_split() & budget > 0\n[take_group -> LeafCache.push]
    SplitParent --> ActiveLeaf: all 4 children are leaves &\nshould_merge() on parent + all 4\n[LeafCache.take or rebuild]

    SplitParent --> EvictedFromCache: LeafCache exceeds 256\n(oldest LRU entry dropped)
    EvictedFromCache --> ActiveLeaf: parent merges later\n[rebuilt via build_leaf_group]

    note right of ActiveLeaf
        in_scene = true
        Mesh + fixed RigidBody +
        Rapier trimesh in Scene
    end note

    note right of SplitParent
        in_scene = false
        children = Some([QuadNode; 4])
        Parent Group sits in LeafCache
    end note
```

### 2.2 Startup Preload vs. Per-Frame Budgeted Streaming

Both startup and gameplay share the exact same traversal engine
(`Planet::update_with_budget`), differing only in `max_splits`:

| Phase | Entry Point | `max_splits` | Behavior |
|---|---|---|---|
| **Before Frame 0** | `Planet::preload` | `usize::MAX` | Synchronously inserts all 20 root faces, then splits all the way to `MAX_DEPTH` around the spawn focus points before the first render/physics tick. |
| **Every Active Frame** | `Planet::update` | `MAX_SPLITS_PER_FRAME = 4` | Caps newly built splits to at most **4 per frame** (up to `4 × 4 × 64 = 1,024` newly generated surface triangles/frame), spreading CPU noise + GPU buffer uploads across frames with zero stutter. |

Two crucial subtleties make streaming feel instantaneous:
1. **Merges are uncapped:** distant sibling collapses happen immediately because
   they simply detach 4 leaves into `LeafCache` and restore the cached parent.
2. **Cache hits are free:** during a split, `splits_left` is only decremented if
   `built_any` is `true` — if all 4 children are already warm in `LeafCache`,
   splitting costs **0 budget**.

![Four-frame wireframe filmstrip showing progressive LOD refinement and trailing merges as a focus point moves](diagrams/streaming-frames-wireframe.svg)

### 2.3 Traversal Order (`Planet::update_node`) & LRU `LeafCache`

`Planet::update_node` traverses each of the 20 root trees using a **bottom-up
merge, top-down split** strategy:

```mermaid
flowchart TD
    Start(["update_node(node, splits_left)"]) --> HasKids{"node.children\nis Some?"}

    HasKids -- "Yes (Internal Parent)" --> RecurseKids["Recurse into all 4 children first\n(bottom-up so grandchildren merge first)"]
    RecurseKids --> AllLeaves{"All 4 children\nare leaves?"}
    AllLeaves -- "No" --> Done1([Return])
    AllLeaves -- "Yes" --> CheckMerge{"should_merge(parent)\nAND all 4 children\n> 1.8 * parent_edge?"}
    CheckMerge -- "No" --> Done2([Return])
    CheckMerge -- "Yes" --> PrepParent["parent_group = LeafCache.take(node.key)\nor build_leaf_group(node)"]
    PrepParent --> DetachKids["Detach all 4 children via scene.take_group()\nand push into LeafCache"]
    DetachKids --> InsertParent["scene.add_group(parent_group)\nnode.in_scene = true"]
    InsertParent --> Done3([Return])

    HasKids -- "No (Active Leaf)" --> CheckSplit{"should_split(depth, min_dist)\nAND splits_left > 0?"}
    CheckSplit -- "No" --> Done4([Return])
    CheckSplit -- "Yes" --> MakeKids["children = node.make_children(sampler)"]
    MakeKids --> FetchOrBuild["For each of 4 children:\nLeafCache.take(child.key) or\nbuild_leaf_group(child) (sets built_any)"]
    FetchOrBuild --> DecBudget{"built_any?"}
    DecBudget -- "Yes" --> SubOne["splits_left -= 1"]
    DecBudget -- "No (all 4 cached!)" --> Swap
    SubOne --> Swap["ATOMIC SWAP:\n1. scene.take_group(parent) -> LeafCache.push\n2. scene.add_group(child 0..3)\n3. node.children = Some(children)"]
    Swap --> MoreBudget{"splits_left > 0?"}
    MoreBudget -- "Yes" --> RecurseNew["Recurse into 4 newly created children\nto refine further in the same call"]
    MoreBudget -- "No" --> Done5([Return])
    RecurseNew --> Done6([Return])
```

#### How `LeafCache` Works

`LeafCache` is a bounded LRU queue (`VecDeque<(u64, Group)>`, capacity `256`):

- **`push(key, group)`**: removes any stale entry with the same `key`, evicts
  the oldest entry from the front if `len >= 256`, and pushes `(key, group)` to
  the back (most recently used).
- **`take(key)`**: removes and returns the complete detached `Group` — still
  holding its already-uploaded WebGPU vertex/index/uniform buffers (`Mesh`) and
  its pre-built Rapier `RigidBody` + `trimesh` `Collider`.
- Because `Scene::take_group` extracts a node's `Mesh`, `RigidBody`, and
  `Collider` cleanly without destroying the GPU buffers, re-entering a recently
  visited area re-attaches terrain in microseconds with **zero noise evaluation
  and zero WebGPU buffer allocations**.

### 2.4 End-to-End Frame Execution Sequence

In [`src/main.rs`](https://github.com/nrayamajhee/wgpu-test/blob/main/src/main.rs), `Planet::update` runs **once per animation
frame before the fixed-timestep physics loop**, ensuring physics and rendering
always see the exact same terrain geometry:

```mermaid
sequenceDiagram
    participant Loop as run_loop (main.rs)
    participant Planet as Planet (planet.rs)
    participant Cache as LeafCache (LRU 256)
    participant Sampler as TerrainSampler
    participant Mesh as Renderer / Mesh::new_solid
    participant Scene as Scene + Rapier3D

    Loop->>Scene: world_transform(Player, Shuttle) + viewport.eye_position()
    Loop->>Planet: update(&mut scene, &renderer, &focus_points)

    loop For each of 20 roots (depth-first)
        alt Distant 4 leaf siblings merge
            Planet->>Cache: take(parent.key)
            opt Cache miss
                Planet->>Sampler: subdivide_leaf() (45 verts, 64 tris + skirts)
                Planet->>Mesh: Mesh::new_solid() (sync GPU buffer upload)
            end
            Planet->>Scene: take_group(child 0..3)
            Planet->>Cache: push(child.key, group) × 4
            Planet->>Scene: add_group(parent_group)
        else Nearby leaf splits (splits_left > 0)
            loop For each of 4 children
                Planet->>Cache: take(child.key)
                opt Cache miss (sets built_any = true)
                    Planet->>Sampler: subdivide_leaf() (noise + vertex colors + skirts)
                    Planet->>Mesh: Mesh::new_solid() (sync GPU buffer upload)
                end
            end
            Planet->>Scene: take_group(parent)
            Planet->>Cache: push(parent.key, parent_group)
            Planet->>Scene: add_group(child_group) × 4
        end
    end

    loop Fixed 60 Hz steps (while accumulator >= 1/60)
        Loop->>Scene: player.update() & scene.physics()
        Loop->>Planet: rescue_underground(Player, 1.0)
        Loop->>Planet: rescue_underground(Shuttle, Shuttle::RADIUS + 1.0)
    end

    Loop->>Scene: sync_transforms() + viewport.resolve_collision()
    Loop->>Mesh: renderer.render(&scene, &viewport)
```

### 2.5 Atomic Swaps, Physics Coupling & `rescue_underground`

Every active leaf `Group` created by `Planet::build_leaf_group` bundles three
components under the same node ID (`"planet_q_{key:x}"`):

1. **GPU Render Mesh (`Mesh::new_solid`)**: synchronously uploads 5 vertex
   buffers (`position`, `normal`, `tangent`, `uv`, `color`) and the index buffer
   using default 1×1 white/flat textures — no `async` texture fetches needed at
   runtime.
2. **Fixed Rigid Body (`RigidBodyBuilder::fixed()`)**: anchored at
   `Planet::CENTER`, so leaf vertices (stored relative to the planet centre)
   align exactly in world space.
3. **Surface-Only Collider (`ColliderBuilder::trimesh`)**: uses only the 45
   surface vertices and 64 surface triangles (no skirts).

Because **all 4 child `Group`s are constructed or pulled from `LeafCache` before
the parent is removed**, the swap in `Scene` is atomic within a single frame —
neither the renderer nor Rapier ever sees a frame with missing ground.

#### Handling Elevation Shifts on Refinement (`rescue_underground`)

When a coarse leaf (`depth d`) splits into finer children (`depth d + 1`), the
newly sampled detail noise can raise the terrain slightly above the old coarse
collider chord. If a fast-moving or grounded rigid body ends up beneath the
newly refined surface, `Planet::rescue_underground` catches it right after each
`Scene::physics()` step:

- Computes radial distance `dist = ||body_pos - Planet::CENTER||` and exact
  surface radius `surface_r = surface_radius(up)`.
- Ignores shallow penetrations (`dist >= surface_r - UNDERGROUND_BUFFER`, where
  `UNDERGROUND_BUFFER = 4.0 m`) so normal slope contacts never jitter.
- If `dist < surface_r - 4.0`, teleports the body radially outward to
  `surface_r + clearance` (`1.0 m` for the player, `Shuttle::RADIUS + 1.0 = 6.0 m`
  for the shuttle) and zeroes out any inward radial velocity (`vel · up < 0`).

![Diagram of atomic parent-child swap sequence and rescue_underground cross-section](diagrams/physics-and-rescue.svg)

---

## Code Map

| File | Key Symbols | Responsibility |
|---|---|---|
| [`src/world/planet.rs`](https://github.com/nrayamajhee/wgpu-test/blob/main/src/world/planet.rs) | `TerrainSampler`, `QuadNode`, `LeafData`, `LeafCache`, `Planet` | Geodesic quadtree, noise sampling, leaf subdivision, skirts, LRU cache, atomic swaps, `rescue_underground` |
| [`src/main.rs`](https://github.com/nrayamajhee/wgpu-test/blob/main/src/main.rs) | `focus_points`, `async_main`, `run_loop` | Calls `Planet::preload` before frame 0, collects `{player, shuttle, camera}` focus points, runs `Planet::update` before physics and `rescue_underground` after physics |
| [`src/scene/mod.rs`](https://github.com/nrayamajhee/wgpu-test/blob/main/src/scene/mod.rs) | `Scene::add_group`, `Scene::take_group`, `Scene::physics` | Inserts/extracts leaf `Group`s (mesh + fixed body + Rapier `trimesh` collider) and updates the Rapier `QueryPipeline` |
| [`src/renderer/mesh.rs`](https://github.com/nrayamajhee/wgpu-test/blob/main/src/renderer/mesh.rs) | `Mesh::new_solid` | Synchronous WebGPU buffer upload for untextured vertex-colored PBR terrain patches |
| [`src/renderer/geometry.rs`](https://github.com/nrayamajhee/wgpu-test/blob/main/src/renderer/geometry.rs) | `Geometry::compute_normals` | Area-weighted smooth vertex normals computed per leaf after noise displacement and skirt generation |

> **Note on inline comments:** A few older doc-comment lines in
> `src/world/planet.rs` still mention earlier tuning values (`MAX_DEPTH = 6`,
> `D = 4` / 256 triangles). The actual compiled constants in `impl Planet` are
> `MAX_DEPTH = 5` and `LEAF_SUBDIVISIONS = 3` (`4³ = 64` surface triangles per
> leaf), which are also verified by `planet::tests::quadtree_has_20_roots_unique_keys_and_outward_leaves`.
