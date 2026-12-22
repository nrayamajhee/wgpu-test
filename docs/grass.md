# Grass

Grass grows where the [biomes](terrain.md) say it should, out to 500 m from
the eye, in four layers. Each clump of blades is one GPU instance. A compute pass culls and
sorts them every frame, and indirect draws draw them, so the CPU never looks at
a single blade.

## Where it grows

Each biome has a grass thickness from 0 to 1:

| Biome      | Grass | Why                                          |
|------------|-------|----------------------------------------------|
| Grassland  | 1.0   | Carpets of it                                |
| Savanna    | 0.9   |                                              |
| Forest     | 0.5   | Tufts under the trees (trees take the rest)  |
| Rainforest | 0.45  |                                              |
| Tundra     | 0.4   | Short and sparse                             |
| Taiga      | 0.35  |                                              |
| Desert     | 0.04  | The odd tuft                                 |
| Snow       | 0     |                                              |

Bare rock, cliffs, beaches, canyon floors washed with sand and the seabed have none.
Thickness blends across biome borders the same way their colors do, so grass
thins out gradually towards a desert or a snowline.

## Layers

Grass is drawn in four layers by each clump's straight-line distance from the
eye. Neither the land's [level of detail](planet-lod.md) nor how high the eye
is changes them, so orbiting the shuttle or climbing a little only moves the
grass a little further off. Each layer is one size of [tile](#tiles) and one
way of drawing:

![Grass level of detail layers and tile tiers](diagrams/grass-lod-layers.svg)

| Layer | Distance | Tile | Drawn as | Widened |
|---|---|---|---|---|
| 0 | 0 to 50 m | 8 m | full clumps: 11 curved blades | 1 to 4× |
| 1 | 50 to 100 m | 16 m | simple clumps: 5 blades | 4 to 8× |
| 2 | 100 to 200 m | 33 m | crossed cards: 3 quads of many blades | 8× |
| 3 | 200 to 500 m | 65 m | one card, turned to face the eye | 8× |

Every clump is drawn within 12.5 m. Past that, a share falling with the square
of the distance: a clump covers four times as much of the screen at half the
distance, so this keeps about as many on screen. Those drawn are widened, both
ways, by as much as they're thinned, up to eight times, so out to 100 m the
ground is as thickly covered seen from above as from the side. Past 500 m, or
from more than 500 m above the ground, the ground's own color carries the grass
on.

Thinning this early keeps the costliest clumps few: in the lushest grassland,
all round the eye, about 80,000 full clumps, then about 30,000 for each
doubling of the distance.

## Tiles

Grass is scattered over quadtree triangles, one size for each layer: 8 m on a
side (depth 13, 29 m²) to 50 m from the eye, then twice as wide each time the
distance doubles, up to 65 m. Wider tiles are scattered thinner, a quarter as
thick for each layer, so every tile holds about as many clumps, at most 1,280.
Each layer starts where what's drawn has thinned to its tiles' thickness or
less, so the renderer can thin from there. Distances are straight-line from the
eye.

About a thousand tiles reach 500 m, fewer from higher up. As the eye
moves, the planet works out which tiles it needs. It walks down the quadtree
from the 20 roots, stopping at triangles small enough for their distance, and
keeps only those near the eye. Tiles more than 15 m past 500 m are
dropped; the margin stops tiles at the edge from coming and going. From higher
than 500 m above the ground, there are none.

When the eye comes closer, a tile gives way to its four smaller children, or
going away, four give way to their parent. The old tiles stay until every new
one over them is scattered, so the ground is never bare. Their clumps differ,
but drawn as thick, so the swap is hard to see, and it only happens past 50 m.

## Scatter

Tiles are scattered on the [leaf workers](planet-lod.md), alongside the land's
own patches and in the same nearest-first queue:

1. The land is sampled on a small lattice over the tile: edges are cut 8, 16,
   and 32 times across layers 0–2 (about 1 m apart) and capped at 32 cuts in
   layer 3 (about 2 m apart). This gives heights, colors, grass thickness and
   how much of the sky the land around hides. Between the lattice points,
   clumps sit on flat triangles; a test keeps them within 25 cm of the true
   ground in the smallest tiles.
2. Each lattice triangle gets up to 44 clumps a m², times its thickness and
   the tile's share. A 3 m noise thins them into patches, so thin grass has
   more bare ground than thick. A 9 m noise makes some stands taller than
   others.
3. Each clump gets a height, the color of the ground under it and how open to
   the sky the ground there is. Packed, a clump takes 16 bytes: its position,
   then one word with the color's square root in 8 bits a channel, the height
   in 5 bits (encoding 0.2 to 2.0 m), and the openness in 3. Its turn is a hash
   of its place in the pool.
4. The clumps are shuffled into a random order. That's what lets the renderer
   thin them with distance by drawing only the first so many.

The scatter is seeded by the tile's key, so a tile comes out the same every
time.

## Drawing

All tiles share one pool on the GPU: 2,048 slots of up to 1,280 clumps each,
42 MB. A
clump's position is stored relative to its tile's origin. Each frame, every
tile's origin is worked out relative to the eye in 64 bits (see
[Precision](architecture.md)), so the clumps themselves never move.

One compute pass inspects every clump:

- **Whole tiles first.** A tile out of view or past 500 m is passed over, and
  so are a tile's clumps past the most any part of it draws, before they're
  read.
- **Thinning.** All the clumps within 12.5 m, and past it a share falling as
  the square of the distance, over the share the tile was scattered with (see
  [Layers](#layers)). As the kept count drops with distance, the last kept
  clump in each tile's shuffled list shrinks smoothly to zero rather than
  popping out. The ones left are drawn wider, both ways, by as much, up to
  eight times.
- **View.** Clumps outside the view are left out.
- **Look.** By the tile's layer: full clumps (11 curved, tapering blades of 4
  segments), simple clumps (5 wider blades of 2 segments), crossed cards (3
  quads textured with many blades) or one such card, turned to face the eye.
  Over the last 60 m the clumps shrink into the ground.

Each clump kept is counted into one of four indirect draws, with room for
131,072 full clumps and 65,536 of each of the others. A second tiny pass cuts
over-full draws back to their room.

## Look

- **Meshes.** The four meshes (full clumps, simple clumps, crossed cards, and
  one billboard card) are built in code at startup: curved blades, leaning and
  tapering, with normals rounded across them.
- **Textures.** These are baked once on the GPU: a blade's color and normal map
  (midrib, veins, a paler foot and a drier tip), and a card of 18 blades for
  far off. Every mip level is worked out from the shapes themselves rather than
  from the level above. Lower levels of the card are made fuller, so far cards
  don't wear thin.
- **Color.** Each clump takes the color of the ground it grows on, made a
  little lighter: the ground's color is that of grass seen from afar, with its
  shadows and soil blended in.
- **Contact shading.** The nearest layer (full clumps, within 50 m) is drawn
  into the depth that [contact shading](rendering.md#contact-shading) reads, so
  clumps shade the ground between them, and each other's lower blades, as the
  player shades the ground at their feet.
- **Light.** Grass is lit like the ground: the sun with its cascaded and cloud
  shadows, the sky, light bounced off the ground, and the air in front. It's
  darker low in the clump, where the other blades hide the sky. The land around
  hides some of the sky too, as it does from the ground under the clump (valley
  sides, canyon walls; see [Indirect light](rendering.md#indirect-light)): that
  share of the sky light gives way to light bounced off the land, as on the
  ground. Seen against the sun, light shines through the blades. Normals lean
  towards the sky, and the underside of a leaning blade is lit like its top,
  so a clump's light changes softly.
- **Wind.** Blades bend across the planet's axis. Gusts roll over the land
  as noise in the planet's frame, and each blade flutters on its own. Higher
  parts bend more, and a blade sinks as it bends, keeping its length.
- **The player.** Blades within 1.1 m of the ground under the player are
  pushed aside.

## Level of detail view

The top bar's grass button (next to the wireframe and ambient occlusion
buttons, in any mode) gives each clump a color for its layer in place of its
own, still lit as grass, and shows a key:

| Color | Layer |
|---|---|
| Red | 0: full clumps, to 50 m |
| Blue | 1: simple clumps, to 100 m |
| Yellow | 2: crossed cards, to 200 m |
| Purple | 3: one card, to 500 m |

The colors are far apart and in blocks, none blended, so each change of layer
shows as an edge. The culling pass assigns those four solid layer colors to
match the key shown on screen. The ambient occlusion view wins over it: there
grass is plain white.

**Settings → Grass** turns grass rendering on or off (remembered in the
browser). Grass also hides automatically in the World Builder whenever land is
hidden (**Hide Land**) or while viewing the **Plates** or climate Ground Views
(**Temperature**, **Rain**, and **Clouds**).

## Cost

On an Apple GPU, landed in thick grassland, an earlier measurement at 300 m
reach (before reach was extended to 500 m) took about 11.5 ms of GPU time and
3 ms of CPU for a whole frame, grass included. Even earlier runs at 75 m reach
found frame times varied more from run to run than grass cost.

## Limits

- Grass grows under and through objects, such as the shuttle, because nothing
  takes it out where something stands.
- Grass casts no directional shadows, and layers 1–3 beyond 50 m aren't
  included in the contact-shading depth pass (only layer 0 within 50 m
  participates).
- Trees and bushes will come next.
