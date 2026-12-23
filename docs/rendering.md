# Rendering

The renderer is a compact WebGPU engine with one physically based shader for
every mesh, plus a skybox. Its main challenges come from scale: a 2 m player on
a 63.7 km planet, viewed from a few centimetres up to orbit.

## Depth at planetary scale: reversed-Z

Standard depth buffers pack most precision close to the camera, causing distant
terrain to flicker (z-fighting). The renderer uses **reversed-Z** instead:

- **Inverted range:** the near plane maps to `1` and infinity to `0`.
- **32-bit float depth:** floating-point precision is densest near zero, now in
  the distance, spreading accuracy evenly from feet to horizon.
- **No far plane:** the skybox draws at depth `0` (infinity), filling only
  uncovered pixels.

![Standard depth vs reversed-Z float precision](diagrams/rendering-reversed-z.svg)

## Draw order and transparency

Each frame runs in three stages: pre-pass compute and depth work, one main
render pass, and a post-pass cloud composite.

```mermaid
flowchart LR
  subgraph Pre["1. Pre-pass"]
    direction TB
    P1["Atmosphere LUTs"] --> P2["Cloud weather & shade"]
    P2 --> P3["Grass cull"]
    P3 --> P4["Skinning"]
    P4 --> P5["Shadow cascades (2–4)"]
    P5 --> P6["Near depth & Contact AO"]
  end

  subgraph Main["2. Main render pass"]
    direction TB
    M1["Skybox"] --> M2["Opaque PBR"]
    M2 --> M3["Alpha-cutout PBR"]
    M3 --> M4["Grass (4 indirect draws)"]
    M4 --> M5["Transparent water"]
    M5 --> M6["Trajectory overlay"]
    M6 --> M7["Wireframe"]
  end

  subgraph Post["3. Post-pass"]
    direction TB
    C1["Cloud ray-march"] --> C2["Temporal resolve"]
    C2 --> C3["Composite"]
  end

  Pre --> Main --> Post
```

Before the main pass, the engine updates the
[atmosphere's tables](atmosphere.md#tables-instead-of-rays), updates
[cloud](clouds.md#drawing-them) weather and shade maps, runs
[grass](grass.md#drawing) culling, poses changed
[skinned meshes](#animated-meshes), renders 2–4 [shadow cascades](#shadows),
and (near the ground) runs the near depth pass (opaque meshes within 120 m plus
near grass) and [contact shading](#contact-shading).

The main render pass executes in five steps:

1. **Opaque & grass:** skybox, opaque PBR meshes, alpha-cutout PBR meshes
   (double-sided surfaces like hair, discarding texels below `0.4` alpha in a
   separate pipeline so opaque meshes keep hardware early-Z), and grass (4
   indirect draws).
2. **Transparent back faces:** drawn only underwater, with their own depth
   pre-pass so far wave backs never blend over near ones.
3. **Transparent front depth pre-pass:** writes front-face depth with color
   writes off.
4. **Transparent front faces:** shades only pixels at or in front of that
   depth.
5. **Overlays:** the **trajectory overlay** (`L`, 3 px screen-space paths and
   round markers) and optional **wireframe overlay**.

After the main pass, cloud ray-march, temporal resolve, and fullscreen
composite draw [clouds](clouds.md#drawing-them) against the frame's depth
buffer. Clouds stay visible in wireframe and ambient occlusion views; wireframe
covers land and water only, while ambient occlusion applies to every PBR mesh.

Water is double-sided so it reads cleanly from underwater; hiding back faces
above water prevents a second sun glint off the far side of the ocean.

Its depth pre-pass shades only the nearest surface so hanging seam skirts stay
hidden unless plugging a real crack. Upward skirts handle the underwater view,
and opaque seabed draws first so it shows through.

![Double-sided water depth pre-pass above and underwater](diagrams/rendering-water-depth.svg)

## Lighting

All meshes share the glTF metallic-roughness PBR model (Cook-Torrance with GGX
distribution, Smith geometry, and Schlick Fresnel). Non-metals reflect 4 %
head-on (`F0`), while water overrides this to 2 %.

| Source | Details | Where computed |
|---|---|---|
| Direct sun / moon | Up to 4 suns; strength 8 above air (sunlit grass and sand sit in mid-tones); casts shadows | Main pass (with atmosphere transmittance) |
| Point lights | Up to 8 local lights; unshadowed | Main pass |
| Sky irradiance & environment cube | Sky, ground, and stars around the camera; rough reflections sample blurred mips with an analytic split-sum BRDF fit | Atmosphere compute tables |
| Ground color cube & underfoot blend | 256²/face (~390 m/texel) for non-land objects and reflections; altitude picks blurrier mips; near player queries exact ground underfoot and mountain shade | Idle workers (~0.2 s when land, water, or climate change) |
| Horizon AO & canyon darkening | 8-direction ray check on a shared 3-triangle-wide globe grid + up to 35 % extra canyon-floor occlusion; stored in vertex tangent (≤ 15 % patch build cost) | Workers, per land vertex |
| Contact shading | Screen-space GTAO (2 m radius) darkening corners, feet, and grass bases | Half-res GPU compute (2 passes) |

Aerial haze blends over each shaded surface. Linear HDR output scales by 0.6 by
day (so colors stay saturated), passes through ACES tone mapping, and encodes
sRGB in hardware. The World Builder uses a brighter fill light than gameplay to
keep the globe readable from orbit.

## Indirect light

Surfaces receive light from the sky and bounced off the ground. How much of
each they see is solved across three scales: terrain valleys, planet-wide
ground bounce, and metre-scale contact creases.

![Indirect lighting, horizon openness, and contact shading](diagrams/indirect-lighting-ao.svg)

**Land** blends sky and ground bounce via `sky_share = open × facing_up`:
`sky × sky_share + ground × nearby_color × (1 − sky_share)`, plus starlight and
ambient light scaled by `open`.

A valley beneath a red cliff reads darker and redder, and sun shadows dim local
bounce too. Workers sample heights and colors on a shared globe grid so
neighboring patches match seamlessly across edges.

**Everything else** reads the 256²-per-face ground color cube (~390 m/texel),
which workers repaint in ~0.2 s whenever land, water, or climate change. Close
to the player, 390 m is too coarse, so the game queries the land directly
underfoot for local color and mountain shade.

### Contact shading

Ground-truth ambient occlusion (GTAO, Jimenez et al. 2016) measures how much
geometry within 2 m blocks each pixel. Two half-resolution compute passes trace
2 rotated directions per pixel (5 steps each way) through depth, then average
over same-surface neighbors to hide the pattern.

Because shading needs occlusion first, solid meshes within 120 m and the
nearest layer of [grass](grass.md) (full clumps within 50 m) render depth-only
ahead of the main pass. The main pass reuses that depth to avoid shading hidden
pixels (making dense grass cheaper); cutout meshes like hair are skipped, and
unmatched pixels default to open.

Contact shading dims indirect light only (the sun casts its own shadows), and
bright surfaces darken less to approximate multi-bounce light. It costs
1–1.5 ms GPU at 1470 × 700, and turns off above 300 m in the World Builder.

## Keeping the main thread free

Every WebGPU call crosses from wasm into JavaScript and is validated by the
browser. With hundreds of terrain patches, call count dominates CPU time, so
the renderer minimizes state changes and work:

| Technique | How it saves work |
|---|---|
| Interleaved vertex buffers | One buffer per mesh (17 floats/vertex: position, normal, tangent, UV, color, surface) — one bind per draw, not six |
| Dirty-checked uniforms | Meshes track last uploaded values and write straight from wasm memory with no JS array; static patches write almost nothing |
| Pipeline sorting | Opaque meshes sort by pipeline; pipelines and frame bind groups rebind only on change |
| Nearest-first opaque order | Draws closest meshes first so occluded mountains fail depth testing early (valley landing: 44 fps / 15–20 ms → 60 fps / 12 ms) |
| Frustum & planet culling | Skips spheres outside side/near planes or inside the planet's horizon cone (modeled under lowest ground) |
| Idle freeze | When paused or behind the menu, settles ~1 s with wind stopped for cloud blending, then stops drawing until resize or toggle |
| Alternating far shadows | Far shadow cascades update on alternate frames (see [Shadows](#shadows)) |

The [performance overlay](performance.md) reports draws vs. meshes, culled
counts, shadow draws, and uniform writes per frame.

## Shadows

One directional light casts shadows: the sun, or the moon after sunset. All
opaque meshes cast shadows; water receives them without casting. Indirect sky
and ground bounce still illuminate shadowed areas so shadows stay dark rather
than pitch black.

### Cascaded shadow maps

One shadow map cannot stay sharp at your feet and reach the horizon. The view
splits into **4 cascades**, each rendered into a 2048 × 2048 depth map from the
light's viewpoint.

![Cascaded shadow maps](diagrams/shadow-cascades.svg)

| Cascade | Ground reach | Texel size (wide / 20 mm) | Filter | Update cadence |
|---|---:|---:|---|---|
| 0 | ~9 m | ~1 cm / ~0.7 cm | PCSS (16 + 16 taps) | Every frame (holds player at default zoom) |
| 1 | ~27 m | ~4 cm / ~2.8 cm | PCSS (16 + 16 taps) | Every frame |
| 2 | ~155 m | ~22 cm / ~15 cm | Fixed 1.5-texel PCF | Alternate frames (instant on big move or motion) |
| 3 | ~1.5 km | ~2 m / ~1.4 m | Fixed 1.5-texel PCF | Alternate frames (instant on big move or motion) |

Gameplay's narrower 20 mm lens produces texels ~30 % finer than the wide view.
Shadow reach grows with altitude by 2 m per metre of height (up to 400 km from
orbit), pushing the near bound out as terrain recedes below.

- **No shimmer:** each cascade bounds its slice in a sphere snapped to whole
  texels in sun space, so camera turns never crawl shadow edges.
- **Off-screen casters & culling:** each map extends 6 km toward the sun so
  mountains behind you still shade valleys ahead; meshes draw only if their
  bounding sphere overlaps the cascade.
- **Far-cascade triggers:** alternating far cascades re-render immediately if a
  camera shift exceeds 5 % of slice size, or if the player or shuttle moves
  (> 0.5 m/s) or turns inside that slice (preventing frame-old shuttle
  self-shadow flicker).
- **Seams:** the last 10 % of each cascade blends into the next, and cascade 3
  fades smoothly to fully lit.

### Soft shadows: PCSS

![PCSS contact hardening and soft penumbra](diagrams/rendering-pcss-penumbra.svg)

Because the sun is a disc, shadows stay crisp near contact and soften with
distance. The two near cascades run per-pixel percentage-closer soft shadows
(PCSS):

1. **Blocker search:** 16 taps average the depth of occluders toward the sun.
2. **Penumbra:** blocker gap times the sun's apparent width (~1 cm blur per
   metre of gap) sets filter radius.
3. **Filtering:** 16 hardware 2 × 2 bilinear comparisons average final light.

The two far cascades skip blocker search for a fixed 1.5-texel filter since
their texels already exceed most penumbras. Rotating the Poisson-disc tap
pattern per pixel turns banding into fine noise.

### Acne and peter-panning

Slanted texels can cause surfaces to self-shadow ("acne"). Shadow passes add a
slope-scaled depth bias, and lookups offset 1.5 texels along the surface
normal. Both scale with texel size so near shadows stay tight and attached.

## Wireframe overlay

The top bar's wireframe toggle draws land and water triangle edges in white
over shaded terrain (leaving player and shuttle shaded).

Rather than building edge buffers, the line shader reads each mesh's index and
position storage buffers directly: vertex `v` picks an end of edge
`(v mod 6) / 2` of triangle `v / 6`. Lines depth-test, nudge 0.1 % toward the
camera to stop flicker, and draw last so water hides seabed wireframes.

## Trajectory overlay

Pressing `L` while flying toggles the **trajectory overlay**. It renders the
shuttle's predicted coasting and powered flight paths as 3 px screen-space
lines with round impact and escape markers, depth-tested and alpha-blended just
before the wireframe.

## Ambient occlusion view

The top bar's AO toggle replaces color and lighting with grayscale occlusion
(`white` = open, `black` = occluded) across all PBR meshes while sky and clouds
draw normally. It shows the product of horizon AO, mesh AO maps, and contact
shading, and works alongside wireframe.

Hills and valleys block up to 17 % of the sky, while canyon floors add up to
35 % darkening. Water and grass draw plain white so shade underneath shows
through — ground under grass reads gray to 50 m (Layer 0) and white beyond.

## Animated meshes

Skinned vertices follow up to four bones. Instead of adding skinning math to
shading, shadow, and wireframe shaders, a compute pre-pass runs whenever a pose
changes and writes posed positions, normals, and tangents into the mesh's
vertex buffer for all later passes.

The CPU computes the pose by blending playing clip transforms (position,
rotation, scale) by weight and multiplying matrices down the bone tree. Only
active skin joints (102 of 149 bones for the player) upload, and only on pose
change.

## Planet surfaces

![Triplanar projection and origin-wrapped sampling](diagrams/rendering-triplanar-wrap.svg)

Spherical quadtree terrain cannot use ordinary UVs without pole pinching or
seams, so planet patches use a dedicated path through the same PBR shader:

| Channel / feature | Behavior |
|---|---|
| Base color & triplanar albedo | Projected along 3 world axes (no UVs, no seams). 637 m tiles blend smoothly to their mean-color mip between 64 px and 16 px across so distant color comes cleanly from biomes. |
| Origin-wrapped sampling | Patch vertices stay local to patch origin (~64 km from planet center); textures and bumps wrap modulo ~2 km repeats, keeping ~0.1 mm precision in 32-bit floats. |
| Procedural bump & flat shading | Per-pixel 3D noise (zero texture memory). Octaves finer than ~2 px fade out to stop shimmer; octaves below 2 cm drop out. Flat shading derives face normals from screen-space derivatives without duplicating vertices. |
| Roughness | Arrives per vertex from biomes so finishes vary within one mesh (values from [Realistic defaults](terrain.md#realistic-defaults)). |
| Water ripple slot | Natural land is non-metallic (`0`). Water is also non-metallic and reuses that channel for ripple strength (`0.1` on calm lakes to `1.0` on open sea). |
| Alpha cutout | Cutout materials (e.g., hair) discard below `0.4` alpha in a double-sided pipeline, preserving early-Z on opaque terrain and props. |

## Textures

Color textures store sRGB data (decoded to linear on sample); data textures
(normals, roughness) store linear values. Every texture generates a full GPU
mip chain, and identical sources upload once and share memory.

## Camera

One orbit control drives the camera everywhere — around the planet, moon,
player, or shuttle. Sideways drags orbit the up axis, vertical drags pitch
toward it, and the scroll wheel zooms within target-specific bounds:

| Following | Closest | Default | Farthest |
|---|---:|---:|---:|
| Player | 1 m | 5 m | 15 m |
| Shuttle | 25 m | 35 m | 180 m |
| World Builder globe | ~510 m up (at default Strength) | ~95.6 km up | ~95.6 km up |
| Spawn point view | 25 m above shuttle | 180 m above shuttle | 19 km up |

- **Lens & showcase flights:** gameplay uses a 10–100 mm full-frame lens
  (default 20 mm; `Shift + scroll` or **Settings → Field of View**), while the
  World Builder fixes a wide 72° vertical FOV. Selecting **Moon**, **Shuttle**,
  or **Player** tabs smoothly flies the camera between the globe and that
  target.
- **Spherical stability:** as local "up" curves across the planet, the camera
  rotates minimally to match it without inheriting body roll — turning,
  looping, or crossing poles never flips or spins the view.
- **Mode axes:** gameplay locks upright to planet-outward (±85° pitch limit);
  the World Builder and moon lock north-up along the spin axis; spawn-point
  selection uses an unconstrained trackball so drags behave identically over
  poles.
- **Chase auto-center:** in gameplay, the camera rests behind the player or
  shuttle at 18° elevation. After 5 s without mouse input (resetting on
  movement key press/release on foot), it glides back behind you while held
  walk keys keep their heading so you never walk in circles.
- **Drag & collision:** drags turn 0.002 rad/px (scaled down near globes so
  ground tracks the cursor). A sphere cast from the target pulls the camera in
  front of blocking terrain, and a downward ray from 5 m above lifts the camera
  at least 0.6 m off slopes even if that temporarily overrides the min zoom.

![Chase camera terrain sphere cast and slope clearance](diagrams/rendering-camera-collision.svg)

## Graphics settings

Debug views live in the top bar; persistent graphics toggles live in the main
menu's **Settings** screen (remembered in the browser):

| Control | Location | Range / options | Effect |
|---|---|---|---|
| Wireframe | Top bar | On / Off | White triangle edges on land and water |
| Ambient Occlusion view | Top bar | On / Off | Grayscale combined occlusion on all PBR meshes |
| Grass LOD | Top bar | On / Off | Colors grass clumps by LOD tier ([Grass](grass.md#level-of-detail-view)) |
| Trajectory | Gameplay (`L`) | On / Off | 3 px coasting/powered flight paths and markers |
| Field of View | Settings / `Shift + scroll` | 10–100 mm (default 20 mm) | Full-frame gameplay camera lens |
| Shadows | Settings | On / Off | Toggles cascaded directional shadow maps |
| Grass | Settings | On / Off | Toggles instanced grass scattering and rendering |
| Ambient Occlusion | Settings | On / Off | Toggles screen-space GTAO contact shading |

## Not yet implemented

- Color bleeding between touching surfaces (contact shading only darkens).
- Point-light shadows, or simultaneous sun and moon shadows.
- GGX-prefiltered environment maps (reflections currently sample plain mips).
- Full glTF alpha modes and `doubleSided` flags: `MASK` and `BLEND` both set
  double-sided and use a fixed `0.4` cutout when base-color alpha is `1`
  (blending only below `1`), ignoring custom `alphaCutoff` and `doubleSided`.
