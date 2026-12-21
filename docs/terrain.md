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
    W --> P["Plates: which plates are near, and how strongly"]
    P --> T["Tilt: slope each plate by what its edges do"]
    P --> B["Boundaries: mountains, rifts, trenches<br/>from relative plate motion"]
    T --> H["Height"]
    B --> R["OpenSimplex fBm varies belt height"] --> H
    H --> E["Erosion carves branching gullies<br/>into the boundary relief"]
    E --> C["Soft clamp, then × Strength (metres)"]
    C --> Bio["Biome color, roughness, metallic"]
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

## 2. Twisted edges

Pure Voronoi cells have perfectly straight edges. To bend them, the point used
for the plate lookup is nudged sideways by a smooth noise field (a *domain
warp*) before the lookup. The real geometry never moves; only the question
"which plate am I on?" changes, so plate edges meander.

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
wide these belts are, and **Mountain Height** and **Rift Depth** scale them.
Boundary features are then scaled by plain **OpenSimplex fBm** (the
**Mountain Noise** panel): smooth octaves summed, with no ridging or folding.
It only varies how tall or deep a belt is from place to place. The sharp ridges
and gullies all come from the erosion filter in the next step, which carves
them into this smooth relief, so the two never stack two kinds of ridges.
**Contrast** (0 to 5, 4 by default) sets how much of a belt's height the noise
decides. At 0, the lowest spots keep a quarter of the uplift, so a belt is one
long plateau. The higher it is, the more the belt breaks up into separate peaks
with low passes between them. The average height stays the same above 1, and the
passes level off at the belt's foot instead of turning into pits. Saves made
before the setting existed load at 0.

## 5. Erosion: gullies without simulation

Real mountains are cut by branching gullies separated by sharp ridges. Water
simulation would make them, but it is slow and needs the whole map at once,
while this terrain is evaluated one point at a time. So the gullies come from
an *erosion filter* (after runevision's "fast and gorgeous erosion filter"):
noise that only needs the height and slope at the point.

- **Stripes running downhill.** Space is split into cells, each with a random
  pivot. Around each pivot, wave stripes run straight down the local slope,
  and neighboring cells' stripes are blended. Crests become ridges, troughs
  become gullies. The blend is renormalized so gullies keep their depth where
  neighboring cells disagree.
- **Fading keeps it clean.** Where the ground is flat (peaks, valley floors,
  and each octave's own ridge crests and gully floors), stripes fade toward a
  target instead: up at peaks, down at valley floors. Finer octaves therefore
  don't scribble over existing ridges and gully floors, peaks stay sharp, and
  valleys stay V-shaped. The fade builds up over the whole side of a gully. If
  it's over too soon, finer gullies cut right through the ridges and the
  branching is lost.
- **Octaves that branch.** Each octave repeats this at half the size. The
  slope that steers the next octave includes the sides of the gullies just
  made, so finer gullies leave their parents at an angle, like tributaries.
  That steering slope uses a constant steepness, which keeps the branches
  straight instead of curling along their parents.
- **A smooth base.** The filter follows the slope of the relief under it, so
  that relief has to be broad and clean. Its own small bumps would only send
  gullies in all directions. The detail is the filter's job.
- **Only what the mesh can hold.** An octave fades out once its gullies are less
  than 5 triangles across, and is gone at 2.5. From far away only the widest
  gullies are left, with smooth sides, where they would turn into random lumps.

Gully depth follows the local boundary relief, so mountains, arcs and rift
walls are carved while plate interiors stay smooth. **Strength** sets the depth,
**Detail** how much finer octaves may cut into coarser ones, and **Gully Weight**
how deep gullies are next to the peaks and valleys they connect. **Ridge** and
**Crease Rounding** set how wide the smooth band along ridge crests and gully
floors is.

The filter also keeps a **ridge map**: 1 on ridges, −1 in the creases where water
would run. The creases branch like rivers, and get their own color (see
[Surface](#8-surface-biomes-and-finish)).

The filter needs the slope, so it differentiates the relief. That only works
if the underlying noise is continuous. The mountain ridge noise is OpenSimplex,
but not the `noise` crate's: that version adds up only the corners of the
lattice cell containing the point. Its kernel also reaches lattice points in
neighboring cells, so values jump at cell boundaries, and differentiating turns
the jumps into abrupt gully turns. Moksha's own OpenSimplex sums all 26 lattice
points the kernel can reach, so it's continuous everywhere.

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

### Mountain defaults

The mountains are smooth and stand in 300 m cells, and the erosion filter cuts
them: gullies about 130 m apart that branch down to 4 m, a few on each side of a
mountain. For rock to show, the mountains themselves have to be steep. With
broad, low ones, the gullies only look like scratches. Measured on the default
planet (`relief` tests in `planet.rs`; slopes on a 40 m baseline inside belts):

| | Default |
|---|---|
| Mountain noise | plain fBm, 300 m, 3 octaves, persistence 0.2, contrast 4 |
| Boundary Size, Mountain Height | 0.16, 0.5 |
| Erosion strength, gully size, octaves | 0.45, 130 m, 6 |
| Gully Weight, Ridge / Crease Rounding | 0.5, 0.1 / 0 |
| Ridge slope, median / 90th percentile | 12° / 28° |
| Ridges per km across a belt | 5.2 |
| Highest 1 % of land | above 82 % of Strength |
| Lowland ground steeper than 35° | 0.5 % |

The filter takes the slope from both sides of a point, and counts hollows as
valleys and crests as peaks, wherever they are. That keeps crests sharp and
clean, and lets snow follow them.

Mountain Height is well below 1 because the height limit of the next step
flattens what comes close to it, and peaks turned into plateaus. The lowlands
barely change: erosion and ridges only act inside the boundary belts, so plains,
coasts and plate interiors stay walkable.

To see what a setting does without starting the game, draw the mountains from
above (`VIEWS` takes pairs of metres per pixel and per triangle):

```sh
OUT=/tmp TERRAIN='{"tectonics":{"erosion":{"strength":0.8}}}' VIEWS='4,4 14,82' \
  cargo test --release draw_relief -- --ignored
```

## 7. Height to metres

The combined height passes through a soft clamp (`tanh`). Stacked features can
approach the limit but never shear off at it. The clamped height is then
multiplied by **Strength**, the planet's maximum relief in metres. Mountain
Height and Rift Depth are fractions of that range, so one slider rescales the
whole planet without changing its shape.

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
- **Narrow, modest mountain belts** and **shallow trenches.**
- **Boundary Size 0.04, Edge Twist 0.54, Tilt 0.75.**
- **Biomes** stay at the defaults, which go by [climate](climate.md).

Only the *shape* is Earth's, not the scale. The planet is Earth at 1:100,
63.71 km in radius, where Everest would stand 88 m tall and the Mariana Trench
would be 110 m deep. One unit of height is about 1.1 km of Earth relief, so true
scale is a Strength of about 110 m, too flat to explore.

The default Strength of **1.27 km** (0.02 of the radius) exaggerates relief
about 12×. Exaggeration steepens every slope by the same factor, which is what
makes terrain look wrong. Measured land slopes with the default terrain, on a
30 m baseline (these were measured on the planet at 1:1000, on a 3 m baseline;
the land has grown with the planet since, the same in every direction, so
they hold ten times wider):

| Strength | Exaggeration | Median | 90th percentile | 99th percentile | Steeper than 35° |
|---|---|---|---|---|---|
| 320 m | 3× | 1.1° | 9° | 23° | 0.2% |
| 640 m | 6× | 2.1° | 18° | 40° | 2% |
| 960 m | 9× | 3.2° | 26° | 51° | 5% |
| **1.27 km** | **12×** | **4.2°** | **33°** | **59°** | **9%** |
| 1.6 km | 15× | 5.3° | 39° | 64° | 13% |

At 1.27 km, plains stay walkable (90 % of lowland ground is flatter than 8°), and
the steep ground is the sides of the mountains.

## 8. Surface: biomes and finish

The ground is made of thirteen **biomes**. Each has a color, a roughness and a
metallic value, all stored per vertex.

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
snow on top. A ridge counts as higher than it is and a gully as lower: wind packs snow along
the ridges and it slides off into the gullies. Snow also lies on beaches.

The steepness is that of the triangles you see. The erosion filter knows the
slope of the relief it starts from, but not of what it makes: its octaves cut
into each other, and estimating that from the filter's own gradients found fewer
than half of the cliffs. Coarse triangles cut corners, so from afar a cliff
counts as one at a lower angle (about 23° for 52 m triangles). That way the
share of cliff stays about the same at any distance.

The seabed fades linearly with depth.

**Borders wander.** If they followed elevation and climate alone, they would be
level lines around every mountain and smooth curves in between. OpenSimplex
noise, in patches from 300 m to 10 m, changes the temperature and rain that the
ground goes by, moves the borders that go by elevation up and down by a share of
it, and shifts the angle at which cliffs begin (**Wander**). The waterline stays
where it is.

**Drainage** lays sand and gravel along the creases of the ridge map, up to the
snow line, as pale branching lines. Triangles above 3 m get wider lines, and by about
25 m they have faded out: thinner than a triangle, they would break into dots.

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

Around the poles it's frozen (see [Climate](climate.md#sea-ice)): white and rough,
and flat, with an edge that wanders like the biomes' borders.

## Realistic defaults

The defaults are derived from the planet's real scale rather than tuned by eye:
a 63.7 km radius, 1.27 km of relief, and triangles from 25 cm underfoot to 520 m
from orbit. Everything is metric and 1:1 locally, so real-world
measurements apply directly. The tests in `realistic_defaults` check each
target below.

### What each layer is for

Each layer covers the range of scales the layer above it can't:

| Layer | Scales | Carries |
|---|---|---|
| Land mesh | 6 km → 10 cm | Plates, mountains, erosion gullies |
| Albedo texture | 240 m → 5 m | Patchy soil and vegetation (640 m tile, 5 m texels) |
| Land normal map | 10 m → 4 cm | Clods, stones, ruts the mesh can't hold |
| Land roughness | < 4 cm | Grain, grass blades: matte |
| Water mesh | 6 km → 10 cm | The sea's curvature and swell |
| Water normal map | 12.5 m → 5 cm | Wind waves and ripples |
| Water roughness | < 5 cm and distant waves | Sun glitter spread |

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

### Roughness and metallic

The shader's GGX uses α = roughness². Roughness stands for the slopes too fine
for the normal map, so for water α ≈ √(unresolved mean-square slope).
That is √(0.0286 · 2.3/10.3) = 0.08, so roughness 0.28 up close. About 500 m
away, where only four octaves survive the distance fade, it rises to 0.36.
So about **0.3** is the physical value. The default is much sharper,
**0.06**: this scene's sky is the dark Milky Way, and at 0.3 the sun glint
spreads so wide it looks dim. The highlight's peak scales with 1/roughness⁴,
so 0.06 makes a small, very bright glint.

Natural ground is a rough dielectric: **metallic is 0 everywhere**, since
metallic tints reflections by the albedo and removes diffuse light, which reads
as plastic or metal. Roughness values follow calibrated scan libraries:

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

**The swell is 48 m by default**: 730 m cells over 4 octaves (lacunarity
2.75), big enough to read from orbit. Wind waves (8–20 m) are far finer than
the water triangles anywhere but nearby, so the normal map carries those instead. The water
roughness is 0.06, for a bright sun glint.

#### Shore mask

When the planet was 1:1000 the default sea was shallow, a median of about
51 m under ±128 m of relief, so a 48 m swell was nearly as tall as the sea was
deep. (The sea has grown with the planet since; the swell hasn't.) Unmasked, its crests rose
through low land as patches of water, and its troughs bared the seabed. The
water sampler reads the land height under every water vertex and masks the
waves by ocean depth:

- **On land**, the water stays at sea level, hidden under the ground.
- **Toward the coast** the waves fade (a smoothstep over the first **13 m**
  of depth), so the coastline stays where the land meets sea level.
- **Troughs** sink at most 80 % of the depth, so the seabed stays covered.

Most of the ocean is deeper than 13 m and gets the full swell. The mask
costs a land lookup per water vertex: a water patch takes about 180 µs to
build instead of 13 µs, on the workers. It's skipped when the swell
strength is 0, and a land change rebuilds the water too while it's on.

#### Lakes

Waves need open water to build up, so lakes lie flat at sea level and keep only
10% of the fine ripples. A lake is water with no way out to the sea, and no single
point on the globe can tell. So the water sampler makes a coarse map first:

1. Lay a grid of points over the globe, about 160 m apart, and mark those below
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
- **Biome contrast** (0.35) and the **albedo texture size** (128 px, 640 m
  tile).
- **Where the beach ends** (4 %), where rock replaces tundra (20 %), and how much
  colder peaks are (45 °C).
- **The mountain targets**: ridge slopes of about 10° and up at 40 m, ridge
  spacing of 200–300 m, and the ridge and erosion settings that reach them.
- **Seabed depth stop** (−25 %): the best linear stand-in for exponential
  absorption between 3 m and fully dark.

The land normal map is on by default. It only costs anything near the ground:
from orbit every octave is finer than a pixel and is skipped.

## Noise controls

Every noise layer uses the same five controls:

| Control | Meaning |
|---|---|
| **Seed** | Which random pattern |
| **Size** | Feature scale, shown as a real distance (centimetres up to planet scale) |
| **Details** | Number of octaves (layers of finer detail) |
| **Persistence** | How strong each finer octave is relative to the last |
| **Lacunarity** | How much finer each octave is than the last |

## Plate debug view

**Plates**, in the World Builder's ground view (its bottom bar), replaces biome colors with the
plate structure:

- Green: continental plates.
- Blue: oceanic plates.
- White: converging boundaries.
- Teal: diverging boundaries.
- Red: sliding boundaries.

It shows the tectonic layout directly, without terrain shading in the way.
