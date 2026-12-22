# Performance

Where a frame's time goes, how to see it, and how the work is split between
the main thread, the worker pool, and the GPU.

## The overlay

Press `` ` `` (backtick) anywhere to show or hide the performance overlay in
the top-right corner, under the frame rate and buttons. It refreshes four times
a second (every 250 ms): the timing rows and `uniform writes` are averages over
that window, while `draws` and `workers` are last-frame snapshots:

| Line | Meaning |
|---|---|
| `frame` | Time between frames, the frame rate, and the worst frame in the window. |
| `main` | Main-thread time inside the frame callback (the rest of a frame is idle, or the browser's). |
| `· lod` | Planet detail: draining finished terrain, water, grass, ground-color, and usual-clouds worker results, uploading patches, walking the quadtree, updating grass tiles, and refreshing physics spatial queries. `uploads` is patches turned into GPU meshes and colliders per frame, and their time. |
| `· sim` | Player, shuttle, character animation, flight trajectory and panel updates, and physics steps. |
| `· render` | Recording and submitting the frame's GPU work. |
| `draws` | Last-frame snapshot: meshes drawn in the main pass, of all meshes in the scene; how many were culled; draws into the shadow maps. |
| `uniform writes` | Per-mesh uniform buffers rewritten per frame (unchanged ones are skipped). |
| `workers` | Last-frame snapshot: workers running; terrain and water leaf patch builds in flight on them; built leaf patches waiting in the cache (grass and map tasks aren't counted here). |

GPU time isn't measured: `render` is only the CPU cost of issuing the work.
If `frame` is well above `main`, the GPU (or the display's refresh rate) is
the limit.

## Measured natively

`cargo test --release main_thread_breakdown -- --ignored --nocapture` builds
the land patches for a camera on the ground (1,682 land leaves at default
settings, 204 vertices / 448 triangles each) and times the main thread's share
of a frame, except the GPU calls, which only the browser can time. On an Apple
laptop (native code; wasm is roughly 2–3× slower):

| Work | Where | Time |
|---|---|---|
| Build one leaf patch (204 vertices / 448 triangles) | worker | ~959 µs |
| Pack it for upload (interleave, bounds, incl. clone) | worker | ~15 µs |
| Build its collider | main | ~22 µs |
| One physics step (all 1,682 leaf colliders, a walking body) | main | ~738 µs |
| Scene transforms and mesh list | main | ~131 µs |

The benchmark builds a collider for every leaf in the tree (1,682), whereas
gameplay only builds colliders for terrain leaves within 300 m of a focus
point, so real physics steps are much faster. The main thread's real costs are
rendering (hundreds of wasm-to-JavaScript calls per frame, each validated by
the browser) and uploading new patches while the camera moves. Those are what
the renderer and the worker pipeline are built to cut.

That only holds for optimized code. Without optimization each vector operation
is a chain of function calls, and the same frame takes six times as long: on
foot 12.7 ms, with frames up to 34 ms whenever a new patch arrived, which
showed as hiccups while walking. So development builds (`trunk serve`) compile
with light optimization (and dependencies with full optimization).

Swept collision is only on for bodies going fast enough to need it, so a
physics step doesn't search every terrain collider.

The raycast acceleration tree is rebuilt whole after every physics step: under
0.1 ms with 900 terrain colliders. It used to move only the few colliders on
bodies, with Rapier's incremental update. That left the tree a little worse
balanced each step, until the shuttle's ~100 ground rays a frame took 10 to
80 ms instead of under 1 ms, and frames stalled for seconds after landing.

## Who does what

```mermaid
flowchart LR
    subgraph Main["Main Thread"]
        Input["Input, UI and Camera"]
        LOD["Quadtree Walk and Dispatch"]
        Upload["GPU Upload and Colliders"]
        Sim["Physics, Animation and Flight"]
        Render["Cull, Record and Submit"]
        Input --> LOD --> Upload --> Sim --> Render
    end

    subgraph Pool["Worker Pool (cores - 2 up to 8 cores, cores - 1 above; 1 to 10)"]
        Albedo["1. World Builder Albedo (urgent)"]
        Clouds["2. Usual-Clouds Cube Map (urgent)"]
        Leaves["3. Leaf Patch Geometry (by distance, cancellable)"]
        Grass["4. Grass Tile Scatter (by distance)"]
        Colors["5. Ground Color Strips (background)"]
    end

    LOD -->|"Prioritized jobs and leaf cancels"| Pool
    Pool -->|"Transferred typed arrays"| Upload
```

- **Worker pool sizing.** At startup the app spawns `cores - 2` Web Workers on
  machines with up to 8 cores and `cores - 1` above 8 cores (clamped to 1–10),
  leaving headroom for the main thread and browser compositor. Each worker
  holds the current land and water samplers and runs one task at a time in
  priority order so cancellations or updated samplers take effect between jobs:
  1. **World Builder albedo map** (urgent): tileable 128 × 128 surface-noise
     texture (falls back to a few rows per frame without workers).
  2. **Usual-clouds cube map** (urgent): climate baseline cloud cover, height,
     and water content (64² per face).
  3. **Leaf patch geometry** (by distance, cancellable): per-vertex terrain and
     water sampling, normals, colors, sky openness, interleaving, bounds, and
     collider meshes. Only leaf builds are cancelled when the camera moves away.
  4. **Grass tile scatter** (by distance): scatters clump positions and packed
     look data onto tiles, returning transferred buffers straight to the GPU
     grass pool.
  5. **Ground color strips** (background): paints the 256²-per-face planet
     color map used for indirect light and reflections once higher-priority
     work is idle.
- **Zero-copy handoff.** Workers return packed geometry, grass buffers, and
  textures as transferred typed arrays whose memory is handed over without
  copying, then copied straight into GPU buffers without passing through wasm
  memory.
- **The main thread** keeps what has to share state with the frame: the
  quadtree, GPU objects, Rapier colliders, and physics.

See [Planet LOD](planet-lod.md#streaming-without-hitches-or-holes) for how
builds are scheduled, and [Rendering](rendering.md#keeping-the-main-thread-free)
for how the frame keeps its call count down.

## GPU and idle savings

- **Idle frame halting.** While paused or behind the main menu, once worker
  builds and clouds have settled, the loop draws for about a second (60 frames)
  with the wind stopped so temporal cloud blending settles, then halts and
  leaves the last frame on the canvas. Resizing, toggling a debug view, or
  opening **Settings** resumes drawing.
- **GPU grass culling and indirect draws.** Up to 2,048 grass tiles live in a
  42 MB GPU pool; each frame a compute shader culls and thins clumps into four
  indirect draw calls with no per-clump CPU work.
- **Stationary shadow cascade caching.** The two near shadow cascades re-render
  every frame, while the two far cascades alternate every other frame unless
  the camera shifts significantly (> 5 % of cascade width or > 1 % size change)
  or a moving body (player or shuttle) overlaps them.
- **Quarter-resolution cloud reprojection.** Cloud ray-marching evaluates one
  pixel of each 2 × 2 block per frame and blends temporally into the full
  canvas; weather and cloud-shade cube maps refresh at most one face per frame.
- **Dirty-flagged atmosphere lookup tables.** Transmittance, multiscatter, and
  sky-irradiance tables rebuild only when atmosphere parameters change;
  sky-view, aerial-perspective, and environment cube maps update only when the
  camera, sun, or ground color map changes.
- **World Builder slider throttle.** Resampling a planet layer is capped at
  once every 250 ms while dragging sliders so workers aren't repeatedly
  cancelled before finishing a preview.
- **Settings toggles.** **Shadows**, **Grass**, and **Ambient Occlusion** can
  each be toggled off in **Settings** (previewed live while paused) to reduce
  GPU load.

## What's next

- **Rendering in a worker.** WebGPU works from a worker through an
  `OffscreenCanvas`. Moving the renderer and simulation there would leave the
  main thread only the UI and input, so dragging World Builder sliders could
  never stall the game. It's the biggest change left, and needs WebGPU in
  workers (Chrome has it).
- **Terrain on the GPU.** Surface bump and clouds already run procedural noise
  on the GPU, while terrain and tectonic sampling remain on CPU workers.
  Moving terrain sampling to a compute shader would build patches far faster
  than any number of workers, though heights would still need readback for
  colliders near the player.
- **Shared-memory threads** (rayon in wasm) need a nightly toolchain and
  cross-origin isolation headers on every host. Not worth it while the worker
  pool keeps up.
