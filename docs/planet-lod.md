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
It's one setting for all worlds, remembered in the browser (`world.lod`), and
the game uses it too.

| Setting | Default | What it does |
|---|---:|---|
| Detail | 3.0 | Triangle size everywhere: higher is finer. |
| Sharp Area | 2.0 × height | How far the finest detail in view reaches before triangles start to grow. |
| Falloff | 1.3 | How fast they grow past that: 1 keeps them about the same size on screen, 4 drops fastest. |
| Subdivisions | 16 (10 cm) | The smallest triangles, however close you are. Matters near the ground. |

However steep the falloff, each level keeps a ring at least half a patch wide,
so neighbours are at most two levels apart.

The defaults keep triangles about the same size on screen out to the horizon.
Standing, the levels end about 32, 56, 99, 174, 308 and 547 m away, and
triangles there are 7 to 16 pixels across (1080 lines, 60° view). The old
defaults (sharp area 1.5, falloff 2.5) were made for a planet ten times smaller.
On this one they ended the finest level 13 m away and left triangles about 25
pixels across everywhere, for about a quarter of the patches (estimated by
`LodParams::outlook`, land and water):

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
how many land and water patches that takes. The tab opens with the
**Wireframe** (top bar) on, to show the triangles themselves.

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
  part, so it runs off the main thread. The app starts a second Trunk binary,
  `leaf-worker` (a `data-type="worker"` target with a loader shim), once per
  spare core: all cores but two, or all but one past eight cores, up to ten.
  Each worker keeps the samplers the layers last sent it, rebuilt from the
  same parameters. It posts each patch back **packed for upload**: vertices
  already interleaved in the GPU layout, plus bounds, as transferred typed
  arrays. The main thread copies those straight into a GPU buffer without
  passing them through wasm memory. Jobs carry the layer's sampler tag, so
  results for settings that have since changed are dropped. Trunk doesn't
  hash a worker's file names, so after each build `scripts/hash-worker.nu`
  renames them after their contents and names the loader in index.html's
  `<meta name="leaf-worker">`. Otherwise a browser could pair a cached old
  `leaf-worker.js` with a new `leaf-worker_bg.wasm`, and the worker would fail
  to link. If a worker fails to start or to load its wasm, its jobs are
  rebuilt inline (the color and cloud maps are only made by workers); native tests build inline too, and so
  do the loading screens' synchronous preloads.
- **Nearest first, and cancelled when no longer wanted.** Each frame the
  quadtree walk lists the patches it wants. The nearest are sent first, up to
  8 in flight per worker: deep enough that no worker idles between frames,
  short enough that a nearer patch never waits long. Each worker also builds
  its own queue nearest first, one patch per task, so messages get through
  between builds. A patch nothing has wanted for 30 frames (the camera moved
  on) is cancelled, and the worker skips it if it hasn't started.
- **A time budget per frame.** The main thread turns finished geometry into
  GPU meshes and colliders within 3 ms per frame for terrain and 1 ms for
  water (at least one patch always goes in). Roots and children are visited
  nearest first, so the budget goes to the patches closest to the camera and
  detail ripples outward over a few frames instead of popping in scattered
  spots.
- **Smooth normals come from the patch's own grid.** Each vertex normal sums
  the normals of the six triangles around it, using a one-vertex border ring
  sampled past the patch's edges, so patches meeting at an edge agree there.
  That's about 30 extra samples per patch, making a smooth patch only about
  60% more expensive than a flat one, for which the shader derives faceted
  normals itself.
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
- **Shared normals.** Normals come from the terrain function itself, by finite
  differences, not from the patch's triangles. Two neighboring leaves compute
  identical normals at a shared point whatever their depth, so lighting has no
  seams either.

![T-junction cracks and the skirts that hide them](diagrams/lod-seam-skirts-wireframe.svg)

## Keeping bodies above ground

When a coarse patch refines, the ground under a resting body can rise. Usually
this is by centimetres, which physics absorbs. If it rises by more than 4 m,
which can happen for something sitting on a large, coarse patch, the body is
lifted back onto the new surface and its downward velocity is cancelled. The
check runs after every physics step.

![Atomic swaps and the underground rescue](diagrams/physics-and-rescue.svg)
