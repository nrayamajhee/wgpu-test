# Grass

Grass grows where the [biomes](terrain.md) say it should, out to 70 m around
the eye. Each clump of blades is one GPU instance. A compute pass culls and
sorts them every frame, and indirect draws draw them, so the CPU never looks at
a single blade.

## Where it grows

Each biome has a grass thickness from 0 to 1 (`Biomes::GRASS`):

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

Bare rock, cliffs, beaches, gullies washed with sand and the seabed have none.
Thickness blends across biome borders the same way their colors do, so grass
thins out gradually towards a desert or a snowline.

## Tiles

Grass is scattered over quadtree triangles of one fixed depth (13, about 8 m on
a side and 29 m² each), no matter how detailed the land around them is drawn.
So grass never moves or pops when the land's patches split or merge.

About 600 tiles lie within 75 m of the eye. As the eye moves, the planet works
out which tiles it needs. It walks down the quadtree from the 20 roots and
keeps only the triangles near the eye. Tiles further than 85 m are dropped; the
10 m margin stops tiles at the edge from coming and going. From more than 75 m
above the ground there are none.

## Scatter

Tiles are scattered on the [leaf workers](planet-lod.md), alongside the land's
own patches and in the same nearest-first queue:

1. The land is sampled on a small lattice over the tile: edges cut 8 times,
   about 1 m apart. This gives heights, colors and grass thickness. Between
   the lattice points, clumps sit on flat triangles; a test keeps them within
   25 cm of the true ground.
2. Each lattice triangle gets up to 14 clumps a m², times its thickness. A
   3 m noise thins them into patches, so thin grass has more bare ground than
   thick. A 9 m noise makes some stands taller than others.
3. Each clump gets a height, a random turn and the color of the ground under
   it.
4. The clumps are shuffled into a random order. That's what lets the renderer
   thin them with distance by drawing only the first so many.

The scatter is seeded by the tile's key, so a tile comes out the same every
time.

## Drawing

All tiles share one pool on the GPU: 1,024 slots of up to 512 clumps each. A
clump's position is stored relative to its tile's origin. Each frame, every
tile's origin is worked out relative to the eye in 64 bits (see
[Precision](architecture.md)), so the clumps themselves never move.

One compute pass (`grass_cull.wgsl`) looks at every clump:

- **Thinning.** Past 10 m, the share of clumps drawn falls as
  `(distance / 10)^-1.1`, down to 12 %. The ones left are drawn wider to make
  up for it. The last clump kept shrinks away rather than popping.
- **View.** Clumps outside the view are left out.
- **Look.** By distance:

  | Distance (m) | Drawn as                                                |
  |--------------|---------------------------------------------------------|
  | 0–12         | Full clumps: 11 curved, tapering blades of 4 segments   |
  | 12–35        | Simple clumps: 5 wider blades of 2 segments             |
  | 35–70        | Crossed cards: 3 quads textured with many blades        |
  | Past 70      | Nothing: the ground's own color carries the grass on    |

  The distance where one look gives way to the next is moved at random by up
  to 2.5 m per clump, so the changes don't draw lines on the ground. Over the
  last 12 m the clumps shrink into the ground.

Each clump kept is counted into one of three indirect draws, with room for
32,768 full clumps and 65,536 of each of the others. A second tiny pass cuts
over-full draws back to their room.

## Look

- **Meshes.** The three meshes are built in code at startup: curved blades,
  leaning and tapering, with normals rounded across them.
- **Textures** (`grass_bake.wgsl`). These are baked once on the GPU: a blade's
  color and normal map (midrib, veins, a paler foot and a drier tip), and a card
  of 18 blades for far off. Every mip level is worked out from the shapes
  themselves rather than from the level above. Lower levels of the card are
  made fuller, so far cards don't wear thin.
- **Color.** Each clump takes the color of the ground it grows on, made a
  little lighter: the ground's color is that of grass seen from afar, with its
  shadows and soil blended in.
- **Light** (`grass.wgsl`). Grass is lit like the ground: the sun with its
  cascaded and cloud shadows, the sky, light bounced off the ground, and the
  air in front. It's darker low in the clump, where the other blades hide the
  sky. Seen against the sun, light shines through the blades. Normals lean
  towards the sky, and the underside of a leaning blade is lit like its top,
  so a clump's light changes softly.
- **Wind.** Blades bend across the planet's axis. Gusts roll over the land
  as noise in the planet's frame, and each blade flutters on its own. Higher
  parts bend more, and a blade sinks as it bends, keeping its length.
- **The player.** Blades within 1.1 m of the ground under the player are
  pushed aside.

## Cost

On an Apple GPU, a landed view of thick grassland takes about 2 ms more per
frame with grass than with every clump culled (15.2 ms against 13.3 ms for
the whole frame).

## Limits

- Grass grows under and through objects, such as the shuttle, because nothing
  takes it out where something stands.
- Grass casts no shadows, and isn't in the contact shading.
- Trees and bushes will come next.
