# Performance

How frame time is measured, how work is split across the main thread, Web Worker
pool, and GPU, and which optimizations keep frame rates smooth.

## The overlay

Press `` ` `` (backtick) anywhere to toggle the top-right performance overlay.
It refreshes every 250 ms (4 Hz): timing rows and `uniform writes` are window
averages, while `draws` and `workers` are last-frame snapshots.

| Line | Meaning |
|---|---|
| `frame` | Frame interval, FPS, and worst frame in the 250 ms window |
| `main` | Main-thread callback time (the remainder is idle or browser overhead) |
| `· lod` | Draining worker results, GPU uploads (`uploads` count and time), quadtree walk, grass tile updates, and physics spatial refreshes |
| `· sim` | Player, shuttle, character animation, flight trajectory/HUD updates, and physics steps |
| `· render` | CPU time to record and submit GPU commands (excludes actual GPU execution time) |
| `draws` | Last-frame snapshot: main-pass draws vs total scene meshes, culled count, and shadow-map draws |
| `uniform writes` | Per-mesh uniform buffers rewritten per frame (unchanged meshes are skipped) |
| `workers` | Last-frame snapshot: active workers, in-flight terrain/water leaf builds, and cached leaf patches (excludes grass/map jobs) |

GPU execution time is not measured: when `frame` is much larger than `main`, the
GPU or display refresh rate is the bottleneck.

## Measured natively

Run `cargo test --release main_thread_breakdown -- --ignored --nocapture` to
build 1,682 ground-camera land leaves (204 vertices / 448 triangles each) and
time main-thread CPU work outside GPU calls. Measured natively on an Apple
laptop (wasm runs ~2–3× slower):

| Work | Where | Time |
|---|---|---|
| Build one leaf patch (204 vertices / 448 triangles) | worker | ~959 µs |
| Pack it for upload (interleave, bounds, incl. clone) | worker | ~15 µs |
| Build its collider | main | ~22 µs |
| One physics step (all 1,682 leaf colliders, a walking body) | main | ~738 µs |
| Scene transforms and mesh list | main | ~131 µs |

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

At startup the app spawns `cores - 2` Web Workers up to 8 cores and `cores - 1`
above 8 cores (clamped to 1–10). Each worker caches active samplers and runs one
task at a time in priority order so cancels apply between jobs:

| Task | Priority | Fallback | Cancellable | Size / output |
|---|---|---|---|---|
| **1. World Builder albedo** | Urgent | Few rows/frame on main thread | No | Tileable 128 × 128 surface-noise texture |
| **2. Usual-clouds cube map** | Urgent | — | No | Climate baseline cover, height, and water (64² per face) |
| **3. Leaf patch geometry** | By distance | — | Yes (camera moves away) | Terrain/water vertices, normals, colors, sky openness, packed GPU & collider buffers |
| **4. Grass tile scatter** | By distance | — | No | Clump positions and packed look buffers sent directly to the GPU grass pool |
| **5. Ground color strips** | Background | — | No | 256²-per-face planet color map for indirect light and reflections |

Workers return packed geometry, grass, and textures as zero-copy transferred
typed arrays copied straight into GPU buffers without crossing wasm memory. The
main thread owns only frame-coupled state: the quadtree, GPU objects, Rapier
colliders, and physics (see
[Planet LOD](planet-lod.md#streaming-without-hitches-or-holes) and
[Rendering](rendering.md#keeping-the-main-thread-free)).

## GPU and idle savings

| Optimization | How it saves work |
|---|---|
| **Idle frame halting** | While paused or in the main menu with workers idle, runs 60 frames (~1 s) with wind stopped so temporal cloud blending settles, then halts; resumes on resize, debug toggle, or **Settings** |
| **GPU grass cull & indirect draws** | Up to 2,048 tiles live in a 42 MB GPU pool; a compute shader culls and thins clumps into 4 indirect draw calls with zero per-clump CPU work |
| **Stationary shadow caching** | Two near cascades update every frame; two far cascades alternate every other frame unless camera moves > 5 % cascade width, size shifts > 1 %, or player/shuttle overlaps |
| **Quarter-res cloud reprojection** | Ray-marches 1 pixel per 2 × 2 block per frame with temporal resolve; weather and cloud-shade cube maps refresh at most 1 face per frame |
| **Dirty atmosphere LUTs** | Transmittance, multiscatter, and sky-irradiance tables rebuild only on parameter edits; sky-view, aerial-perspective, and env cube maps refresh only when camera, sun, or ground color changes |
| **Builder slider throttle** | Caps planet-layer resampling to once every 250 ms while dragging sliders so workers are not repeatedly cancelled mid-preview |
| **Settings toggles** | **Shadows**, **Grass**, and **Ambient Occlusion** toggle off in **Settings** (previewed live while paused) to lower GPU load |

## What's next

| Idea | Benefit & trade-off |
|---|---|
| **Rendering in a worker** | Moving renderer and simulation onto `OffscreenCanvas` leaves the main thread solely for UI/input so sliders never stall frames; requires WebGPU-in-workers (supported in Chrome) |
| **Terrain on the GPU** | Compute-shader terrain sampling would outpace any CPU worker pool (bump and clouds already run on GPU), though nearby heights still require readback for colliders |
| **Shared-memory threads** | Rayon in wasm needs a nightly toolchain plus cross-origin isolation headers on every host—unnecessary while the worker pool keeps up |
