# Terrain Generation

The whole planet comes from one function: give it a direction from the planet's
center, and it returns the ground height, color and surface finish there. It has
no stored heightmap and no mesh it depends on. That one property drives the rest
of the design:

- **The preview and the game agree.** Both call the same function, just at
  different resolutions.
- **Patches are independent.** The quadtree can build any patch at any detail
  level without knowing its neighbors (see [Planet LOD](planet-lod.md)).
- **Everything is deterministic.** Saving a world means saving its parameters,
  which are only a few kilobytes.

The land is built from plate tectonics rather than plain noise, so mountain
ranges, trenches and coastlines follow a believable logic.

```mermaid
flowchart TD
    D["Direction on the sphere"] --> W["Twist: warp the lookup point"]
    D --> Cli["Climate: temperature and rain"]
    W --> P["Plates: which plates are near, and how strongly"]
    P --> T["Tilt: slope each plate by what its edges do"]
    P --> B["Boundaries: mountains, rifts, and trenches from relative plate motion"]
    T --> H["Height"]
    B --> R["Ridged noise for mountains, terraced billow noise for rifts"] --> H
    H --> C["Soft clamp, then × Strength (metres)"]
    C --> Bio["Biome color and roughness"]
    Cli --> Bio
```

## 1. Plates

Plate centers start as evenly spread points on a Fibonacci sphere. Each point
is jittered, and the whole set gets a random rotation, so no seed produces a
visible pattern or a fixed pole.

Each plate gets:

- **A spin axis:** an Euler pole, as in real plate tectonics. A plate's surface
  velocity at any point is its rotation about that axis, so motion varies
  smoothly across the plate.
- **A crust type:** continental or oceanic. A seeded shuffle picks which plates
  are land. Raising **Land Ratio** only adds land plates and never reshuffles
  the existing ones, so the slider feels continuous.

Continental plates start at a base height above sea level and oceanic plates
well below it.

**Plate Count** goes from 4 to 64, 32 by default. Detailed models of Earth
count about 52 plates, the small ones included, so 64 covers that with some
room. At 32, a plate on this planet is about 40 km across; at 64, about 28 km.
Each height lookup goes through every plate, so more plates cost more time.

## 2. Twisted edges

Pure Voronoi cells have perfectly straight edges. To bend them, the point used
for the plate lookup is nudged sideways in the surface tangent plane by a
smooth two-octave SuperSimplex noise field (a *domain warp*) before the lookup.
The real geometry never moves; only the question "which plate am I on?" changes,
so plate edges meander.

**Edge Twist** sets how far the lookup point moves. The width of each bend is
tied to the average plate spacing, so the same twist looks equally twisted
with 8 plates or 40.

## 3. Soft plate membership

A point belongs mostly to its nearest plate, but not exclusively. Each nearby
plate gets a smooth weight that falls off with distance, and the weights sum
to one. Heights blend through these weights, so seams are always continuous.
That matters both for shading and for the physics colliders.

## 4. Boundaries: relative motion decides the landform

At each boundary, the two plates' velocities are compared:

- **Converging:** moving toward each other.
- **Diverging:** moving apart.
- **Sliding** (transform): moving past each other.

The combination of crust types decides what forms:

| Boundary | Converging | Diverging |
|---|---|---|
| Land / land | Wide mountain belt, like the Himalayas | Rift valley with raised shoulders |
| Land / ocean | Ocean trench offshore and a volcanic arc inland, like the Andes | Quiet margin |
| Ocean / ocean | Trench and a volcanic island arc on the overriding plate | Mid-ocean ridge with a central rift |

Sliding boundaries of any type get a fault scarp texture.

Each feature has a smooth cross-section profile. **Boundary Size** sets how
wide these belts are, and **Mountain Height** and **Rift Depth** scale them
(0.25 and 0.6 by default, see [Earth-like proportions](#earth-like-proportions)).
Boundary features are then shaped by the noise of the next step (the
**Mountains & Rifts** panel): ridged mountains on the belts that rise, canyons
in the rifts and trenches that sink. **Contrast** (0 to 5, 1.7 by default) sets
how much of a belt's height the noise decides. At 0, the lowest spots keep a quarter of the uplift, so a belt is one
long plateau. The higher it is, the more the belt breaks up into separate peaks
with low passes between them. The average height stays the same above 1, and the
passes level off at the belt's foot instead of turning into pits. Saves made
before the setting existed load at 0.

![Tectonic boundaries and plate tilt](diagrams/tectonic-boundaries.svg)

## 5. Mountains and canyons: ridged and billow noise

Real mountains are long ridges with sharp crests, branching into smaller ones,
over valleys that are smooth by comparison. Rift valleys and trenches are the
other way round: flat floors cut by canyons, with walls that come down in steps.
Both come from OpenSimplex noise, evaluated one point at a time, with no
simulation.

- **Ridged multifractal for mountains** (after Musgrave). Each octave is
  `(1 − |n|)²`: the noise's zero lines, where `|n|` is lowest, become crests.
  Each octave is weighted by the one before it, so finer ridges grow along the
  crests and high slopes, while valleys stay smooth, much as erosion leaves
  them.
- **Billow for canyons.** Each octave is `|n|`, lowest along the same kind of
  zero lines: rifts and trenches are cut deepest there. A canyon's depth comes
  down in **Rift Terraces** steps, each a flat tread and a steep wall (0 turns
  them off).
- **Roughness.** Plain OpenSimplex fBm, from a third of the ridge spacing
  down, is added over the mountains (**Roughness**, 0.8 by default). Ridged
  noise alone makes slopes too smooth and crests too clean; this breaks both
  up, as rockfall and weathering would.
- **Sharpness.** `|n|` is a soft `√(n² + k²) − k`: the larger `k`, the rounder
  the crests and canyon floors. Sharpness 1 makes knife edges, 0 rounded hills.
- **Warp.** Both noises are looked up through one domain warp, a low-frequency
  noise that pushes the lookup point sideways by up to about a ridge spacing
  (**Warp** 1). Straight noise ridges then bend, curve and fork.
- **Only what the mesh can hold.** An octave fades out once its cells are less
  than 4 vertices of the mesh across, and is gone at 1.5. In between, it gives
  way to its average, so a coarse patch has the height the finer ones average
  to, and the ground doesn't jump as patches split. From far away only the
  widest ridges are left, smooth, where they would turn into random lumps.
- **Always the same range.** How high the sums run depends on the sharpness
  and the octaves, so each terrain measures the 5th and 95th percentile of both
  noises over 1,500 points when it's made, and maps them to 0 and 1. Contrast
  means the same whatever the other settings.

**Size** is the spacing of the largest ridges (~860 m by default; 863 m),
**Details** the number of octaves (8, down to about 7 m) and **Persistence** how
strongly each finer octave shows.

The noise also gives a **ridge map**: 1 on mountain crests, −1 on canyon floors,
0 elsewhere. Snow gathers on the crests and sand washes into the canyons (see
[Surface](#8-surface-biomes-and-finish)).

The generator uses a continuous OpenSimplex implementation rather than a
cell-corner approximation: implementations that add up only the corners of the
lattice cell containing the sample miss contributions from neighboring cells
within the kernel radius, creating value jumps at cell boundaries that show up
as steps in the ground. Untethered's OpenSimplex sums all 26 lattice points the
kernel can reach, so it is continuous everywhere.

Saves from before this noise, which had an erosion filter instead, load with
their erosion settings ignored. If their mountain noise and contrast were the
defaults of the time (smooth hills for the filter to carve), they get today's.

### Mountain defaults

Ridges about 300 m apart stand across the belts, with smaller ones branching
off their crests down to about 7 m. Peaks only ~300 m tall (see
[Height to metres](#7-height-to-metres)) would make wide ridges gentle, so the
ridges are small instead: their slopes are as steep as when the mountains stood
four times taller, at four times the spacing. Roughness and a persistence of 0.5
crumple their faces a little, as rockfall and weathering would. Measured on the
default planet (ridge slopes on a ~38 m baseline inside belts; local mountain
slopes on a ~3 m baseline):

| | Default |
|---|---|
| Mountain noise | ridged, ~860 m (863 m), 8 octaves, persistence 0.5, contrast 1.7 |
| Sharpness, Roughness, Warp, Rift Terraces | 0.8, 0.8, 0.5, 4 |
| Boundary Size, Mountain Height, Rift Depth | 0.16, 0.25, 0.6 |
| Ridge slope (~38 m baseline), median / 90th percentile | 12° / 31° |
| Mountain slope (~3 m baseline), median / 90th percentile | 20° / 40° |
| Ridges per km across a belt | 3.2 |
| Highest 1 % of land | above 64 % of Strength (205 m) |
| Lowland ground steeper than 35° | none |

Mountain Height is well below 1 because the height limit of the next step
flattens what comes close to it, and peaks turned into plateaus. At 0.5, 1 %
of the whole planet stood above three-quarters of the Strength; at 0.25 high
ground is rarer, as on Earth. The lowlands barely change: the ridges only grow
inside the boundary belts, so plains, coasts and plate interiors stay walkable.

The noise is cheap next to the erosion filter it replaced: a land patch takes
about 290 µs to build, against 630 µs before.

To inspect what a setting does from above without starting the game, render
top-down relief previews (`VIEWS` takes pairs of metres per pixel and per
triangle):

```sh
OUT=/tmp TERRAIN='{"tectonics":{"sharpness":1.0,"warp":0.8}}' VIEWS='4,4 14,82' \
  cargo test --release draw_relief -- --ignored
```

## 6. Tilt: coastlines inside plates

If every plate were flat, each coastline would sit exactly on a plate boundary.
Real coasts mostly don't. A continent slopes from its active edge down to a
quiet one and meets the sea partway across.

So each plate leans toward each of its edges, depending on what happens there:

| Plate side | Colliding edge | Sliding edge | Separating edge |
|---|---|---|---|
| Land next to land | Rises | Slight dip | Sinks into a rift sea |
| Land next to ocean | Rises | Sinks to a shelf | Sinks to a shelf |
| Ocean next to land | Deepens | Rises to a shelf | Rises to a shelf |
| Ocean next to ocean | Deepens | Flat | Rises toward the ridge |

Inside a plate, these edge offsets are blended by closeness to each edge, so the
plate grades smoothly from one edge to the next. A continent that collides on
one side and slides along another ends up with mountains on the first and a
gentle, drowned coastline running through its interior. **Tilt** scales the
effect; at 0, plates are flat.

## 7. Height to metres

The combined height passes through a soft clamp (`tanh`). Stacked features can
approach the limit but never shear off at it. The clamped height is then
multiplied by **Strength**, the planet's maximum relief in metres. Mountain
Height and Rift Depth are fractions of that range, so one slider rescales the
whole planet without changing its shape.

Strength goes from **100 m to 2 km**. 2 km stands well above the cloud tops
(1 km) and under the top of the air (4 km). The orbit spawn sits above
whichever is higher, the air or the peaks, so taller peaks would push it up.
Saves outside the range load clamped into it.

### Earth-like proportions

| Earth | Real | At 1:100 | Here, by default |
|---|---|---|---|
| Highest peak (Everest) | 8.85 km | 88 m | about 290 m |
| Deepest trench (Challenger Deep) | 10.9 km | 109 m | about 295 m |
| Mean ocean depth | 3.7 km | 37 m | about 120 m |

The defaults keep two of Earth's proportions at about **3× its relief at
1:100**:

- **Trenches go deeper than peaks go high.** Mountain Height 0.25 takes the
  peaks to about 0.92 of the Strength, Rift Depth 0.6 the trenches to 0.93.
- **High ground is rare.** Only the top 1 % of land stands above 64 % of the
  Strength.

Earth's trenches, deeper than Everest is high by 1.2 to 1, would need Rift
Depth near 1. Rift Depth also digs the rift valleys on land, though, and those
are shallow on Earth, so 0.6 is the balance between the two. A test checks
that the default trenches outdo the peaks.

## Earth-like settings

The defaults (32 plates, half continental, wide belts) favor a busy, explorable
planet. An Earth-like alternative is fitted to Earth's *hypsometric curve*, the
share of the surface at each elevation. Earth's curve has two humps: low continents
averaging under 1 km, and a deep ocean floor around 4–5 km, with only a thin
tail of high mountains and deep trenches.

A test compares the resulting elevation bands with Earth's. The fit is:

- **16 plates:** Earth has about 15 major and minor plates.
- **45% continental crust:** tilt drowns its shelves, leaving 29% dry land, as
  on Earth.
- **Narrow, tall mountain belts** (Mountain Height 0.5 — double the default —
  with Boundary Size narrowed to 0.04) and **shallow trenches** (Rift Depth 0.2).
- **Edge Twist 0.54, Tilt 0.75.**
- **Biomes** stay at the defaults, which go by [climate](climate.md).

Only the *shape* is Earth's, not the scale. The planet is Earth at 1:100,
63.71 km in radius, where Everest would stand 88 m tall and the Mariana Trench
would be 110 m deep. One unit of height is about 1.1 km of Earth relief, so true
scale is a Strength of about 110 m, too flat to explore.

The default Strength of **319 m** (0.005 of the radius) exaggerates relief
about 3×: the highest peaks stand about 290 m, where Everest would be 88 m.
That's dramatic from the ground without mountains towering over a planet this
small, as they did at the old default of 1.27 km (12×). Exaggeration steepens
every slope by the same factor, which is what makes terrain look wrong; here
the mountains get their steepness from smaller ridges instead (see
[Mountain defaults](#mountain-defaults)). Measured with the default terrain on
a ~3 m local baseline:

| Strength | Exaggeration | Lowland slope, median | 90th percentile | 99th percentile | Mountain slope, median |
|---|---|---|---|---|---|
| **319 m** | **3×** | **0.5°** | **4°** | **18°** | **20°** |

The plains are gentle and walkable, and the steep ground is the sides of the
mountains.

## 8. Surface: biomes and finish

The ground is made of thirteen **biomes**. Each carries a color, a roughness,
and a per-biome grass density (see [Grass](grass.md)), all stored per vertex.

**Five go by the shape of the land:**

- **Ocean Deep, Underwater and Shoreline** begin at a percentage of Strength. The
  beach ends at **Inland** (4 %).
- **Highland** is bare rock, which takes the place of tundra above 20 %.
- **Cliff Face** covers whatever is steeper than 38°, above the sea. Neither
  grass nor snow holds on there.

**Eight go by [climate](climate.md):** each has its place on a map of temperature and rain,
and the ground takes the nearest one.

| Biome | °C | mm per year | Share of land |
|---|---|---|---|
| Rainforest | 26 | 2,400 | 7 % |
| Savanna | 24 | 1,100 | 9 % |
| Desert | 20 | 50 | 13 % |
| Grassland | 10 | 450 | 11 % |
| Forest | 11 | 1,100 | 15 % |
| Taiga | 0 | 600 | 13 % |
| Tundra (or Highland) | −7 | 300 | 13 % |
| Snow | −19 | 150 | 20 % |

On that map 60 mm of rain count as much as 1 °C. In the cold, plants have no use
for much rain, so only the first 300 mm count at −7 °C, and 100 mm more for each °C
above that. Otherwise rainforest would climb up to the snow.

Where two biomes are about as near, they blend (**Blend**), so there are no hard
borders for coarse triangles to break up.

It gets colder uphill, so a mountain by the equator has forest, then rock, then
snow on top. A crest counts as higher than it is and a canyon floor as lower: wind packs snow
along the ridges and it slides off into the canyons. Snow also lies on beaches.

The steepness is that of the triangles you see, not of the noise: what the
mesh can't hold shouldn't make a cliff. Coarse triangles cut corners, so from afar a cliff
counts as one at a lower angle (about 30° for 52 m triangles). That way the
share of cliff stays about the same at any distance.

The seabed fades linearly with depth.

**Borders wander.** If they followed elevation and climate alone, they would be
level lines around every mountain and smooth curves in between. OpenSimplex
noise, in patches from ~2 km to ~62 m, changes the temperature and rain that the
ground goes by, moves the borders that go by elevation up and down by a share of
it, and shifts the angle at which cliffs begin (**Wander**). The waterline stays
where it is.

**Drainage** lays sand and gravel along the creases of the ridge map, up to the
snow line, as pale branching lines. Between ~3 m and ~10 m triangles the lines
widen and stay visible on coarser triangles so distant vertices don't miss them
and break them into dots.

Saves from before the climate had a single Green, with rock and snow above it by
elevation. They load with the default climate. A Green whose color was changed
becomes the color of everything that grows, and changed rock, cliffs, snow and seabed stay
too. Where the snow begins is now up to the temperature.

Two detail layers sit on top, both evaluated on the GPU (see
[Rendering](rendering.md)):

- **Albedo noise:** a tileable texture that lightens and darkens patches. It's
  generated from 4D noise sampled around a torus, which makes it seamless in
  both directions.
- **Normal map:** a procedural bump that adds fine relief no mesh could hold.

## Water

The ocean is a second, separate shell with noise displacement (a long swell)
and a single color, a dark open-water blue by default.
Most of its brightness is reflected sky. It's translucent, so the seabed shows
through: shallow shelves show darkened sand, and the deep seabed matches the
water color so deep basins blend into the water.

Around the poles it's frozen (see [Climate](climate.md#sea-ice)): pale blue-white,
flat, and matte (roughness 0.6), with an edge that wanders like the biomes'
borders.

## Realistic defaults

The defaults are derived from the planet's real scale rather than tuned by eye:
a 63.7 km radius, 319 m of relief, and triangles from ~25 cm underfoot to ~520 m
from orbit. Everything is metric and 1:1 locally, so real-world
measurements apply directly. Automated checks verify each target below.

### What each layer is for

Each layer covers the range of scales the layer above it can't:

| Layer | Scales | Carries |
|---|---|---|
| Land mesh | ~4.2 km → ~25 cm (down to ~6 cm at max subdivisions) | Plates, mountains, ridges and canyons |
| Albedo texture | 240 m → 5 m | Patchy soil and vegetation (640 m tile, 5 m texels) |
| Land normal map | 10 m → ~8 cm | Clods, stones, ruts the mesh can't hold |
| Land roughness | < 8 cm | Grain, grass blades: matte |
| Water mesh | ~4.2 km → ~25 cm (down to ~6 cm at max subdivisions) | The sea's curvature and swell |
| Water normal map | 12.5 m → ~10 cm | Wind waves and ripples |
| Water roughness | < 10 cm and distant waves | Sun glitter spread |

A normal map that starts at kilometre scale re-shades relief the mesh already
has. The old 1.5 km land bump added fake 300 m hills of shading, which is why
heavy bumps looked wrong. The land normal map starts at 10 m.

### Bump slopes

The shader's noise has a measured RMS slope of 0.35 per octave at unit
strength. With persistence 0.5 and lacunarity 2, every octave carries the
same slope, so `n` octaves give `0.35·√n / (2 − 2^(1−n))`: 0.494 for 8.

- **Land:** natural ground has about 5–9° RMS slope at metre-to-centimetre
  baselines (planetary roughness surveys). Smooth plains are lower, and lava
  and talus higher. Strength 0.24 × 0.494 gives 0.12, about 7°.
- **Water:** for wind speed *U*, Cox and Munk measured a total mean-square
  sea slope of 0.003 + 0.00512·*U*. A gentle breeze of 5 m/s over a 10 km
  fetch gives 0.0286, with peak waves 8–20 m long. Ocean slope is spread
  evenly over the octaves from the peak waves down to 1 cm capillaries (the
  Phillips spectrum), about 10.3 octaves. The 8-octave normal map carries
  8/10.3 of it: RMS 0.149, so strength 0.30. Equal slope per octave is
  exactly what persistence 0.5 gives.

### Roughness, reflectance and metallic

The shader's GGX uses α = roughness². Roughness stands for the slopes too fine
for the normal map, so for water α ≈ √(unresolved mean-square slope).
That is √(0.0286 · 2.3/10.3) = 0.08, so roughness 0.28 up close. About 500 m
away, where only four octaves survive the distance fade, it rises to 0.36.
So about **0.3** is the physical value. The default is much sharper,
**0.06**: this scene's sky is the dark Milky Way, and at 0.3 the sun glint
spreads so wide it looks dim. The highlight's peak scales with 1/roughness⁴,
so 0.06 makes a small, very bright glint.

Natural ground and water are dielectrics: **metallic is 0 everywhere**, with
no setting for it, since metallic tints reflections by the albedo and removes
diffuse light, which reads as plastic or metal. (Saves from when there was a
setting load with it dropped.) What a dielectric reflects head-on (F0) comes
from its refractive index: **4 %** for the ground (index about 1.5, glTF's
default) and **2 %** for water (1.33). At glancing angles both rise toward a
full mirror (Schlick Fresnel), which is where water's shine comes from.
Roughness values follow calibrated scan libraries:

| Band | Stop | Effective albedo | Roughness |
|---|---|---|---|
| Deep seabed | −25 % | = water color (fully absorbed) | 0.95 |
| Shallow shelf | −3 % | darkened sand: 0.15, 0.13, 0.08 | 0.9 |
| Shore | 0 % | quartz sand: 0.40, 0.35, 0.26 | 0.75 (damp) |
| Highland | 20 %, where it's cold | dark rock: 0.10, 0.09, 0.07 | 0.85 |
| Cliff face | steeper than 38° | dark rock: 0.07, 0.06, 0.05 | 0.85 |
| Rainforest, forest, taiga | by climate | 0.02 to 0.04 | 0.9 |
| Savanna, grassland, tundra | by climate | 0.09 to 0.1 | 0.9 |
| Desert | by climate | 0.18 | 0.9 |
| Snow | by climate | settled snow: 0.73 | 0.5 |

Palette colors are these albedos divided by the albedo texture's average
(0.733 linear at Lighten/Darken 0.3), so the rendered ground lands on the
measured value. That 0.3 gives ±8 % patchiness, inside the 5–15 % seen in
satellite imagery of fields and scrub. The shallow shelf is sand, only
darkened. Two-way pure-water absorption through 3 m (about 0.34/m of red,
0.056/m of green and 0.012/m of blue) would make it turquoise, but seen
through the 0.9-alpha water that made the coasts glow, so it stays sandy. The
deep seabed is the water's own color, so the 10 % of it the water lets through
is invisible.

Biome colors are those of whole landscapes as seen by satellites, where leaves,
shadows and soil blend into one. That is darker than a leaf or a stone up close.

A test checks that each climate biome covers between 2 % and 35 % of the land, and the beach
10 to 30 %.

### Water color and waves

Open-ocean water sends back about 2–3 % of blue light, about 1 % of green
and almost no red, and real seas get most of their brightness from the
reflected sky. This sky is dark, so the default is a little brighter than
measured: sRGB **[24, 52, 72]**, linear about (0.006, 0.030, 0.062), a dark
blue. The old color had a 48 % blue albedo, like a lit swimming pool.

**The swell is 13 m by default**: 7.3 km cells over 4 octaves (lacunarity
2.75). It was 48 m, sized to read from orbit, which stood out next to 300 m
mountains; now it's a quarter, as the land is. Wind waves (8–20 m) are far finer than
the water triangles anywhere but nearby, so the normal map carries those instead. The water
roughness is 0.06, for a bright sun glint.

#### Shore mask

When the planet was 1:1000 the default sea was shallow, a median of about
51 m under ±128 m of relief, so a 48 m swell was nearly as tall as the sea was
deep. (The sea has grown with the planet since, and the swell is smaller.) Unmasked, its crests rose
through low land as patches of water, and its troughs bared the seabed. The
water sampler reads the land height under every water vertex and masks the
waves by ocean depth:

- **On land**, the water stays at sea level, hidden under the ground.
- **Toward the coast** the waves fade, a smoothstep over the first
  **Shore Fade** metres of *distance* from the coast (100 m by default, in the
  World Builder's Water card), so the coastline stays where the land meets sea
  level. The distance is the depth over the seabed's slope, both taken from
  the land without its detail under 600 m: bumps in the seabed would make the
  slope, and the fade with it, jump about into walls of water. Water deeper
  than five wave strengths (64 m by default) always gets the full swell.
- **Crests and troughs** stay under a share of the depth: troughs 45 %, so
  the seabed stays covered, crests 60 %, as they bare nothing. Right by a sea
  cliff the smoothed land misses, this keeps the water sloping no more than
  60 % as steeply as the cliff. The cap is soft, `x / (1 + (x / cap)⁴)^¼`: a
  wave well under it is left as it is, and nearer it bends over smoothly.
- **At the mesh's own detail.** A water vertex reads the depth of the land as
  a mesh as fine as its own would have it. A coarse water patch fades its
  waves by the seabed its vertices see, not by bumps between them that its
  triangles can't follow.

Nothing in the mask is cut off hard, so the surface has no kinks. Fading by
distance rather than depth keeps the fade as narrow on gentle shores as on
steep ones. Each earlier step was harder: waves faded over just 13 m of
depth, which steep coasts reach within a few metres, and troughs stopped at
80 % of the depth with a hard limit. Crests then stood against the beach as
walls of water. Fading over 100 m of depth instead calmed them, but also a
fifth of the open sea: every shelf and slope shallower than 100 m. Walking
lines across the default world's coasts 2 m at a time and sampling over the
open sea:

| | 13 m of depth | 100 m of depth | 100 m of distance (now) |
|---|---:|---:|---:|
| Open sea with under 90 % of the swell | — | 20 % | 7 % |
| Steepest water within 200 m of land | 0.99 (45°) | 0.23 | 0.75 |
| 99th percentile | 0.086 | 0.027 | 0.055 |
| Highest water within 30 m of land | 3.2 m | 0.95 m | 3.8 m |

The steepest water and the highest by the land are now at a few sea cliffs
the smoothed land doesn't see: the water there slopes at 60 % of the cliff.
Most of what's still calm is water shallower than about 20 m, where full
troughs would bare the seabed. The mask costs a land lookup per water
vertex, and three coarse ones in water under 64 m: a water patch takes about
500 µs to build, on the workers. Setting swell strength to 0 skips shore-wave
damping per vertex, though any terrain change still rebuilds the water layer
for buried-patch culling, lake detection, and the planet-wide color map.

#### Lakes

Waves need open water to build up, so lakes lie flat at sea level and keep only
10% of the fine ripples. A lake is water with no way out to the sea, and no single
point on the globe can tell. So the water sampler makes a coarse map first:

1. Lay a grid of points over the globe, about 1.6 km apart, and mark those below
   sea level.
2. Join neighbouring wet points into bodies of water.
3. Those that cover at least 1% of the globe are seas, and the rest are lakes.

The default world has one sea with 58% of the globe, and some 130 lakes, the
biggest with 0.07%. Waves fade between sea and lake across one grid cell, on top
of the shore mask. A bay whose mouth is narrower than the grid can count as a
lake, which suits it: it's sheltered.

The map takes about 0.1 s. The workers make it, once per change to the land's
shape.

### Not derived analytically

These remain judgement calls:

- **Wind speed** (5 m/s) sets the whole water normal map and roughness.
- **Water alpha** (0.9) stands in for depth-dependent transparency, which a
  single alpha can't represent. It also dims the reflection, which real
  water doesn't.
- **Roughness → Blend** (0.35) and the **albedo texture size** (128 px, 640 m
  tile).
- **Where the beach ends** (4 %), where rock replaces tundra (20 %), and how much
  colder peaks are (45 °C).
- **The mountain targets**: ridge slopes of about 10° and up on a ~38 m
  baseline, long ridges a kilometre or two apart, and the ridge settings that
  reach them.
- **Seabed depth stop** (−25 %): the best linear stand-in for exponential
  absorption between 3 m and fully dark.

The land normal map is on by default. It only costs anything near the ground:
from orbit every octave is finer than a pixel and is skipped.

## Noise controls

Every noise layer uses the same five controls (and **Plate Boundaries** has its
own **Plate Seed** for the tectonic layout):

| Control | Meaning |
|---|---|
| **Random Seed** | Which random pattern |
| **Size** | Feature scale, shown as a real distance (centimetres up to planet scale) |
| **Details** | Number of octaves (layers of finer detail) |
| **Persistence** | How strong each finer octave is relative to the last |
| **Lacunarity** | How much finer each octave is than the last |

## Plate debug view

The World Builder's bottom bar offers five Ground Views: **Biomes** (normal
surface colors), **Plates**, **Temperature**, **Rain**, and **Clouds**.
Choosing any diagnostic view hides the albedo texture and normal map so the
data colors read cleanly.

**Plates** replaces biome colors with the tectonic structure:

- Green: continental plates.
- Blue: oceanic plates.
- White: converging boundaries.
- Teal: diverging boundaries.
- Red: sliding boundaries.

It shows the tectonic layout directly, without terrain shading in the way.
