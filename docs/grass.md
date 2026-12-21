# Grass

Grass grows where the [biomes](terrain.md) say it should, over the rings of
the land's level of detail nearest the eye: thickest where the land is finest,
and out to about 75 m when standing. Each clump of blades is one GPU instance. A compute pass culls and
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

Bare rock, cliffs, beaches, canyon floors washed with sand and the seabed have none.
Thickness blends across biome borders the same way their colors do, so grass
thins out gradually towards a desert or a snowline.

## Tiles

Grass is scattered over quadtree triangles of one fixed depth (13, about 8 m on
a side and 29 m² each), no matter how detailed the land around them is drawn.
So grass never moves or pops when the land's patches split or merge.

## Rings

Grass follows the land's [level of detail](planet-lod.md). The land's patches
are finest in a ring around the eye, and each coarser level is a ring around
the one before. Grass grows in the four finest rings, thickest in the first and
thinner in each after (`LodParams::rings` works out where they end). Standing,
2 m up:

| Ring | Land's triangles | Ends   | Clumps drawn | Drawn as      |
|------|------------------|--------|--------------|---------------|
| 1    | 4 m (finest)     | ~13 m  | all          | Full clumps   |
| 2    | 8 m              | ~22 m  | half         | Simple clumps |
| 3    | 16 m             | ~39 m  | a quarter    | Simple clumps |
| 4    | 33 m             | ~75 m  | an eighth    | Crossed cards |

From higher up the rings grow with the land's (from 10 m up, the first ends
at 26 m), out to at most 85 m, as far as there's room for tiles. Changing the
level of detail settings moves them too.

About 600 tiles lie within the last ring, standing. As the eye moves, the
planet works out which tiles it needs. It walks down the quadtree from the 20
roots and keeps only the triangles near the eye. Tiles more than 10 m past the
last ring are dropped; the margin stops tiles at the edge from coming and
going. From higher above the ground than the last ring reaches, there are none.

## Scatter

Tiles are scattered on the [leaf workers](planet-lod.md), alongside the land's
own patches and in the same nearest-first queue:

1. The land is sampled on a small lattice over the tile: edges cut 8 times,
   about 1 m apart. This gives heights, colors and grass thickness. Between
   the lattice points, clumps sit on flat triangles; a test keeps them within
   25 cm of the true ground.
2. Each lattice triangle gets up to 22 clumps a m², times its thickness. A
   3 m noise thins them into patches, so thin grass has more bare ground than
   thick. A 9 m noise makes some stands taller than others.
3. Each clump gets a height, a random turn and the color of the ground under
   it.
4. The clumps are shuffled into a random order. That's what lets the renderer
   thin them with distance by drawing only the first so many.

The scatter is seeded by the tile's key, so a tile comes out the same every
time.

## Drawing

All tiles share one pool on the GPU: 1,280 slots of up to 768 clumps each. A
clump's position is stored relative to its tile's origin. Each frame, every
tile's origin is worked out relative to the eye in 64 bits (see
[Precision](architecture.md)), so the clumps themselves never move.

One compute pass (`grass_cull.wgsl`) looks at every clump:

- **Thinning.** By [ring](#rings): all the clumps in the first, half in the
  second, a quarter in the third, an eighth in the fourth. The ones left are
  drawn wider to make up for it.
- **View.** Clumps outside the view are left out.
- **Look.** By ring:

  | Ring     | Drawn as                                                |
  |----------|---------------------------------------------------------|
  | 1        | Full clumps: 11 curved, tapering blades of 4 segments   |
  | 2 and 3  | Simple clumps: 5 wider blades of 2 segments             |
  | 4        | Crossed cards: 3 quads textured with many blades        |
  | Past 4   | Nothing: the ground's own color carries the grass on    |

  Where one ring gives way to the next is moved at random by up to 2.5 m per
  clump, so the changes don't draw lines on the ground. Over the last 12 m
  (less if the last ring is narrow) the clumps shrink into the ground.

Each clump kept is counted into one of three indirect draws, with room for
49,152 full clumps and 65,536 of each of the others. A second tiny pass cuts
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

On an Apple GPU, landed in thick grassland, whole frames took 11.0–11.1 ms with
grass and 13.0 ms with every clump culled: the grass costs less than frames
vary from one run to the next. Before grass followed the land's rings (sparser,
out to 70 m), a run measured it at about 2 ms.

## Limits

- Grass grows under and through objects, such as the shuttle, because nothing
  takes it out where something stands.
- Grass casts no shadows, and isn't in the contact shading.
- Trees and bushes will come next.
