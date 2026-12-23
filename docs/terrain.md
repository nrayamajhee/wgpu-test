# Terrain Generation

The entire planet comes from one stateless evaluator ([`SurfaceSampler`](api/wgpu_test/world/planet/trait.SurfaceSampler.html),
implemented for land by [`TerrainSampler`](api/wgpu_test/world/planet/struct.TerrainSampler.html)):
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
    B --> RW["Ridge warp (2-oct SuperSimplex)"]
    RW --> M["Mountains: 8-oct weighted ridged + 5-oct fBm roughness + Contrast"]
    RW --> CYN["Rifts & trenches: 8-oct billow + Terraces"]
    M --> H["Sum height + Transform scarp"]
    CYN --> H
    T --> H
    H --> SC["Soft clamp, then × Strength (metres)"]
    SC --> Bio["Biomes, cliffs, snowline & drainage"]
    Cli --> Bio
    Bio --> GPU["GPU procedural bump (10 m → 8 cm) & albedo noise"]
```

![Four-stage terrain layer composition](diagrams/terrain-composition-stack.svg)

## 1. Plates

Plate centers begin on an evenly spaced Fibonacci sphere, then receive per-point
jitter and a global random rotation so no seed produces visible patterns or
fixed poles. Each [`Plate`](api/wgpu_test/world/planet/struct.Plate.html) gets two properties:

- **Spin axis (Euler pole):** surface velocity comes from rotation around this
  axis, varying smoothly across the plate just like real tectonics.
- **Crust type (continental or oceanic):** continental plates start above sea
  level and oceanic plates well below. A seeded shuffle assigns land so raising
  **Land Ratio** only converts additional plates without reshuffling existing
  ones.

**Plate Count** in [`TectonicParams`](api/wgpu_test/world/planet/struct.TectonicParams.html) ranges from 4 to 64 (default 32; detailed Earth models count ~52
including minor plates). Plates average ~40 km across at 32 and ~28 km at 64.
Every height query scans all plates, so more plates cost more CPU time.

## 2. Twisted edges

Pure Voronoi cells have straight borders. Before finding nearby plates, a smooth
two-octave SuperSimplex *domain warp* ([`WarpField`](api/wgpu_test/world/planet/struct.WarpField.html)) nudges the lookup point sideways in the
surface tangent plane. Real geometry never moves—only plate assignment bends so
edges meander naturally.

**Edge Twist** controls warp distance. Bend width scales with average plate
spacing so a given twist reads identically with 8 plates or 40.

![Tectonic plates untwisted vs twisted](diagrams/terrain-plates-twist.svg)

## 3. Soft plate membership

A point blends smoothly across nearby plates using distance-falloff weights that
sum to one inside a [`TectonicField`](api/wgpu_test/world/planet/struct.TectonicField.html). Seamless height blending avoids sharp steps for both lighting and
physics colliders.

## 4. Boundaries: relative motion decides the landform

At each plate edge, relative velocities classify motion as **converging**
(colliding), **diverging** (separating), or **sliding** (transform). Crust types
determine the resulting landform:

| Plate pair | Converging | Diverging | Sliding |
|---|---|---|---|
| **Land / land** | Wide mountain belt (Himalayas) | Rift valley with raised shoulders | Fault scarp texture |
| **Land / ocean** | Offshore trench + inland volcanic arc (Andes) | Quiet margin | Fault scarp texture |
| **Ocean / ocean** | Trench + volcanic island arc on overriding plate | Mid-ocean ridge with central rift | Fault scarp texture |

Each belt follows a smooth cross-section scaled by **Boundary Size** (0.16),
**Mountain Height** (0.25), and **Rift Depth** (0.6; see
[`TectonicParams`](api/wgpu_test/world/planet/struct.TectonicParams.html) and
[Earth-like proportions](#earth-like-proportions)), then modulated by the next
stage's noise (**Mountains & Rifts** panel).

**Contrast** (0–5, default 1.7) sets how strongly noise breaks up a belt. At 0,
lows keep 25 % uplift as long plateaus; higher values carve peaks with passes
floored at the belt's foot (constant mean above 1). Pre-Contrast saves load at 0.

![Tectonic boundaries and plate tilt](diagrams/tectonic-boundaries.svg)

## 5. Mountains and canyons: ridged and billow noise

Mountains form sharp branching ridges over smooth valleys, whereas rifts and
trenches form flat canyon floors with stepped walls. Both evaluate per point in
[`Ridges`](api/wgpu_test/world/planet/struct.Ridges.html) using
[`ContinuousOpenSimplex`](api/wgpu_test/world/planet/struct.ContinuousOpenSimplex.html),
which sums all 26 kernel-reachable lattice points (avoiding the cell-boundary
steps produced by corner-only approximations).

| Component | Default / Formula | Role |
|---|---|---|
| **Ridged multifractal** | `(1 − |n|)²` per octave (Musgrave) | Zero-lines form crests; each octave weights by the prior one so fine ridges branch along crests over smooth valleys. |
| **Billow & Rift Terraces** | `|n|` per octave; **Rift Terraces** 4 (0 = off) | Cuts canyons along zero-lines and steps walls into flat treads and steep drops. |
| **Roughness** | 0.8 ([`SimplexFbm`](api/wgpu_test/world/planet/struct.SimplexFbm.html) from 1/3 ridge spacing down) | Breaks overly clean slopes and crests like rockfall and weathering. |
| **Sharpness** | 0.8 (`√(n² + k²) − k`) | Softens `|n|`: 1 = knife edges, 0 = rounded hills. |
| **Warp** | 0.5 (shared low-frequency [`WarpField`](api/wgpu_test/world/planet/struct.WarpField.html)) | Shifts lookups up to ~1 ridge spacing (at Warp 1) so ridges curve and fork. |
| **Size / Details / Persistence** | ~860 m (863 m) / 8 octaves (~7 m) / 0.5 | Largest ridge spacing, finest octave scale, and octave decay. |
| **Mesh-aware octave fade** | Fades < 4 vertices/cell, gone at 1.5 | Blends sub-mesh octaves to their mean so coarse patches don't jump on split or lump up from afar. |
| **Percentile normalization** | 5th–95th pct over 1,500 samples → 0..1 | Keeps **Contrast** consistent regardless of sharpness or octave count. |

The noise also emits a **ridge map** inside [`Landform`](api/wgpu_test/world/planet/struct.Landform.html) (+1 on crests, −1 on canyon floors, 0
elsewhere) that packs snow on crests and sand in canyons (see
[Surface](#8-surface-biomes-and-finish)). Pre-noise erosion saves ignore legacy
erosion settings and upgrade old smooth-hill defaults to the current noise.

![Tier-2 noise layers comparison](diagrams/terrain-noise-layers.svg)

### Mountain defaults

Because peaks stand only ~300 m tall (see
[Height to metres](#7-height-to-metres)), ridges sit ~300 m apart (branching to
~7 m), keeping slopes as steep as 4× taller mountains. Measured on the default
planet (~38 m ridge baseline; ~3 m local baseline):

| Metric / Setting | Default |
|---|---|
| Mountain noise | Ridged, ~860 m (863 m), 8 octaves, persistence 0.5, contrast 1.7 |
| Sharpness, Roughness, Warp, Rift Terraces | 0.8, 0.8, 0.5, 4 |
| Boundary Size, Mountain Height, Rift Depth | 0.16, 0.25, 0.6 |
| Ridge slope (~38 m baseline), median / 90th pct | 12° / 31° |
| Mountain slope (~3 m baseline), median / 90th pct | 20° / 40° |
| Ridges per km across a belt | 3.2 |
| Highest 1 % of land | Above 64 % of Strength (205 m) |
| Lowland ground steeper than 35° | None |

**Mountain Height** stays at 0.25 so peaks don't flatten into plateaus against
the soft clamp (at 0.5, 1 % of the planet exceeded 75 % of Strength). Ridges
stay inside belts, keeping lowlands walkable.

A land patch builds in ~290 µs versus ~630 µs for the old erosion filter.

To inspect relief changes top-down without launching the app (`VIEWS` pairs
metres per pixel and per triangle):

```sh
OUT=/tmp TERRAIN='{"tectonics":{"sharpness":1.0,"warp":0.8}}' VIEWS='4,4 14,82' \
  cargo test --release draw_relief -- --ignored
```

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

Edge offsets blend by proximity across each [`Plate`](api/wgpu_test/world/planet/struct.Plate.html), producing mountains on active
margins and drowned coastlines across quiet interiors. **Tilt** (in [`TectonicParams`](api/wgpu_test/world/planet/struct.TectonicParams.html)) scales the
effect (0 leaves plates flat).

## 7. Height to metres

Combined height in [`TerrainSampler`](api/wgpu_test/world/planet/struct.TerrainSampler.html) passes through a soft clamp (`tanh`) so stacked features never
shear off, then multiplies by **Strength** in [`TerrainParams`](api/wgpu_test/world/planet/struct.TerrainParams.html) (maximum relief in metres). Because
Mountain Height and Rift Depth are fractions of Strength, one slider rescales
planet relief without altering shape.

**Strength** spans **100 m to 2 km** (out-of-range saves clamp in). 2 km sits
above cloud tops (1 km) and below the atmosphere top (4 km); orbit spawn sits
above whichever is higher.

### Earth-like proportions

| Feature | Earth real | At 1:100 | Default planet |
|---|---|---|---|
| Highest peak (Everest) | 8.85 km | 88 m | ~290 m |
| Deepest trench (Challenger Deep) | 10.9 km | 109 m | ~295 m |
| Mean ocean depth | 3.7 km | 37 m | ~120 m |

Defaults preserve two Earth proportions at roughly **3× relief at 1:100**:

- **Trenches outdo peaks:** Mountain Height 0.25 reaches ~0.92 of Strength while
  Rift Depth 0.6 reaches ~0.93 (verified by test). Matching Earth's 1.2:1 trench
  ratio would require Rift Depth near 1, which over-deepens continental rifts,
  so 0.6 balances both.
- **High ground stays rare:** only the top 1 % of land exceeds 64 % of Strength.

## Earth-like settings

Default [`TerrainParams`](api/wgpu_test/world/planet/struct.TerrainParams.html) (32 plates, 50 % continental, wide belts) favor a varied,
explorable world. An Earth-like preset instead fits Earth's bimodal *hypsometric
curve* (low continents under 1 km, deep 4–5 km ocean floors, thin peak/trench
tails), verified by a band-comparison test:

| Parameter | Earth-like fit | Rationale |
|---|---|---|
| **Plate Count** | 16 | Matches Earth's ~15 major and minor plates. |
| **Land Ratio** | 45 % continental | Tilt drowns shelves, leaving 29 % dry land like Earth. |
| **Belts & rifts** | Mountain Height 0.5, Boundary Size 0.04, Rift Depth 0.2 | Narrow, tall mountain chains and shallower rifts. |
| **Edge Twist / Tilt** | 0.54 / 0.75 | Natural meandering margins and continental shelves. |
| **Biomes** | Default ([Climate](climate.md)) | Latitude/altitude climate bands unchanged. |

![Default planet vs Earth-like preset globes](diagrams/terrain-presets-globe.svg)

Only the *shape* matches Earth, not scale: at 1:100 (63.71 km radius; 1 unit ≈
1.1 km), true-scale Strength (~110 m) is too flat.

Default **319 m** (0.005 R) exaggerates relief ~3× (~290 m peaks vs old 1.27 km
/ 12×), while narrow ridges supply slope (see
[Mountain defaults](#mountain-defaults)). On a ~3 m baseline:

| Strength | Exaggeration | Lowland slope, median | 90th pct | 99th pct | Mountain slope, median |
|---|---|---|---|---|---|
| **319 m** | **3×** | **0.5°** | **4°** | **18°** | **20°** |

## 8. Surface: biomes and finish

Thirteen vertex **biomes** in [`Biomes`](api/wgpu_test/world/planet/struct.Biomes.html) (each a [`Biome`](api/wgpu_test/world/planet/struct.Biome.html) with a [`Finish`](api/wgpu_test/world/planet/struct.Finish.html)) define color, roughness, and per-biome grass density
(see [Grass](grass.md)): **five by land shape** and **eight by
[climate](climate.md)**.

![Whittaker climate biome chart and shape overrides](diagrams/biome-matrix.svg)

Each [`ClimateBiome`](api/wgpu_test/world/planet/struct.ClimateBiome.html) sits at a point on a temperature–rain chart ([`BiomeMap`](api/wgpu_test/world/planet/struct.BiomeMap.html)), and ground resolves to a [`Surface`](api/wgpu_test/world/planet/struct.Surface.html) taking
the nearest one (blended via **Blend** where distances tie so coarse triangles
avoid hard edges):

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
| **Albedo noise (GPU)** | Seamless 4D-torus noise from [`generate_albedo_map`](api/wgpu_test/world/planet/fn.generate_albedo_map.html) lightening and darkening patches ([Rendering](rendering.md)). |
| **Normal map (GPU)** | Procedural micro-relief below mesh scale via [`ProceduralBump`](api/wgpu_test/renderer/material/struct.ProceduralBump.html) ([Rendering](rendering.md)). |

![Surface painting mountain and coastline close-ups](diagrams/terrain-biomes-closeup.svg)

Pre-climate saves (formerly a single Green plus elevation rock/snow) load with
the default climate; custom Green tints all vegetation while custom rock,
cliffs, snow, and seabed carry over, with snow line now driven by temperature.

<div class="shots">
<figure><a href="screenshots/09-builder-biomes.png"><img src="screenshots/09-builder-biomes.png" alt="World Builder Biomes tab with climate and biome settings" loading="lazy"></a><figcaption>The Biomes tab, where climate and biome colors are set.</figcaption></figure>
</div>

## Water

The ocean is a second shell sampled by [`WaterSampler`](api/wgpu_test/world/planet/struct.WaterSampler.html) from [`WaterParams`](api/wgpu_test/world/planet/struct.WaterParams.html), with long-swell displacement and a dark open-water
blue color whose brightness comes mostly from reflected sky. Translucency shows
darkened sand on shallow shelves while deep basins match the water color to
blend seamlessly.

Polar water freezes per [Climate](climate.md#sea-ice): pale blue-white, flat,
matte (roughness 0.6), with a wandering edge like biome borders.

## Realistic defaults

Defaults derive from 1:1 local metric scale—63.7 km radius, 319 m relief, and
triangles from ~25 cm underfoot to ~520 m from orbit—verified by automated
checks.

### What each layer is for

Each layer handles the scale band finer than the layer above it:

| Layer | Scales | Carries |
|---|---|---|
| Land mesh | ~4.2 km → ~25 cm (~6 cm at max subdivisions) | Plates, mountains, ridges, and canyons |
| Albedo texture | 240 m → 5 m | Patchy soil and vegetation (640 m tile, 5 m texels) |
| Land normal map | 10 m → ~8 cm | Clods, stones, and ruts below mesh scale |
| Land roughness | < 8 cm | Grain and grass blades (matte) |
| Water mesh | ~4.2 km → ~25 cm (~6 cm at max subdivisions) | Ocean curvature and long swell |
| Water normal map | 12.5 m → ~10 cm | Wind waves and ripples |
| Water roughness | < 10 cm & distant waves | Sun glitter spread |

Starting the land normal map at 10 m avoids re-shading mesh relief (the old
1.5 km land bump painted fake 300 m hills).

### Bump slopes

Shader noise (configured via [`BumpParams`](api/wgpu_test/world/planet/struct.BumpParams.html) and rendered by [`ProceduralBump`](api/wgpu_test/renderer/material/struct.ProceduralBump.html)) has a measured RMS slope of 0.35 per octave at unit strength. With
persistence 0.5 and lacunarity 2, every octave carries equal slope, giving
`0.35·√n / (2 − 2^(1−n))` = 0.494 across 8 octaves:

- **Land:** planetary roughness surveys measure 5–9° RMS slope at
  metre-to-centimetre baselines (lower on plains, higher on lava/talus).
  Strength 0.24 × 0.494 = 0.12 (~7°).
- **Water:** Cox and Munk's total mean-square slope `0.003 + 0.00512·U` gives
  0.0286 for a 5 m/s breeze over a 10 km fetch (8–20 m peak waves down to 1 cm
  capillaries ≈ 10.3 Phillips octaves). Equal slope per octave (persistence 0.5)
  puts 8/10.3 of that in the 8-octave map: RMS 0.149 → strength 0.30.

### Roughness, reflectance and metallic

GGX uses `α = roughness²` for slopes finer than the normal map. Water's
unresolved 2.3/10.3 octaves give `α = 0.08` (roughness 0.28 close, 0.36 at
~500 m; ~0.3 physical).

Default roughness is **0.06** so sun glint stays bright against the dark Milky
Way sky (peak scales as `1/roughness⁴`).

Ground and water are dielectrics with **metallic = 0** (no setting; older saves
drop it) because metallic tints reflections and kills diffuse light. Head-on
reflectance (`F0`) is **4 %** for ground (IOR ~1.5) and **2 %** for water
(IOR 1.33), rising toward mirror via Schlick Fresnel.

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
(0.733 linear at Lighten/Darken 0.3, ±8 % patchiness inside the 5–15 % observed
in imagery). Automated tests verify 2–35 % land share per climate biome and
10–30 % for beaches.

Shallow shelves stay darkened sand—pure-water absorption over 3 m (0.34/m red,
0.056/m green, 0.012/m blue) glowed turquoise through 0.9-alpha water—while
matching deep seabed to water hides the 10 % transmitted light.

### Water color and waves

Open ocean scatters ~2–3 % blue, ~1 % green, and almost no red; against the dark
sky, the default sRGB **[24, 52, 72]** (~(0.006, 0.030, 0.062) linear) lifts
brightness slightly without looking like the old 48 % swimming-pool blue.

![Ocean swell, shore mask, and inland lake detection](diagrams/water-shore-mask.svg)

| Water mechanism | Default / Rule | Effect |
|---|---|---|
| **Long swell** | 13 m height, 7.3 km cells, 4 octaves, lacunarity 2.75 | Quartered from 48 m to match 300 m mountains; 8–20 m wind waves live in the normal map; roughness 0.06 gives bright glint. |
| **Shore fade** | Smoothstep over 100 m **Shore Fade** distance | Damps swell using smoothed-seabed distance (`depth / slope`); full swell past 5× wave strength (64 m). |
| **Depth cap** | Soft cap: troughs ≤ 45 %, crests ≤ 60 % depth | Keeps seabeds covered and caps sea-cliff wave slope at 60 % smoothly. |
| **Inland lakes** | Flat at sea level, 10 % fine ripples | Bodies < 1 % of globe stay calm; 1-cell (~1.6 km) fade at inlets. |
| **Sea ice** | Below −8 °C mean air temperature | Flat, pale blue-white, roughness 0.6, wandering edge ([Climate](climate.md#sea-ice)). |

#### Shore mask

Unmasked swell would poke through low coasts and bare shallow seabeds (an acute
problem on the older 1:1000 planet with 51 m median sea depth, ±128 m relief,
and 48 m swell). Every water vertex reads the land height beneath it at its own
LOD resolution:

- **On land:** water sits flat at sea level beneath the terrain.
- **Distance fade:** smoothsteps across **Shore Fade** (100 m default in the
  World Builder Water card) using `depth / slope` from terrain smoothed below
  600 m so small seabed bumps never create water walls. Deeper than 64 m (5×
  wave strength) always keeps full swell.
- **Soft amplitude cap:** `x / (1 + (x / cap)⁴)^¼` gently bends troughs under
  45 % of depth (never exposing the floor) and crests under 60 % (capping wave
  slope against sheer cliffs to 60 %).

Fading by distance keeps bands narrow on both gentle beaches and steep coasts,
unlike depth-only fades that either built 45° beach walls (13 m depth) or
calmed 20 % of the open sea (100 m depth). Sampled every 2 m across default
coasts and open sea:

| Metric | 13 m of depth | 100 m of depth | 100 m of distance (now) |
|---|---:|---:|---:|
| Open sea with under 90 % of swell | — | 20 % | 7 % |
| Steepest water within 200 m of land | 0.99 (45°) | 0.23 | 0.75 |
| 99th percentile slope | 0.086 | 0.027 | 0.055 |
| Highest water within 30 m of land | 3.2 m | 0.95 m | 3.8 m |

The steepest/highest spots sit against unsmoothed sea cliffs; most calm open sea
is shallower than ~20 m where full troughs would bare the floor.

Masking adds 1 land lookup per vertex (+3 coarse under 64 m), totaling ~500 µs
per water patch on workers. Swell 0 skips per-vertex damping, though terrain
edits still rebuild water for culling, lakes, and the [`ColorMap`](api/wgpu_test/world/planet/color_map/struct.ColorMap.html).

#### Lakes

Open-water swell cannot build inside enclosed basins, so lakes stay flat at sea
level with 10 % fine ripples. Because no single point knows whether it connects
to the ocean, workers build a coarse connectivity map ([`OpenSea`](api/wgpu_test/world/planet/open_sea/struct.OpenSea.html), ~0.1 s per terrain-shape
change):

```mermaid
flowchart TD
    G["Sample ~1.6 km globe grid (below sea level)"] --> J["Flood-fill neighboring wet cells"]
    J --> C{"Body covers ≥ 1% of globe?"}
    C -- "Yes" --> Sea["Sea (full swell + shore mask)"]
    C -- "No" --> Lake["Lake (flat, 10% ripples, 1-cell transition)"]
```

The default world has one sea (58 % of the globe) and ~130 lakes (largest
0.07 %). Narrow-mouthed bays below grid spacing classify as sheltered lakes.

### Not derived analytically

Several defaults remain artistic or engineering judgement calls:

| Setting / Target | Value | Why it is a judgement call |
|---|---|---|
| **Wind speed** | 5 m/s | Drives the entire water normal map and roughness derivation. |
| **Water alpha** | 0.9 | Single constant standing in for depth-dependent transparency (also slightly dims reflections). |
| **Albedo & blend** | Roughness → Blend 0.35; 128 px / 640 m tile | Balances surface softness and tiling repeat distance. |
| **Biome thresholds** | 4 % beach, 20 % rock, 45 °C peak lapse | Tuned for balanced landscape proportions. |
| **Mountain targets** | ≥10° ridges (~38 m baseline), 1–2 km ridge scale | Chosen for dramatic yet walkable relief. |
| **Seabed depth stop** | −25 % | Best linear approximation of exponential absorption from 3 m to full dark. |

The land normal map is enabled by default and free from orbit, where sub-pixel
octaves are skipped automatically.

## Noise controls

Every noise layer shares five controls in [`NoiseParams`](api/wgpu_test/world/planet/struct.NoiseParams.html) (plus **Plate Seed** on **Plate
Boundaries** for tectonic layout):

| Control | Meaning |
|---|---|
| **Random Seed** | Selects the random pattern |
| **Size** | Feature scale in real distance (centimetres to planet scale) |
| **Details** | Number of octaves (layers of finer detail) |
| **Persistence** | Strength of each finer octave relative to the previous |
| **Lacunarity** | Frequency multiplier between successive octaves |

## Plate debug view

The World Builder's bottom bar offers five [`GroundView`](api/wgpu_test/world/planet/enum.GroundView.html) modes: **Biomes**, **Plates**,
**Temperature**, **Rain**, and **Clouds**. Diagnostic views hide the albedo
texture and normal map so data colors read cleanly.

**Plates** displays the raw tectonic structure:

| Color | Meaning |
|---|---|
| **Green** | Continental plates |
| **Blue** | Oceanic plates |
| **White** | Converging boundaries |
| **Teal** | Diverging boundaries |
| **Red** | Sliding boundaries |

<div class="shots">
<figure><a href="screenshots/03-ground-view-plates.png"><img src="screenshots/03-ground-view-plates.png" alt="Globe colored by tectonic plates with a color key" loading="lazy"></a><figcaption>The Plates view: white mountain-building boundaries cross the green continent.</figcaption></figure>
</div>
