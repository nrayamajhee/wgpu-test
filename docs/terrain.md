# Terrain Generation

This is how land is made up. It can also be the [Real Earth](real-earth.md)'s.

The entire planet comes from one stateless evaluator
([`TerrainSampler`](api/wgpu_test/world/planet/struct.TerrainSampler.html)):
give it a direction from the planet's center and it returns ground height,
color, and surface finish. Having no stored heightmap or mesh dependency drives
the whole architecture:

- **Preview and game agree:** both [`PlanetPreview`](api/wgpu_test/world/planet/struct.PlanetPreview.html)
  and gameplay call the same function at different resolutions.
- **Independent patches:** the quadtree builds any patch at any detail level
  without consulting neighbors (see [Planet LOD](planet-lod.md)).
- **Deterministic worlds:** saving a planet stores only a few kilobytes of
  [`PlanetParams`](api/wgpu_test/world/planet/struct.PlanetParams.html).

Landforms grow from plate tectonics rather than plain noise, so mountain belts,
trenches, and coastlines follow coherent geology.

```mermaid
flowchart TD
    D["Direction on the sphere"] --> W["Plate twist (2-oct SuperSimplex warp)"]
    D --> Cli["Climate (temperature & rain)"]
    W --> P["Plates (Voronoi weights & crust type)"]
    P --> T["Plate base + Tilt"]
    P --> B["Boundaries (uplift, rift, shoulder, transform)"]
    P --> OF["Ocean floor: ridge swell & crack + 3-oct billow hills"]
    B --> RW["Ridge warp (2-oct SuperSimplex)"]
    RW --> M["Mountains: 8-oct weighted ridged + 6-oct fBm roughness + Contrast"]
    RW --> CYN["Rifts & trenches: depth from distance to the boundary + Terraces, gorge, roughness"]
    M --> H["Sum height + Transform scarp"]
    CYN --> H
    OF --> H
    T --> H
    H --> SC["Soft clamp, then × Strength (metres)"]
    SC --> GR["Optional airfield grading (cut & fill)"]
    GR --> Bio["Biomes, cliffs, snowline & drainage"]
    Cli --> Bio
    Bio --> GPU["GPU procedural bump (10 m → 8 cm) & albedo noise"]
```

![Four-stage terrain layer composition](diagrams/terrain-composition-stack.svg)

## 1. Plates

Plate centers begin on an evenly spaced Fibonacci sphere, then receive per-point
jitter and a global random rotation so no seed produces visible patterns or
fixed poles. Each plate gets two properties:

- **Spin axis (Euler pole):** surface velocity comes from rotation around this
  axis, varying smoothly across the plate just like real tectonics.
- **Crust type (continental or oceanic):** continental plates start above sea
  level and oceanic plates well below. A seeded shuffle assigns land so raising
  **Land Ratio** only converts additional plates without reshuffling existing
  ones.

**Plate Count** in [`TectonicParams`](api/wgpu_test/world/planet/struct.TectonicParams.html)
ranges from 4 to 64 (default 32; detailed Earth models count ~52 including
minor plates). Plates average ~40 km across at 32 and ~28 km at 64. Every
height query scans all plates, so more plates cost more CPU time.

## 2. Twisted edges

Pure Voronoi cells have straight borders. Before finding nearby plates, a smooth
two-octave SuperSimplex *domain warp* nudges the lookup point sideways in the
surface tangent plane. Real geometry never moves—only plate assignment bends so
edges meander naturally.

**Edge Twist** controls warp distance. Bend width scales with average plate
spacing so a given twist reads identically with 8 plates or 40.

![Tectonic plates untwisted vs twisted](diagrams/terrain-plates-twist.svg)

## 3. Soft plate membership

A point blends smoothly across nearby plates using distance-falloff weights that
sum to one. Seamless height blending avoids sharp steps for both lighting and
physics colliders.

## 4. Boundaries: relative motion decides the landform

At each plate edge, relative velocities classify motion as **converging**
(colliding), **diverging** (separating), or **sliding** (transform). Crust types
determine the resulting landform:

| Plate pair | Converging | Diverging | Sliding |
|---|---|---|---|
| **Land / land** | Wide mountain belt (Himalayas) | Rift valley with raised shoulders | Fault scarp texture |
| **Land / ocean** | Offshore trench + inland volcanic arc (Andes) | Quiet margin | Fault scarp texture |
| **Ocean / ocean** | Trench + volcanic island arc on overriding plate | [Mid-ocean ridge](#the-ocean-floor): wide swell with a crack along its crest | Nothing but the hills of the ocean floor |

Each belt follows a smooth cross-section scaled by **Boundary Size** (0.16),
**Mountain Height** (0.25), and **Rift Depth** (0.6; see
[Earth-like proportions](#earth-like-proportions)), then modulated by the next
stage's noise (**Mountains & Rifts** panel).

**Contrast** (0–5, default 1.7) sets how strongly noise breaks up a belt. At 0,
lows keep 25 % uplift as long plateaus; higher values carve peaks with passes
floored at the belt's foot (constant mean above 1).

![Tectonic boundaries and plate tilt](diagrams/tectonic-boundaries.svg)

## 5. Mountains and rifts

Mountains form sharp branching ridges over smooth valleys. Noise shapes them,
evaluated per point in
[`Ridges`](api/wgpu_test/world/planet/struct.Ridges.html) using continuous
OpenSimplex (summing all 26 kernel-reachable lattice points to avoid
cell-boundary steps). Rifts and trenches are the other way round: the plate
boundary shapes them and noise adds only detail
([below](#rifts-and-trenches)).

| Component | Default / Formula | Role |
|---|---|---|
| **Ridged multifractal** | `(1 − |n|)²` per octave (Musgrave) | Zero-lines form crests; each octave weights by the prior one so fine ridges branch along crests over smooth valleys. |
| **Roughness** | 0.8 (fBm from 1/3 ridge spacing down) | Breaks overly clean slopes and crests like rockfall and weathering, and makes rift walls ragged. |
| **Sharpness** | 0.8 (`√(n² + k²) − k`) | Softens `|n|`: 1 = knife edges, 0 = rounded hills. |
| **Warp** | 0.5 (shared low-frequency warp) | Shifts lookups up to ~1 ridge spacing (at Warp 1) so ridges curve and fork and rifts wind. |
| **Size / Details / Persistence** | ~860 m (863 m) / 8 octaves (~7 m) / 0.5 | Largest ridge spacing, finest octave scale, and octave decay. |
| **Mesh-aware octave fade** | Fades < 4 vertices/cell, gone at 1.5 | Blends sub-mesh octaves to their mean so coarse patches don't jump on split or lump up from afar. |
| **Percentile normalization** | 5th–95th pct over 1,500 samples → 0..1 | Keeps **Contrast** consistent regardless of sharpness or octave count. |

Mountains and rifts also emit a **ridge map** (+1 on crests, −1 on the floor of
a gorge or trench, 0 elsewhere) that packs snow on crests and sand in canyons (see
[Surface](#8-surface-biomes-and-finish)).

![Tier-2 noise layers comparison](diagrams/terrain-noise-layers.svg)

### Rifts and trenches

A rift's depth depends on the distance to the plate boundary, so it's one valley
along the boundary that reaches its full depth everywhere along the middle:
**Rift Depth** times how fast the plates part.

![Cross-sections of a rift on land and an ocean trench](diagrams/terrain-rift-profile.svg)

| Part | Default | What it does |
|---|---|---|
| **Valley** | ±4.6 km (45 % of Boundary Size) | Smooth fall from the rim to 70 % of the depth. |
| **Ledges** | **Rift Terraces** 4 (0 = smooth) | Splits each wall into steep faults and gentle treads. They follow the valley's own depth, so they run along it for kilometres like real fault blocks. Treads sit half above and half below the smooth slope, so more of them never make a rift shallower. |
| **Gorge** | ±160 m, the last 30 % of the depth | Winding canyon down the middle, with a sandy floor. |
| **Trench** | ±4.7 km, 1.35 × Rift Depth | Smooth, narrow V where ocean floor goes under, on the side of the plate that sinks. No ledges. |

Noise does three things: **Warp** bends the middle by up to a ridge spacing, a
slow noise makes the valley up to 20 % deeper or shallower along its length, and
**Roughness** shifts walls and gorge from side to side.

Where rifts meet, the deeper one wins with a smooth transition, so junctions are
no pits. From afar, details narrower than a few mesh triangles give way: the
gorge gets wider and shallower, and ledges turn into the slope they follow.

Most rifts on land lie below sea level, because tilt already sinks the plates
there (see [Tilt](#6-tilt-coastlines-inside-plates)). For dry rift valleys, lower
both **Tilt** and Rift Depth (to about 0.1).

### The ocean floor

Away from coasts and trenches, two more shapes make up the ocean floor
([`SeaFloor`](api/wgpu_test/world/planet/struct.SeaFloor.html)):

![Cross-sections of a mid-ocean ridge](diagrams/terrain-ocean-ridge.svg)

| Part | Default | What it does |
|---|---|---|
| **Ridge** | Up to 30 km to each side, ~60 m high | Smooth swell where ocean plates part. New floor is hot and high, then cools and sinks, so height falls with the square root of the distance: fast at first, then ever more slowly, with no edge where it ends. **Mountain Height** sets how high it is, and levels off so that no ridge reaches the surface. |
| **Crack** | ±460 m, 0.22 × Rift Depth | Narrow valley along the crest, with raised lips. |
| **Hills** | **Ocean Hills**: Size ~1.7 km, Height 0.2 (0 = none) | Three octaves of billow noise (`|n|`: round tops, narrow creases), stretched 3.5 times along the nearest ridge, as real floor cracks along the ridge where it forms. About 30 m high beside a ridge, a third of that far away. |

A ridge follows only a quarter of the plates' **Edge Twist**: something this wide
would turn every small bend into a loop. Where the nearest ridge changes, hills of
both directions blend by height, because turning one direction into the other would
make swirls. Hills fade out in shallow water, so they never make islands or move
a coast.

From afar, the crack gets wider and shallower like the gorge of a rift, and hills
smaller than a few mesh triangles are left out.

### Mountain defaults

Because peaks stand only ~300 m tall (see [Height to metres](#7-height-to-metres)),
ridges sit ~300 m apart (branching to ~7 m) so slopes stay dramatic while
lowlands remain walkable (< 1 % of lowland ground steeper than 35°):

| Metric / Setting | Default |
|---|---|
| Mountain noise | Ridged, ~860 m (863 m), 8 octaves, persistence 0.5, contrast 1.7 |
| Sharpness, Roughness, Warp, Rift Terraces | 0.8, 0.8, 0.5, 4 |
| Boundary Size, Mountain Height, Rift Depth | 0.16, 0.25, 0.6 |
| Ocean Hills: Size, Height | ~1.7 km, 0.2 |
| Ridge slope (~38 m baseline), median / 90th pct | 12° / 31° |
| Mountain slope (~3 m baseline), median / 90th pct | 20° / 40° |
| Ridges per km across a belt | 3.2 |
| Highest 1 % of land | Above 64 % of Strength (205 m) |

**Mountain Height** stays at 0.25 so peaks don't flatten into plateaus against
the soft clamp.

## 6. Tilt: coastlines inside plates

Flat plates would force every coastline onto a plate boundary. Instead, each
plate slopes smoothly toward or away from every edge based on what happens
there:

| Plate side | Colliding edge | Sliding edge | Separating edge |
|---|---|---|---|
| **Land next to land** | Rises | Slight dip | Sinks into a rift sea |
| **Land next to ocean** | Rises | Sinks to a shelf | Sinks to a shelf |
| **Ocean next to land** | Deepens | Rises to a shelf | Rises to a shelf |
| **Ocean next to ocean** | Deepens | Flat | Rises toward the ridge |

Edge offsets blend by proximity across each plate, producing mountains on active
margins and drowned coastlines across quiet interiors. **Tilt** scales the
effect (0 leaves plates flat).

## 7. Height to metres

Combined height passes through a soft clamp (`tanh`) so stacked features never
shear off, then multiplies by **Strength** (maximum relief in metres, spanning
**100 m to 2 km**). Because Mountain Height and Rift Depth are fractions of
Strength, one slider rescales planet relief without altering shape.

### Airfield grading

When an [airfield](airfield.md) is placed, a
[`Grading`](api/wgpu_test/world/planet/grading/struct.Grading.html) override is
attached to the terrain sampler. Inside the rounded runway, taxiway, and
hangar-apron plots (joined with filleted inner corners so slopes never crease)
plus a 12 m level shoulder, natural terrain is cut or filled flush with the
airfield—tangent-plane flat around the hangar and planet-curved along the
runway. Beyond the shoulder, the grade eases smoothly from 0 % up to 20 % over
24 m, then steepens progressively out to at most 300 m and rounds into natural
ground in an S-curve, so cars can drive off cleanly without carving into
distant mountains. Coarser LOD meshes extend the flat margin by one triangle
width so distant triangles never poke up through the pavement.

### Earth-like proportions

| Feature | Earth real | At 1:100 | Default planet |
|---|---|---|---|
| Highest peak (Everest) | 8.85 km | 88 m | ~290 m |
| Deepest trench (Challenger Deep) | 10.9 km | 109 m | ~290 m |
| Mean ocean depth | 3.7 km | 37 m | ~120 m |

Default **Strength** of **319 m** (0.005 R) exaggerates relief ~3× at 1:100
while keeping lowlands gently sloped (median 0.5°, 90th pct 4°) and mountains
steep (median 20°). Trenches go about as deep as peaks go high (Rift Depth 0.6
reaches ~0.91 of Strength, Mountain Height 0.25 ~0.92), and only the top 1 % of
land exceeds 64 % of Strength.

### Earth-like settings

Default settings (32 plates, 50 % continental, wide belts) favor a varied,
explorable world. An Earth-like tuning instead fits Earth's bimodal
*hypsometric curve* (low continents, deep ocean floors, thin peak/trench tails):

| Parameter | Earth-like fit | Rationale |
|---|---|---|
| **Plate Count** | 16 | Matches Earth's ~15 major and minor plates. |
| **Land Ratio** | 45 % continental | Tilt drowns shelves, leaving 29 % dry land like Earth. |
| **Belts & rifts** | Mountain Height 0.5, Boundary Size 0.04, Rift Depth 0.2 | Narrow, tall mountain chains and shallower rifts. |
| **Edge Twist / Tilt** | 0.54 / 0.75 | Natural meandering margins and continental shelves. |
| **Biomes** | Default ([Climate](climate.md)) | Latitude/altitude climate bands unchanged. |

![Default planet vs Earth-like preset globes](diagrams/terrain-presets-globe.svg)

## 8. Surface: biomes and finish

Thirteen vertex **biomes** in [`Biomes`](api/wgpu_test/world/planet/struct.Biomes.html)
define color, roughness, and per-biome grass density (see [Grass](grass.md)):
**five by land shape** and **eight by [climate](climate.md)**.

![Whittaker climate biome chart and shape overrides](diagrams/biome-matrix.svg)

Each climate biome sits at a point on a temperature–rain chart, and ground
takes the nearest one (blended via **Blend** where distances tie so coarse
triangles avoid hard edges):

| Biome | °C | mm per year | Share of land |
|---|---:|---:|---:|
| Rainforest | 26 | 2,400 | 7 % |
| Savanna | 24 | 1,100 | 9 % |
| Desert | 20 | 50 | 13 % |
| Grassland | 10 | 450 | 11 % |
| Forest | 11 | 1,100 | 15 % |
| Taiga | 0 | 600 | 13 % |
| Tundra (or Highland) | −7 | 300 | 13 % |
| Snow | −19 | 150 | 20 % |

On the chart, 60 mm of rain equals 1 °C. Cold temperatures cap usable rain—300 mm
at −7 °C plus 100 mm per °C above—preventing rainforest from climbing up to the
snow line.

Shape overrides, border variation, and GPU detail layers complete the surface:

| Layer / Rule | Behavior |
|---|---|
| **Ocean Deep / Underwater / Shoreline** | Depth thresholds by % of Strength; beach ends at **Inland** (4 %); seabed fades linearly with depth. |
| **Highland** | Bare rock replacing tundra above 20 % of Strength. |
| **Cliff Face** | Above sea and >38° (no grass/snow). Uses rendered triangle slope, lowering on coarse meshes (~30° at 52 m tris) so cliff share stays constant with distance. |
| **Elevation & ridge shift** | Uphill cooling layers equatorial mountains (forest → rock → snow). Crests count higher (wind-packed snow), canyons lower (snow slides off); snow also lies on beaches. |
| **Wander** | OpenSimplex noise (~2 km to ~62 m) perturbs climate, elevation borders, and cliff angles while keeping the waterline fixed. |
| **Drainage** | Pale sand/gravel traces ridge-map creases to the snow line, widening across ~3–10 m tris so distant lines stay unbroken. |
| **Albedo noise (GPU)** | Seamless 4D-torus noise lightening and darkening patches ([Rendering](rendering.md#planet-surfaces)). |
| **Normal map (GPU)** | Procedural micro-relief below mesh scale ([Rendering](rendering.md#planet-surfaces)). |

![Surface painting mountain and coastline close-ups](diagrams/terrain-biomes-closeup.svg)

<div class="shots">
<figure><a href="screenshots/09-builder-biomes.png"><img src="screenshots/09-builder-biomes.png" alt="World Builder Biomes tab with climate and biome settings" loading="lazy"></a><figcaption>The Biomes tab, where climate and biome colors are set.</figcaption></figure>
</div>

## Water

The ocean is a second shell sampled by [`WaterSampler`](api/wgpu_test/world/planet/struct.WaterSampler.html),
with long-swell displacement and a dark open-water blue (`[24, 52, 72]` sRGB)
whose brightness comes mostly from reflected sky. Translucency (`alpha = 0.9`)
shows darkened sand on shallow shelves while deep basins match water color to
blend seamlessly.

Polar water freezes per [Climate](climate.md#sea-ice): pale blue-white, flat,
matte (roughness 0.6), with a wandering edge like biome borders.

## Realistic defaults

Defaults derive from 1:1 local metric scale—63.7 km radius, 319 m relief, and
triangles from ~25 cm underfoot to ~520 m from orbit.

### What each layer is for

Each layer handles the scale band finer than the layer above it:

| Layer | Scales | Carries |
|---|---|---|
| Land mesh | ~2.1 km → ~25 cm (~6 cm at max subdivisions) | Plates, mountains, ridges, and canyons |
| Albedo texture | 240 m → 5 m | Patchy soil and vegetation (640 m tile, 5 m texels) |
| Land normal map | 10 m → ~8 cm | Clods, stones, and ruts below mesh scale |
| Land roughness | < 8 cm | Grain and grass blades (matte) |
| Water mesh | ~2.1 km → ~25 cm (~6 cm at max subdivisions) | Ocean curvature and long swell |
| Water normal map | 12.5 m → ~10 cm | Wind waves and ripples |
| Water roughness | < 10 cm & distant waves | Sun glitter spread |

Starting the land normal map at 10 m avoids re-shading mesh relief.

### Bump slopes

Shader noise has a measured RMS slope of 0.35 per octave at unit strength. With
persistence 0.5 and lacunarity 2, every octave carries equal slope, giving
`0.35·√n / (2 − 2^(1−n))` = 0.494 across 8 octaves:

- **Land:** planetary roughness surveys measure 5–9° RMS slope at
  metre-to-centimetre baselines; strength 0.24 × 0.494 = 0.12 (~7°).
- **Water:** Cox and Munk's mean-square slope `0.003 + 0.00512·U` gives 0.0286
  for a 5 m/s breeze over a 10 km fetch (~10.3 Phillips octaves); putting
  8/10.3 of that in the 8-octave map gives RMS 0.149 → strength 0.30.

### Roughness, reflectance and metallic

Ground and water are dielectrics (`metallic = 0`) with head-on reflectance
(`F0`) of **4 %** for ground (IOR ~1.5) and **2 %** for water (IOR 1.33). Water
uses roughness **0.06** so sun glint stays bright against the dark sky.

| Band | Stop | Effective albedo | Roughness |
|---|---|---|---|
| Deep seabed | −25 % | = water color (fully absorbed) | 0.95 |
| Shallow shelf | −3 % | Darkened sand: 0.15, 0.13, 0.08 | 0.9 |
| Shore | 0 % | Quartz sand: 0.40, 0.35, 0.26 | 0.75 (damp) |
| Highland | 20 %, cold | Dark rock: 0.10, 0.09, 0.07 | 0.85 |
| Cliff face | > 38° | Dark rock: 0.07, 0.06, 0.05 | 0.85 |
| Rainforest, forest, taiga | By climate | 0.02 to 0.04 | 0.9 |
| Savanna, grassland, tundra | By climate | 0.09 to 0.1 | 0.9 |
| Desert | By climate | 0.18 | 0.9 |
| Snow | By climate | Settled snow: 0.73 | 0.5 |

Palette colors divide these satellite-scale albedos by the albedo texture mean
(0.733 linear at Lighten/Darken 0.3, ±8 % patchiness).

### Water color and waves

![Ocean swell, shore mask, and inland lake detection](diagrams/water-shore-mask.svg)

| Water mechanism | Default / Rule | Effect |
|---|---|---|
| **Long swell** | 13 m height, 7.3 km cells, 4 octaves, lacunarity 2.75 | Ocean-scale swell; 8–20 m wind waves live in the normal map. |
| **Shore fade** | Smoothstep over 100 m **Shore Fade** distance | Damps swell using smoothed-seabed distance (`depth / slope`); full swell past 5× wave strength (64 m). |
| **Depth cap** | Soft cap: troughs ≤ 45 %, crests ≤ 60 % depth | Keeps seabeds covered and caps sea-cliff wave slope smoothly via `x / (1 + (x / cap)⁴)^¼`. |
| **Inland lakes** | Flat at sea level, 10 % fine ripples | Bodies < 1 % of globe stay calm; 1-cell (~1.6 km) fade at inlets. |
| **Sea ice** | Below −8 °C mean air temperature | Flat, pale blue-white, roughness 0.6, wandering edge ([Climate](climate.md#sea-ice)). |

Every water vertex reads land height beneath it at its own LOD resolution
(sitting flat beneath land, and using terrain smoothed below 600 m for shore
distance so small seabed bumps never create water walls). Fading by shore
distance keeps the calm band narrow on both gentle beaches and steep coasts
without calming large swathes of open sea.

#### Lakes

Open-water swell cannot build inside enclosed basins, so workers build a coarse
connectivity map ([`OpenSea`](api/wgpu_test/world/planet/open_sea/struct.OpenSea.html),
~0.1 s per terrain-shape change):

```mermaid
flowchart TD
    G["Sample ~1.6 km globe grid (below sea level)"] --> J["Flood-fill neighboring wet cells"]
    J --> C{"Body covers ≥ 1% of globe?"}
    C -- "Yes" --> Sea["Sea (full swell + shore mask)"]
    C -- "No" --> Lake["Lake (flat, 10% ripples, 1-cell transition)"]
```

The default world has one ocean (58 % of the globe) and ~130 lakes (largest
0.07 %). Narrow-mouthed bays below grid spacing classify as sheltered lakes.

## Noise controls

Every noise layer shares five controls (plus **Plate Seed** on **Plate
Boundaries** for tectonic layout):

| Control | Meaning |
|---|---|
| **Random Seed** | Selects the random pattern |
| **Size** | Feature scale in real distance (centimetres to planet scale) |
| **Details** | Number of octaves (layers of finer detail) |
| **Persistence** | Strength of each finer octave relative to the previous |
| **Lacunarity** | Frequency multiplier between successive octaves |

## Plate debug view

The World Builder's bottom bar offers five Ground View modes: **Biomes**,
**Plates**, **Temperature**, **Rain**, and **Clouds**. Diagnostic views hide
the albedo texture and normal map so data colors read cleanly.

**Plates** displays the raw tectonic structure:

| Color | Meaning |
|---|---|
| **Green** | Continental plates |
| **Blue** | Oceanic plates: dark where deep, light where shallow |
| **White** | Converging boundaries |
| **Teal** | Diverging boundaries |
| **Red** | Sliding boundaries |

<div class="shots">
<figure><a href="screenshots/03-ground-view-plates.png"><img src="screenshots/03-ground-view-plates.png" alt="Globe colored by tectonic plates with a color key" loading="lazy"></a><figcaption>The Plates view: white mountain-building boundaries cross the green continent.</figcaption></figure>
</div>
