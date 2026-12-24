# Grass

Grass grows across [biomes](terrain.md) out to 250 m from the eye in two detail
layers. Each blade clump is one GPU instance; compute culling and indirect
draws in [`Grass`](api/wgpu_test/renderer/grass/struct.Grass.html) manage every
clump on the GPU so the CPU never touches individual blades.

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

### Bare patches

Grass leaves bare patches, in every biome. **Bare Patches** is the share of the
ground they take: at 0 % grass grows everywhere, at 100 % nowhere, and by
default they take 20 %. **Patch Size** is how wide they usually are, 1–20 m
(3 m by default). At a patch's rim the grass gets thinner and shorter over
about half a metre. Thickness only sets how dense grass is where it does grow.
Both are in the World Builder's [Vegetation](world-builder.md#vegetation) tab.

Worlds saved before patches were really bare keep about as much grass as they
had: their old setting is turned into a share on loading (the old default
becomes 20 %).

### Clearings

Placed [airfields](airfield.md) pass rectangular
[`Clearing`](api/wgpu_test/world/planet/grass/struct.Clearing.html) zones to
grass scatter workers covering the runway, taxiway, hangar, aprons, and exposed
overrun ramps (plus a 0.5 m edge margin so tall blades do not lean over
pavement). Clumps falling inside a clearing are skipped during scatter.

## Layers

Grass splits into two layers by straight-line distance from the eye,
independent of terrain [level of detail](planet-lod.md) or altitude above
ground:

![Grass level of detail layers and tile tiers](diagrams/grass-lod-layers.svg)

| Layer | Distance | Tile size | Mesh | Widened |
|---|---:|---:|---|---:|
| 0 | 0–50 m | 8 m | Full clumps: 11 curved blades (4 segments) | 1–4× |
| 1 | 50–250 m | 16–65 m | Simple clumps: 5 wider blades (2 segments) | 4× |

These are the distances at **High**; [lower levels](#quality) end sooner. Every
clump renders within 12.5 m. Beyond that, kept density falls with the inverse
square of distance while surviving clumps widen both ways up to 4×, keeping
screen coverage steady from top and side views. Past that width, blades look
oversized, so farther grass thins instead and sinks into the ground over the
final 40 % of reach; beyond that, terrain color carries the look.

Early thinning keeps peak counts manageable: lush grassland draws ~80,000 full
clumps near the eye and ~30,000 for each doubling of distance.

## Tiles

Grass scatters over quadtree triangles matching each layer: 8 m edges (depth
13, 29 m²) within 50 m, doubling in width each tier up to 65 m. Each wider tier
scatters at a quarter the density so every tile holds roughly the same count—at
most 1,280 clumps.

[`GrassField`](api/wgpu_test/world/planet/grass/struct.GrassField.html) keeps
tiles out to the active **Grass** quality **Reach** (250 m on High, up to 500 m
on Custom; none above that altitude, and none when Grass is Off) with a 15 m
drop hysteresis to prevent edge thrashing. Moving closer or farther swaps a
tile with its four children (or merges four into a parent) only after all
replacement tiles finish scattering, so ground is never bare.

## Scatter

Tiles scatter on [leaf workers](planet-lod.md#streaming-without-hitches-or-holes)
in the same nearest-first queue as terrain patches, seeded deterministically by
tile key:

| Aspect | Specification |
|---|---|
| Sampling lattice | Edge cuts of 8, 16, 32 (~1 m spacing) up to 32 max (~2 m); clumps interpolate on flat lattice triangles (≤ 25 cm height error in Layer 0). |
| Clump density | Up to 44 clumps/m² × biome thickness × tile tier share. |
| Patch & height noise | Bare patches come from a noise 0.7 × **Patch Size** to a cell, evened out so its lowest 20 % is 20 % of the ground; 9 m noise varies stand height. |
| Packed layout | 16 bytes/clump: tile-local position + 1 packed word (`√RGB` in 8 bits/channel, 5-bit height for 0.2–2.0 m, 3-bit sky openness). Yaw hashes from pool slot. |
| Distance shuffling | Clumps shuffle randomly on workers so the GPU thins smoothly by drawing only a prefix of each tile. |
| Wind & player push | Planet-frame gust noise plus per-blade flutter bend blades while keeping arc length; blades within 1.1 m of the player push aside. |

## Drawing

```mermaid
flowchart TD
  Q["Quadtree tile selection"] --> W["Worker scatter & shuffle (16 B/clump)"]
  W --> P["42 MB GPU pool (2,048 slots)"]
  P --> C["Compute cull, thin & clamp"]
  C --> D0["Layer 0 near depth (<= 50 m)"]
  C --> I["2 indirect draws (Layers 0–1)"]
```

All tiles share one 42 MB GPU pool (2,048 slots × up to 1,280 clumps). Clump
positions stay tile-local while tile origins compute eye-relative in 64 bits
each frame ([Precision](architecture.md#precision-64-bits-in-the-world-32-on-the-gpu)),
so clump buffers never rewrite.

One compute pass filters every active tile:

- **Tile & prefix cull:** skips tiles outside view or beyond reach, and skips
  clumps past the tile's maximum kept prefix before reading them.
- **Smooth thinning & widening:** keeps all clumps within 12.5 m, then applies
  inverse-square thinning over the tile's scatter share; the last kept clump
  shrinks smoothly to zero to eliminate popping, while kept clumps widen up to
  4×.
- **Frustum & horizon fade:** discards off-screen clumps and shrinks the rest
  into the ground over the last two-fifths of reach.

Kept clumps append into two 131,072-clump slices of one shared draw buffer,
driven by two indirect draw commands, followed by a tiny clamp pass capping
overflows.

## Look

- **Procedural meshes & baked textures:** both clump meshes build at startup
  with leaning, tapering blades and rounded normals. Startup GPU bakes generate
  blade albedo and normal maps (midrib, veins, paler base, dry tip), computing
  every mip from geometry. Clumps widen without leaning further so distant
  grass still stands upright.
- **Color & contact shading:** clumps lighten their underlying terrain color
  (compensating for baked soil/shadow tones). Layer 0 (out to active **Full
  Detail** distance, 50 m on High) writes into the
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
| Blue | 1: simple clumps (50–250 m) |

Ambient occlusion view overrides this mode, drawing grass plain white so ground
occlusion shows beneath. In the World Builder, grass auto-hides whenever **Hide
Land** is active or when viewing **Plates** or climate Ground Views.

## Quality

**Settings → Grass** picks a level ([`GrassQuality`](api/wgpu_test/renderer/quality/struct.GrassQuality.html)),
kept in [saved games](world-builder.md#saving-games), with live-editable
**Custom** values:

| | Low | Medium | High (default) | Custom |
|---|---:|---:|---:|---:|
| Every clump drawn within | 6 m | 10 m | 12.5 m | 2–12.5 m |
| Full clumps to | 12 m | 25 m | 50 m | 5–50 m |
| Widened at most | 4× | 4× | 4× | 1–8× |
| Grass reaches | 120 m | 180 m | 250 m | 50–500 m |
| Shadow samples at most | 1, not softened | 4 | 4 | 1–16 |
| Whole frame, GPU | ~12 ms | ~16 ms | ~20 ms | — |

**Off** grows none and frames take about as long as **Low** since the ground
underneath must be shaded instead (timed on an Apple GPU at 1600×900 with MSAA
4x in a dense field). Below **High**, simple clumps fade in gradually inside
Layer 0 so no hard edge appears. Nearly all cost is pixel shading—MSAA shades
every blade touching a pixel, which is why grass caps shadow samples lower than
terrain.

## Limits

- Placed airfields clear grass via [`Clearing`](api/wgpu_test/world/planet/grass/struct.Clearing.html),
  but movable craft like the shuttle and car have no dynamic footprint cutout
  yet.
- Grass casts no directional shadows, and only Layer 0 (up to active **Full
  Detail** distance, 50 m on High) enters the contact-shading depth pass.
- Trees and bushes are planned next.
