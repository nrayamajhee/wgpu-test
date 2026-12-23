# Planet LOD

Covering a 63.7 km-radius planet in 3 m triangles would require ~13 billion
triangles plus colliders. Instead, [`Planet`](api/wgpu_test/world/planet/struct.Planet.html) keeps full detail near the player,
shuttle, and camera while coarsening smoothly with distance—typically 1,000 to
3,000 patches cover the entire globe.

Terrain and water use two identical [`QuadtreeLayer`](api/wgpu_test/world/planet/struct.QuadtreeLayer.html) instances with the same
[`LodParams`](api/wgpu_test/world/planet/lod/struct.LodParams.html).

## A quadtree on an icosahedron

Cube-spheres distort heavily near their corners, so each [`QuadtreeLayer`](api/wgpu_test/world/planet/struct.QuadtreeLayer.html) starts from an
**icosahedron** of 20 nearly equal triangles, each the root of a quadtree of [`QuadNode`](api/wgpu_test/world/planet/struct.QuadNode.html)s.
Splitting connects edge midpoints into four children and projects those
midpoints onto the sphere so every level hugs the curvature more closely.

![Splitting a triangle into four and projecting midpoints onto the sphere](diagrams/triangle-split-wireframe.svg)

Every node carries a 64-bit key packing its root face, depth, and child path.
The same key names the node in the scene and indexes the [`LeafCache`](api/wgpu_test/world/planet/struct.LeafCache.html) without
extra bookkeeping.

## Leaves are fixed-size patches

Only leaves render. Every leaf at any depth is a fixed 256-triangle [`LeafData`](api/wgpu_test/world/planet/struct.LeafData.html) patch (configured per [`LayerConfig`](api/wgpu_test/world/planet/struct.LayerConfig.html)) that
shrinks as depth grows. Large leaves cut patch count to a quarter of 64-triangle
leaves at equal detail, reducing builds, swaps, and draw calls.

Each terrain leaf becomes one mesh and—within 300 m of a focus point—one static
Rapier [`LeafCollider`](api/wgpu_test/world/planet/enum.LeafCollider.html), so physics automatically matches visual detail.

| | Terrain | Water |
|---|---|---|
| Deepest level | 14 (~25 cm triangles); range 9–16 in settings | Same |
| Triangles per leaf | 256 | Same |
| Collider | Yes (within 300 m of focus) | No |
| Upload budget per frame | 2 ms | 2 ms |

Because each leaf adds 4 subdivisions, level 14 equals 14 + 4 = 18 whole-globe
subdivisions (settings reach 20, or ~6 cm). Finer than default makes a running
player cross patch seams so often that swaps jolt the ground; the bump map
handles detail below ~25 cm.

Water buried under land stays coarse: each water patch checks terrain height at
its center via [`WaterSampler`](api/wgpu_test/world/planet/struct.WaterSampler.html) and only splits if the sea could surface inside it.

## When to split and merge

One continuous [`LodRule`](api/wgpu_test/world/planet/lod/struct.LodRule.html) spans every altitude from walking to orbit—replacing earlier
ground/flight/orbit bands that visibly rebuilt at altitude borders. A patch
splits while its edge exceeds the allowed length at distance `d`:

```text
allowed(d) = view / detail × max(1, d / (sharp area × height)) ^ falloff
```

`height` is altitude above ground or sea. `view = height × R / (height + R)`
tracks `height` near the surface and levels off toward planet radius `R` in
orbit, so triangles stop growing once the whole globe fits in view.

### The settings

The World Builder's **LOD** tab configures [`LodParams`](api/wgpu_test/world/planet/lod/struct.LodParams.html) for all worlds (saved in browser storage
as [`LOD_STORAGE_KEY`](api/wgpu_test/ui/world_generator/constant.LOD_STORAGE_KEY.html), auto-migrating older [`LEGACY_LOD_STORAGE_KEY`](api/wgpu_test/ui/world_generator/constant.LEGACY_LOD_STORAGE_KEY.html) saves) and carries straight
into gameplay.

| Setting | Default | What it does |
|---|---:|---|
| Detail | 3.0 | Global triangle fineness: higher is finer. |
| Sharp Area | 2.0 × height | How far the finest in-view detail extends before triangles grow. |
| Falloff | 1.3 | Growth rate beyond Sharp Area: 1 holds screen size roughly constant, 4 coarsens fastest. |
| Subdivisions | 18 (25.6 cm) | Smallest triangles up close (range 13–20, ~8.2 m down to ~6.4 cm). |

Regardless of falloff, every level keeps a ring at least half a patch wide so
neighbors differ by at most two levels.

On foot, default level rings end at ~32, 56, 99, 174, 308, and 547 m, keeping
triangles 7–16 pixels wide to the horizon (1080p, 60° FOV).

Older defaults (Sharp Area 1.5, Falloff 2.5, for a 10× smaller planet) stopped
at 13 m with ~25 px triangles at a quarter of the patches:

| | Old defaults | Defaults |
|---|---|---|
| Finest level ends, standing | 13 m | 32 m |
| Patches standing / 20 m up | 351 / 683 | 1,244 / 2,609 |

Default settings cost ~3 ms CPU and ~11.5 ms GPU per ground frame (Apple GPU).
Grass uses its own eye-distance LOD (see [Grass](grass.md)). Older saved
settings stay intact until you click **Reset** on the tab.

Below the sliders, a preview table computed via [`LodOutlook`](api/wgpu_test/world/planet/lod/struct.LodOutlook.html) estimates underfoot/horizon triangle size and
patch counts on foot and at 100 m, 1 km, and 10 km.

Opening the tab turns on **Wireframe**, hides **Clouds**, and selects **Biomes**
Ground View. Each layer caps at 4,000 patches so extreme settings cannot stall
the app.

<div class="shots">
<figure><a href="screenshots/07-builder-lod-wireframe.png"><img src="screenshots/07-builder-lod-wireframe.png" alt="LOD tab with the globe in wireframe" loading="lazy"></a><figcaption>The LOD tab, with wireframe on and clouds hidden.</figcaption></figure>
</div>

### Focus points

Camera, player, and shuttle positions (collected by [`focus_points`](api/wgpu_test/fn.focus_points.html)) each evaluate the rule as a [`LodEye`](api/wgpu_test/world/planet/lod/struct.LodEye.html) from their own height; every
patch uses the finest request so terrain refines around the player while the
camera descends.

| Rule | Behavior |
|---|---|
| **Bounding-circle distance** | Measured to each patch's bounding circle ([`patch_radius`](api/wgpu_test/world/planet/lod/fn.patch_radius.html)) so the patch underfoot always refines. |
| **Merge hysteresis** | Merges only past 1.25× split distance *and* 1.2× finer than needed, preventing split/merge flicker. |
| **Horizon culling** | Patches behind the planet's horizon ([`horizon_angle`](api/wgpu_test/world/planet/lod/fn.horizon_angle.html)) never split, with margin for tall mountains. |

## Streaming without hitches or holes

Generating terrain and uploading buffers for many patches in one frame would
stutter, so streaming spreads work across Web Workers, queues, budgets, and
safeguards:

| Mechanism | Budget / Rule | Role |
|---|---|---|
| **Worker pool** | Spare cores (`cores − 2`, or `cores − 1` past 8 cores, max 10) | [`LeafWorkers`](api/wgpu_test/world/planet/jobs/wasm/struct.LeafWorkers.html) (running [`run_leaf_worker`](api/wgpu_test/world/planet/jobs/wasm/fn.run_leaf_worker.html)) handle off-thread builds for terrain/water patches, grass scatter, albedo texture, and ground-color / usual-clouds cube maps. |
| **Worker queue** | Up to 8 in-flight patch+grass jobs per worker | [`LeafBuilds`](api/wgpu_test/world/planet/struct.LeafBuilds.html) schedules [`LeafJob`](api/wgpu_test/world/planet/struct.LeafJob.html)s in priority order: (1) urgent albedo & usual-clouds maps, (2) nearest terrain & grass, (3) ground-color strips. Cancels after 30 unwanted frames; sampler tags drop stale results. |
| **Worker fallback** | Content-hashed assets; inline fallback on crash | Prevents stale loader/wasm mismatches. Failed workers fall back to other workers or inline (cube maps stay worker-only); loading-screen preloads run inline with **Detail** capped at 1.0. |
| **Frame upload budget** | 2 ms/frame terrain + 2 ms/frame water (≥1 patch always) | [`BuildBudget`](api/wgpu_test/world/planet/struct.BuildBudget.html) paces main-thread uploads nearest-first so detail ripples outward smoothly without frame spikes. |
| **Patch-local precision** | 64-bit math shifted to whole-metre patch origin | Keeps 32-bit GPU vertices within a few km of zero for sub-millimetre precision everywhere on the 64 km sphere. |
| **Detached patch cache** | 256-entry LRU ([`LeafCache`](api/wgpu_test/world/planet/struct.LeafCache.html)) | Detached leaves keep GPU buffers and colliders alive; re-splitting or merging back to cached patches is free and skips the frame budget. |
| **Collider reach** | Within 300 m of any focus point | Avoids building costly colliders far away; raycast tree rebuilds once per frame after swaps and after each physics step ([Performance](performance.md)). |
| **Ground-loading hold** | Within 50 m of surface without collider below | Zeroes body velocity until the collider arrives (e.g., right after spawn). |
| **Underground rescue** | >4 m below exact terrain surface | Lifts body to surface clearance (1.1 m player, 6 m shuttle) and cancels inward radial velocity after every physics step. |

Key streaming details that keep frames seamless:

- **Zero-copy GPU upload:** workers transfer interleaved, GPU-ready vertex
  arrays and bounds as [`PackedLeaf`](api/wgpu_test/world/planet/struct.PackedLeaf.html) so the main thread copies straight into GPU buffers without
  bouncing through wasm memory.
- **Border-ring normals:** every 16-per-edge patch samples a 1-vertex border
  ring (54 extra samples) to compute area-weighted normals from the 6 triangles
  around each vertex. Grid normals always run—even with flat shading—so biome
  cliff slopes stay accurate while flat shading stores radial normals and
  derives faceted triangles in the shader.
- **Atomic swaps:** all four children must finish building (or come from cache)
  before their parent leaves the scene, so neither rendering nor physics ever
  sees a hole.
- **Seamless launch:** World Builder patches carry directly into gameplay, and
  confirming a spawn point adds player and shuttle focus points while the camera
  descends.

```mermaid
flowchart TD
    Walk["Quadtree walk (nearest first)"] --> Q["Worker queue (priority + 8/worker cap)"]
    Q --> W["Web Worker builds packed GPU buffers"]
    W --> B["Main-thread upload (2 ms/layer budget)"]
    B --> S["Atomic 4-child swap + 256-entry LRU cache"]
```

![Detail refining over successive frames as a focus point moves](diagrams/streaming-frames-wireframe.svg)

## Seams between levels

Where a fine leaf meets a coarser one, extra vertices along the shared edge
(T-junctions) hug the true surface while the coarse edge cuts across, risking
hairline cracks. Two measures hide them:

| Measure | How it works |
|---|---|
| **Skirts** | Every land and water [`LeafData`](api/wgpu_test/world/planet/struct.LeafData.html) drops a double-sided, surface-normal wall deep enough for neighbors up to 3 levels coarser (8× triangles sagging `8·tri²/R` + relief; none for flat water). Depth tests and water's depth pre-pass hide buried skirts ([Rendering](rendering.md#draw-order-and-transparency)); underwater views draw upward skirts. Excluded from [`LeafCollider`](api/wgpu_test/world/planet/enum.LeafCollider.html). |
| **Shared normals** | The symmetric 6-triangle stencil over the 1-vertex border ring yields identical normals on equal-depth shared edges, preventing lighting seams. |

![T-junction cracks and the skirts that hide them](diagrams/lod-seam-skirts-wireframe.svg)

## Keeping bodies above ground

When coarse patches refine underfoot, resting bodies usually settle over
centimetre shifts through [`Scene`](api/wgpu_test/scene/struct.Scene.html) physics. If a collider is still loading within 50 m or
a large refinement leaves a body >4 m underground, the hold and rescue
safeguards on [`Planet`](api/wgpu_test/world/planet/struct.Planet.html) keep [`Player`](api/wgpu_test/game/player/struct.Player.html) and [`Shuttle`](api/wgpu_test/game/shuttle/struct.Shuttle.html) safe:

```mermaid
flowchart TD
    Swap["Atomic quadtree swap (all 4 children ready)"] --> Reach{"Within 300 m of focus?"}
    Reach -- "Yes" --> Col["Build static Rapier collider"]
    Reach -- "No" --> Mesh["Render mesh only"]
    Col --> Ray["Rebuild raycast tree"]
    Ray --> Hold{"Body within 50 m of ground without collider below?"}
    Hold -- "Yes" --> Freeze["Hold body still (zero velocity) until collider loads"]
    Hold -- "No" --> Step["Physics step"]
    Step --> Depth{"Body more than 4 m below exact surface?"}
    Depth -- "Yes" --> Lift["Lift above surface (1.1 m player / 6 m shuttle) and cancel downward speed"]
    Depth -- "No" --> Ok["Continue normal motion"]
```
