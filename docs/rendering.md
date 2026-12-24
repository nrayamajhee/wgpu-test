# Rendering

The [`Renderer`](api/wgpu_test/renderer/struct.Renderer.html) is a compact
WebGPU engine with one physically based shader for every mesh, plus a skybox.
Its main challenges come from scale: a 2 m player on a 63.7 km planet, viewed
from a few centimetres up to orbit.

## Depth at planetary scale: reversed-Z

Standard depth buffers pack most precision close to the camera, causing distant
terrain to flicker (z-fighting). The renderer uses **reversed-Z** instead
(configured in [`Viewport`](api/wgpu_test/renderer/viewport/struct.Viewport.html)):

- **Inverted range:** the near plane maps to `1` and infinity to `0`.
- **32-bit float depth:** floating-point precision is densest near zero, now in
  the distance, spreading accuracy evenly from feet to horizon.
- **No far plane:** the skybox draws at depth `0` (infinity), filling only
  uncovered pixels.

![Standard depth vs reversed-Z float precision](diagrams/rendering-reversed-z.svg)

## Draw order and transparency

Each frame runs in three stages: pre-pass compute and depth work, one main
render pass, and a post-pass that composites clouds, tone-maps real light into
[colors](#exposure), and draws HUD-style world overlays on top.

```mermaid
flowchart LR
  subgraph Pre["1. Pre-pass"]
    direction TB
    P1["Atmosphere LUTs"] --> P2["Cloud weather & shade"]
    P2 --> P3["Grass cull"]
    P3 --> P4["Skinning"]
    P4 --> P5["Shadow cascades (1–4)"]
    P5 --> P6["Near depth & Contact AO"]
  end

  subgraph Main["2. Main render pass"]
    direction TB
    M1["Skybox"] --> M2["Opaque PBR"]
    M2 --> M3["Alpha-cutout PBR"]
    M3 --> M4["Grass (2 indirect draws)"]
    M4 --> M5["Transparent water"]
    M5 --> M6["Wireframe & Collision"]
  end

  subgraph Post["3. Post-pass"]
    direction TB
    C1["Cloud ray-march"] --> C2["Temporal resolve"]
    C2 --> C3["Composite"]
    C3 --> C4["Water in the way (underwater only)"]
    C4 --> C5["Measure & tone map"]
    C5 --> C6["Flight lines & prompts"]
  end

  Pre --> Main --> Post
```

Before the main pass, the engine updates the
[atmosphere's tables](atmosphere.md#tables-instead-of-rays), updates
[cloud](clouds.md#drawing-them) weather and shade maps, runs
[grass](grass.md#drawing) culling, poses changed [skinned meshes](#animated-meshes),
renders [shadow cascades](#shadows), and (when enabled) runs the near depth
pass (opaque meshes within 120 m plus near grass) and
[contact shading](#contact-shading).

The main render pass executes in five steps:

1. **Opaque & grass:** skybox, opaque PBR meshes, alpha-cutout PBR meshes
   (double-sided surfaces like hair, discarding texels below `0.4` alpha in a
   separate pipeline so opaque meshes keep hardware early-Z), and grass (2
   indirect draws).
2. **Transparent back faces:** drawn only underwater, with their own depth
   pre-pass so far wave backs never blend over near ones.
3. **Transparent front depth pre-pass:** writes front-face depth with color
   writes off.
4. **Transparent front faces:** shades only pixels at or in front of that
   depth.
5. **Scene debug overlays:** optional **wireframe overlay**
   and **collision shapes** ([`CollisionView`](api/wgpu_test/renderer/collision/struct.CollisionView.html)),
   depth-tested against the scene.

After the main pass, cloud ray-march, temporal resolve, and fullscreen
composite draw [clouds](clouds.md#drawing-them) against the frame's depth
buffer. While underwater (outside AO view), a fullscreen fog pass dims the
image by distance and adds water glow. Histogram measurement and ACES tone
mapping then convert real light to screen colors, and finally the **trajectory
& airfield lines** (`L`/`M`), **key prompts**, and **runway labels** (`M`) draw
last over the tone-mapped image. Clouds stay visible in wireframe and ambient
occlusion views.

Water is double-sided so it reads cleanly from underwater; hiding back faces
above water prevents a second sun glint off the far side of the ocean. Its
depth pre-pass shades only the nearest surface so hanging seam skirts stay
hidden unless plugging a real crack; upward skirts handle the underwater view (at
the surface, each half of the picture gets its own),
and opaque seabed draws first so it shows through.

![Double-sided water depth pre-pass above and underwater](diagrams/rendering-water-depth.svg)

With the camera below the waves, the view also goes through [the water itself](#underwater).

## Lighting

All meshes share the glTF metallic-roughness PBR model (Cook-Torrance with GGX
distribution, Smith geometry, and Schlick Fresnel). Non-metals reflect 4 %
head-on (`F0`), while water overrides this to 2 %.

| Source | Details | Where computed |
|---|---|---|
| Direct sun / moon | Up to 4 suns; strength 8 above air (sunlit grass and sand sit in mid-tones); casts shadows | Main pass (with atmosphere transmittance) |
| [Lamps](#lamps) | Up to 16 spot and point lights near the camera; unshadowed | Main pass |
| Sky irradiance & environment cube | Sky, ground, and stars around the camera; rough reflections sample blurred mips with an analytic split-sum BRDF fit | [`Atmosphere`](api/wgpu_test/renderer/atmosphere/struct.Atmosphere.html) compute passes |
| Ground color cube & underfoot blend | 256²/face ([`ColorMap`](api/wgpu_test/world/planet/color_map/struct.ColorMap.html), ~390 m/texel) for non-land objects and reflections; altitude picks blurrier mips; near player queries exact ground underfoot and mountain shade | Idle workers (~0.2 s on terrain/climate change) |
| Horizon AO & canyon darkening | 8-direction ray check on a shared 3-triangle-wide globe grid + up to 35 % extra canyon-floor occlusion; stored in vertex tangent (≤ 15 % patch build cost) | Workers, per land vertex |
| Contact shading | Screen-space GTAO (2 m radius) darkening corners, feet, and grass bases | [`ContactShading`](api/wgpu_test/renderer/contact/struct.ContactShading.html) half-res GPU compute (2 passes) |

Aerial haze blends over each shaded surface. The result is real light, which
[exposure](#exposure) turns into colors on screen. The World Builder is lit like
the game, but its moonlight and starlight are 100 times as strong: a full moon there
is a quarter of the noon sun, so the night side can be seen to work on.
**Moonlight** and **Starlight** on its Atmosphere tab make either stronger or
weaker, there and in the game.

### Lamps

Lamps shine an oval beam, a rectangular one with crisp edges, or all round, and
fade to nothing at their reach:

| Where | Lamps | Switch |
|---|---|---|
| Shuttle | Two very wide, strong ovals ahead, for 1.2 km in clear air; rectangular floods along both sides and at the tail, which light the hull and the ground beside it | `K` or **Lights**, aboard |
| Car | Two wide oval headlights, dipped a little | `K` or **Lights**, driving |
| Hangar | Three rectangular lamps in the roof, four round ones on the walls | Always on |

They cast no shadows, but the hangar's walls stop them: lamps inside only reach out
through the open door, and lamps outside only shine in through it. Under water their
light fades along its way like any other, so they show what's near when the deep is dark.

## Underwater

During gameplay, crossing below the waves enables
[`Underwater`](api/wgpu_test/renderer/water/struct.Underwater.html), changing
four things about how the scene looks. None of them costs anything while the
camera is well above water.

Right at the surface the view is split: every pixel that starts below the water
gets all of this, those above it none. The line between them follows the slope of
the wave the camera's in. Water climbs the lens along it, and that rim bends the
view like a small lens: under the line it shows what's above, upside down and half
as high, and that blurs and melts into the water further down. It's drawn while
[tone mapping](#exposure), which reads the finished picture anyway, and only
while the line is in view.

![Light dimmed by depth, the sky's window overhead, and light gathered by waves](diagrams/rendering-underwater.svg)

- **Fog:** water swallows light over distance, red within a few metres and blue
  last, and sends a little of its own color back. One full-screen step does this
  for the finished picture from each pixel's distance, so everything fades the
  same way. The water's own light falls off with depth too: it glows when you
  look up, and goes dark when you look down.
- **Depth:** sun, moon and sky light dim on their way down too, losing their red in
  the first few metres and the rest more evenly after. A tenth is left at 50 m and a
  thirtieth at 100 m, so the deep is nearly black: turn the lamps on (`K`).
  Forward-scattered water light fills in shadows with depth (up to 35 % of
  direct light, over a ~6 m depth scale).
- **Caustics:** waves gather sunlight into a moving web of bright lines. Each
  frame a grid of sunbeams goes down through a 10 m piece of waves, bent by their
  slopes, and is drawn where it lands: the more its cells shrink, the brighter
  they are, and where the light folds over itself it adds up. That's done for four
  depths, and each lit point looks up the web for its own, along the sunbeam that
  reaches it. The web multiplies the sunlight itself, so shadows and clouds switch
  it off, and the moon makes a faint one. The lines are sharpest 4 to 6 m down,
  split in two below, and blur out over about 25 m. They fade out between 35 m and
  90 m from the camera, where they'd only flicker. The piece is laid out twice, the
  second time turned, in patches, so it doesn't look tiled. It takes about 0.3 ms of
  GPU time a frame on the Mac it was measured on, and is skipped when the camera is
  out of the water, no sun or moon is up, or it's more than 200 m deep.
- **The surface from below:** water bends the whole sky into a round window
  about 97° wide, with the sun and moon spread by fine ripples and Fresnel
  reflection brightening toward the rim. Outside the window, the surface is a
  mirror. Over shallows it shows the sand below with the light the waves gather on
  it, broken up by the ripples; the farther down the floor is, or the flatter you
  look, the more of it the water swallows, down to its own dark blue. Only the
  ground is mirrored, not you, your car or its lights. Under polar sea ice, the
  surface becomes an opaque lid that blocks the sky and lets only a dim tinted glow
  (~15 % of surface light) through.

| | Red | Green | Blue |
|---|---|---|---|
| Lost toward the eye, per metre, near the surface | 0.05 | 0.02 | 0.016 |
| Lost toward the eye, per metre, in the deep | 0.017 | 0.013 | 0.012 |
| Lost on the way down, per metre, in the first ~15 m | 0.14 | 0.072 | 0.06 |
| Lost on the way down, per metre, below that | 0.03 | 0.03 | 0.03 |

The fog takes its color from the water color set in the World Builder. Seen from
above, water keeps one fixed transparency, and what's under it shows no caustics.

## Exposure

Noon is ~3,000 times brighter than a moonless night, far more than a display
can show. The scene renders in real light into 16-bit floats, and
[`Exposure`](api/wgpu_test/renderer/exposure/struct.Exposure.html) adapts how
much light virtual eyes let in:

```mermaid
flowchart LR
  A["Scene, clouds &<br/>underwater fog"] --> B["Measure 128 × 72 points<br/>into a histogram"]
  B -- "a frame or two later" --> C["Eyes open or close<br/>toward target"]
  C -- "exposure" --> A
  A --> D["Fade colors in the dark,<br/>tone map (ACES)"] --> E["Flight lines<br/>& labels"] --> F["Screen"]
```

- **Measuring:** average brightness in stops (doublings of light), center-weighted
  up to 4×. The darkest and brightest tenths are ignored so neither the sun nor
  a starry sky skews the reading.
- **Partial adaptation:** compensates for 60 % of light changes—full adaptation
  would make night look like a gray day.
- **Speed:** ~0.5 s adapting into light, ~4 s into darkness (walk into the
  hangar and close the door to see it).
- **Dark vision:** surface colors desaturate up to 80 % toward cool gray under
  starlight and partly under moonlight, leaving the sky and stars untouched.
- **In space:** locked to day exposure since sunlit hulls are always at full
  brightness; at night the moon is capped well below the ground's exposure, so it's
  bright white but keeps its darker seas.

| | Light on the ground, vs. noon sun | In reality |
|---|---|---|
| Full moon | 1/400 | 1/400,000 |
| Moonless night sky | 1/3,000 | 1/100,000,000 |

## Indirect light

Surfaces receive light from the sky and bounced off the ground across three
scales: terrain valleys, planet-wide ground bounce, and metre-scale contact
creases.

![Indirect lighting, horizon openness, and contact shading](diagrams/indirect-lighting-ao.svg)

**Land** blends sky and ground bounce via `sky_share = open × facing_up`:
`sky × sky_share + ground × nearby_color × (1 − sky_share)`, plus starlight
scaled by `open`. A valley beneath a red cliff reads darker and
redder, and sun shadows dim local bounce too. Workers sample heights and colors
on a shared globe grid so neighboring patches match seamlessly across edges.

**Everything else** reads the 256²-per-face ground color cube (~390 m/texel),
blended close to the player with exact underfoot ground color and mountain
shade.

**In the hangar**, light enters only through the doorway. Each interior point
receives sky and outside pavement light proportional to the open doorway's
solid angle (Lambert's form factor of a rectangle), plus an even interior bounce
glow. Closing the door narrows both down to a faint 5 % floor so it is never
pitch black.

### Contact shading

Ground-truth ambient occlusion (GTAO, Jimenez et al. 2016;
[`ContactShading`](api/wgpu_test/renderer/contact/struct.ContactShading.html))
measures how much geometry within 2 m blocks each pixel. Two half-resolution
compute passes trace 2 rotated directions per pixel (5 steps each way) through
depth, then average over same-surface neighbors to hide the pattern.

Solid meshes within 120 m and Layer 0 [grass](grass.md) (out to active Full
Detail distance, 50 m on High) render depth-only ahead of the main pass; with
MSAA off, the main pass reuses that depth to avoid shading hidden pixels (under
MSAA 4x, the main pass uses its own 4-sample depth buffer). Cutout meshes like
hair are skipped, and unmatched pixels default to open. Contact shading dims
indirect light only (bright surfaces darken less to approximate multi-bounce
light), costs 1–1.5 ms GPU at 1470 × 700, and turns off above 300 m in the
World Builder.

## Keeping the main thread free

Every WebGPU call crosses from wasm into JavaScript and is validated by the
browser. With hundreds of terrain patches, call count dominates CPU time, so
the renderer minimizes state changes and work:

| Technique | How it saves work |
|---|---|
| Interleaved vertex buffers | One buffer per mesh (17 floats/vertex: position, normal, tangent, UV, color, surface) — one bind per draw, not six |
| Packed uniform blocks | Meshes pack into shared 1,024-slot uniform blocks uploaded in contiguous dirty spans, skipping writes when camera and meshes are still |
| Pipeline sorting | Opaque meshes sort by pipeline; pipelines and frame bind groups rebind only on change |
| Nearest-first opaque order | Draws closest meshes first so occluded mountains fail depth testing early |
| Frustum & planet culling | Skips spheres outside side/near planes or hidden behind the planet's horizon cone |
| Idle freeze & far-shadow caching | Halts drawing after ~1 s when paused/menu-idle and throttles far shadow cascades ([Performance](performance.md#gpu-and-idle-savings)) |

## Shadows

One directional light casts shadows: the sun, or the moon after sunset. All
opaque meshes cast shadows, but for the runway and taxiway, which lie flat on the
ground; water receives them without casting. Indirect sky
and ground bounce still illuminate shadowed areas.

### Cascaded shadow maps

One shadow map cannot stay sharp at your feet and reach the horizon.
[`Shadows`](api/wgpu_test/renderer/shadows/struct.Shadows.html) splits the view
into up to **4 cascades** (on High), each rendered into a 2048 × 2048 depth map
from the light's viewpoint.

![Cascaded shadow maps](diagrams/shadow-cascades.svg)

| Cascade | Ground reach | Texel size (wide / 20 mm) | Filter | Update cadence |
|---|---:|---:|---|---|
| 0 | ~9 m | ~1 cm / ~0.7 cm | PCSS (16 + 16 taps) | Every frame (holds player at default zoom) |
| 1 | ~27 m | ~4 cm / ~2.8 cm | PCSS (16 + 16 taps) | Every frame |
| 2 | ~155 m | ~22 cm / ~15 cm | Fixed 1.5-texel PCF | Every 4th frame quiet (2nd if a moving caster overlaps; every frame if moving inside or drifted) |
| 3 | ~1.5 km | ~2 m / ~1.4 m | Fixed 1.5-texel PCF | Every 4th frame quiet (2nd if a moving caster overlaps; every frame if moving inside or drifted) |

Gameplay's narrower 20 mm lens produces texels ~30 % finer than the wide view.
Shadow reach grows with altitude by 2 m per metre of height (up to 400 km from
orbit), pushing the near bound out as terrain recedes below.

- **No shimmer:** each cascade slice bounds in a sphere snapped to whole texels
  in sun space so camera turns never crawl shadow edges.
- **Off-screen casters & culling:** each map extends 6 km toward the sun so
  mountains behind you still shade valleys ahead; meshes draw only if their
  bounding sphere overlaps the cascade.
- **Far-cascade triggers:** cascades 2 and 3 stagger updates every 4th frame
  when quiet, step up to every 2nd frame when a moving body casts into the map
  from outside the slice, and re-render immediately if the cascade shifts > 5 %
  or resizes > 1 %, or if the player, car, or shuttle moves (> 0.5 m/s) or turns
  inside that slice.
- **Seams:** the last 10 % of each cascade blends into the next, and the far
  cascade fades smoothly to fully lit.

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

### Shadow quality

The figures above are for High. **Settings** has three levels plus **Custom**:

| Level | Maps | Resolution | Distance on ground | Softness | Samples |
|---|---:|---:|---:|---:|---:|
| Low | 2 | 1024 | 250 m | 0 (1.5-texel blur everywhere) | 4 |
| Medium | 3 | 2048 | 700 m | 1 (PCSS) | 8 + 8 |
| High | 4 | 2048 | 1.5 km | 1 (PCSS) | 16 + 16 |
| Custom | 1–4 | 512–4096 | 50 m–5 km | 0–4 | 1–16 |

**Off** saves by far the most; Low, Medium, and High are close in speed and
differ mostly in appearance. Objects under 4 texels wide in a map are skipped
(e.g. player and car in the farthest cascade). Resolution 4096 uses 256 MB;
shorter distances pack finer texels over less ground.

### Acne and peter-panning

Slanted texels can cause surfaces to self-shadow ("acne"). Shadow passes add a
slope-scaled depth bias, and lookups offset 1.5 texels along the surface
normal. Both scale with texel size so near shadows stay tight and attached.

## Wireframe overlay

The top bar's wireframe toggle draws every triangle edge in white over the shaded
scene: land, grass, water, moon, player, car, shuttle, hangar and airfield. Where triangles are smaller than a pixel, the lines merge into
solid white. Rather
than building edge buffers, the wireframe shader reads each mesh's index and
position storage buffers directly: vertex `v` picks an end of edge
`(v mod 6) / 2` of triangle `v / 6`. Lines depth-test, nudge 0.1 % toward the
camera to prevent flicker, and draw after water so water hides seabed lines.

<div class="shots">
<figure><a href="screenshots/20-wireframe.png"><img src="screenshots/20-wireframe.png" alt="White triangle edges showing through grass and on distant hills" loading="lazy"></a><figcaption>Wireframe on the ground: edges show between the grass and on the distant hills.</figcaption></figure>
</div>

## Key prompts & runway labels

World prompts by the car, shuttle, and hangar door—plus airfield runway labels
—are rendered by [`Signs`](api/wgpu_test/renderer/signs/struct.Signs.html) in
the post-pass so they stay legible over clouds and terrain. Prompts hold a
constant 14 px screen size at every distance so they stay readable near or far.

Text uses a startup signed-distance-field font atlas generated from browser
2D canvas glyphs, keeping edges and drop shadows sharp at any scale, with key
caps drawn analytically in the shader.

## Trajectory & airfield lines

Pressing `L` (predicted path) or `M` (lines to and from the runway) draws 3 px screen-space
paths and round impact/escape markers via
[`TrajectoryLines`](api/wgpu_test/renderer/trajectory/struct.TrajectoryLines.html).
They render in the post-pass—after clouds and tone mapping—depth-tested against
terrain so they show through clouds without piercing hills.

## Collision view

The top bar's box button ([`CollisionView`](api/wgpu_test/renderer/collision/struct.CollisionView.html))
draws the edges of the exact shapes in Rapier at the end of the main pass:

| Shape | Color | What to expect |
|---|---|---|
| Player | Orange | Capsule starting 25 cm above the soles (hidden while driving or flying) |
| Player's legs | Blue | Support post from capsule to soles—not a collider; ground is sampled with a ray so the capsule never snags triangle edges |
| Car | Orange | Simplified body hull (wheels feel terrain via separate suspension rays) |
| Shuttle | Orange | Nine convex hull pieces (terrain is felt by ~100 separate feeler rays) |
| Airfield & terrain | Green | Runway, taxiway, hangar walls, sliding door panels, flanking buildings, plus terrain triangles within 300 m of focus |

Moving-body lines (orange, plus the player's blue leg post) show faintly
through foreground geometry since most sit slightly inside the visual model.
Works alongside wireframe.

## Ambient occlusion view

The top bar's AO toggle replaces color and lighting with grayscale occlusion
(`white` = open, `black` = occluded) across all PBR meshes while sky and clouds
draw normally. It shows the product of horizon AO, mesh AO maps, and
[contact shading](#contact-shading)—and inside the hangar, the open doorway's
light share plus its 5 % bounce floor—and works alongside wireframe.

Hills and valleys block up to ~17 % of the sky on default terrain, while canyon
floors add up to 35 % darkening. Grass and above-water sea draw plain white so
shade underneath shows through—ground under grass reads gray to Layer 0's reach
and white beyond. Underwater, AO view skips the fog pass while the ocean
underside still renders from below.

<div class="shots">
<figure><a href="screenshots/21-ambient-occlusion.png"><img src="screenshots/21-ambient-occlusion.png" alt="Grayscale ambient occlusion view of the player in grass" loading="lazy"></a><figcaption>The ambient occlusion view: grass is white, and the ground shaded beneath it shows through.</figcaption></figure>
</div>

## Animated meshes

Skinned vertices follow up to four bones. Instead of adding skinning math to
shading, shadow, and wireframe shaders, a [`Skin`](api/wgpu_test/renderer/skin/struct.Skin.html)
compute pre-pass runs whenever a pose changes and writes posed positions,
normals, and tangents into the mesh's vertex buffer for all later passes.

On the CPU, [`Rig`](api/wgpu_test/renderer/rig/struct.Rig.html) blends active
clips by weight and multiplies matrices down the bone tree. Only active skin
joints (102 of 149 bones for the player) upload, and only when the pose changes.

## Planet surfaces

![Triplanar projection and origin-wrapped sampling](diagrams/rendering-triplanar-wrap.svg)

Spherical quadtree terrain cannot use ordinary UVs without pole pinching or
seams, so planet patches use a dedicated path through the same PBR shader:

| Channel / feature | Behavior |
|---|---|
| Base color & triplanar albedo | Projected along 3 world axes (no UVs, no seams). 637 m tiles blend smoothly to their mean-color mip between 64 px and 16 px across so distant color comes cleanly from biomes. |
| Origin-wrapped sampling | Patch vertices stay local to patch origin (~64 km from planet center); textures and bumps wrap modulo ~2 km repeats, keeping ~0.1 mm precision in 32-bit floats. |
| Procedural bump & flat shading | Per-pixel 3D noise (zero texture memory). Octaves finer than ~2 px fade out to stop shimmer; octaves below 2 cm drop out. Flat shading derives face normals from screen-space derivatives without duplicating vertices. |
| Roughness | Arrives per vertex from biomes so finishes vary within one mesh ([Realistic defaults](terrain.md#realistic-defaults)). |
| Water ripple slot | Land and water are non-metallic (`0`); water reuses that channel for ripple strength (`0.1` on calm lakes to `1.0` on open sea). |
| Alpha cutout | Cutout materials (e.g., hair) discard below `0.4` alpha in a double-sided pipeline, preserving early-Z on opaque meshes. |

## Textures

Color textures store sRGB data (decoded to linear on sample); data textures
(normals, roughness) store linear values. Every texture generates a full GPU
mip chain, and identical texture sources upload once and share GPU memory.

## Camera

One orbit control ([`Viewport`](api/wgpu_test/renderer/viewport/struct.Viewport.html),
exported to the GPU as an eye-relative [`EyeView`](api/wgpu_test/renderer/viewport/struct.EyeView.html))
drives the camera everywhere—around the planet, moon, player, car, or shuttle:

| Following | Closest | Default | Farthest |
|---|---:|---:|---:|
| Player | 1 m, then [first person](movement.md#first-person) | 5 m | 15 m |
| Car | 4.5 m | 9 m | 40 m |
| Shuttle | 25 m | 50 m | 180 m |
| World Builder globe | ~510 m up (at default Strength) | ~95.6 km up | ~95.6 km up |
| Spawn Select | 25 m above shuttle | 180 m above shuttle | 19 km up |

- **Lens & showcase flights:** gameplay uses a 10–100 mm full-frame lens
  (default 20 mm; `Cmd`/`Ctrl` + scroll or **Settings → Field of View**), while
  the World Builder fixes a wide 72° vertical FOV. Showcase tabs smoothly fly
  between targets ([World Builder](world-builder.md#the-shuttle-the-car-and-the-player)).
- **Spherical stability:** as local "up" curves across the planet, the camera
  rotates minimally without inheriting body roll—turning, looping, or crossing
  poles never flips the view.
- **Mode axes:** gameplay locks upright to planet-outward (±85° pitch limit);
  the World Builder and moon lock north-up along the spin axis; Spawn Select
  uses an unconstrained trackball so drags behave identically over poles.
- **Chase auto-center:** in gameplay, [`Chase`](api/wgpu_test/game/chase/struct.Chase.html)
  rests behind the active target at 18° elevation. After 3 s without mouse
  input, it glides back behind you while held walk keys keep their heading so
  you never walk in circles.
- **First person:** the same orbit at zero distance, centered on the character's
  eyes instead of its head, so the mouse, pitch limit, and lens work alike. The
  camera takes 0.35 s to move between the two. The parts of the character that
  hang from the neck are skipped in every pass the camera sees but still drawn
  into the shadow maps.
- **Drag & collision:** drags turn 0.002 rad/px (scaled down near globes so
  ground tracks the cursor). A sphere cast pulls the camera in front of
  blocking geometry, wall clearance swings it up or closer to stay on the
  target's side of walls (such as inside the hangar), and a downward ray from
  5 m above lifts it at least 0.6 m off slopes even if that overrides min zoom.

![Chase camera terrain sphere cast and slope clearance](diagrams/rendering-camera-collision.svg)

<div class="shots">
<figure><a href="screenshots/37-field-of-view.png"><img src="screenshots/37-field-of-view.png" alt="Shuttle in orbit through a longer lens with a field of view readout" loading="lazy"></a><figcaption><code>Cmd</code>/<code>Ctrl</code> + scroll zooms the lens, with the readout at the bottom.</figcaption></figure>
</div>

## Anti-aliasing

With **MSAA 4x** the main pass draws into 4-sample color and depth textures,
shading each pixel once and resolving samples into the 16-bit HDR buffer before
clouds, underwater fog, and tone mapping onto the canvas. Cut-out materials use
alpha-to-coverage so textured edges smooth cleanly.

```mermaid
flowchart LR
  Near["Near depth (1 sample)"] --> Contact["Contact shading"] --> Main
  Main["Main pass (4 samples)"] -- resolve --> HDR["16-bit HDR buffer"]
  Main -- "depth, first sample" --> Depth["Plain depth"] --> Post["Clouds, underwater fog & exposure"]
  HDR --> Post --> Canvas
```

WebGPU has no 2x MSAA. Switching rebuilds the main pass pipelines while keeping
the world loaded.

See [World Builder → Top-bar toggles](world-builder.md#top-bar-debug--view-toggles)
and [Settings](world-builder.md#settings) for all debug views and graphics
quality controls.

## Not yet implemented

- Color bleeding between touching surfaces (contact shading only darkens).
- Point-light shadows, or simultaneous sun and moon shadows.
- GGX-prefiltered environment maps (reflections currently sample plain mips).
- Full glTF alpha modes and `doubleSided` flags: `MASK` and `BLEND` both set
  double-sided and use a fixed `0.4` cutout when base-color alpha is `1`
  (blending only below `1`), ignoring custom `alphaCutoff` and `doubleSided`.
