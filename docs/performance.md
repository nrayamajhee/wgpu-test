# Performance

How frame time is measured, how work is split across the main thread, Web Worker
pool, and GPU, and which optimizations keep frame rates smooth.

## The overlay

Press `` ` `` (backtick) anywhere to toggle the top-right [`PerfOverlay`](api/wgpu_test/ui/perf/struct.PerfOverlay.html).
It aggregates [`FrameSample`](api/wgpu_test/ui/perf/struct.FrameSample.html) measurements every 250 ms (4 Hz): timing rows and `uniform writes` are window
averages, while `draws` and `workers` are last-frame snapshots.

| Line | Meaning |
|---|---|
| `frame` | Frame interval, FPS, and worst frame in the 250 ms window |
| `main` | Main-thread callback time (the remainder is idle or browser overhead) |
| `· lod` | Draining worker results, GPU uploads ([`take_upload_stats`](api/wgpu_test/world/planet/fn.take_upload_stats.html)), [`QuadtreeLayer`](api/wgpu_test/world/planet/struct.QuadtreeLayer.html) walk, [`GrassField`](api/wgpu_test/world/planet/grass/struct.GrassField.html) tile updates, and physics spatial refreshes |
| `· sim` | Player, shuttle, character animation, flight trajectory/HUD updates, and physics steps |
| `· render` | CPU time in [`Renderer`](api/wgpu_test/renderer/struct.Renderer.html) to record and submit GPU commands (excludes actual GPU execution time) |
| `draws` | Last-frame [`RenderStats`](api/wgpu_test/renderer/struct.RenderStats.html) snapshot: main-pass draws vs total scene meshes, [`Culling`](api/wgpu_test/renderer/struct.Culling.html) count, and shadow-map draws |
| `uniform writes` | Per-mesh uniform buffers rewritten per frame (unchanged meshes are skipped) |
| `workers` | Last-frame snapshot: active [`LeafWorkers`](api/wgpu_test/world/planet/jobs/wasm/struct.LeafWorkers.html), in-flight terrain/water leaf builds, and [`LeafCache`](api/wgpu_test/world/planet/struct.LeafCache.html) patches (excludes grass/map jobs) |
| `memory` | RAM in use, then its parts: the game's own memory, the workers' together, and the page's JavaScript heap (Chrome and Edge only). The first two never shrink, so they show the most used so far. Textures and meshes on the GPU aren't counted |

GPU execution time is not measured: when `frame` is much larger than `main`, the
GPU or display refresh rate is the bottleneck.

<div class="shots">
<figure><a href="screenshots/23-performance-overlay.png"><img src="screenshots/23-performance-overlay.png" alt="Performance overlay open over a grass field" loading="lazy"></a><figcaption>The overlay while standing in dense grass.</figcaption></figure>
</div>

## Measured natively

Run `cargo test --release main_thread_breakdown -- --ignored --nocapture` to
build 1,682 ground-camera land leaves (204 vertices / 448 triangles each) and
time main-thread CPU work outside GPU calls. Measured natively on an Apple
laptop (wasm runs ~2–3× slower):

| Work | Where | Time |
|---|---|---|
| Build one leaf patch ([`LeafData`](api/wgpu_test/world/planet/struct.LeafData.html): 204 vertices / 448 triangles) | worker | ~959 µs |
| Pack it for upload ([`PackedLeaf`](api/wgpu_test/world/planet/struct.PackedLeaf.html): interleave, bounds, incl. clone) | worker | ~15 µs |
| Build its collider ([`LeafCollider`](api/wgpu_test/world/planet/enum.LeafCollider.html)) | main | ~22 µs |
| One physics step (all 1,682 leaf colliders, a walking body) | main | ~738 µs |
| [`Scene`](api/wgpu_test/scene/struct.Scene.html) transforms and mesh list | main | ~131 µs |

Gameplay builds colliders only for leaves within 300 m of focus, making live
physics far faster than the full-tree benchmark. Real main-thread costs are
wasm-to-JS render calls (hundreds per frame) and uploading new patches while
moving.

Unoptimized frames run ~6× slower (12.7 ms on foot, 34 ms spikes on patch
arrival), so `trunk serve` builds app code with light optimization and
dependencies with full optimization.

Swept collision runs only on fast bodies. The raycast tree rebuilds whole each
step (< 0.1 ms for 900 terrain colliders), avoiding Rapier's incremental drift
that once slowed the shuttle's ~100 feeler rays from < 1 ms to 10–80 ms.

## Who does what

```mermaid
flowchart TD
    subgraph Main["Main Thread"]
        direction TB
        Input["Input, UI and Camera"]
        LOD["Quadtree Walk and Dispatch"]
        Upload["GPU Upload and Colliders"]
        Sim["Physics, Animation and Flight"]
        Render["Cull, Record and Submit"]
        Input --> LOD --> Upload --> Sim --> Render
    end

    subgraph Pool["Worker Pool (1–10 threads)"]
        direction TB
        Albedo["1. World Builder Albedo (urgent)"]
        Clouds["2. Usual-Clouds Cube Map (urgent)"]
        Leaves["3. Leaf Patch Geometry (by distance, cancellable)"]
        Grass["4. Grass Tile Scatter (by distance)"]
        Colors["5. Ground Color Strips (background)"]
    end

    LOD -->|"Prioritized jobs & leaf cancels"| Pool
    Pool -->|"Transferred typed arrays"| Upload
```

At startup [`LeafWorkers`](api/wgpu_test/world/planet/jobs/wasm/struct.LeafWorkers.html) spawns `cores - 2` Web Workers up to 8 cores and `cores - 1`
above 8 cores (clamped to `1..=`[`MAX_WORKERS`](api/wgpu_test/world/planet/jobs/wasm/constant.MAX_WORKERS.html)), each running [`run_leaf_worker`](api/wgpu_test/world/planet/jobs/wasm/fn.run_leaf_worker.html). Each worker caches active [`SamplerSpec`](api/wgpu_test/world/planet/enum.SamplerSpec.html) samplers and runs one
task at a time in priority order so cancels apply between jobs:

| Task | Priority | Fallback | Cancellable | Size / output |
|---|---|---|---|---|
| **1. World Builder albedo** | Urgent | Few rows/frame ([`AlbedoJob`](api/wgpu_test/world/planet/struct.AlbedoJob.html)) on main thread | No | Tileable 128 × 128 [`albedo_pixels`](api/wgpu_test/world/planet/fn.albedo_pixels.html) surface-noise texture |
| **2. Usual-clouds cube map** | Urgent | — | No | [`UsualClouds`](api/wgpu_test/world/climate/struct.UsualClouds.html) baseline cover, height, and water via [`paint_clouds`](api/wgpu_test/world/planet/color_map/fn.paint_clouds.html) (64² per face) |
| **3. Leaf patch geometry** | By distance | — | Yes (camera moves away) | [`LeafJob`](api/wgpu_test/world/planet/struct.LeafJob.html) terrain/water vertices, normals, colors, sky openness, packed GPU & collider buffers ([`PackedLeaf`](api/wgpu_test/world/planet/struct.PackedLeaf.html)) |
| **4. Grass tile scatter** | By distance | — | No | [`GrassJob`](api/wgpu_test/world/planet/grass/struct.GrassJob.html) clump positions and packed [`GrassTile`](api/wgpu_test/world/planet/grass/struct.GrassTile.html) look buffers sent directly to the GPU grass pool |
| **5. Ground color strips** | Background | — | No | 256²-per-face [`ColorMap`](api/wgpu_test/world/planet/color_map/struct.ColorMap.html) for indirect light and reflections |

Workers return packed geometry, grass, and textures as zero-copy transferred
typed arrays copied straight into GPU buffers without crossing wasm memory. The
main thread owns only frame-coupled state: the quadtree, GPU objects, Rapier
colliders, and physics (see
[Planet LOD](planet-lod.md#streaming-without-hitches-or-holes) and
[Rendering](rendering.md#keeping-the-main-thread-free)).

## GPU and idle savings

| Optimization | How it saves work |
|---|---|
| **Idle frame halting** | While paused or in the main menu with workers idle, [`run_loop`](api/wgpu_test/fn.run_loop.html) runs 60 frames (~1 s) with wind stopped so temporal cloud blending settles, then halts; resumes on resize, debug toggle, or **Settings** |
| **GPU grass cull & indirect draws** | Up to 2,048 tiles live in a 42 MB [`Grass`](api/wgpu_test/renderer/grass/struct.Grass.html) GPU pool; a compute shader culls and thins clumps into 4 indirect draw calls with zero per-clump CPU work |
| **Stationary shadow caching** | In [`Shadows`](api/wgpu_test/renderer/shadows/struct.Shadows.html), two near cascades update every frame; [`CascadeCache`](api/wgpu_test/renderer/shadows/struct.CascadeCache.html) alternates two far cascades every other frame unless camera moves > 5 % cascade width, size shifts > 1 %, or player/shuttle overlaps |
| **Quarter-res cloud reprojection** | [`Clouds`](api/wgpu_test/renderer/clouds/struct.Clouds.html) ray-marches 1 pixel per 2 × 2 block per frame with temporal resolve; weather and cloud-shade cube maps refresh at most 1 face per frame |
| **Dirty atmosphere LUTs** | [`AtmosphereTables`](api/wgpu_test/renderer/atmosphere/struct.AtmosphereTables.html) rebuilds transmittance, multiscatter, and sky-irradiance tables only on parameter edits; sky-view, aerial-perspective, and env cube maps refresh only when camera, sun, or ground color changes |
| **Builder slider throttle** | [`PlanetPreview`](api/wgpu_test/world/planet/struct.PlanetPreview.html) caps planet-layer resampling to once every 250 ms while dragging sliders so workers are not repeatedly cancelled mid-preview |
| **Settings toggles** | [`AppState`](api/wgpu_test/ui/app_state/struct.AppState.html) sets **Render Scale**, **Anti-Aliasing**, **Shadows**, **Grass** and **Clouds** (by level or detail), and toggles **Ambient Occlusion** ([`ContactShading`](api/wgpu_test/renderer/contact/struct.ContactShading.html)) off in **Settings** (previewed live while paused) to lower GPU load |

## What's next

| Idea | Benefit & trade-off |
|---|---|
| **Rendering in a worker** | Moving [`Renderer`](api/wgpu_test/renderer/struct.Renderer.html) and simulation onto `OffscreenCanvas` leaves the main thread solely for UI/input so sliders never stall frames; requires WebGPU-in-workers (supported in Chrome) |
| **Terrain on the GPU** | Compute-shader [`TerrainSampler`](api/wgpu_test/world/planet/struct.TerrainSampler.html) evaluation would outpace any CPU [`LeafWorkers`](api/wgpu_test/world/planet/jobs/wasm/struct.LeafWorkers.html) pool (bump and clouds already run on GPU), though nearby heights still require readback for colliders |
| **Shared-memory threads** | Rayon in wasm needs a nightly toolchain plus cross-origin isolation headers on every host—unnecessary while the [`jobs`](api/wgpu_test/world/planet/jobs/index.html) worker pool keeps up |
