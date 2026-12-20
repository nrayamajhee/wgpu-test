# Planet LOD

Covering a 10 km-radius planet in 5 m triangles everywhere would take about
84 million triangles, plus colliders for all of them. The planet instead keeps
full detail only near the player, the shuttle and the camera, and it coarsens
smoothly with distance. A few hundred patches cover the whole globe at any
moment.

Terrain and water are two independent copies of the same structure.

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
patch: terrain leaves have 256 triangles and water leaves 64. The patch shrinks
as depth grows. Leaves are deliberately big, so a quarter as many cover the
view as with 64-triangle leaves at the same detail: fewer patches to build,
swap and draw, and detail arrives in bigger pieces. Each terrain leaf is one mesh and one static Rapier collider,
so physics detail follows rendering detail automatically.

| | Terrain | Water |
|---|---|---|
| Deepest level | 9 in the game (about 1.3 m triangles), 7 in the World Builder (about 5 m) | 5 (about 41 m triangles) |
| Triangles per leaf | 256 | 64 |
| Collider | Yes | No |
| Build time per frame | 3 ms | 1 ms |

Water needs far less detail. It's mostly seen from a distance, and nothing
stands on it.

## When to split and merge

In the game, a leaf **splits** when the nearest focus point (player, shuttle or
camera) is closer than 0.7× its edge length. Four sibling leaves **merge** back
only when they, and their parent, are all farther than 0.9× the parent's edge
length. (Water uses 0.55× and 0.75×.)

The gap between the two thresholds is deliberate. Without it, a node right at
the boundary would split and merge on alternate frames.

| Depth | Leaf edge | Splits within | Merges beyond |
|---:|---:|---:|---:|
| 0 | 10.5 km | 7.4 km | 9.5 km |
| 3 | 1.31 km | 920 m | 1.18 km |
| 6 | 164 m | 115 m | 148 m |
| 8 | 41 m | 29 m | 37 m |

Only the game uses levels 8 and 9, so the finest triangles stay close around
the focus points. With the on-foot camera at its farthest zoom (15 m), the
horizon on level ground is about 600 m away, and six levels lie before it.
Detail keeps updating while the game is paused.

### Orbit view

The World Builder's orbit camera uses a rule that follows the zoom. The leaf
size it aims for grows with distance `d` from the camera as
`size₀ × (d / altitude)^p`, where both terms depend on the camera's altitude:

| Camera | Size beneath the camera | Falloff `p` | Result |
|---|---|---|---|
| Zoomed out (3R from the centre) | altitude ÷ 2.5 | 0.5 | Low detail, even across the whole visible globe |
| Zoomed in (1.05R) | altitude ÷ 6, the deepest level | 2 | The patch beneath the camera at full detail, falling off sharply around it |

Between the two, both terms blend with the logarithm of the altitude. Either
way the globe holds about 60 to 400 leaves; in the game, about 150 to 170 land and
30 water leaves.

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
  results for settings that have since changed are dropped. If a worker fails
  to start, its jobs are rebuilt inline; native tests build inline too, and so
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

At launch, the builder's patches carry over. While the camera moves in and the
spawn point is chosen, the orbit rule keeps refining around the camera, and
every new land patch gets a collider; a builder patch without one is rebuilt
with it, within the budget, once a focus point comes as close as its split
distance. Confirming the spawn point switches the layers to the gameplay rule
in place, so gameplay detail fills in around the shuttle during the camera's
move down. A rule change keeps the patch cache (only a collider change empties
it), and merging back to a parent that isn't cached waits for the budget, so
the switch never stalls a frame.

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
  only the part filling a crack is ever seen. Skirts are visual only and left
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
