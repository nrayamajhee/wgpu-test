# Performance

How frame time is measured, how work is split across the main thread, Web Worker
pool, and GPU, and which optimizations keep frame rates smooth.

## The overlay

Press `` ` `` (backtick) anywhere to toggle the top-right
[`PerfOverlay`](api/wgpu_test/ui/perf/struct.PerfOverlay.html). It aggregates
measurements every 250 ms (4 Hz): timing rows and `uniform writes` are window
averages, while `draws` and `workers` are last-frame snapshots.

| Line | Meaning |
|---|---|
| `frame` | Frame interval, FPS, and worst frame in the 250 ms window |
| `main` | Main-thread callback time (the remainder is idle or browser overhead) |
| `· lod` | Draining worker results, GPU uploads (also showing uploads/frame and upload ms), quadtree walk, grass tile updates, and physics spatial refreshes |
| `· sim` | Player, car, shuttle, animation, airfield door, flight trajectory/HUD updates, and physics steps |
| `· render` | CPU time in [`Renderer`](api/wgpu_test/renderer/struct.Renderer.html) to record and submit GPU commands (excludes GPU execution time) |
| `draws` | Last-frame snapshot: main-pass draws vs. total scene meshes, culled count, and shadow-map draws |
| `uniform writes` | Per-mesh uniform buffers rewritten per frame (unchanged meshes are skipped) |
| `workers` | Last-frame snapshot: active [`LeafWorkers`](api/wgpu_test/world/planet/jobs/wasm/struct.LeafWorkers.html), in-flight terrain/water leaf builds, and completed patches waiting to upload (excludes grass/map jobs and detached LRU cache) |
| `memory` | RAM in use: app memory, workers combined, and JS heap (Chrome/Edge only). The first two are high-water marks; GPU buffers and textures are not included |

GPU execution time is not measured: when `frame` is much larger than `main`, the
GPU or display refresh rate is the bottleneck.

<div class="shots">
<figure><a href="screenshots/23-performance-overlay.png"><img src="screenshots/23-performance-overlay.png" alt="Performance overlay open over a grass field" loading="lazy"></a><figcaption>The overlay while standing in dense grass.</figcaption></figure>
</div>

## Measured natively

Run `cargo test --release main_thread_breakdown -- --ignored --nocapture` to
build all ground-camera land leaves (660 vertices / 1,408 triangles each
including skirts—1,024 surface triangles) and time main-thread CPU work outside
GPU calls. Reference numbers below were measured natively on an Apple laptop
with the earlier 256-surface-triangle leaf size (1,682 leaves, 204 vertices /
448 triangles with skirts; wasm runs ~2–3× slower, and current 1,024-triangle
leaves cut total leaf count by ~4×):

| Work | Where | Time |
|---|---|---|
| Build one leaf patch (204 vertices / 448 triangles) | worker | ~959 µs |
| Pack it for upload (interleave, bounds, incl. clone) | worker | ~15 µs |
| Build its collider | main | ~22 µs |
| One physics step (all 1,682 leaf colliders, a walking body) | main | ~738 µs |
| [`Scene`](api/wgpu_test/scene/struct.Scene.html) transforms and mesh list | main | ~131 µs |

Gameplay builds colliders only within 300 m of focus, making live physics far
faster than the full-tree benchmark. Real main-thread costs are wasm-to-JS
render calls (hundreds per frame) and uploading new patches while moving.
Unoptimized frames run ~6× slower (12.7 ms on foot, 34 ms spikes on patch
arrival), so dev builds optimize app code lightly and dependencies fully.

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
        Urgent["Urgent: Albedo & Usual-Clouds Cube Map"]
        Near["By distance: Leaf Patches (cancellable) & Grass Tiles"]
        Colors["Background: Ground Color Strips"]
    end

    LOD -->|"Prioritized jobs & leaf cancels"| Pool
    Pool -->|"Transferred typed arrays"| Upload
```

Each worker in [`LeafWorkers`](api/wgpu_test/world/planet/jobs/wasm/struct.LeafWorkers.html)
(`cores − 2` up to 8 cores, `cores − 1` above, capped at 10) caches active
samplers and runs one job at a time across three priority tiers, returning
zero-copy transferred typed arrays so uploads skip wasm memory (see
[Planet LOD](planet-lod.md#streaming-without-hitches-or-holes) for queue caps
and upload budgets):

| Task | Priority | Fallback | Cancellable | Output |
|---|---|---|---|---|
| **World Builder albedo** | Urgent | Few rows/frame on main thread | No | Tileable 128 × 128 surface-noise texture |
| **Usual-clouds cube map** | Urgent | — | No | 64²-per-face climate cover, towers, and water |
| **Leaf patch geometry** | By distance (dispatched first) | Inline on crash | Yes | Interleaved terrain/water GPU & collider buffers |
| **Grass tile scatter** | By distance | Inline on crash (≤ 2/frame) | No | Shuffled 16 B/clump tile buffers for the GPU grass pool |
| **Ground color strips** | Background | — | No | 256²-per-face ground bounce & reflection cube |

## GPU and idle savings

| Optimization | How it saves work |
|---|---|
| **Idle frame halting** | While paused or in the main menu with workers idle (and **Settings** closed), renders 60 frames (~1 s) with wind stopped so temporal cloud blending settles, then halts until resize, toggle, or resume |
| **GPU grass cull & indirect draws** | Up to 2,048 tiles live in a 42 MB GPU pool; a compute shader culls and thins clumps into 2 indirect draw calls with zero per-clump CPU work ([Grass](grass.md#drawing)) |
| **Stationary shadow caching** | Near cascades update every frame; far cascades refresh every 4th frame when quiet, every 2nd when a moving caster overlaps, and every frame when a body moves inside or the slice drifts ([Shadows](rendering.md#cascaded-shadow-maps)) |
| **Quarter-res cloud reprojection** | Ray-marches 1 pixel per 2 × 2 block with temporal resolve; steady-state weather and shade cube maps refresh at most 1 face per frame (all 6 on load or edit) ([Clouds](clouds.md#level-of-detail)) |
| **Dirty atmosphere LUTs** | Static scattering tables rebuild only on air edits; dynamic tables refresh only when camera, sun, or ground color changes ([Atmosphere](atmosphere.md#tables-instead-of-rays)) |
| **Builder slider throttle** | Caps planet resampling to once every 250 ms while dragging sliders ([World Builder](world-builder.md#smooth-frames-first)) |
| **Quality settings** | **Render Scale**, **Anti-Aliasing**, **Shadows**, **Grass**, **Clouds**, **Ambient Occlusion**, and **Frosted Glass** scale GPU load live from [Settings](world-builder.md#settings) |

## What's next

| Idea | Benefit & trade-off |
|---|---|
| **Rendering in a worker** | Moving [`Renderer`](api/wgpu_test/renderer/struct.Renderer.html) and simulation onto `OffscreenCanvas` leaves the main thread solely for UI/input so sliders never stall frames; requires WebGPU-in-workers (supported in Chrome) |
| **Terrain on the GPU** | Compute-shader terrain evaluation would outpace any CPU worker pool (bump and clouds already run on GPU), though nearby heights still require readback for colliders |
| **Shared-memory threads** | Rayon in wasm needs a nightly toolchain plus cross-origin isolation headers on every host—unnecessary while the worker pool keeps up |
