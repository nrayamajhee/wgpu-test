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

Each frame is one render pass in four steps:

1. Opaque meshes, then the skybox.
2. **Back faces** of double-sided transparent meshes.
3. **Depth pre-pass:** the depth of the front faces of double-sided
   transparent meshes, with color writes off.
4. **Front faces** of transparent meshes, passing only at or in front of that
   depth.

The water is double-sided so it looks right from below. Back faces are drawn
only while the camera is below sea level: from above they would be the far
side of the ocean (with a second sun glint). Drawing them before the front
faces means the far side of a wave never blends on top of the near side.

The pre-pass means only the nearest water surface at each pixel is shaded.
Without it, every water layer behind it would blend in too: the seam skirts
hanging below patch edges showed through the translucent surface as dark
lines. Now a skirt only shows where it fills a real crack, and there it
shades like the surface. The seabed and terrain behind the water are opaque
and drawn first, so they still show through.

## Lighting

Surfaces use the glTF metallic-roughness model:

- **Direct light:** Cook-Torrance (GGX distribution, Smith geometry, Schlick
  Fresnel). It comes from up to four suns and eight point lights.
- **Indirect light:** the Milky Way skybox doubles as the environment. Rough
  surfaces sample blurrier mip levels of it, and an analytic fit of the
  split-sum BRDF replaces the usual lookup texture.
- **Output:** linear HDR, ACES tone-mapped, then written to an sRGB target that
  encodes gamma in hardware.

The sun's strength is 8 (linear, before tone mapping): space sunlight with no
sky to fill shadows, bright enough that sunlit grass and sand sit in the tone
curve's mid-tones. The builder uses a brighter fill light than the game. That makes the globe
readable from orbit while gameplay keeps deep shadows on the night side.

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
shuttle.

- **No spinning when you turn.** On a sphere, "up" changes as you travel. The
  camera rotates its frame by the smallest amount needed to match the new up,
  rather than copying the body's full orientation. Turning the character never
  spins the view, and crossing a pole doesn't flip it.
- **Terrain never hides the target.** A small sphere is cast from the target
  toward the camera. If terrain is in the way, the camera moves in front of it.

## Not yet implemented

- Shadows.
- Prefiltered (GGX-convolved) environment maps: reflections use the plain mip
  chain.
- glTF alpha modes: transparency is set per material.
