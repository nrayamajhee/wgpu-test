# World Builder & Procedural Terrain

Implemented across [`src/ui/world_generator.rs`](https://github.com/nrayamajhee/wgpu-test/blob/main/src/ui/world_generator.rs),
[`src/world/planet.rs`](https://github.com/nrayamajhee/wgpu-test/blob/main/src/world/planet.rs),
and [`src/renderer/pbr.wgsl`](https://github.com/nrayamajhee/wgpu-test/blob/main/src/renderer/pbr.wgsl),
the **World Builder** is the interactive startup studio where you sculpt both
the **Water** ocean shell and the **Terrain** lithosphere on a live high-density
preview globe before launching into full geodesic quadtree gameplay.

Every parameter edited in the World Builder lives inside `PlanetParams`
(`WaterParams` + `TerrainParams`) and drives both the preview icospheres and
the gameplay quadtree identically—nothing is approximated or discarded when you
click **Launch**.

---

## Two-Stage Studio Flow & Live `S = 5` Preview

The application follows a four-step lifecycle (`AppMode`):
`Loading → Water → Terrain → Game`.

```mermaid
flowchart LR
    Load["Loading<br/>Init WebGPU, skybox, S=5 water"] --> Water["Stage 1: Water<br/>Displacement, Normal, Material"]
    Water -- "Next" --> Terrain["Stage 2: Terrain<br/>Tectonics, Displacement, Normal,<br/>Albedo, Albedo Noise, Roughness, Metallic"]
    Terrain -- "Back" --> Water
    Terrain -- "Launch" --> Launch["into_planet()<br/>Reuse 128×128 textures,<br/>preload terrain & water quadtrees"]
    Launch --> Game["Game<br/>10,000 m dual-quadtree planet"]
```

### Live `PlanetPreview` Architecture

Rather than running the camera-streaming quadtree during editing, `PlanetPreview`
renders two precomputed **`S = 5` icospheres** (`PlanetPreview::SUBDIVISIONS = 5`,
`20 × 4⁵ = 20,480` triangles and `11,220` vertices per layer) centered at
`Planet::CENTER = [0, -10010, 0]`:

- **Staged Visibility & Lazy Build:** The studio opens in `Water` mode with only
  `"preview_water"` mounted. `"preview_land"` and its procedural textures are
  built lazily the first time you click **Next**. Toggling between `Water` and
  `Terrain`—or clicking **Hide Water / Show Water** in Terrain mode—stashes the
  detached `Group` via `Scene::take_group` so toggling is instant.
- **Builder Lighting & Orbit Camera:** `Planet::set_builder_ambient(scene, true)`
  raises ambient fill to a soft cool tint (`[0.65, 0.75, 0.95]`, intensity `0.22`)
  so the shadow hemisphere stays readable while tuning. Dragging on the canvas
  orbits around the globe and scrolling zooms between `1.18×` and `3.0×`
  `Planet::RADIUS` (initial distance `2.55×`, `25,500 m`).
- **Granular Dirty-Flag `sync()`:** Every frame, `PlanetPreview::sync` diffs the
  incoming `PlanetParams` and `show_plates_debug` toggle against its cached
  snapshot and rebuilds only what changed:
  - **Biome fast path (`land_surface_dirty` without displacement edits):**
    Changing biome altitudes/colors, per-biome roughness/metallic, or blend
    contrast re-evaluates `TerrainSampler::biome_surface` directly from cached
    vertex radii without re-running tectonics or displacement noise.
  - **Texture & shader fast paths:** Dragging normal `Strength` (`normal_scale`),
    water `Roughness`/`Alpha`, toggling `Smooth`/`Flat` shading, or flipping
    **Plates: On/Off** reuses cached geometry and textures (`land_debug_colors`
    is cached separately and invalidated only when `TectonicParams` changes).
- **Zero-Rebake Launch (`PlanetPreview::into_planet`):** Clicking **Launch**
  removes both preview spheres and hands the already-baked `128 × 128` textures
  (`land_albedo`, `land_normal`, `water_normal`) straight to
  `Planet::from_params_with_textures`, drops ambient light to gameplay space
  fill (`0.05`), loads the shuttle and player, and preloads both quadtrees.

### Independent Presets & Studio Actions

Water and Terrain configurations are persisted **independently** in browser
`localStorage` as JSON maps (`BTreeMap<String, WaterParams>` under `world.water`
and `BTreeMap<String, TerrainParams>` under `world.terrain`) with generated
preset IDs (`water-<8 hex>` / `terrain-<8 hex>`):

| Control | Scope | Behavior |
|---|---|---|
| **Save** | Active stage | Stores the active layer (`WaterParams` or `TerrainParams`) under a new unique ID in `localStorage` and lists it in the bottom-left panel (`Load` / `Delete`). Clicking **Launch** also auto-saves both layers if they are not already exact duplicates. |
| **Randomize** | Active stage | Advances a deterministic LCG (`n = n · 1664525 + 1013904223`) to roll fresh seeds for the active layer only (`water`: displacement + normal; `terrain`: tectonics + displacement + albedo noise + normal). |
| **Reset** | Active stage | Restores `WaterParams::default()` or `TerrainParams::default()` without touching the other layer. |
| **Hide / Show Water** | Terrain stage | Temporarily detaches `"preview_water"` so submerged ocean trenches, abyssal plains, and mid-ocean ridges can be inspected directly. |
| **Plates: Off / On** | Terrain stage | Switches the terrain sphere to the matte tectonic plate & seam debug overlay and displays the top-center color guide. |

---

## How Tectonic Plates Generate the Terrain Mesh

Unlike pure fractal noise planets—which scatter random mountains everywhere
without geological structure—terrain elevation in `wgpu-test` is driven by a
deterministic **spherical plate tectonics** simulation (`TerrainSampler` in
`src/world/planet.rs`) combined with a decoupled crustal thickness field,
cascaded ridged detail along active boundaries, and flatness-shaped interior
relief.

![End-to-end schematic of how TectonicParams and NoiseParams transform unit direction dir into displaced terrain vertex radius](diagrams/tectonic-pipeline.svg)

### `TectonicParams` Reference

All 10 sliders in the Terrain **Tectonics** accordion map directly to
`TectonicParams`:

| UI Label | Field | Default | Range | Effect on Terrain Mesh |
|---|---|---:|---|---|
| **Plate Seed** | `seed` | `34` | `0..999,999` | Seeds SplitMix64 plate placement & velocities, the crustal field (`seed + 13337`), and boundary warp (`seed + 7919`). |
| **Plates** | `plate_count` | `16` | `4..48` | Number of spherical Voronoi tectonic plates (`MAX_PLATES = 48`). |
| **Land Ratio** | `land_ratio` | `0.54` | `0.00..1.00` | Target continental crust fraction via a cubic bias applied to the decoupled crustal field. |
| **Boundary Warp** | `warp_strength` | `0.27` | `0.00..0.50` | Tangent-plane domain warp amplitude that bends straight Voronoi edges into organic, curved fault lines. |
| **Warp Size** | `warp_size` | `18` | `4..64` | Cell size of the 2-octave warp noise (also scales the crustal field cell size by `1.85×`, clamped to `[24, 96]`). |
| **Boundary Width** | `boundary_width` | `0.08` | `0.04..0.45` | Chord half-width `bw` of tectonic belts—controls mountain chain width, rift width, trench spacing, and softmax blending. |
| **Mountain Height** | `mountain_height` | `0.85` | `0.00..1.20` | Uplift scale for convergent mountain ranges, volcanic arcs, island arcs, mid-ocean ridges, and transform ridges. |
| **Rift Depth** | `rift_depth` | `0.70` | `0.00..1.00` | Carve depth for continental rifts, subduction trenches, and mid-ocean axial rifts. |
| **Flatness** | `flatness` | `0.74` | `0.00..1.00` | Sharpens continental shelves, flattens continental plains and abyssal ocean floors, dampens per-plate offsets, and increases the interior noise power exponent. |
| **Interior Noise** | `interior_amp` | `0.80` | `0.00..1.00` | Amplitude of background `Fbm<OpenSimplex>` terrain relief across plate interiors away from seams. |

### Step 1: Deterministic Spherical Plate Generation (`generate_plates`)

Whenever `TerrainSampler` is built, `generate_plates` constructs `N` plates
using a self-contained **SplitMix64** PRNG (`Rng64`) so native and `wasm32`
builds generate bit-identical continents for any `seed`:

1. **Fibonacci Spiral Lattice:** Places `N` evenly spaced base points on the
   unit sphere using the golden angle `φ = π(3 − √5)`:
   `y_i = 1 − 2(i + 0.5)/N`, `r_i = √(1 − y_i²)`, `θ_i = φ₀ + φ · i`.
2. **Tangent-Plane Disk Jitter & Global Rotation:** Perturbs each point within
   an area-uniform tangent disk of radius `0.35 · √(4/N)`, re-normalizes onto
   `S²`, and applies a random 3D `UnitQuaternion` so the Fibonacci pole axis
   varies per seed.
3. **Per-Plate Kinematics & Offsets:** Each plate receives:
   - `elev_offset ∈ [-0.04, +0.04]`: a subtle vertical height bias (also used to
     decide which oceanic plate overrides in Ocean–Ocean subduction).
   - `spin_axis = spin_dir · spin_speed` (`spin_speed ∈ [0.55, 1.0]`): a 3D
     Euler angular velocity vector defining rigid drift velocity at any point
     `p ∈ S²` as `v_i(p) = spin_axis × p`.
   - Paired muted linear-RGB tints (`land_debug_color` and `ocean_debug_color`)
     drawn from curated 10-entry palettes with `±10/255` per-channel jitter for
     the debug overlay.

### Step 2: Decoupled Crustal Thickness & Passive Margins (`crust_at`)

A key realism choice in `TerrainSampler` is that **continental vs. oceanic crust
is decoupled from Voronoi plate boundaries**. Just as Earth's North American
Plate carries both continental landmass and half of the Atlantic Ocean floor, a
single Voronoi plate here can span both land and ocean, naturally forming calm
**passive continental margins** alongside active tectonic margins.

1. A coarse 3-octave 3D `Fbm<OpenSimplex>` (`crust_noise`, `seed + 13337`,
   `size = (warp_size * 1.85).clamp(24, 96)`, `persistence = 0.48`) is shifted
   by a cubic bias from `land_ratio`:
   ```text
   lr         = 2 · land_ratio − 1           ∈ [-1, 1]
   crust_bias = lr · (0.72 + 0.68 · lr²)
   crust(dir) = crust_noise(dir) / crust_norm + crust_bias
   ```
   Positive values are continental crust; negative values are oceanic crust.
2. `crust_base_elevation(crust, flatness)` maps signed crustal thickness into a
   smooth passive-margin base elevation:
   ```text
   shelf_half = 0.36 − 0.24 · flatness
   land_mask  = smoothstep(-shelf_half, +shelf_half, crust)
   dome_slope = 0.24 · (1 − flatness)
   crust_base = -0.46 + 0.64 · land_mask + dome_slope · clamp(crust, -1, 1)
   ```
   - At high `flatness` (`→ 1.0`), `shelf_half` tightens to `0.12` (crisp
     continental shelf drop-off) and `dome_slope → 0`, locking continental
     interiors onto a flat `+0.18` plain and ocean basins onto a flat `-0.46`
     abyssal floor.
   - At low `flatness` (`→ 0.0`), `shelf_half` widens to `0.36` and continents
     form broad gentle domes.

### Step 3: Tangent-Plane Boundary Warp & Active Voronoi Pairs (`warp_dir`)

Straight Voronoi boundaries look unnaturally polygonal on a globe. Before
evaluating plate distances, `warp_dir` bends the lookup direction along its
local tangent plane using a 2-octave `Fbm<OpenSimplex>` (`seed + 7919`,
`size = warp_size`, `persistence = 0.5`) evaluated at three decorrelated 3D
offsets:

```text
tangent = raw − dir · (raw · dir)
p_w     = normalize(dir + tangent · warp_strength)
```

From `p_w`, `eval_tectonic_field` computes the 3D chord distance to every plate
center `d_i = √(2 · max(1 − p_w · center_i, 0) + 10⁻⁸)`, identifies the nearest
primary plate `A` (`d_a = min d_i`), and does two things:

1. **C∞ Softmax Plate Offset Blending:** Blends per-plate `elev_offset` across
   all plates with weights `w_i = exp(-(3.5 / bw) · (d_i − d_a))`, then adds the
   flatness-damped offset to `crust_base`:
   ```text
   base_elev = crust_base + plate_offset · (1 − 0.9 · flatness)
   ```
2. **Active Plate Set (`dd < 2.6 · bw`):** Collects every plate close enough to
   form a nearby seam so that **triple junctions** (where 3 or more plates meet)
   blend smoothly across all contributing pairs without hard kinks.

### Step 4: Relative Plate Kinematics & The 3-Pair Boundary Matrix

For every unordered pair `(i, j)` in the active plate set, `eval_tectonic_field`
computes the signed normalized coordinate across the Voronoi bisector seam:

```text
signed_d = (d_j − d_i) / 2
u        = signed_d / boundary_width        (u = 0 on seam; |u| >= 1 skipped)
off_seam = min(d_i, d_j) − d_a
fade     = smooth_fade(off_seam / (0.6 · boundary_width))
```

- `fade` uses the C¹ cubic Hermite falloff `1 − t²(3 − 2t)` to smoothly silence
  non-adjacent pairs at triple junctions.
- Projecting `center_j − center_i` onto the tangent plane at `dir` gives the
  unit seam normal `n_ij` (pointing from plate `i` toward plate `j`).
- Subtracting the two plates' Euler velocities at `dir` yields their relative
  tangent motion `dv = (ω_i − ω_j) × dir`, decomposed into:
  - **Convergence / Divergence:** `c = clamp(dv · n_ij, -1, 1)` (`c > 0`
    colliding; `c < 0` pulling apart).
  - **Transform Shear:** `s = min(‖dv − (dv · n_ij) · n_ij‖, 1)`, weighted into
    pure transform activity `trans = s · max(1 − |c|, 0)`.
- **Bilinear Local Crustal Blending:** To keep coastlines crossing a plate
  boundary C¹-continuous, `crust_at` is sampled `0.35 · bw` on each side of the
  seam (`dir ∓ n_ij · 0.35 · bw`), mapped through `smoothstep(-0.14, 0.14, crust)`
  into `li, lj ∈ [0, 1]`, and combined into four partition-of-unity weights:
  `w_ll = li·lj`, `w_lo_i = li·(1−lj)`, `w_lo_j = (1−li)·lj`,
  `w_oo = (1−li)·(1−lj)`.

Every boundary profile is built from the compact C²-smooth bell kernel
`bell(x) = (1 − x²)³` for `|x| < 1` (`0` outside):

![Cross-section elevation profiles of the 3-pair tectonic boundary matrix and transform faults](diagrams/tectonic-boundaries.svg)

| Crust Pair | Motion | Geological Feature | Profile Formula (multiplied by `fade` & crust weight) |
|---|---|---|---|
| **Land–Land** (`w_ll`) | Convergent (`c > 0`) | Wide Himalayan folded mountain belt | `uplift += mh · c · bell(u)` |
| **Land–Land** (`w_ll`) | Divergent (`c < 0`) | Continental rift valley + raised shoulders | `rift_carve += rd · (-c) · bell(2.2u)`<br/>`shoulder_uplift += 0.14 · rd · (-c) · bell((\|u\| − 0.50) · 2.2)` |
| **Land–Ocean** (`w_lo`) | Convergent (`c > 0`) | Subduction trench + coastal volcanic arc (`s_land = ±u`) | `rift_carve += 0.90 · rd · c · bell((s_land + 0.32) / 0.48)`<br/>`uplift += 0.85 · mh · c · bell((s_land − 0.42) / 0.58)` |
| **Land–Ocean** (`w_lo`) | Divergent (`c < 0`) | Clean passive / rifted ocean margin | *(No extra seam relief)* |
| **Ocean–Ocean** (`w_oo`) | Convergent (`c > 0`) | Deep subduction trench + volcanic island arc (higher `elev_offset` overrides, tie-break: lower `id`) | `rift_carve += 0.95 · rd · c · bell((s_over + 0.30) / 0.45)`<br/>`uplift += 0.72 · mh · c · bell((s_over − 0.38) / 0.50)` |
| **Ocean–Ocean** (`w_oo`) | Divergent (`c < 0`) | Broad mid-ocean ridge + narrow axial rift | `uplift += 0.32 · mh · (-c) · bell(u)`<br/>`rift_carve += 0.40 · rd · (-c) · bell(3.0u)` |
| **All Pairs** | Transform (`trans > 0`) | Lateral shear fault scarp / ridge texture | `transform_weight += trans · bell(2.4u)` |

*(Where `mh = mountain_height` and `rd = rift_depth`.)*

### Step 5: Ridged Detail, Interior Flattening & Final Mesh Radius (`evaluate_height`)

Once `eval_tectonic_field(dir)` returns the smooth tectonic envelopes,
`evaluate_height` sculpts fine geological character and maps it into world
metres:

1. **Cascaded Ridged OpenSimplex (`RidgedSimplex`):** Driven by the Terrain
   **Displacement** accordion's `NoiseParams`. To save CPU time across flat
   plate interiors, `RidgedSimplex::sample(dir)` is **only evaluated when near a
   boundary** (`uplift > 1e-5 || rift_carve > 1e-5 || transform_weight > 1e-5`),
   defaulting to `0.5` elsewhere. Each octave applies a C∞ smooth absolute value
   `√(raw² + 0.03²) − 0.03` (keeping finite-difference normals free of sharp
   creases), squares the inverted ridge `(1 − min(1.35 · smooth_abs, 1))²`, and
   cascades `weight = clamp(1.8 · signal, 0.25, 1.0)` so sharp mountain crests
   gain richer detail than valley floors:
   ```text
   tectonic_delta = uplift · (0.4 + 0.6 · ridged)
                  + shoulder_uplift
                  − rift_carve · (0.55 + 0.45 · ridged)
                  + transform_weight · 0.12 · mountain_height · (ridged − 0.45)
   ```
2. **Flatness-Shaped Interior Relief (`interior_noise`):** A secondary
   `Fbm<OpenSimplex>` derived from Terrain `displacement` (`seed + 50021`,
   `size = (displacement.size * 1.35).clamp(4, 128)`, `details = clamp(1..=3)`,
   same `persistence`) adds rolling hills and seabed texture inside plate
   interiors, masked down along active seams (`interior_mask = (1 − 0.65 · boundary_mask) · interior_amp`):
   ```text
   delta      = clamp(raw_interior · 1.65, -1, 1)
   flat_exp   = 1.0 + 2.2 · flatness          // 1.0 (rolling) .. 3.2 (flat plains)
   delta_flat = sign(delta) · |delta|^flat_exp
   interior_delta = delta_flat · interior_mask · 0.65
   ```
   Raising `|delta|` to `flat_exp` suppresses small undulations near zero into
   calm plains and abyssal beds while preserving prominent interior hills.
3. **Soft Clamping & World Radius:** Summing all three layers and passing
   through `tanh` keeps elevations smoothly bounded inside `(-1, 1)` even where
   multiple mountain belts collide at a triple junction:
   ```text
   h            = tanh(1.15 · (base_elev + tectonic_delta + interior_delta))
   max_disp     = Planet::RADIUS · displacement_amp     // Strength slider (0..2000 m, default 740 m)
   world_radius = max(Planet::RADIUS + h · max_disp, 1.0)
   vertex_pos   = dir · world_radius
   ```

### Step 6: Tectonic Plates Debug Overlay (`Plates: On`)

Enabling **Plates: On** in the Terrain bottom bar calls
`TerrainSampler::debug_color(dir)` instead of biome coloring:

- **Plate interiors** blend each plate's muted continental (**Green/Tan**) and
  oceanic (**Blue/Teal**) debug tint by `land_mask`, making both the Voronoi
  plate partitions and the decoupled coastlines visible at once.
- **Active seams** highlight over a crisp `bell(2.8u) · fade` ribbon:
  - **Red** (`[0.95, 0.08, 0.06]`): Convergent (mountains / subduction)
  - **Cyan** (`[0.02, 0.72, 0.96]`): Divergent (rifts / mid-ocean ridges)
  - **Yellow** (`[0.98, 0.82, 0.04]`): Transform (shear fault)
- To keep colors readable without specular glare, `PlanetPreview::rebuild_land`
  temporarily overrides vertex PBR to matte `[roughness = 0.92, metallic = 0.0]`,
  sets `normal_scale = 0.0`, and omits `land_albedo` texture multiplication.

---

## Shared `NoiseParams` Engine: Displacement, Normal Maps & Albedo

Both **Terrain** and **Water** share a single reusable `NoiseParams` structure
(`Seed`, `Size`, `Details`, `Persistence`) across five accordions:

1. **Water → Displacement** (3D unit-sphere ocean waves)
2. **Water → Normal** (4D-torus `128 × 128` micro-ripple normal map)
3. **Terrain → Displacement** (3D `RidgedSimplex` boundary detail + derived interior FBM)
4. **Terrain → Normal** (4D-torus `128 × 128` micro-slope normal map)
5. **Terrain → Albedo Noise** (4D-torus `128 × 128` grayscale lighten/darken map)

![Diagram showing how NoiseParams drives 3D spherical displacement, 4D-torus normal and albedo maps, and triplanar shading for both Terrain and Water](diagrams/noise-and-maps-pipeline.svg)

### How `NoiseParams::build_fbm` Works

Every `NoiseParams` accordion configures an `Fbm<OpenSimplex>` fractal noise
stack normalized for a domain of `domain_span` units:

| Parameter | Range | Mathematical Role |
|---|---|---|
| **Random Seed** (`seed`) | `0..999,999` | Deterministic seed for `OpenSimplex`. |
| **Size** (`size`) | `1..128` | **Cell spacing** (inversely proportional to frequency): `freq = domain_span / max(size, 1.0)`. Larger `Size` produces broader, smoother features; smaller `Size` packs finer detail. `domain_span` is `SPHERE_NOISE_SPAN = 96.0` for 3D spherical displacement and `Planet::NORMAL_MAP_SIZE = 128.0` for 2D tileable textures. |
| **Details** (`details`) | `1..6` | Number of FBM octaves; each octave doubles spatial frequency (`lacunarity = 2.0`). |
| **Persistence** (`persistence`) | `0.00..1.00` | Amplitude multiplier applied to each finer octave. Higher persistence boosts high-frequency roughness. |

Because adding octaves or raising persistence increases raw FBM variance—and
`OpenSimplex` peaks around `~0.65`—`build_fbm` divides samples by an analytic
**RMS × 0.65 normalization factor**:

```text
rms     = max(sqrt(sum_{i=0..octaves-1} persistence^(2i)), 1.0)
divisor = rms · 0.65
```

This keeps normalized output close to `[-1, +1]` regardless of `Details` or
`Persistence`, ensuring the **Strength** slider in metres closely matches actual
peak height.

---

## Displacement & Shading (Terrain vs. Water)

### Terrain vs. Water Vertex Displacement

| Aspect | Terrain Mesh (`TerrainSampler`) | Water Mesh (`WaterSampler`) |
|---|---|---|
| **Displacement Function** | Tectonic field (`base_elev` + `RidgedSimplex`-modulated boundaries + flatness-shaped `interior_noise`), soft-clamped with `tanh(1.15 · h)` | Direct 3D `Fbm<OpenSimplex>` sampled on unit direction `dir` (`n = fbm(dir) / amp_norm`) |
| **Radius Formula** | `max(10,000 + h · Strength, 1.0)` | `max(10,000 · (1 + displacement_amp · n), 1.0)` |
| **Default Noise (`seed / size / details / pers`)** | `1 / 23 / 4 / 0.55` | `10 / 20 / 3 / 0.50` |
| **Strength Slider** | `0..2,000 m` (default `740 m`, `displacement_amp = 0.074`) | `0..1,000 m` (default `100 m`, `displacement_amp = 0.01`) |
| **Collision & Skirts (Gameplay)** | Fixed Rapier `trimesh` collider + visual seam skirts | Render-only (no collider, no skirts) |

### Smooth Analytic Normals vs. Flat Shading

Both the Water and Terrain **Displacement** accordions expose an independent
**Shading** toggle (`Smooth` / `Flat`):

- **Smooth (`flat_shading = false`, default):** `SurfaceSampler::normal(dir, r)`
  estimates the continuous outward surface normal on the local tangent plane
  `(t₁, t₂)` via central finite differences at `EPS = 10⁻³`:
  ```text
  slope_k = (radius(normalize(dir + t_k · EPS)) − radius(normalize(dir − t_k · EPS))) / (2 · EPS · r)
  normal  = normalize(dir − t₁ · slope₁ − t₂ · slope₂)
  ```
  Because this depends *only* on `dir` (never on triangle connectivity or skirts),
  neighboring quadtree leaves at different LOD depths share bit-for-bit
  identical normals along seams.
- **Flat (`flat_shading = true`):** `flatten_mesh` splits indexed triangles into
  unshared vertices and assigns every triangle its geometric face normal
  `normalize((p₁ − p₀) × (p₂ − p₀))`, giving either the terrain, the water, or
  both a crisp faceted low-poly appearance while keeping UV and PBR attributes
  intact.

---

## Albedo, Albedo Noise & Surface PBR (Terrain vs. Water)

### Terrain: 6-Band Elevation Biome Palette + Per-Biome PBR

Every terrain vertex computes its normalized elevation percentage relative to
sea level (`Planet::RADIUS = 10,000 m`):

```text
elevation_percent = ((radius − Planet::RADIUS) / max_disp) · 100    // 0% = sea level
```

The six stops in the **Albedo**, **Roughness**, and **Metallic** accordions are
sorted by altitude and evaluated by `TerrainSampler::biome_surface`:

| Biome Band | Default Altitude | Default Color (sRGB) | Default Roughness | Default Metallic |
|---|---:|---|---:|---:|
| **Ocean Deep** | `-50%` | `#0e484e` `[14, 72, 78]` | `0.60` | `0.00` |
| **Underwater** | `-10%` | `#7a6e54` `[122, 110, 84]` | `0.30` | `0.00` |
| **Shoreline** | `0%` | `#c2ae80` `[194, 174, 128]` | `0.42` | `0.10` |
| **Green** | `+10%` | `#2a5c2e` `[42, 92, 46]` | `0.50` | `0.00` |
| **Highland** | `+35%` | `#766c62` `[118, 108, 98]` | `0.65` | `0.36` |
| **Snowcap** | `+50%` | `#ebf0f5` `[235, 240, 245]` | `0.04` | `0.12` |

- **Vertex Color Interpolation:** sRGB stop colors are converted to linear RGB
  via `(c / 255)^2.2` and linearly interpolated between adjacent elevation bands.
- **Per-Biome Roughness & Metallic (`Blend` S-Curve):** Terrain passes
  per-vertex `[roughness, metallic]` through vertex attribute `@location(5) surface`
  (with `Material` factors set to `1.0`). Each channel's **Blend** slider
  (`roughness_blend` and `metallic_blend`, range `0.0..1.0`, default `0.35`)
  shapes the band interpolation parameter `t ∈ [0, 1]` through a symmetric
  S-curve (`TerrainSampler::shape_transition`):
  ```text
  p = 2^(5 · blend)                         // p = 1 (linear) .. p = 32 (sharp step)
  f(t) = 0.5 · (2t)^p                       if t < 0.5
       = 1.0 − 0.5 · (2(1 − t))^p           if t >= 0.5
  ```
  Setting `Blend = 0.0` produces gradual linear PBR gradients across elevation
  zones; raising `Blend → 1.0` creates crisp material boundaries (for example,
  switching sharply from matte highland rock to glossy snowpack).

### Terrain Albedo Noise (`generate_albedo_map`)

To break up uniform biome bands with natural soil, rock, and foliage mottling,
the **Albedo Noise** accordion bakes a seamlessly tileable `128 × 128` **sRGB
RGBA8 neutral grayscale** texture sampled on a 4D flat torus (see below):

- Defaults: `seed = 300`, `size = 48`, `details = 4`, `persistence = 0.5`,
  **Lighten/Darken** (`albedo_strength`) = `0.30` (`0.00..1.00`).
- Each texel computes:
  ```text
  lum = clamp(1.0 − 0.45 · s + 0.45 · s · v, 0.15, 1.0)     // s = albedo_strength
  ```
- When `s = 0.0`, `lum = 1.0` everywhere (pure white, leaving biome colors
  untouched). Increasing `s` darkens troughs down toward `0.15` while peaks stay
  near `1.0`.
- In `pbr.wgsl`, this triplanar-sampled grayscale texture multiplies the
  interpolated biome vertex color:
  `base = base_sample * object.base_color * vec4(in.color, 1.0)`.

### Water Albedo & Material (Why Water Uses Alpha Blending Instead of Albedo Noise)

Unlike terrain, the Water mesh does **not** use an albedo noise texture
(`albedo_map = None`, defaulting to a 1×1 white texture):

- **Uniform Linear Ocean Color:** `WaterSampler::COLOR` assigns every water
  vertex a deep linear ocean blue (`[0.015, 0.16, 0.48]`).
- **Depth-Driven Coastal Color via Alpha Blending:** Water renders in the
  transparent double-sided PBR pass (`SrcAlpha` / `OneMinusSrcAlpha`, depth
  writes off) using the **Material → Alpha** slider (`0.25..1.00`, default
  `0.95`). Where the submerged terrain rises through the `Ocean Deep`,
  `Underwater`, and `Shoreline` biome bands, alpha blending naturally shifts the
  ocean from rich abyssal blue to warm aqua along shallow coasts.
- **Glossy Dielectric Reflections:** Water sets `metallic = 0.0` and exposes
  **Material → Roughness** (`0.04..0.60`, default `0.11`) so sunlight and the
  Milky Way cubemap reflect crisply across displaced swells and micro-ripple
  normal maps. Double-sided rendering ensures the water surface also shades and
  reflects accurately when viewed from underwater.

---

## Normal Map Noise (Terrain & Water) & Seamless Triplanar Mapping

Both Terrain and Water bake a seamlessly tileable `128 × 128` tangent-space
normal map via the same `generate_normal_map` pipeline, differing only in their
`NoiseParams`, bake slope multiplier, shader perturbation `Strength`, and
triplanar tiling density.

### 1. Seam-Free 4D Flat-Torus Sampling

Both `generate_normal_map` and `generate_albedo_map` map each pixel `(x, y)` of
a `128 × 128` tile onto a flat torus embedded in 4D Euclidean space:

```text
au = 2π · (x / 128),    av = 2π · (y / 128),    r = 1 / (2π)
p₄ = [r · cos(au),  r · sin(au),  r · cos(av),  r · sin(av)]
h  = fbm.get(p₄) / amp_norm
```

Because `sin` and `cos` are `2π`-periodic and `r = 1/(2π)` preserves unit arc
length across `[0, 1]`, opposite edges of the texture match with C∞ continuity—no
edge blending or mirroring artifacts when tiled across the planet.

### 2. Heightfield-to-Normal Baking (`generate_normal_map`)

For normal maps, `heights` is converted to tangent-space normals using
**wrap-around central finite differences**:

```text
dh_du  = (heights[y, (x + 1) mod N] − heights[y, (x − 1) mod N]) · normal_strength
dh_dv  = (heights[(y + 1) mod N, x] − heights[(y − 1) mod N, x]) · normal_strength
normal = normalize(-dh_du, -dh_dv, 1.0)
rgb    = round(clamp(normal · 0.5 + 0.5, 0, 1) · 255)    // Linear RGBA8, A = 255
```

Uploaded textures automatically receive a full GPU mipmap chain (`Mipmapper`)
and 8× anisotropic filtering to eliminate shimmering at grazing angles.

### 3. Terrain vs. Water Normal Map Configuration

Two separate multipliers control perceived surface bumpiness:

- **Bake `normal_strength`:** Steepness baked into the texture pixels (fixed per
  layer: `2.8` for Terrain, `1.6` for Water).
- **Shader `Strength` (`normal_scale`):** Live UI slider scaling the sampled XY
  tangent components in `pbr.wgsl` (`tn.xy * object.params.z`) without
  re-baking the texture.

| Setting | Terrain Normal (`TerrainParams`) | Water Normal (`WaterParams`) |
|---|---|---|
| **Default Noise (`seed / size / details / pers`)** | `100 / 16 / 5 / 0.60` | `200 / 30 / 3 / 0.55` |
| **Bake Slope (`normal_strength`)** | `2.8` | `1.6` |
| **UI Strength Slider (`normal_scale`)** | `0.00..2.00` (default `0.25`) | `0.00..1.50` (default `0.75`) |
| **Triplanar Tiling (`uv_scale`)** | `10.0` (broader rock/soil grain) | `85.0` (8.5× tighter fine ocean micro-ripples) |

### 4. Seamless 3-Axis Triplanar Projection & Whiteout Normal Blending

Spherical UV parameterizations inevitably introduce seams or polar pinching
across the 20 icosahedron faces. Both Terrain and Water bypass UV seams
entirely by enabling triplanar projection (`Material::with_triplanar(uv_scale / Planet::RADIUS)`,
packed into `object.emissive.w`) in [`src/renderer/pbr.wgsl`](https://github.com/nrayamajhee/wgpu-test/blob/main/src/renderer/pbr.wgsl):

1. **Axis Blend Weights:** Computes sharp weights from the front-face-corrected
   local normal `tri_n_ff`:
   ```wgsl
   let w_raw = pow(abs(tri_n_ff), vec3(4.0));
   let blend = w_raw / max(w_raw.x + w_raw.y + w_raw.z, 1e-5);
   ```
2. **Orthogonal Plane Sampling:** Projects `p = in.local_position * tri_scale`
   onto `uv_x = p.zy`, `uv_y = p.xz`, and `uv_z = p.xy` and blends the three
   samples of `base_color_texture` (terrain albedo noise) and
   `metallic_roughness_texture`.
3. **Whiteout Triplanar Normal Blending:** Unpacks the three normal samples
   `tnx`, `tny`, `tnz`, scales their XY perturbation by `normal_scale`, swizzles
   each projection onto `tri_n_ff` (Whiteout blend), weights by `blend`, and
   normalizes into world space:
   ```wgsl
   let nx = vec3(tnx.z * tri_n_ff.x, tnx.y + tri_n_ff.y, tnx.x + tri_n_ff.z);
   let ny = vec3(tny.x + tri_n_ff.x, tny.z * tri_n_ff.y, tny.y + tri_n_ff.z);
   let nz = vec3(tnz.x + tri_n_ff.x, tnz.y + tri_n_ff.y, tnz.z * tri_n_ff.z);
   let tri_local_n = normalize(nx * blend.x + ny * blend.y + nz * blend.z);
   ```
   This guarantees C¹-continuous surface normals across all 20 icosahedron
   faces, both poles, and every quadtree LOD transition—working identically on
   both the Terrain and Water meshes.
