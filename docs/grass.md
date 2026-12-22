# Grass

Grass grows across [biomes](terrain.md) out to 500 m from the eye in four
detail layers. Each blade clump is one GPU instance; compute culling and
indirect draws manage every clump on the GPU so the CPU never touches
individual blades.

## Where it grows

Each biome assigns a grass thickness from `0` to `1`:

| Biome | Grass | Character |
|---|---:|---|
| Grassland | 1.0 | Dense carpets |
| Savanna | 0.9 | Broad open cover |
| Forest | 0.5 | Tufts beneath trees |
| Rainforest | 0.45 | Understory cover |
| Tundra | 0.4 | Short and sparse |
| Taiga | 0.35 | Sparse boreal tufts |
| Desert | 0.04 | Occasional tuft |
| Snow | 0 | None |

Bare rock, cliffs, beaches, sand-washed canyon floors, and seabed grow no
grass. Thickness blends smoothly across biome borders alongside terrain color.

## Layers

Grass splits into four layers by straight-line distance from the eye,
independent of terrain [level of detail](planet-lod.md) or altitude above
ground:

![Grass level of detail layers and tile tiers](diagrams/grass-lod-layers.svg)

| Layer | Distance | Tile size | Mesh | Widened |
|---|---:|---:|---|---:|
| 0 | 0–50 m | 8 m | Full clumps: 11 curved blades (4 segments) | 1–4× |
| 1 | 50–100 m | 16 m | Simple clumps: 5 wider blades (2 segments) | 4–8× |
| 2 | 100–200 m | 33 m | Crossed cards: 3 multi-blade quads | 8× |
| 3 | 200–500 m | 65 m | Single billboard card facing the eye | 8× |

Every clump renders within 12.5 m. Beyond that, kept density falls with the
inverse square of distance while surviving clumps widen both ways up to 8×,
keeping screen coverage steady from both top and side views. Past 500 m (or
above 500 m altitude), terrain color carries the look.

Early thinning keeps peak counts manageable: lush grassland draws ~80,000 full
clumps near the eye and ~30,000 for each doubling of distance.

## Tiles

Grass scatters over quadtree triangles matching each layer: 8 m edges (depth
13, 29 m²) within 50 m, doubling in width each layer up to 65 m. Each wider
tier scatters at a quarter the density so every tile holds roughly the same
count — at most 1,280 clumps.

Around 1,000 tiles cover the 500 m radius (fewer when elevated; zero above
500 m altitude). Walking down from the 20 icosahedron roots, the planet keeps
tiles within 500 m plus a 15 m drop hysteresis to prevent edge thrashing.

When moving closer or farther, a tile swaps with its four children (or four
merge into a parent) only after all replacement tiles finish scattering. Swaps
occur only beyond 50 m, keeping density matched and ground never bare.

## Scatter

Tiles scatter on [leaf workers](planet-lod.md) in the same nearest-first queue
as terrain patches, seeded deterministically by tile key:

| Aspect | Specification |
|---|---|
| Sampling lattice | Edge cuts of 8, 16, 32 for layers 0–2 (~1 m spacing) and 32 max for layer 3 (~2 m). Clumps interpolate on flat lattice triangles (≤ 25 cm height error in layer 0). |
| Clump density | Up to 44 clumps/m² × biome thickness × layer share. |
| Patch & height noise | 3 m noise thins sparser grass into natural patches; 9 m noise varies stand height. |
| Packed layout | 16 bytes/clump: tile-local position + 1 word (`√RGB` in 8 bits/channel, 5-bit height for 0.2–2.0 m, 3-bit sky openness). Yaw hashes from pool slot. |
| Distance shuffling | Clumps shuffle randomly on workers so the GPU thins smoothly by drawing only a prefix of each tile. |
| Wind & player push | Planet-frame gust noise plus per-blade flutter bend blades while keeping arc length; blades within 1.1 m of the player push aside. |

## Drawing

```mermaid
flowchart LR
  Q["Quadtree tile selection"] --> W["Worker scatter & shuffle (16 B/clump)"]
  W --> P["42 MB GPU pool (2,048 slots)"]
  P --> C["Compute cull, thin & clamp"]
  C --> D0["Layer 0 near depth (<= 50 m)"]
  C --> I["4 indirect draws (Layers 0–3)"]
```

All tiles share one 42 MB GPU pool (2,048 slots × up to 1,280 clumps). Clump
positions stay tile-local while tile origins compute eye-relative in 64 bits
each frame ([Precision](architecture.md)), so clump buffers never rewrite.

One compute pass filters every active tile:

- **Tile & prefix cull:** skips tiles outside view or beyond 500 m, and skips
  clumps past the tile's maximum kept prefix before reading them.
- **Smooth thinning & widening:** keeps all clumps within 12.5 m, then applies
  inverse-square thinning over the tile's scatter share; the last kept clump
  shrinks smoothly to zero to eliminate popping, while kept clumps widen up to
  8×.
- **Frustum & horizon fade:** discards off-screen clumps and shrinks layer 3
  clumps into the ground over the last 60 m.

Kept clumps append into four indirect draw buffers (capacity 131,072 full
clumps; 65,536 for each outer layer), followed by a tiny clamp pass capping
overflows.

## Look

- **Procedural meshes & baked textures:** all four meshes build at startup with
  leaning, tapering blades and rounded normals. Startup GPU bakes generate the
  blade albedo/normal maps (midrib, veins, paler base, dry tip) and an 18-blade
  distant card, computing every mip from geometry with fuller distant cards so
  they don't thin out.
- **Color & contact shading:** clumps lighten their underlying terrain color
  (compensating for baked soil/shadow tones). Layer 0 (≤ 50 m) writes into the
  [contact shading](rendering.md#contact-shading) depth pass so clumps shade
  the ground and lower blades like the player's feet.
- **Lighting:** lit like terrain (cascaded and cloud shadows, sky, ground
  bounce, aerial haze), darkened at clump bases and modulated by terrain sky
  openness ([Indirect light](rendering.md#indirect-light)). Backlit blades
  transmit sunlight, and upward-tilted normals light both sides softly.
- **Motion:** planet-frame wind gusts and per-blade flutter bend and sink
  blades along their length; blades within 1.1 m of the player part around
  their feet.

## Level of detail view

The top bar's grass button replaces clump colors with solid per-layer tints
(still lit as grass) and displays a matching key:

| Color | Layer |
|---|---|
| Red | 0: full clumps (0–50 m) |
| Blue | 1: simple clumps (50–100 m) |
| Yellow | 2: crossed cards (100–200 m) |
| Purple | 3: single card (200–500 m) |

Sharp unblended colors expose every tier boundary directly. Ambient occlusion
view overrides this mode, drawing grass plain white so ground occlusion shows
beneath.

**Settings → Grass** toggles grass on or off (persisted in the browser). In the
World Builder, grass auto-hides whenever **Hide Land** is active or when
viewing **Plates** or climate Ground Views (**Temperature**, **Rain**,
**Clouds**).

## Cost

On an Apple GPU landed in dense grassland, an earlier 300 m-reach benchmark
measured ~11.5 ms GPU and ~3 ms CPU for the entire frame including grass.
Earlier 75 m runs showed normal run-to-run frame variance exceeded grass cost.

## Limits

- Grass grows under and through placed objects like the shuttle (no footprint
  cutout yet).
- Grass casts no directional shadows, and only layer 0 (≤ 50 m) enters the
  contact-shading depth pass.
- Trees and bushes are planned next.
