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
**Boundary Noise** panel): smooth octaves summed, with no ridging or folding.
It only varies how tall or deep a belt is from place to place. The sharp ridges
and gullies all come from the erosion filter in the next step, which carves
them into this smooth relief, so the two never stack two kinds of ridges.
**Ridge Contrast** sets how much of a belt's height the noise decides. At 0, the
lowest spots keep a quarter of the uplift. At 1 (the default), they drop almost
to the belt's foot. Saves made before the setting existed load at 0, so their
terrain doesn't change. It has no slider yet.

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
- **Octaves that branch.** Each octave repeats this at half the size. The
  slope that steers the next octave includes the sides of the gullies just
  made, so finer gullies leave their parents at an angle, like tributaries.
  That steering slope uses a constant steepness, which keeps the branches
  straight instead of curling along their parents.
- **Fading keeps it clean.** Where the ground is flat (peaks, valley floors,
  and each octave's own ridge crests and gully floors), stripes fade toward a
  target instead: up at peaks, down at valley floors. Finer octaves therefore
  don't scribble over existing ridges and gully floors, peaks stay sharp, and
  valleys stay V-shaped.

Gully depth follows the local boundary relief, so mountains, arcs and rift
walls are carved while plate interiors stay smooth. **Strength** sets the depth,
**Detail** how much finer octaves may cut into coarser ones, and **Ridge** and
**Crease Rounding** how wide the smooth band along ridge crests and gully floors
is.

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

With 100 m of relief, a mountain belt about 2 km wide can only look like a
gentle swell, whatever its texture: 100 m over 1 km is about 6°. Mountains have
to come from short horizontal scales. The defaults put ridge crests every
300–500 m and carve gullies from about 210 m down to 26 m between them, all
from the erosion filter over 520 m OpenSimplex fBm cells. Measured
on the default planet (`relief` tests in `planet.rs`; slopes on a 60 m and a
200 m baseline inside belts, and ridges as crests of a 60 m-smoothed profile
with at least 8 m of prominence on both sides):

| | Before | Now |
|---|---|---|
| Boundary noise | ridged, 2.4 km cells, persistence 0.55, contrast 0 | plain fBm, **520 m**, **0.5**, **1** |
| Mountain Height | 0.8 | **1.0** |
| Erosion strength, gully size | 0.35, 260 m | **0.6**, **210 m** |
| Ridge / Crease Rounding | 0.2 / 0.3 | **0.1 / 0.25** (knife-edge spurs) |
| Ridge slope, median / 90th percentile | 7° / 20° | **10° / 27°** |
| Range slope, median / 90th percentile | 3° / 10° | **4° / 12°** |
| Ridges per km across a belt | 4.3 | **5.6** |
| Highest 1 % of land | 76 % of Strength | **91 %** |
| Lowland ground steeper than 35° | 0.1 % | **0.2 %** |

The lowlands barely change: erosion and ridges only act inside the boundary
belts, so plains, coasts and plate interiors stay walkable. Other seeds give
the same picture (ridge slope medians of 11–13°).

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
- **Biome stops** stay at the defaults, which are placed by land area instead
  (see [Realistic defaults](#realistic-defaults)).

Only the *shape* is Earth's, not the scale. Shrunk to a 10 km radius, Everest
would stand 14 m tall and the Mariana Trench would be 17 m deep. One unit of
height is about 11 km of Earth relief, so true scale is a Strength of about
17 m, too flat to explore.

The default Strength of **100 m** exaggerates relief about 6×. Exaggeration
steepens every slope by the same factor, which is what makes terrain look
wrong. Measured land slopes (5 m baseline) with the default terrain:

| Strength | Exaggeration | Median | 90th percentile | 99th percentile | Steeper than 35° |
|---|---|---|---|---|---|
| 17 m | 1× (Earth) | 0.2° | 7° | 23° | 0.2% |
| 50 m | 3× | 0.7° | 21° | 51° | 4% |
| **100 m** | **6×** | **1.3°** | **37°** | **68°** | **11%** |
| 200 m | 12× | 2.7° | 56° | 79° | 19% |

At 100 m, plains stay flat (lowland ground steeper than 35° is 0.2 %), and the
steep ground is the mountain ranges' ridges and gully walls, which take about
29 % of the land. The softer terrain before the mountain tuning measured
1.2° / 21° / 51° / 4 % at 100 m. Past about 200 m, steep ground is everywhere
and the planet looks like a crumpled asteroid.

## 8. Surface: biomes and finish

Color comes from six biome stops (deep ocean, underwater, shoreline, green,
highland, snow), each placed at a percentage of Strength. Each stop also has
its own **roughness** and **metallic** values, so any band can have its own
finish. A contrast control sharpens or softens each transition. All of this
is stored per vertex.

On land, a stop marks where its band begins. Each band holds its color up to
4 % of Strength below the next stop, then blends into it over those 4 %, so
green stays green all the way up to the rock line. Underwater stops fade
linearly with depth instead. Saves made before this setting existed blend
linearly across the whole gap between stops, as before. The blend width has no
slider yet.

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

## Realistic defaults

The defaults are derived from the planet's real scale rather than tuned by eye:
a 10 km radius, 100 m of relief, terrain triangles down to about 5 m, and water
triangles of about 41 m. Everything is metric and 1:1 locally, so real-world
measurements apply directly. The tests in `realistic_defaults` check each
target below.

### What each layer is for

Each layer covers the range of scales the layer above it can't:

| Layer | Scales | Carries |
|---|---|---|
| Land mesh | 10 km → 5 m | Plates, mountains, erosion gullies |
| Albedo texture | 375 m → 8 m | Patchy soil and vegetation (1 km tile, 8 m texels) |
| Land normal map | 10 m → 4 cm | Clods, stones, ruts the mesh can't hold |
| Land roughness | < 4 cm | Grain, grass blades: matte |
| Water mesh | 10 km → 41 m | The sea's curvature (no waves: see below) |
| Water normal map | 12.5 m → 5 cm | Wind waves and ripples |
| Water roughness | < 5 cm and distant waves | Sun glitter spread |

A normal map that starts at kilometre scale re-shades relief the mesh already
has. The old 1.5 km land bump added fake 300 m hills of shading, which is why
heavy bumps looked wrong. The land normal map now starts at twice the finest
triangle.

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
| Lowland | 8 % | grass and forest: 0.031, 0.106, 0.022 | 0.9 |
| Highland | 66 % | granite and basalt: 0.22, 0.20, 0.18 | 0.8 |
| Snow | 86 % | settled snow: 0.73 | 0.5 |

Palette colors are these albedos divided by the albedo texture's average
(0.733 linear at Lighten/Darken 0.3), so the rendered ground lands on the
measured value. That 0.3 gives ±8 % patchiness, inside the 5–15 % seen in
satellite imagery of fields and scrub. The shallow shelf is sand, only
darkened. Two-way pure-water absorption through 3 m (about 0.34/m of red,
0.056/m of green and 0.012/m of blue) would make it turquoise, but seen
through the 0.9-alpha water that made the coasts glow, so it stays sandy. The
deep seabed is the water's own color, so the 10 % of it the water lets through
is invisible.

The green is a vivid but natural grass-and-forest mix: about 0.08 luminance,
with green three times red, like healthy vegetation.

The land stops are placed by **land area** on the default planet rather than
by Earth's altitudes. Scaling Earth's treeline and snowline to these peaks put
rock and snow on a third of the land, so the planet read as grey. With each
band holding until just below the next stop, the default planet's land
divides into:

| Band | Shows from | Share of land |
|---|---|---|
| Shore (sand) | sea level | 20 % |
| Green | 6 % | 74 % |
| Rock | 64 % | 3.5 % |
| Snow | 84 % | 1.9 % |

Green and sand cover about 94 % of the land. Rock is a narrow ring on the
upper mountain slopes just below the snow, and snow caps only the highest
peaks. A test pins these shares.

### Water color and waves

Open-ocean water sends back about 2–3 % of blue light, about 1 % of green
and almost no red, and real seas get most of their brightness from the
reflected sky. This sky is dark, so the default is a little brighter than
measured: sRGB **[24, 52, 72]**, linear about (0.006, 0.030, 0.062), a dark
blue. The old color had a 48 % blue albedo, like a lit swimming pool.

**The swell is 75 m by default**: 1.1 km cells over 4 octaves (lacunarity
2.75), big enough to read from orbit. Wind waves (8–20 m) are far finer than
the 41 m water triangles, so the normal map carries those instead. The water
roughness is 0.06, for a bright sun glint.

#### Shore mask

The default sea is shallow, a median of about 40 m under ±100 m of relief,
so a 75 m swell is taller than the sea is deep. Unmasked, its crests rose
through low land as patches of water, and its troughs bared the seabed. The
water sampler reads the land height under every water vertex and masks the
waves by ocean depth:

- **On land**, the water stays at sea level, hidden under the ground.
- **Toward the coast** the waves fade (a smoothstep over the first **20 m**
  of depth), so the coastline stays where the land meets sea level.
- **Troughs** sink at most 80 % of the depth, so the seabed stays covered.

Most of the ocean is deeper than 20 m and gets the full swell. The mask
costs a land lookup per water vertex: a water patch takes about 180 µs to
build instead of 13 µs, on the workers. It's skipped when the swell
strength is 0, and a land change rebuilds the water too while it's on.

### Not derived analytically

These remain judgement calls:

- **Wind speed** (5 m/s) sets the whole water normal map and roughness.
- **Water alpha** (0.9) stands in for depth-dependent transparency, which a
  single alpha can't represent. It also dims the reflection, which real
  water doesn't.
- **Biome contrast** (0.35) and the **albedo texture size** (128 px, 1 km
  tile).
- **Band shares**: sand on a fifth of the land, rock about 3 % and snow about
  2 %, and the 4 % band blend, follow the requested look rather than Earth.
- **The mountain targets**: ridge slopes of about 10° and up at 60 m, ridge
  spacing of 300–500 m, and the ridge and erosion settings that reach them.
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

**Show Plates** in the World Builder replaces biome colors with the plate
structure:

- Green: continental plates.
- Blue: oceanic plates.
- White: converging boundaries.
- Teal: diverging boundaries.
- Red: sliding boundaries.

It shows the tectonic layout directly, without terrain shading in the way.
