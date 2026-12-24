# Planet LOD

Covering a 63.7 km-radius planet in 3 m triangles would require ~13 billion
triangles plus colliders. Instead, [`Planet`](api/wgpu_test/world/planet/struct.Planet.html)
keeps full detail near the player, active craft, and camera while coarsening
smoothly with distance—typically 500 to 900 patches per layer cover the entire
globe.

Terrain and water use two identical [`QuadtreeLayer`](api/wgpu_test/world/planet/struct.QuadtreeLayer.html)
instances with the same [`LodParams`](api/wgpu_test/world/planet/lod/struct.LodParams.html).

## A quadtree on an icosahedron

Cube-spheres distort heavily near their corners, so each layer starts from an
**icosahedron** of 20 nearly equal triangles, each the root of a quadtree.
Splitting connects edge midpoints into four children and projects those
midpoints onto the sphere so every level hugs the curvature more closely.

![Splitting a triangle into four and projecting midpoints onto the sphere](diagrams/triangle-split-wireframe.svg)

Every node carries a 64-bit key packing its root face, depth, and child path.
The same key names the node in the scene and indexes the patch cache without
extra bookkeeping.

## Leaves are fixed-size patches

Only leaves render. Every leaf at any depth is a fixed 1,024-triangle patch
(32 triangles per edge, 561 surface vertices) that shrinks as depth grows. Large
leaves cut patch count to a quarter of 256-triangle leaves at equal detail,
reducing builds, swaps, and draw calls.

Each terrain leaf becomes one mesh and—within 300 m of a focus point—one static
Rapier collider, so physics automatically matches visual detail.

| | Terrain | Water |
|---|---|---|
| Deepest level | 13 (~25 cm triangles); range 8–15 in settings | Same |
| Triangles per leaf | 1,024 | Same |
| Collider | Yes (within 300 m of focus) | No |
| Upload budget per frame | 2 ms | 2 ms |

Because each leaf adds 5 subdivisions, level 13 equals 13 + 5 = 18 whole-globe
subdivisions (settings reach 20, or ~6 cm). Finer than default makes a running
player cross patch seams so often that swaps jolt the ground; the bump map
handles detail below ~25 cm.

Water buried under land stays coarse: each water patch checks terrain height at
its center and only splits if the sea could surface inside it.

## When to split and merge

One continuous [`LodRule`](api/wgpu_test/world/planet/lod/struct.LodRule.html)
spans every altitude from walking to orbit. A patch splits while its edge
exceeds the allowed length at distance `d`:

```text
allowed(d) = 2 × view / detail × max(1, d / (sharp area × height)) ^ falloff
```

`height` is altitude above ground or sea (at least 2 m).
`view = height × R / (height + R)` tracks `height` near the surface and levels
off toward planet radius `R` in orbit, so triangles stop growing once the whole
globe fits in view.

### The settings

**Settings → Terrain** has **Low**, **Medium** and **High**, or **Custom** with
[`LodParams`](api/wgpu_test/world/planet/lod/struct.LodParams.html) of your own
under **Terrain Detail**. Changes show at once, on the globe behind the menu as in
a paused game. These are **High**'s:

| Setting | High | What it does |
|---|---:|---|
| Sharpness | 3.0 | Global triangle fineness: higher is finer. |
| Sharp Area | 2.0 × height | How far the finest in-view detail extends before triangles grow. |
| Falloff | 1.3 | Growth rate beyond Sharp Area: 1 holds screen size roughly constant, 4 coarsens fastest. |
| Subdivisions | 18 (25.6 cm) | Smallest triangles up close (range 13–18, ~8.2 m down to 25.6 cm). |

Regardless of falloff, every level keeps a ring at least half a patch wide so
neighbors differ by at most two levels. On foot, default level rings end at
~37, 66, 118, 212, 383, and 698 m (~488 patches per layer at 2 m / ~631 at 6 m /
~887 at 20 m up), keeping triangles 7–16 pixels wide to the horizon at 1080p /
60° FOV. Grass uses its own eye-distance LOD (see [Grass](grass.md)).

**Low** goes to 17 subdivisions at 60 % of the sharpness, and **Medium** to 18 at
80 %. To see what a setting does, turn on **Wireframe** in the top bar. Each layer
caps at 4,000 patches so extreme settings cannot stall the app.

<div class="shots">
<figure><a href="screenshots/07-builder-lod-wireframe.png"><img src="screenshots/07-builder-lod-wireframe.png" alt="The globe in wireframe" loading="lazy"></a><figcaption>The globe in wireframe, with the clouds hidden: triangles grow toward its edge.</figcaption></figure>
</div>

### Focus points

Camera, player, car, and shuttle positions each evaluate the rule from their
own height; every patch uses the finest request so terrain refines around the
player and craft while the camera descends.

| Rule | Behavior |
|---|---|
| **Bounding-circle distance** | Measured to each patch's bounding circle so the patch underfoot always refines. |
| **Merge hysteresis** | Merges only when past 1.25× split distance *or* 1.2× finer than needed (and all four children agree, unless held by a finer level's ring), preventing split/merge flicker. |
| **Horizon culling** | Patches behind the planet's horizon never split, with margin for tall mountains. |

## Streaming without hitches or holes

Generating terrain and uploading buffers for many patches in one frame would
stutter, so streaming spreads work across Web Workers, queues, budgets, and
safeguards:

| Mechanism | Budget / Rule | Role |
|---|---|---|
| **Worker pool** | Spare cores (`cores − 2`, or `cores − 1` past 8 cores, max 10) | [`LeafWorkers`](api/wgpu_test/world/planet/jobs/wasm/struct.LeafWorkers.html) handle off-thread builds for terrain/water patches, grass scatter, albedo texture, and ground-color / usual-clouds cube maps. |
| **Worker queue** | Up to 8 in-flight patch+grass jobs per worker | Schedules jobs in priority order: (1) urgent albedo & usual-clouds maps, (2) nearest terrain & grass, (3) ground-color strips. Cancels after 30 unwanted frames; sampler tags drop stale results. |
| **Worker fallback** | Content-hashed assets; inline fallback on crash | Prevents stale loader/wasm mismatches. Failed workers fall back to other workers or inline (cube maps stay worker-only); loading-screen preloads run inline with **Detail** capped at 1.0. |
| **Frame upload budget** | 2 ms/frame terrain + 2 ms/frame water (≥1 patch always) | Paces main-thread uploads nearest-first so detail ripples outward smoothly without frame spikes. |
| **Patch-local precision** | 64-bit math shifted to whole-metre patch origin | Keeps 32-bit GPU vertices within a few km of zero for sub-millimetre precision everywhere on the 64 km sphere. |
| **Detached patch cache** | 256-entry LRU ([`LeafCache`](api/wgpu_test/world/planet/struct.LeafCache.html)) | Detached leaves keep GPU buffers and colliders alive; re-splitting or merging back to cached patches is free and skips the frame budget. |
| **Collider reach** | Within 300 m of any focus point | Avoids building costly colliders far away; raycast tree rebuilds once per frame after swaps and after each physics step ([Performance](performance.md)). |
| **Ground-loading hold** | Within 50 m of surface without collider below | Cancels inward (downward) velocity until the collider arrives while preserving sideways and upward motion (e.g., right after spawn). |
| **Underground rescue** | >4 m below exact terrain surface | Lifts body to surface clearance (1.1 m player, ~1.3 m car, 6 m shuttle) and cancels inward radial velocity after every physics step. |

Key streaming details that keep frames seamless:

- **Zero-copy GPU upload:** workers transfer interleaved, GPU-ready vertex
  arrays and bounds so the main thread copies straight into GPU buffers without
  bouncing through wasm memory.
- **Border-ring normals:** every 32-per-edge patch samples a 1-vertex border
  ring (102 extra samples) to compute area-weighted normals from the 6 triangles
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
| **Skirts** | Every land and water patch drops a double-sided, surface-normal wall deep enough for neighbors up to 3 levels coarser (`1 m + 8·tri²/R` + relief, capped at 200 m; flat water keeps the curvature drop). Depth tests and water's depth pre-pass hide buried skirts ([Rendering](rendering.md#draw-order-and-transparency)); underwater views draw upward skirts. Excluded from physics colliders. |
| **Shared normals** | The symmetric 6-triangle stencil over the 1-vertex border ring yields identical normals on equal-depth shared edges, preventing lighting seams. |

![T-junction cracks and the skirts that hide them](diagrams/lod-seam-skirts-wireframe.svg)

## Keeping bodies above ground

When coarse patches refine underfoot, resting bodies usually settle over
centimetre shifts through physics. If a collider is still loading within 50 m
or a large refinement leaves a body >4 m underground, the hold and rescue
safeguards keep bodies safe:

```mermaid
flowchart TD
    Swap["Atomic quadtree swap (all 4 children ready)"] --> Reach{"Within 300 m of focus?"}
    Reach -- "Yes" --> Col["Build static Rapier collider"]
    Reach -- "No" --> Mesh["Render mesh only"]
    Col --> Ray["Rebuild raycast tree"]
    Ray --> Hold{"Body within 50 m of ground without collider below?"}
    Hold -- "Yes" --> Freeze["Cancel downward velocity until collider loads"]
    Hold -- "No" --> Step["Physics step"]
    Step --> Depth{"Body more than 4 m below exact surface?"}
    Depth -- "Yes" --> Lift["Lift above surface (1.1 m player / ~1.3 m car / 6 m shuttle) and cancel downward speed"]
    Depth -- "No" --> Ok["Continue normal motion"]
```
