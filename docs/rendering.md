# Rendering

The renderer is a small WebGPU engine with one physically based shader for
every mesh, plus a skybox. Most of the interesting parts exist because of the
scale: a 2 m player on a 10 km planet, seen from a few centimetres up to orbit.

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

Each frame first fills the [atmosphere's tables](atmosphere.md#tables-instead-of-rays),
then renders the four [shadow maps](#shadows), one depth-only
pass each. The frame itself is one render pass in four steps:

1. Opaque meshes, then the skybox.
2. **Back faces** of double-sided transparent meshes.
3. **Depth pre-pass:** the depth of the front faces of double-sided
   transparent meshes, with color writes off.
4. **Front faces** of transparent meshes, passing only at or in front of that
   depth.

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
- **Indirect light:** from the [sky and ground](atmosphere.md#what-it-lights),
  and for reflections a cube of the sky, ground and stars around the camera. Rough
  surfaces sample blurrier mip levels of it, and an analytic fit of the
  split-sum BRDF replaces the usual lookup texture.
- **Air:** haze between the camera and the surface goes on top.
- **Output:** linear HDR, ACES tone-mapped, then written to an sRGB target that
  encodes gamma in hardware.

The sun's strength is 8 above the air (linear, before tone mapping), bright enough that sunlit grass and sand sit in the tone
curve's mid-tones. The builder uses a brighter fill light than the game. That makes the globe
readable from orbit while gameplay keeps deep shadows on the night side.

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

The first sun casts shadows on everything opaque: terrain, the shuttle, the
player. The water receives them but doesn't cast any. Only the sun's direct
light is shadowed. Sky light and reflections still reach shadowed ground, so
shadows are dark but not black.

### Cascaded shadow maps

A single shadow map can't be both sharp at your feet and wide enough to reach
the horizon. So the view is cut into **4 cascades**: slices of increasing
depth, each with its own 2048 × 2048 depth map rendered from the sun.

- **Splits** are mostly logarithmic, so each cascade reaches several times
  farther than the one before. On the ground they end at about 9 m, 27 m,
  155 m and 1.5 km, with texels of about 1 cm, 4 cm, 22 cm and 2 m. The first
  cascade holds the player at the default zoom.
- **Range grows with altitude.** On the ground shadows reach 1.5 km; the
  reach grows by 2 m per metre of height, up to 40 km from orbit. The near
  end also moves out, since the nearest ground is then far below.
- **No shimmer.** Each map wraps its slice in a sphere, so its size depends
  only on the slice, not on which way the camera looks. Its centre is snapped
  to whole texels in the sun's frame. Moving or turning the camera shifts the
  map by whole texels, so shadow edges don't crawl.
- **Casters out of view.** Each map reaches 2 km past its slice toward the
  sun, so a mountain behind you still shades the valley ahead.
- **Culling.** A mesh is drawn into a map only if its bounding sphere
  overlaps it.
- **Far maps every other frame.** The two near maps re-render every frame.
  The two far ones take turns, each keeping last frame's map in between, since
  that map still covers its slice. A turn or move large enough to shift a
  far slice by more than 5 % of its size re-renders it at once.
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
(`Material::with_wireframe`) are drawn: the player and shuttle stay shaded. The line shader reads each mesh's own index and position buffers
(both also bound as storage), so no line buffers are built: vertex `v` is one
end of edge `(v mod 6) / 2` of triangle `v / 6`. Lines are depth tested
against the surface and nudged 0.1 % of their distance toward the camera, so
hidden edges stay hidden and visible ones don't flicker. They are drawn
last, so the water hides the seabed's lines and only the surface on top shows
its own.

## Animated meshes

A skinned mesh's vertices each follow up to four bones. Rather than teach the
shading, shadow and wireframe shaders about bones, a compute pass
(`skin.wgsl`) runs first each frame and writes the posed positions, normals and
tangents into the mesh's own vertex buffer. Every later pass reads that buffer
as usual.

The pose is made on the CPU (`Rig::pose`): each playing clip gives every bone a
position, rotation and scale, these are averaged by the clips' weights, and
the bones' matrices are multiplied down the tree. Only those matrices (49 for
the player) are uploaded each frame.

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
  Octaves below about 2 cm are dropped entirely, because 32-bit positions can't
  resolve them 10 km from the center.
- **Per-vertex material.** Roughness and metallic arrive per vertex from the
  biome palette, so each band can have its own finish within one mesh. The
  default values come from physical measurements: see
  [Realistic defaults](terrain.md#realistic-defaults).
- **Flat shading on demand.** For a faceted look, the shader rebuilds each
  triangle's true normal from screen-space derivatives, so the mesh never
  duplicates vertices, and terrain patches skip their smooth normals
  entirely.

## Textures

Color textures are stored as sRGB, so sampling returns linear values; data
textures (normals, roughness) are stored as linear values. Every texture gets
a full mip chain generated on the GPU. Identical sources are uploaded once and
shared.

## Camera

The camera orbits whatever it follows: the player's head on foot, or the
shuttle. The wheel zooms within limits that suit each:

| Following | Closest | Default | Farthest |
|---|---|---|---|
| Player | 1 m | 5 m | 15 m |
| Shuttle | 25 m | 35 m | 180 m |
| World Builder globe | 500 m up | 15.5 km up | 20 km up |
| Spawn point view | 40 m above the shuttle | 300 m above the shuttle | 10 km up |

- **No spinning when you turn.** On a sphere, "up" changes as you travel. The
  camera rotates its frame by the smallest amount needed to match the new up,
  rather than copying the body's full orientation. Turning the character never
  spins the view, and crossing a pole doesn't flip it.
- **Terrain never hides the target.** A small sphere is cast from the target
  toward the camera. If terrain is in the way, the camera moves in front of it.

## Not yet implemented

- Shadows from point lights, or from suns other than the first.
- Prefiltered (GGX-convolved) environment maps: reflections use the plain mip
  chain.
- glTF alpha modes: transparency is set per material.
