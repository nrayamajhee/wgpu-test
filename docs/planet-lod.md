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
patch: terrain leaves have 64 triangles and water leaves 16. The patch shrinks
as depth grows. Each terrain leaf is one mesh and one static Rapier collider,
so physics detail follows rendering detail automatically.

| | Terrain | Water |
|---|---|---|
| Deepest level | 8 (about 5 m triangles) | 6 (about 41 m triangles) |
| Triangles per leaf | 64 | 16 |
| Collider | Yes | No |
| New splits per frame | 4 | 2 |

Water needs far less detail. It's mostly seen from a distance, and nothing
stands on it.

## When to split and merge

A leaf **splits** when the nearest focus point (player, shuttle or camera) is
closer than 1.4× its edge length. Four sibling leaves **merge** back only when
they, and their parent, are all farther than 1.8× the parent's edge length.

The gap between the two thresholds is deliberate. Without it, a node right at
the boundary would split and merge on alternate frames.

| Depth | Leaf edge | Splits within | Merges beyond |
|---:|---:|---:|---:|
| 0 | 10.5 km | 14.7 km | 18.9 km |
| 4 | 657 m | 920 m | 1.18 km |
| 7 | 82 m | 115 m | 148 m |

## Streaming without hitches or holes

Building a patch means sampling terrain and uploading buffers. Doing that for a
hundred patches in one frame would stutter, so the work is spread out:

- **A split budget per frame.** Only four new terrain splits are built each
  frame. Detail ripples outward over a few frames instead of arriving all at
  once.
- **A cache of detached patches.** Leaves that merge away aren't destroyed.
  They're detached from the scene, GPU buffers and colliders intact, into a
  256-entry least-recently-used cache. Re-splitting a cached area costs nothing
  and doesn't count against the budget. Merges are never limited.
- **Atomic swaps.** All four children are ready, built or pulled from the
  cache, before their parent is removed. Neither the renderer nor physics ever
  sees a frame with a hole in the ground.

![Detail refining over successive frames as a focus point moves](diagrams/streaming-frames-wireframe.svg)

At launch, the patches around the spawn point are built with no budget, so the
first frame is already sharp.

## Seams between levels

A fine leaf next to a coarse one has extra vertices along the shared edge
(T-junctions). Those vertices follow the true surface while the coarse edge
cuts straight across, which can open hairline cracks.

Two measures hide the seams:

- **Skirts.** Each terrain leaf hangs a short wall down from its edges, deep
  enough to cover any crack. Skirts are visual only and left out of colliders,
  so nothing can catch on them.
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
