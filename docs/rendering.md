# Rendering

The renderer is a small WebGPU engine with one physically based shader for
every mesh, plus a skybox. Most of the interesting parts exist because of the
scale: a 2 m player on a 63.7 km planet, seen from a few centimetres up to orbit.

## Depth at planetary scale: reversed-Z

A standard depth buffer spends most of its precision just in front of the
camera. Far terrain then flickers as surfaces fight over the same depth values
(z-fighting).

The renderer uses **reversed-Z** instead:

- **Depth runs backwards:** the near plane maps to 1 and infinity to 0.
- **Float storage:** depth is stored as a 32-bit float.
- **No far plane:** the projection has none.

Floats are densest near zero, which now sits in the distance. Precision ends up
spread almost evenly with distance, from the player's feet to the horizon. The
skybox is drawn at depth 0, exactly at infinity, so it only fills pixels nothing
else covered.

## Draw order and transparency

Each frame runs in three stages: pre-pass compute and depth work, one main render pass, and a post-pass cloud composite.

```mermaid
flowchart TD
  subgraph Pre["Pre-pass"]
    direction LR
    P1["Atmosphere LUTs"] --> P2["Cloud weather & shade"]
    P2 --> P3["Grass cull"]
    P3 --> P4["Skinning"]
    P4 --> P5["Shadow cascades (2–4 passes)"]
    P5 --> P6["Near depth (opaque + near grass) & Contact shading"]
  end

  subgraph Main["Main render pass"]
    direction LR
    M1["Skybox"] --> M2["Opaque PBR"]
    M2 --> M3["Alpha-cutout PBR"]
    M3 --> M4["Grass (4 indirect draws)"]
    M4 --> M5["Transparent back/front (with depth pre-pass)"]
    M5 --> M6["Trajectory overlay"]
    M6 --> M7["Wireframe"]
  end

  subgraph Post["Post-pass"]
    direction LR
    C1["Cloud ray-march"] --> C2["Temporal resolve"]
    C2 --> C3["Composite"]
  end

  Pre --> Main --> Post
```

Before the main render pass, the frame updates the
[atmosphere's tables](atmosphere.md#tables-instead-of-rays), updates the
[clouds'](clouds.md#drawing-them) weather and shade maps, runs
[grass](grass.md#drawing) culling, poses any changed
[skinned meshes](#animated-meshes), renders 2 to 4 [shadow maps](#shadows)
(depth-only), and near the ground runs the near depth pass (solid opaque meshes
within 120 m plus near grass) and [contact shading](#contact-shading).

The main pass draws in five steps:

1. **Skybox**, then **opaque PBR** meshes, then **alpha-cutout PBR** meshes
   (double-sided surfaces with holes, such as hair, discarding texels below an
   alpha cutoff of 0.4 in a separate pipeline so ordinary opaque meshes keep
   hardware early-Z depth rejection), then **grass** (four indirect draws, one
   per layer).
2. **Back faces** of double-sided transparent meshes, with a depth pre-pass of
   their own (drawn only while underwater).
3. **Depth pre-pass:** the depth of the front faces of double-sided
   transparent meshes, with color writes off.
4. **Front faces** of transparent meshes, passing only at or in front of that
   depth.
5. **Overlays:** the **trajectory overlay** (`L`, 3 px screen-space flight-path
   lines and round markers) and, when enabled, the **wireframe overlay**.

After the main pass, two cloud compute passes (ray-march and temporal resolve)
and a fullscreen composite pass draw the [clouds](clouds.md#drawing-them) on
top, using the depth the frame left (the other two cloud compute passes —
weather and shade — ran ahead of the main pass). Clouds stay drawn in the
wireframe and ambient occlusion views; the wireframe covers land and water
alone, while the ambient occlusion view applies to every PBR mesh.

The water is double-sided so it looks right from below. Back faces are drawn
only while the camera is below the waves: from above they would be the far
side of the ocean (with a second sun glint). Drawing them before the front
faces means the far side of a wave never blends on top of the near side.

The pre-pass means only the nearest water surface at each pixel is shaded.
Without it, every water layer behind it would blend in too: the seam skirts
hanging below patch edges showed through the translucent surface as dark
lines. Now a skirt only shows where it fills a real crack, and there it
shades like the surface. From below, hanging skirts would stand in front of the
surface, so water patches also have a set rising above it. Only the set behind
the surface is drawn, and the back faces get a depth pre-pass of their own. The seabed and terrain behind the water are opaque
and drawn first, so they still show through.

## Lighting

Surfaces use the glTF metallic-roughness model:

- **Direct light:** Cook-Torrance (GGX distribution, Smith geometry, Schlick
  Fresnel). It comes from up to four suns and eight point lights.
- **Reflectance:** a non-metal reflects 4 % of light head-on (F0), as glTF
  assumes, unless its material overrides reflectance: water reflects 2 %.
- **Indirect light:** from the [sky and ground](atmosphere.md#what-it-lights),
  and for reflections a cube of the sky, ground and stars around the camera. Rough
  surfaces sample blurrier mip levels of it, and an analytic fit of the
  split-sum BRDF replaces the usual lookup texture. See
  [Indirect light](#indirect-light).
- **Air:** haze between the camera and the surface goes on top.
- **Output:** linear HDR, scaled by 0.6 by day (what the curve is made for:
  at full strength it turns every color pale), ACES tone-mapped, then written to an sRGB target that
  encodes gamma in hardware.

The sun's strength is 8 above the air (linear, before tone mapping), bright enough that sunlit grass and sand sit in the tone
curve's mid-tones. The builder uses a brighter fill light than the game. That makes the globe
readable from orbit while gameplay keeps deep shadows on the night side.

## Indirect light

Light also arrives from the sky and off the ground. Which of the two a surface
sees, and what color that ground is, is worked out at three sizes:

| Size | What | Where it's worked out |
|---|---|---|
| Hills and valleys | Share of the sky the land hides, and the color of the land in view | By the workers, for every vertex |
| The ground below | Its color, for everything that isn't land | A map of the whole planet |
| Where things touch | The soft shade in corners and under feet | On the GPU, for every other pixel |

**Land** blends sky and ground light by how open the sky is and how much the
surface normal faces upward: `sky_share = open × facing_up`, giving
`sky × sky_share + ground light × nearby color × (1 − sky_share)`, plus
starlight and ambient light scaled by `open`. A valley under a red cliff is
darker than the plain, and redder. While building a patch, the workers look out
in 8 directions from each vertex. Heights and colors come from a grid fixed to
the globe, three triangles wide, so patches share most of the work and agree
along their edges. Canyon floors also add up to 35 % extra sky occlusion on top
of that horizon check. This adds up to about 15 % to the time a patch takes,
except for the few coarsest. The result travels in the vertex tangent, which
triplanar surfaces don't use. Where the sun is hidden, the light off the
surrounding land is dimmed too: much of it lies in the same shadow.

**Everything else** reads the ground color map: a cube of 256² texels a face,
about 390 m each. The workers paint it when no patches wait for them, which
takes them about a fifth of a second, and only when the land, water or climate
change. The higher something is, the more ground it sees, and the blurrier the
mip level it reads. Reflections use the map as well. Near the player 390 m is
far too coarse, so the game asks the land itself for the color underfoot, and
whether a mountain shades it.

### Contact shading

Ground-truth ambient occlusion (GTAO, Jimenez et al. 2016) finds how much of its
surroundings each pixel sees past anything within 2 m. It runs in two compute
passes at half resolution:

1. Look along 2 lines through the pixel, 5 steps each way, for the highest
   things in the depth buffer. The lines turn from pixel to pixel.
2. Average over the neighbors on the same surface, which hides the pattern.

The passes need the depth before anything is shaded, so solid meshes within 120 m are
drawn once more ahead of the frame, depth only, and so is the nearest layer of
[grass](grass.md) (full clumps, within 50 m): the clumps shade the ground between them
and each other's lower blades as the player shades the ground at their feet. The main
pass keeps that depth, and shades each of those pixels once; for the grass that's
cheaper than without it, as blades hidden behind others are no longer shaded. Meshes
with see-through parts (hair) are left out, and pixels that find nobody on their own
surface in the map count as open.

Only indirect light is dimmed, since the sun casts its own shadows. Bright
surfaces are dimmed less, as light bounces between them. At 1470 × 700 on the
development machine it all takes 1 to 1.5 ms of GPU time. In the World Builder it's off
above 300 m, where 2 m is too small to see.

## Keeping the main thread free

Every WebGPU call is a call from wasm into JavaScript, and the browser
validates each one. With a few hundred terrain patches the frame's call count
matters more than anything the GPU does, so the renderer avoids calls it
doesn't need:

- **One vertex buffer per mesh.** Position, normal, tangent, UV, color and
  surface are interleaved (17 floats a vertex): one bind per draw, not six.
- **Uniforms written only when they change.** Each mesh remembers what it
  last uploaded. Terrain patches don't move during play, so most frames
  write almost none. Writes go straight from wasm memory, with no JS array.
- **State set only when it changes.** Opaque meshes are sorted by pipeline,
  and the pipeline and frame bind group are set only when they differ from
  the last draw's.
- **Nothing drawn while frozen.** Paused, or behind the main menu, nothing
  on screen changes. Once the patches and the clouds are in, the frame loop
  draws about a second more with the wind stopped, so the clouds' blend of
  frames settles, then stops: the canvas keeps the last frame. A resize, or a
  debug view switched on or off, draws again.
- **Nearest first.** Within each pipeline, opaque meshes are drawn nearest
  first, so what they hide fails the depth test before it's shaded. Among
  mountains, slope behind slope fills the view: drawn in any order, a landing
  in a valley ran at 44 fps (15–20 ms of GPU time a frame); nearest first, 60
  fps (12 ms).
- **Culling.** A mesh is drawn only if its bounding sphere is inside the
  view's side and near planes, and not wholly hidden behind the planet. The
  planet counts as an opaque ball under its lowest possible ground. Seen from
  outside that ball, a sphere is hidden if it lies inside the cone the ball
  fills and farther than the horizon. On the ground that skips the far side of
  the planet and everything behind the camera.
- **Far shadow cascades every other frame.** See [Shadows](#shadows).

The [performance overlay](performance.md) shows the effect: draws against
meshes, culled meshes, shadow draws and uniform writes per frame.

## Shadows

One light casts shadows: the sun, or the moon once the sun has set where the
camera is. Everything opaque casts them: terrain, the shuttle, the player. The
water receives them but doesn't cast any. Only that light itself is shadowed. Sky light and reflections still reach shadowed ground, so
shadows are dark but not black.

### Cascaded shadow maps

A single shadow map can't be both sharp at your feet and wide enough to reach
the horizon. So the view is cut into **4 cascades**: slices of increasing
depth, each with its own 2048 × 2048 depth map rendered from the sun.

![Cascaded shadow maps](diagrams/shadow-cascades.svg)

- **Splits** are mostly logarithmic, so each cascade reaches several times
  farther than the one before. On the ground they end at about 9 m, 27 m,
  155 m and 1.5 km, with texels of about 1 cm, 4 cm, 22 cm and 2 m in the wide
  view — and about 30 % finer in gameplay's narrower default 20 mm lens. The
  first cascade holds the player at the default zoom.
- **Range grows with altitude.** On the ground shadows reach 1.5 km; the
  reach grows by 2 m per metre of height, up to 400 km from orbit. The near
  end also moves out, since the nearest ground is then far below.
- **No shimmer.** Each map wraps its slice in a sphere, so its size depends
  only on the slice, not on which way the camera looks. Its centre is snapped
  to whole texels in the sun's frame. Moving or turning the camera shifts the
  map by whole texels, so shadow edges don't crawl.
- **Casters out of view.** Each map reaches 6 km past its slice toward the
  sun, so a mountain behind you still shades the valley ahead.
- **Culling.** A mesh is drawn into a map only if its bounding sphere
  overlaps it.
- **Far maps every other frame.** The two near maps re-render every frame.
  The two far ones take turns, each keeping last frame's map in between, since
  that map still covers its slice. A turn or move large enough to shift a
  far slice by more than 5 % of its size re-renders it at once.
  So does a far map that the moving shuttle or player is in (faster than
  0.5 m/s, or turning): a kept map holds them where they were a frame ago. Seen
  from the chase camera, the shuttle's own body is in the far maps, and a
  frame-old shadow of it, metres off at takeoff speed, would fall on it every
  other frame as a flickering dark band.
- **Seams.** The last 10 % of each slice fades into the next cascade, and the
  last one fades out to fully lit.

### Soft shadows: PCSS

Sunlight comes from a disc, not a point. A shadow is sharp where an object
meets the ground and blurs with distance from it. Percentage-closer soft
shadows (PCSS) reproduce this per pixel:

1. **Blocker search:** 16 taps around the pixel average the depth of whatever
   lies between it and the sun.
2. **Penumbra:** the gap between that blocker and the pixel, times the sun's
   apparent size (about 1 cm of blur per metre of gap), sets the blur width.
3. **Filtering:** 16 hardware-compared taps over that width (each a bilinear
   2 × 2 compare) average to the light reaching the pixel.

The two near cascades get full PCSS. The two far ones use a fixed blur of
1.5 texels: their texels are already wider than most penumbras. The tap
pattern (a Poisson disc) is rotated per pixel, so 16 taps read as fine noise
rather than banding.

### Acne and peter-panning

A surface can shadow itself where the map's texels slant across it
("acne"). Two biases prevent that: the shadow passes add a slope-scaled depth
bias, and each lookup starts 1.5 texels off the surface along its normal.
Both scale with the texel size, so near cascades stay tight and shadows stay
attached to their casters.

## Wireframe overlay

The top bar's wireframe button (next to the frame rate, in any mode) draws
every edge of the land's and water's triangles as a white line over the shaded
surface, to show the level of detail. Only meshes whose material opts in
(land and water) are drawn: the player and shuttle stay shaded. The line shader reads each mesh's own index and position buffers
(both also bound as storage), so no line buffers are built: vertex `v` is one
end of edge `(v mod 6) / 2` of triangle `v / 6`. Lines are depth tested
against the surface and nudged 0.1 % of their distance toward the camera, so
hidden edges stay hidden and visible ones don't flicker. They are drawn
last, so the water hides the seabed's lines and only the surface on top shows
its own.

## Trajectory overlay

Pressing `L` while flying toggles the **trajectory overlay**, which draws the
shuttle's predicted coasting and powered flight paths as 3 px screen-space lines
with round markers (such as impact or escape points), depth tested and
alpha-blended right before the wireframe.

## Ambient occlusion view

The button next to it shows ambient occlusion alone, as gray in place of color
and light: white sees all of its surroundings, black none. It's the product of
all a pixel can have (see [Indirect light](#indirect-light)): the land's own
shading, per vertex, a mesh's own occlusion map, and contact shading. It isn't
laid over the picture: in the normal view the same share dims the light from the
sky and the ground around (not the sun, which casts its own shadows), and this
view shows that share alone. It shows on every PBR mesh: the land, the water, the
player, the shuttle and the moon. The clouds and the sky are drawn as usual. It
works in any mode and together with the wireframe. Hills and valleys hide little of the sky (a few
percent, 17 % in the deepest places measured), while canyon floors add up to
35 % extra sky occlusion, so from afar the land is nearly white except inside
deep canyons.
Water and grass are plain white, so the shade on what's under them shows: hide
the water to see the seabed. Under grass the ground is gray to 50 m, where the
nearest layer ends, and white past it.

## Animated meshes

A skinned mesh's vertices each follow up to four bones. Rather than teach the
shading, shadow and wireframe shaders about bones, a compute skinning pass
runs ahead of the main pass whenever a pose changes and writes the posed
positions, normals and tangents into the mesh's own vertex buffer. Every later
pass reads that buffer as usual.

The pose is computed on the CPU: each playing clip gives every bone a
position, rotation and scale, these are averaged by the clips' weights, and
the bones' matrices are multiplied down the tree. Only the active skin's joint
matrices (102 joints out of 149 bones for the player) are uploaded, and only
when the pose changes.

## Planet surfaces

The planet can't use ordinary UV textures. Unwrapping a sphere leaves seams and
pinched poles, and the quadtree changes the mesh constantly. Planet surfaces
take a different path through the same shader.

- **Triplanar texturing.** Textures are projected along the three world axes and
  blended by how much the surface faces each axis. No UVs means no seams.
- **Procedural bump.** Fine relief is computed per pixel from 3D noise at the
  surface point. It can't tile, can't seam, and costs no texture memory.
- **Bump detail fades with distance.** Each pixel works out how much surface it
  covers and fades out octaves finer than about two pixels. Detail keeps
  appearing as the camera approaches, and distant ground doesn't shimmer.
  Octaves below about 2 cm are dropped entirely.
- **Sampled near the origin.** Each planet patch keeps its vertices relative
  to its own origin, 64 km from the planet's centre, where 32 bits can't place
  a millimetre. The textures and bumps repeat every 2 km or so (a whole number
  of texture tiles, each bump octave adjusted a hair to fit whole waves in), so
  a patch samples them from its origin less whole repeats: a point within 2 km
  of zero, sampled to a tenth of a millimetre.
- **Tiles fade from afar.** From high up, hundreds of 637 m texture tiles fit
  on screen and their repeats form a pattern. As a tile shrinks from 64 to 16
  pixels across, it gives way to its mean color (its smallest mip); the color
  of the land then comes from the biomes alone.
- **Per-vertex material.** Roughness arrives per vertex from the biomes, so
  each can have its own finish within one mesh (natural land is never metallic,
  so its second value is always 0). Water is also non-metallic and reuses that
  metallic slot for ripple strength (`0.1` on calm lakes up to `1.0` on open
  sea). The default values come from physical measurements: see
  [Realistic defaults](terrain.md#realistic-defaults).
- **Flat shading on demand.** For a faceted look, the shader rebuilds each
  triangle's geometric normal from screen-space derivatives, so the mesh never
  needs to duplicate vertices per face.

## Textures

Color textures are stored as sRGB, so sampling returns linear values; data
textures (normals, roughness) are stored as linear values. Every texture gets
a full mip chain generated on the GPU. Identical sources are uploaded once and
shared.

## Camera

One control works the camera everywhere: it orbits what it looks at, be it the
planet, the moon, the player's head or the shuttle. Dragging sideways goes around
the up axis, dragging up or down goes toward it. The wheel zooms within limits that suit each:

| Following | Closest | Default | Farthest |
|---|---|---|---|
| Player | 1 m | 5 m | 15 m |
| Shuttle | 25 m | 35 m | 180 m |
| World Builder globe | ~510 m up (at default Strength) | ~95.6 km up | ~95.6 km up |
| Spawn point view | 25 m above the shuttle | 180 m above the shuttle | 19 km up |

- **Field of View / lens.** During gameplay, the camera uses an adjustable
  full-frame focal length from 10 mm to 100 mm (default 20 mm), changed with
  `Shift + scroll` or **Settings → Field of View**. The World Builder uses a
  fixed wide 72° vertical field of view so the whole planet frames cleanly.
- **Showcase camera flights.** In the World Builder, switching to the **Moon**,
  **Shuttle**, or **Player** showcase tabs flies the camera smoothly from the
  planet view to inspect that target and back again.
- **No spinning when you turn.** On a sphere, "up" changes as you travel. The
  camera rotates its frame by the smallest amount needed to match the new up,
  and takes nothing else from the body. Turning the character never
  spins the view, rolling or looping the shuttle never tilts it, and crossing a
  pole doesn't flip it.
- **Always upright in the game.** Up is away from the planet's centre wherever
  you are. The axis is locked to it: the view stops at 85° up or down, so you
  can't go over the top and end up upside down.
- **North up in the World Builder.** There the axis is the planet's own spin
  axis (the one the sun circles and the climate goes by), so the poles are at
  the top and bottom of the globe, and a drag stops right above either. The
  moon is seen north up too.
- **Free while choosing a spawn point.** The camera turns about its own axes, like a
  trackball, so you can go over the poles and on, upside down. No place is special: a
  drag moves the ground the same way everywhere.
- **Back behind you.** In the game the chase camera rests behind the player or
  the shuttle, looking down from 18° above. Move the mouse to look around
  freely; 5 seconds after you stop, it glides back and stays behind, through
  the shuttle's turns too. On foot, the 5 seconds also start over when you
  press or release a direction key. A key held while the camera comes round
  keeps walking the same way: if it went by the moving camera, you'd walk in
  circles.
- **The ground follows the cursor.** A drag turns the view by 0.002 radians per
  pixel, or less around a globe: just enough to keep the ground under the
  cursor, however close the camera is.
- **Terrain never hides the target.** A small sphere is cast from the target
  toward the camera. If terrain is in the way, the camera moves in front of it.
- **The camera stays off the ground.** The sphere keeps the line to the target
  clear, but not the camera's own footing: on a slope behind the player, or
  zoomed in closer than the sphere's limit, it could sink into the terrain. So
  a ray also looks down from 5 m above the camera. If the ground under it is
  less than 0.6 m below, the camera rises to 0.6 m above it, still looking at
  the target. That may bring it a little closer than its zoom limit: staying
  out of the ground comes first.

## Graphics settings

The main menu's **Settings** screen exposes four graphics options, each
remembered in the browser:

- **Field of View** — gameplay lens from 10 mm to 100 mm (default 20 mm).
- **Shadows** — enables or disables cascaded directional shadows.
- **Grass** — enables or disables instanced grass rendering.
- **Ambient Occlusion** — enables or disables screen-space contact shading.

## Not yet implemented

- Color bleeding between things that touch: contact shading only darkens.
- Shadows from point lights, or from the sun and the moon at once.
- Prefiltered (GGX-convolved) environment maps: reflections use the plain mip
  chain.
- Full glTF alpha modes and double-sided flags: `MASK` and `BLEND` both set a
  mesh double-sided and render with a fixed `0.4` alpha cutout when base-color
  alpha is `1` (switching to alpha blending only when base-color alpha is below
  `1`), while custom `alphaCutoff` and `doubleSided` properties aren't read yet.
