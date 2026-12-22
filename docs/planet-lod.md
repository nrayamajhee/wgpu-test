# Planet LOD

Covering a 63.7 km-radius planet in 3 m triangles everywhere would take about
13 billion triangles, plus colliders for all of them. The planet instead keeps
full detail only near the player, the shuttle and the camera, and it coarsens
smoothly with distance. One to three thousand patches cover the whole globe at
any moment.

Terrain and water are two copies of the same structure, with the same settings.

## A quadtree on an icosahedron

A cube-sphere distorts badly near its corners, so the planet starts from an
**icosahedron** instead: 20 nearly equal triangles. Each triangle is the root of
a quadtree.

Splitting a triangle connects its edge midpoints, giving four children. The new
midpoints are pushed out onto the sphere, so every level hugs the curve more
closely than the last.

![Splitting a triangle into four and projecting midpoints onto the sphere](diagrams/triangle-split-wireframe.svg)

Each node has a 64-bit key packing its root face, depth and the path of child
choices. The same key names the node in the scene and identifies it in the
patch cache, so no other bookkeeping is needed.

## Leaves are fixed-size patches

Only leaves are drawn. Every leaf, at any depth, is the same small triangulated
patch of 256 triangles. The patch shrinks
as depth grows. Leaves are deliberately big, so a quarter as many cover the
view as with 64-triangle leaves at the same detail: fewer patches to build,
swap and draw, and detail arrives in bigger pieces. Each terrain leaf is one mesh, and within
300 m of a focus point also one static Rapier collider, so physics detail follows
rendering detail automatically.

| | Terrain | Water |
|---|---|---|
| Deepest level | 14 (about 25 cm triangles); 9 to 16 in the settings | Same |
| Triangles per leaf | 256 | Same |
| Collider | Yes | No |
| Build time per frame | 2 ms | 2 ms |

Counted as subdivisions of the whole icosahedron, that's 14 + 4 = 18, since each
leaf is 4 more subdivisions. The settings go up to 20 (6 cm). Finer than the
default, a running player crosses patches so often that swapping them under
their feet jolts the ground; the bump map carries the detail below that.

Water lying under land can't be seen, so it stays coarse. Each water patch
checks the ground at its middle, and only splits if the sea could surface
somewhere in it.

## When to split and merge

One rule covers every view, from standing on the ground to looking at the whole
globe. A patch splits while its edge is longer than what's allowed at its
distance `d`:

```text
allowed(d) = view / detail × max(1, d / (sharp area × height)) ^ falloff
```

`height` is measured above the ground (or the sea). `view` is the same height
near the ground, but levels off toward the planet's radius from far away:
`height × R / (height + R)`. Once the whole globe is in view, going higher
shows no more of it, so triangles stop growing.

Nothing switches at a set height, so taking off or landing changes detail
gradually, level by level. Earlier versions had a separate rule for the ground,
for flight and for orbit, and the ground visibly rebuilt itself at each border.

### The settings

The World Builder's **LOD** tab sets the rule.
It's one setting for all worlds, remembered in the browser (`world.lod.v2`, with
older `world.lod` saves migrated automatically), and the game uses it too.

| Setting | Default | What it does |
|---|---:|---|
| Detail | 3.0 | Triangle size everywhere: higher is finer. |
| Sharp Area | 2.0 × height | How far the finest detail in view reaches before triangles start to grow. |
| Falloff | 1.3 | How fast they grow past that: 1 keeps them about the same size on screen, 4 drops fastest. |
| Subdivisions | 18 (25.6 cm) | The smallest triangles, however close you are (range 13–20, ~8.2 m down to ~6.4 cm). Matters near the ground. |

However steep the falloff, each level keeps a ring at least half a patch wide,
so neighbours are at most two levels apart.

The defaults keep triangles about the same size on screen out to the horizon.
Standing, the levels end about 32, 56, 99, 174, 308 and 547 m away, and
triangles there are 7 to 16 pixels across (1080 lines, 60° view). The old
defaults (sharp area 1.5, falloff 2.5) were made for a planet ten times smaller.
On this one they ended the finest level 13 m away and left triangles about 25
pixels across everywhere, for about a quarter of the patches (estimated for land
and water):

| | Old defaults | Defaults |
|---|---|---|
| Finest level ends, standing | 13 m | 32 m |
| Patches standing / 20 m up | 351 / 683 | 1,244 / 2,609 |

With the defaults, a frame on the ground in the World Builder's default world
takes about 3 ms of CPU and 11.5 ms of GPU (Apple GPU). Grass has its own
level of detail, by distance from the eye alone (see [Grass](grass.md)).
Settings saved before the change stay as they were: **Reset** on the tab picks
up the defaults.

Below the sliders, a table shows what the settings come to on foot and 100 m,
1 km and 10 km up: triangle size straight below and at the horizon, and roughly
how many land and water patches that takes. Opening the tab turns **Wireframe**
(top bar) on, hides **Clouds**, and defaults the Ground View to **Biomes** so
the triangles read clearly.

More patches cost frame time. Each layer stops refining at 4,000, so extreme
settings slow the app down but can't stall it.

### Focus points

The camera, the player and the shuttle each apply the rule from their own
height, and a patch gets the finest detail any of them asks for. So the ground
fills in around the player while the camera is still coming down to them.

- Distances run to a patch's bounding circle, so wherever you stand on a patch,
  it refines.
- Patches merge only beyond 1.25× their split distance, and only once they're
  1.2× finer than needed. Without that gap, one right at the limit would split
  and merge on alternate frames.
- Patches behind the planet's horizon never split, allowing for mountains that
  rise above it.

## Streaming without hitches or holes

Building a patch means sampling terrain and uploading buffers. Doing that for a
hundred patches in one frame would stutter, so the work is spread out:

- **Built on Web Workers.** Sampling the terrain for a patch is the expensive
  part, so it runs off the main thread in a dedicated worker pool — one worker
  per spare CPU core (all cores minus two, or minus one past eight cores, up to
  ten). The same worker pool also handles grass tile scatter, the World
  Builder's tileable albedo texture, and the planet-wide ground-color and
  usual-clouds cube maps. Each worker keeps the latest samplers sent by the
  layers, rebuilt from the same parameters, and posts each finished patch back
  **packed for upload**: vertices already interleaved in the GPU layout, plus
  bounds, as transferred typed arrays. The main thread copies those straight
  into a GPU buffer without passing them through wasm memory. Jobs carry the
  layer's sampler tag, so results for settings that have since changed are
  dropped. Worker assets are content-hashed after builds so a browser never
  pairs a stale cached loader script with a new wasm binary. If a worker fails
  to start or crashes, its unanswered jobs fall back to another worker or run
  inline (the planet-wide color and cloud maps run on workers only); synchronous
  loading-screen preloads also run inline, temporarily capping **Detail** at
  1.0 so loading finishes quickly while workers refine the scene immediately
  afterward.
- **Patch-local origins for precision.** A planet 64 km in radius would lose
  millimetre precision in 32-bit GPU floats if vertices were stored from the
  planet's center. Each patch instead computes its positions in 64-bit
  coordinates and shifts them relative to a patch-local origin rounded to the
  nearest whole metre, so GPU vertices stay within a few kilometres of zero and
  remain sub-millimetre accurate everywhere on the globe.
- **Nearest first, and cancelled when no longer wanted.** Each frame the
  quadtree walk lists the patches it wants. The nearest are sent first, up to
  8 combined patch and grass builds in flight per worker: deep enough that no
  worker idles between frames, short enough that a nearer patch never waits
  long. Each worker drains its own queue by priority — urgent albedo and
  usual-clouds jobs first, then terrain patches and grass tiles nearest first,
  then ground-color map strips — one task at a time so cancellations and updated
  settings are seen between builds. A patch nothing has wanted for 30 frames
  (the camera moved on) is cancelled, and the worker skips it if it hasn't
  started.
- **A time budget per frame.** The main thread turns finished geometry into
  GPU meshes and colliders within 2 ms per frame for terrain and 2 ms for
  water (at least one patch always goes in). Roots and children are visited
  nearest first, so the budget goes to the patches closest to the camera and
  detail ripples outward over a few frames instead of popping in scattered
  spots.
- **Smooth normals come from the patch's own grid.** Each vertex normal is the
  area-weighted sum of the normals of the six triangles around it, using a
  one-vertex border ring sampled past the patch's edges so neighboring patches
  agree there. That takes 54 extra samples per 16-per-edge patch. Grid normals
  are always computed even when flat shading is enabled, because biome painting
  needs each vertex's slope to place cliff faces; flat shading simply stores
  radial normals on the mesh and lets the shader derive faceted triangle normals
  per pixel.
- **A cache of detached patches.** Leaves that merge away aren't destroyed.
  They're detached from the scene, GPU buffers and colliders intact, into a
  256-entry least-recently-used cache. Re-splitting a cached area costs nothing
  and doesn't count against the budget, nor does merging back to a cached parent.
- **Atomic swaps.** All four children are ready, built or pulled from the
  cache, before their parent is removed. Neither the renderer nor physics ever
  sees a frame with a hole in the ground.

![Detail refining over successive frames as a focus point moves](diagrams/streaming-frames-wireframe.svg)

At launch, the builder's patches carry over, and detail follows the camera as it
moves in. Confirming the spawn point adds the player and the shuttle as focus
points, so the ground fills in around them during the camera's move down.

Colliders cost more to build than meshes, so only patches within 300 m of a
focus point have one. A patch without one is rebuilt with it, within the
budget, once a focus point comes that close. The raycast tree over all
colliders is rebuilt once per frame, after all of that frame's swaps, and again
after each physics step (see [Performance](performance.md)).

## Seams between levels

A fine leaf next to a coarse one has extra vertices along the shared edge
(T-junctions). Those vertices follow the true surface while the coarse edge
cuts straight across, which can open hairline cracks.

Two measures hide the seams:

- **Skirts.** Each land and water leaf hangs a wall down from its edges, deep
  enough to cover the crack to a neighbour up to three levels coarser: that
  neighbour's flat triangles (8× ours) sag below the sphere by 8·tri²/R, plus
  up to the layer's relief (none for flat water). A crack can be seen from
  either side, so each skirt has triangles facing both ways, carrying the
  surface normal so they shade like the surface above them. Below the surface
  a skirt is hidden: land by depth, and the translucent water by its depth
  pre-pass (see [Rendering](rendering.md#draw-order-and-transparency)), so
  only the part filling a crack is ever seen. Water can also be seen from
  below, where hanging skirts would be in plain view: there a second set, rising
  above the surface, is drawn instead. Skirts are visual only and left
  out of colliders, so nothing can catch on them.
- **Shared normals.** Each vertex normal is the area-weighted sum of its six
  surrounding grid triangles, using the one-vertex border ring sampled one step
  past the patch's edges. Because the stencil is symmetric, two equal-depth
  neighbors compute identical normals along their shared edge, so lighting has
  no seams there either.

![T-junction cracks and the skirts that hide them](diagrams/lod-seam-skirts-wireframe.svg)

## Keeping bodies above ground

Two safeguards protect the player and shuttle while patches stream in and
refine:

- **Ground-loading hold.** If a body is within 50 m of the surface and no ground
  collider exists beneath it yet (for instance, right after spawning while
  colliders within 300 m finish building), its velocity is zeroed to hold it in
  place until the terrain collider arrives.
- **Underground rescue.** When a coarse patch refines, the ground under a
  resting body can rise. Usually this is by centimetres, which physics absorbs.
  If a body ends up more than 4 m below the exact terrain surface, it is lifted
  back onto the surface with clearance (1.1 m for the player, 6 m for the
  shuttle) and its inward radial velocity is cancelled. The check runs after
  every physics step.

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
