# Performance

Where a frame's time goes, how to see it, and how the work is split between
the main thread and the workers.

## The overlay

Press `` ` `` (backtick) anywhere to show or hide the performance overlay in
the top-right corner, under the frame rate and buttons. It refreshes four times a second with averages over
that window:

| Line | Meaning |
|---|---|
| `frame` | Time between frames, the frame rate, and the worst frame in the window. |
| `main` | Main-thread time inside the frame callback (the rest of a frame is idle, or the browser's). |
| `· lod` | Planet detail: applying worker results, uploading patches, walking the quadtree. `uploads` is patches turned into GPU meshes and colliders per frame, and their time. |
| `· sim` | Player, shuttle and physics steps. |
| `· render` | Recording and submitting the frame's GPU work. |
| `draws` | Meshes drawn in the main pass, of all meshes in the scene; how many were culled; draws into the shadow maps. |
| `uniform writes` | Per-mesh uniform buffers rewritten per frame (unchanged ones are skipped). |
| `workers` | Patch workers running; patch builds in flight on them; built patches waiting to be used. |

GPU time isn't measured: `render` is only the CPU cost of issuing the work.
If `frame` is well above `main`, the GPU (or the display's refresh rate) is
the limit.

## Measured natively

`cargo test --release main_thread_breakdown -- --ignored --nocapture` builds
the land patches for a camera on the ground and times the main thread's
share of a frame, except the GPU calls, which only the browser can time. On
an Apple laptop (native code; wasm is roughly 2–3× slower):

| Work | Where | Time |
|---|---|---|
| Build one patch (256 + skirt triangles) | worker | ~300 µs |
| Pack it for upload (interleave, bounds) | worker | ~3 µs |
| Build its collider | main | ~14 µs |
| One physics step (134 patch colliders, a walking body) | main | ~30 µs |
| Scene transforms and mesh list | main | ~6 µs |

So physics and scene upkeep are small. The main thread's real costs are
rendering (hundreds of wasm-to-JavaScript calls per frame, each validated by
the browser) and uploading new patches while the camera moves. Those are what
the renderer and the worker pipeline are built to cut.

That only holds for optimized code. Without optimization each vector operation
is a chain of function calls, and the same frame takes six times as long: on
foot 12.7 ms, with frames up to 34 ms whenever a new patch arrived, which
showed as hiccups while walking. So `[profile.dev]` in `Cargo.toml`, which
`trunk serve` builds, optimizes lightly (and dependencies fully).

Swept collision is only on for bodies going fast enough to need it, so a
physics step doesn't search every terrain collider.

The raycast tree is rebuilt whole after every physics step
(`Scene::update_queries`): under 0.1 ms with 900 terrain colliders. It used to
move only the few colliders on bodies, with rapier's incremental update. That
left the tree a little worse balanced each step, until the shuttle's 91 ground
rays a frame took 10 to 80 ms instead of under 1 ms, and frames stalled for
seconds after landing.

## Who does what

```text
main thread                               leaf workers (one per spare core)
───────────                               ─────────────────────────────────
input, UI, camera
quadtree walk: which patches are wanted
  → send nearest wanted builds  ───────▶  queue, nearest first
  → cancel builds nobody wants  ───────▶  skip them if not started
                                          sample terrain, build patch,
                                          interleave vertices, bounds
  apply results  ◀── transferred arrays ─ post packed patch
  copy into GPU buffers, build colliders
physics (Rapier), player, shuttle
cull, record and submit the frame         albedo map (World Builder)
```

- **Workers** do everything per-vertex: sampling, normals, colors,
  interleaving. Their results arrive as typed arrays whose memory is handed
  over, not copied, and go into GPU buffers with one copy that never passes
  through wasm memory.
- **The main thread** keeps what has to share state with the frame: the
  quadtree, GPU objects, Rapier colliders, physics.
- **The World Builder's albedo map** (a 128 × 128 noise texture, a few
  milliseconds) is made on a worker too. Without workers it falls back to a few
  rows per frame.

See [Planet LOD](planet-lod.md#streaming-without-hitches-or-holes) for how
builds are scheduled, and [Rendering](rendering.md#keeping-the-main-thread-free)
for how the frame keeps its call count down.

## What's next

- **Rendering in a worker.** WebGPU works from a worker through an
  `OffscreenCanvas`. Moving the renderer and simulation there would leave the
  main thread only the UI and input, so dragging World Builder sliders could
  never stall the game. It's the biggest change left, and needs WebGPU in
  workers (Chrome has it).
- **Terrain on the GPU.** Sampling the terrain in a compute shader would build
  patches far faster than any number of workers. The noise and tectonics
  would need porting to WGSL, and heights read back for colliders near the
  player.
- **Shared-memory threads** (rayon in wasm) need a nightly toolchain and
  cross-origin isolation headers on every host. Not worth it while the worker
  pool keeps up.
