# Grass

Grass grows where the [biomes](terrain.md) say it should, over the rings of
the land's level of detail nearest the eye: thickest where the land is finest,
and out to about 300 m when standing. Each clump of blades is one GPU instance. A compute pass culls and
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

## Rings

Grass follows the land's [level of detail](planet-lod.md). The land's patches
are finest in a ring around the eye, and each coarser level is a ring around
the one before. Grass grows over the five finest rings (`LodParams::rings`
works out where they end). Standing, 2 m up:

| Ring | Land's patches | Ends    | Clumps drawn          | Drawn as                     |
|------|----------------|---------|-----------------------|------------------------------|
| 1    | 4 m (finest)   | ~32 m   | all                   | full, then simple past ~16 m |
| 2    | 8 m            | ~56 m   | falling as 1/distance² | simple clumps                |
| 3    | 16 m           | ~99 m   | falling as 1/distance² | simple clumps                |
| 4    | 33 m           | ~174 m  | falling as 1/distance² | crossed cards                |
| 5    | 65 m           | ~308 m  | falling as 1/distance² | crossed cards                |

Past the first ring, a clump covers four times as much of the screen at half
the distance, so drawing a share that falls with the square of the distance
keeps grass about as thick on screen however far off. Those left are drawn
wider (up to four times) to make up for it.

From higher up the rings grow with the land's (from 20 m up they end at 36
to 400 m). The first ends at most 36 m out and the last 400 m, as far as there's
room for tiles. Changing the level of detail settings moves them too.

## Tiles

Grass is scattered over quadtree triangles. Within the first ring they're 8 m on
a side (depth 13, 29 m²); further out, a tile can be as wide as 8 m times its
distance over the first ring's, from 16 m up to 130 m. Wider tiles are
scattered thinner: a quarter as thick for each level, as thick as the first
ring's grass at its nearest point or more, so the renderer can thin from there.
Every tile holds about as many clumps, at most 1,280.

Standing, about 1,300 tiles cover the rings, 1,650 from 20 m up. As the eye
moves, the planet works out which tiles it needs. It walks down the quadtree
from the 20 roots, stopping at triangles small enough for their distance, and
keeps only those near the eye. Tiles more than 15 m past the last ring are
dropped; the margin stops tiles at the edge from coming and going. From higher
above the ground than the last ring reaches, there are none.

When the eye comes closer, a tile gives way to its four smaller children, or
going away, four give way to their parent. The old tiles stay until every new
one over them is scattered, so the ground is never bare. Their clumps differ,
but drawn as thick, so the swap is hard to see, and it only happens past the
first ring.

## Scatter

Tiles are scattered on the [leaf workers](planet-lod.md), alongside the land's
own patches and in the same nearest-first queue:

1. The land is sampled on a small lattice over the tile: edges cut 8 times
   in the smallest tiles, about 1 m apart, and up to 32 times in bigger ones,
   about 2 to 4 m apart. This gives heights, colors, grass thickness and how
   much of the sky the land around hides. Between the lattice points, clumps
   sit on flat triangles; a test keeps them within 25 cm of the true ground in
   the smallest tiles.
2. Each lattice triangle gets up to 44 clumps a m², times its thickness and
   the tile's share. A 3 m noise thins them into patches, so thin grass has
   more bare ground than thick. A 9 m noise makes some stands taller than
   others.
3. Each clump gets a height, the color of the ground under it and how open to
   the sky the ground there is. Packed, a clump takes 16 bytes: its position,
   then one word with the color's square root in 8 bits a channel, the height
   in 5 and the openness in 3. Its turn is a hash of its place in the pool.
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

One compute pass (`grass_cull.wgsl`) looks at every clump:

- **Thinning.** All the clumps within the first [ring](#rings), and past it
  a share falling as the square of the distance, over the share the tile was
  scattered with. The ones left are drawn wider to make up for it.
- **View.** Clumps outside the view are left out.
- **Look.** By distance:

  | Where                | Drawn as                                              |
  |----------------------|-------------------------------------------------------|
  | First half of ring 1 | Full clumps: 11 curved, tapering blades of 4 segments |
  | To the end of ring 3 | Simple clumps: 5 wider blades of 2 segments           |
  | Rings 4 and 5        | Crossed cards: 3 quads textured with many blades      |
  | Past ring 5          | Nothing: the ground's own color carries the grass on  |

  Where one look gives way to the next is moved at random by up to 2.5 m per
  clump, so the changes don't draw lines on the ground. Over the last 30 m the
  clumps shrink into the ground.

Each clump kept is counted into one of three indirect draws, with room for
65,536 full clumps and 131,072 of each of the others. A second tiny pass cuts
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
  sky. The land around hides some of the sky too, as it does from the ground
  under the clump (valley sides, canyon walls; see
  [Indirect light](rendering.md#indirect-light)): that share of the sky light gives way to light
  bounced off the land, as on the ground. Seen against the sun, light shines through the blades. Normals lean
  towards the sky, and the underside of a leaning blade is lit like its top,
  so a clump's light changes softly.
- **Wind.** Blades bend across the planet's axis. Gusts roll over the land
  as noise in the planet's frame, and each blade flutters on its own. Higher
  parts bend more, and a blade sinks as it bends, keeping its length.
- **The player.** Blades within 1.1 m of the ground under the player are
  pushed aside.

## Cost

On an Apple GPU, landed in thick grassland, a whole frame takes about 11.5 ms
of GPU time and 3 ms of CPU, grass out to 300 m included. Earlier runs, with
grass to 75 m, found frames vary by more from run to run than grass costs.

## Limits

- Grass grows under and through objects, such as the shuttle, because nothing
  takes it out where something stands.
- Grass casts no shadows, and isn't in the contact shading.
- Trees and bushes will come next.
