// glTF metallic-roughness PBR. See docs/rendering.md.
//
// Direct light: Cook-Torrance (GGX, Smith-Schlick, Schlick Fresnel) from
// suns and point lights; the first sun is shadowed by cascaded shadow maps
// filtered with PCSS (see `sun_shadow`) and reddened by the air. Indirect light:
// sky, ground and ambient, and the environment cube map for reflections
// (split-sum approximation). The air in front of the surface goes on top. Output
// is linear; the sRGB render target encodes it. Follows `atmosphere.wgsl`.

const PI: f32 = 3.14159265;
// Must match MAX_SUNS / MAX_LAMPS in src/lights.rs.
const MAX_SUNS: u32 = 4u;
const MAX_LAMPS: u32 = 16u;
// How far behind a lamp its light seems to come from, as a share of its range. Must
// match `Lamp::SOURCE`.
const LAMP_SOURCE: f32 = 0.1;
// Must match CASCADES / PCSS_CASCADES in src/renderer/shadows.rs.
const CASCADES: u32 = 4u;
const PCSS_CASCADES: u32 = 2u;
// Share of each cascade's slice, at its far end, blended into the next.
const CASCADE_BLEND: f32 = 0.1;
// Farthest an occluder is looked for above a receiver (m), for the blocker search.
const BLOCKER_REACH: f32 = 150.0;
// Widest blur, in shadow-map texels.
const MAX_BLUR_TEXELS: f32 = 24.0;

struct Sun {
  direction: vec4<f32>, // xyz: direction light travels (world)
  color: vec4<f32>,     // rgb: color * intensity
};

struct Lamp {
  position: vec4<f32>,  // xyz: world position, w: range
  color: vec4<f32>,     // rgb: color * intensity, w: 0 = all around, 1 = an oval, 2 = a rectangle; and 4 if it's in the room
  right: vec4<f32>,     // xyz: across its beam, w: half as wide as that is, a metre ahead
  up: vec4<f32>,        // the same for up
};

// Group 0: per frame, owned by the renderer.
struct Frame {
  view_proj: mat4x4<f32>,
  camera_position: vec4<f32>, // w: 1 = antialiased (MSAA)
  ambient: vec4<f32>,     // w: 1 = show ambient occlusion alone
  counts: vec4<f32>,      // x: suns, y: lamps, z: environment max mip, w: sun with shadows
  suns: array<Sun, MAX_SUNS>,
  lamps: array<Lamp, MAX_LAMPS>,
  camera_forward: vec4<f32>, // w: 1 = contact shading is on
  cascade_view_proj: array<mat4x4<f32>, CASCADES>, // world → shadow-map clip
  cascade_split: vec4<f32>,  // camera depth where each cascade's slice ends
  cascade_size: vec4<f32>,   // world width of each cascade's map (m)
  cascade_depth: vec4<f32>,  // world depth range of each cascade's map (m)
  shadow: vec4<f32>,         // x: taps (0: no shadows), y: map size (texels), z: sun softness (0: fixed blur), w: first slice start
  place: vec4<f32>,          // xyz: ground under the player (world), w: share of it in the sun
  place_color: vec4<f32>,    // rgb: its color, w: 1 = known
  room: mat4x4<f32>,         // world → room: x out of its doorway, y up, from the middle of its sill
  room_size: vec4<f32>,      // half its width (0: no room), height of its eaves and roof, length
  room_door: vec4<f32>,      // half the doorway's width as it's open, its height, z: roof's exponent, w: share of the light at the door that's all about inside
  sea: vec4<f32>,            // rgb: its color, w: how deep in it the eye is (m; just above it: less than 0)
  web: array<vec4<f32>, 2>,  // the two sides of the web of light under waves: xyz: which way (world), w: the eye along it (m)
  waterline: vec4<f32>,      // xyz: way the surface by the eye faces (0: the eye's nowhere near it)
};

// Flags in `Object.bump_shape.w`: flat normals.
const OBJECT_FLAT: u32 = 1u;

// Group 1: per mesh.
struct Object {
  model: mat4x4<f32>,     // uniform scale only
  base_color: vec4<f32>,
  params: vec4<f32>,      // metallic, roughness, normal_scale, occlusion_strength
  emissive: vec4<f32>,    // rgb: emissive factor, w: triplanar_scale (> 0 enables triplanar)
  bump_noise: vec4<f32>,  // procedural bump fBM: 1/size, octaves, persistence, lacunarity
  bump_shape: vec4<f32>,  // procedural bump: strength (0 = off), distance, seed; w: flags (OBJECT_FLAT)
  // Where the textures and bumps are sampled from: xyz is added to the local
  // position, w is how often (m) they repeat (0: never). A planet's patches
  // keep their vertices near their own origin, 64 km from the planet's
  // centre; this is that origin less whole repeats, so it stays small too.
  texture_origin: vec4<f32>,
  surface: vec4<f32>,     // x: share of light a non-metal reflects head-on (F0): 0.04, water 0.02
  wear: vec4<f32>,        // from the UVs to those of its wear: scale (0: it has none) and offset
};

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var env_sampler: sampler;
@group(0) @binding(2) var environment: texture_cube<f32>;
@group(0) @binding(3) var shadow_map: texture_depth_2d_array;
@group(0) @binding(4) var shadow_sampler: sampler_comparison;
@group(0) @binding(5) var<uniform> atmosphere: Atmosphere;
@group(0) @binding(6) var lut_sampler: sampler;
@group(0) @binding(7) var transmittance_lut: texture_2d<f32>;
@group(0) @binding(8) var multiscatter_lut: texture_2d<f32>; // for vertices only, so it isn't one of a pixel's 16 textures
@group(0) @binding(9) var irradiance_lut: texture_2d<f32>;
@group(0) @binding(10) var aerial_light_lut: texture_3d<f32>;
@group(0) @binding(11) var aerial_clear_lut: texture_3d<f32>;
@group(0) @binding(12) var sky_view_lut: texture_2d<f32>;
@group(0) @binding(13) var ground_colors: texture_cube<f32>;
@group(0) @binding(14) var contact_map: texture_2d<f32>; // see contact.wgsl
@group(0) @binding(15) var cloud_shade: texture_cube<f32>; // see clouds.wgsl
@group(0) @binding(16) var caustic_web: texture_2d<f32>; // for pixels only; see caustics.wgsl

@group(1) @binding(0) var<uniform> object: Object;
@group(1) @binding(1) var tex_sampler: sampler;
@group(1) @binding(2) var base_color_texture: texture_2d<f32>;         // sRGB
@group(1) @binding(3) var normal_texture: texture_2d<f32>;             // tangent space
@group(1) @binding(4) var metallic_roughness_texture: texture_2d<f32>; // G roughness, B metallic
@group(1) @binding(5) var occlusion_texture: texture_2d<f32>;          // R
@group(1) @binding(6) var emissive_texture: texture_2d<f32>;           // sRGB; or its wear, linear: a shader has 16 textures at most, all taken

struct VertexInput {
  @location(0) position: vec3<f32>,
  @location(1) normal: vec3<f32>,
  // w: bitangent sign; zero = no normal mapping. Triplanar surfaces need none and
  // have what's around them here: the color of the land in view, and in w the
  // share of the sky it hides (less than 0: not known). For the sea it's the floor's
  // (see `Wave`).
  @location(2) tangent: vec4<f32>,
  @location(3) uv: vec2<f32>,
  @location(4) color: vec3<f32>,
  @location(5) surface: vec2<f32>,  // x: roughness multiplier, y: metallic multiplier
                                    // (of the procedural bump, if not metallic)
};

struct VertexOutput {
  // Invariant: the translucent depth pre-pass and the shading pass must
  // produce bit-identical depths for the same triangle.
  @builtin(position) @invariant clip_position: vec4<f32>,
  @location(0) world_position: vec3<f32>,
  @location(1) normal: vec3<f32>,
  @location(2) tangent: vec4<f32>,
  @location(3) uv: vec2<f32>,
  @location(4) color: vec3<f32>,
  @location(5) local_position: vec3<f32>,
  @location(6) local_normal: vec3<f32>,
  @location(7) surface: vec2<f32>,
  // Seen from above the air: the air in front, per unit of sunlight.
  @location(8) haze_light: vec3<f32>,
  @location(9) haze_clear: vec3<f32>,
};

@vertex
fn vs_main(in: VertexInput) -> VertexOutput {
  let world = object.model * vec4(in.position, 1.0);
  var out: VertexOutput;
  out.clip_position = frame.view_proj * world;
  out.world_position = world.xyz;
  // Uniform scale: the model matrix rotates directions, scale is normalized away.
  out.normal = (object.model * vec4(in.normal, 0.0)).xyz;
  out.tangent = in.tangent;
  if object.emissive.w <= 0.0 {
    out.tangent = vec4((object.model * vec4(in.tangent.xyz, 0.0)).xyz, in.tangent.w);
  }
  out.uv = in.uv;
  out.color = in.color;
  out.local_position = in.position;
  out.local_normal = in.normal;
  out.surface = in.surface;
  // From above, all the air in view lies between the camera and the ground, and
  // changes little across a triangle. Crossing it here costs a small part of
  // what it would for every pixel.
  out.haze_light = vec3(0.0);
  out.haze_clear = vec3(1.0);
  if atmosphere.camera.w > 0.5 {
    let away = world.xyz - frame.camera_position.xyz;
    let distance = length(away);
    let crossing = cross_air(atmosphere.camera.xyz, away / distance, distance, 16u, true);
    out.haze_light = crossing.light;
    out.haze_clear = crossing.clear;
  }
  return out;
}

// Position alone, for the depth-only passes.
@vertex
fn vs_depth(@location(0) position: vec3<f32>) -> DepthOutput {
  var out: DepthOutput;
  out.clip_position = frame.view_proj * (object.model * vec4(position, 1.0));
  return out;
}

struct DepthOutput {
  // Must match `VertexOutput`'s exactly.
  @builtin(position) @invariant clip_position: vec4<f32>,
};

// Depth-only pre-pass for double-sided translucent surfaces (the ocean): only
// the nearest layer is then shaded, so seam skirts below the surface never
// show through it. Color writes are masked off; the value is unused.
@fragment
fn fs_depth() -> @location(0) vec4<f32> {
  return vec4(0.0);
}

// 16-tap Poisson disc in the unit circle, for blocker search and PCF. Lower
// qualities take the first 4 or 8, which go all round it too.
const POISSON = array<vec2<f32>, 16>(
  vec2(0.94558609, -0.76890725), vec2(-0.81544232, -0.87912464),
  vec2(0.97484398, 0.75648379), vec2(-0.81409955, 0.91437590),
  vec2(-0.09418410, -0.92938870), vec2(-0.38277543, 0.27676845),
  vec2(0.19984126, 0.78641367), vec2(0.14383161, -0.14100790),
  vec2(-0.94201624, -0.39906216), vec2(0.34495938, 0.29387760),
  vec2(-0.91588581, 0.45771432), vec2(0.44323325, -0.97511554),
  vec2(0.53742981, -0.47373420), vec2(-0.26496911, -0.41893023),
  vec2(0.79197514, 0.19090188), vec2(-0.24188840, 0.99706507),
);

// Per-pixel noise in [0, 1) (interleaved gradient noise): rotates the disc so
// its 16 taps don't band.
fn pixel_noise(pixel: vec2<f32>) -> f32 {
  return fract(52.9829189 * fract(dot(pixel, vec2(0.06711056, 0.00583715))));
}

// Sunlight reaching `world` (0 shadowed .. 1 lit) through cascade `c`.
//
// PCSS on the near cascades: (1) average the depth of the occluders around
// the receiver (blocker search), (2) the penumbra grows with the gap between
// blocker and receiver times the sun's angular size, (3) PCF over that width.
// Shadows are sharp where things touch and soften with distance, like real
// sunlight. Far cascades use a fixed 1.5-texel blur, as everything does with
// `most` taps 1: one look can't tell how wide a penumbra is.
fn cascade_shadow(c: u32, world: vec3<f32>, normal: vec3<f32>, rotation: mat2x2<f32>, most: u32) -> f32 {
  let map_size = frame.shadow.y;
  let texel_world = frame.cascade_size[c] / map_size;
  let texel_uv = 1.0 / map_size;
  // Look up from slightly off the surface (normal offset), against acne.
  let p = frame.cascade_view_proj[c] * vec4(world + normal * texel_world * 1.5, 1.0);
  let uv = vec2(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
  if any(uv < vec2(0.0)) || any(uv > vec2(1.0)) || p.z > 1.0 {
    return 1.0;
  }
  let receiver = p.z - 0.5 * texel_world / frame.cascade_depth[c];

  var radius = 1.5 * texel_uv;
  let taps = min(u32(frame.shadow.x), most);
  if c < PCSS_CASCADES && frame.shadow.z > 0.0 && most > 1u {
    // 1. Blocker search over the area occluders within reach could shade.
    let search = clamp(frame.shadow.z * BLOCKER_REACH / frame.cascade_size[c],
                       2.0 * texel_uv, MAX_BLUR_TEXELS * texel_uv);
    var blockers = 0.0;
    var count = 0.0;
    for (var i = 0u; i < taps; i++) {
      let at = uv + rotation * POISSON[i] * search;
      let texel = clamp(vec2<i32>(at * map_size), vec2(0), vec2(i32(map_size) - 1));
      let depth = textureLoad(shadow_map, texel, c, 0);
      if depth < receiver {
        blockers += depth;
        count += 1.0;
      }
    }
    if count == 0.0 {
      return 1.0;
    }
    // 2. Penumbra: the sun's size times the blocker-receiver gap (in metres).
    let gap = (receiver - blockers / count) * frame.cascade_depth[c];
    radius = clamp(frame.shadow.z * gap / frame.cascade_size[c], texel_uv, MAX_BLUR_TEXELS * texel_uv);
  }

  // 3. Percentage-closer filtering: each tap is itself a bilinear 2×2 compare.
  var lit = 0.0;
  for (var i = 0u; i < taps; i++) {
    lit += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + rotation * POISSON[i] * radius, c, receiver);
  }
  return lit / f32(taps);
}

// Sunlight reaching `world` through the cascade covering its view depth,
// blending into the next cascade (or out to fully lit past the last) at
// each cascade's far end. Takes `most` taps (up to 16) if the settings' own
// aren't fewer.
fn sun_shadow(world: vec3<f32>, normal: vec3<f32>, pixel: vec2<f32>, most: u32) -> f32 {
  if frame.shadow.x < 0.5 {
    return 1.0;
  }
  let depth = dot(world - frame.camera_position.xyz, frame.camera_forward.xyz);
  var c = 0u;
  for (var i = 0u; i < CASCADES; i++) {
    if depth > frame.cascade_split[i] {
      c = i + 1u;
    }
  }
  if c >= CASCADES {
    return 1.0;
  }
  let angle = 6.2831853 * pixel_noise(pixel);
  let rotation = mat2x2(cos(angle), sin(angle), -sin(angle), cos(angle));
  var lit = cascade_shadow(c, world, normal, rotation, most);
  let start = select(frame.shadow.w, frame.cascade_split[max(c, 1u) - 1u], c > 0u);
  let band = CASCADE_BLEND * (frame.cascade_split[c] - start);
  let t = (depth - (frame.cascade_split[c] - band)) / band;
  if t > 0.0 {
    var next = 1.0;
    // The maps not in use have no size.
    if c + 1u < CASCADES && frame.cascade_size[min(c + 1u, CASCADES - 1u)] > 0.0 {
      next = cascade_shadow(c + 1u, world, normal, rotation, most);
    }
    lit = mix(lit, next, saturate(t));
  }
  return lit;
}

// GGX / Trowbridge-Reitz normal distribution. `a` = roughness².
fn distribution_ggx(n_dot_h: f32, a: f32) -> f32 {
  let a2 = a * a;
  let d = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
  return a2 / (PI * d * d);
}

// Smith geometry term with Schlick-GGX, k for direct lighting.
fn geometry_smith(n_dot_v: f32, n_dot_l: f32, roughness: f32) -> f32 {
  let r = roughness + 1.0;
  let k = r * r / 8.0;
  let g_v = n_dot_v / (n_dot_v * (1.0 - k) + k);
  let g_l = n_dot_l / (n_dot_l * (1.0 - k) + k);
  return g_v * g_l;
}

fn fresnel_schlick(cos_theta: f32, f0: vec3<f32>) -> vec3<f32> {
  return f0 + (1.0 - f0) * pow(clamp(1.0 - cos_theta, 0.0, 1.0), 5.0);
}

// Analytic fit of the split-sum environment BRDF (Karis, "Physically Based
// Shading on Mobile"); replaces a BRDF lookup texture.
fn env_brdf(f0: vec3<f32>, roughness: f32, n_dot_v: f32) -> vec3<f32> {
  let c0 = vec4(-1.0, -0.0275, -0.572, 0.022);
  let c1 = vec4(1.0, 0.0425, 1.04, -0.04);
  let r = roughness * c0 + c1;
  let a004 = min(r.x * r.x, exp2(-9.28 * n_dot_v)) * r.x + r.y;
  let ab = vec2(-1.04, 1.04) * a004 + r.zw;
  return f0 * ab.x + ab.y;
}

// Outgoing radiance toward `v` from light arriving along `l` with `radiance`.
fn direct(
  n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, radiance: vec3<f32>,
  albedo: vec3<f32>, metallic: f32, roughness: f32, f0: vec3<f32>,
) -> vec3<f32> {
  let n_dot_l = max(dot(n, l), 0.0);
  if n_dot_l <= 0.0 {
    return vec3(0.0);
  }
  let h = normalize(v + l);
  let n_dot_v = max(dot(n, v), 1e-4);
  let f = fresnel_schlick(max(dot(h, v), 0.0), f0);
  let d = distribution_ggx(max(dot(n, h), 0.0), roughness * roughness);
  let g = geometry_smith(n_dot_v, n_dot_l, roughness);
  let specular = d * g * f / (4.0 * n_dot_v * n_dot_l + 1e-4);
  let k_d = (1.0 - f) * (1.0 - metallic);
  return (k_d * albedo / PI + specular) * radiance * n_dot_l;
}

// Share of the light from `start`, in the room or not, that gets to `to`, which is in
// it as far as `inside`: all if both are, or neither, else what goes by the doorway.
fn past_walls(start: vec3<f32>, indoors: bool, to: vec3<f32>, inside: f32) -> f32 {
  if frame.room_size.x <= 0.0 {
    return 1.0;
  }
  let together = select(1.0 - inside, inside, indoors);
  if together > 0.99 {
    return 1.0;
  }
  let a = (frame.room * vec4(start, 1.0)).xyz;
  let b = (frame.room * vec4(to, 1.0)).xyz;
  // The middle of the front wall.
  const WALL: f32 = -1.1;
  const SOFT: f32 = 0.3;
  if (a.x - WALL) * (b.x - WALL) >= 0.0 {
    return together;
  }
  let through = mix(a, b, (WALL - a.x) / (b.x - a.x));
  let half = frame.room_door.x;
  let open = smoothstep(0.0, SOFT, half) * (1.0 - smoothstep(half - SOFT, half + SOFT, abs(through.z)))
    * (1.0 - smoothstep(frame.room_door.y - SOFT, frame.room_door.y + SOFT, through.y));
  return max(together, open);
}

// Light from `lamp` on what's at `world`, in the room as far as `inside`.
fn lamp_light(lamp: Lamp, world: vec3<f32>, inside: f32) -> vec3<f32> {
  let way = world - lamp.position.xyz;
  let distance = length(way);
  if distance >= lamp.position.w {
    return vec3(0.0);
  }
  let kind = u32(lamp.color.w);
  var shown = 1.0;
  if (kind & 3u) != 0u {
    let ahead = dot(way, cross(lamp.up.xyz, lamp.right.xyz));
    if ahead <= 0.0 {
      return vec3(0.0);
    }
    let at = vec2(dot(way, lamp.right.xyz) / lamp.right.w, dot(way, lamp.up.xyz) / lamp.up.w) / ahead;
    if (kind & 3u) == 1u {
      shown = 1.0 - smoothstep(0.3, 1.0, length(at));
    } else {
      let edge = 1.0 - smoothstep(vec2(0.8), vec2(1.0), abs(at));
      shown = edge.x * edge.y;
    }
    if shown <= 0.0 {
      return vec3(0.0);
    }
  }
  shown *= past_walls(lamp.position.xyz, (kind & 4u) != 0u, world, inside);
  let window = 1.0 - pow(distance / lamp.position.w, 4.0);
  let source = LAMP_SOURCE * lamp.position.w;
  var light = lamp.color.rgb * shown * window * window / (distance * distance + source * source);
  if eye_under() {
    light *= exp(-murk() * distance);
  }
  return light;
}

// --- Procedural bump (fBM height -> bumped normal) ---

// Pixels across a triplanar texture tile at which it has given way to its mean
// color, and from which it shows in full.
const TILE_FADE_PIXELS: vec2<f32> = vec2(16.0, 64.0);

// Octaves whose wavelength drops below this (local units) fade out.
const BUMP_MIN_WAVELENGTH: f32 = 0.02;
const BUMP_MAX_OCTAVES: i32 = 16;


// Gradient (per local unit) of normalized fBM height in [0, 1]: `octaves`
// whole octaves, each `lacunarity` times finer and `persistence` times weaker.
// Octaves under ~2 pixels (`footprint` = local units per pixel) fade out, so
// detail appears as the camera approaches without aliasing.
fn bump_height_gradient(p: vec3<f32>, footprint: f32) -> vec3<f32> {
  let inv_size = object.bump_noise.x;
  let octaves = min(i32(object.bump_noise.y), BUMP_MAX_OCTAVES);
  let persistence = object.bump_noise.z;
  let lacunarity = object.bump_noise.w;
  let seed = u32(object.bump_shape.z);
  let min_wavelength = max(footprint * 2.0, BUMP_MIN_WAVELENGTH);

  let period = object.texture_origin.w;
  var freq = inv_size;
  var amp = 1.0;
  var max_amp = 0.0;
  var sum = vec3(0.0);
  for (var k = 0; k < octaves; k++) {
    max_amp += amp;
    // Fully visible above two minimum wavelengths, gone below one.
    let fade = clamp(1.0 / (freq * min_wavelength) - 1.0, 0.0, 1.0);
    if fade > 0.0 {
      // A whole number of waves to each repeat of the textures: a hair off
      // the asked-for size, so that every octave repeats with them.
      var cells = 0;
      var f = freq;
      if period > 0.0 {
        cells = max(i32(round(period * freq)), 1);
        f = f32(cells) / period;
      }
      let n = gradient_noise_tiled(p * f, seed + u32(k) * 1013u, cells);
      sum += n.yzw * f * fade * amp;
    }
    amp *= persistence;
    freq *= lacunarity;
  }
  return 0.5 * sum / max(max_amp, 1e-6);
}

// Blender Bump node: tilts `n` against the height gradient scaled by `distance`
// (displacement along `n` is `distance * height`), then blends back to `n` by
// `share` of its strength. `side` is -1 for back faces so undersides tilt consistently.
fn apply_bump(n: vec3<f32>, p: vec3<f32>, footprint: f32, side: f32, share: f32) -> vec3<f32> {
  let strength = object.bump_shape.x * share;
  let distance = object.bump_shape.y;
  let g = bump_height_gradient(p, footprint) * distance;
  let surface_g = g - n * dot(g, n);
  let bumped = normalize(n - side * surface_g);
  return normalize(mix(n, bumped, strength));
}

// Color of the night sky's light.
const STARLIGHT: vec3<f32> = vec3(0.6, 0.8, 1.2);
// Distances (m) from the player over which the ground under them stops counting.
const PLACE: vec2<f32> = vec2(15.0, 60.0);
// Share of the land around a place in shadow that the sun still shines on.
const SHADED_AROUND: f32 = 0.4;
// Most exposure the moon itself is shown with: bright white, its seas still darker.
const MOON_EXPOSURE: f32 = 8.0;
// How it looks to eyes open for the night: no brown, and a little blue against the
// warmth the air gives it, so it's white when it's high up.
const MOON_WHITE: vec3<f32> = vec3(0.94, 1.0, 1.08);
// Color of the concrete before the hangar.
const PAVING: vec3<f32> = vec3(0.5, 0.49, 0.46);
// Distances (m) over which reflections change from what's around the camera to
// the average sky over the surface itself, which may be in another time of day.
const LOCAL_REFLECTIONS: vec2<f32> = vec2(800.0, 4000.0);

@fragment
fn fs_main(in: VertexOutput, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
  return shade(in, front_facing);
}

// For surfaces with holes in their texture, like strands of hair: leaves out
// what's more see-through than CUTOFF and draws the rest solid, so it needs no
// sorting. Apart from fs_main because a discard there would cost every surface
// the GPU's early depth test.
const CUTOFF: f32 = 0.4;

@fragment
fn fs_cutout(in: VertexOutput, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
  let color = shade(in, front_facing);
  let covered = coverage(color.a, CUTOFF);
  if covered <= 0.0 {
    discard;
  }
  return vec4(color.rgb, covered);
}

// Share of the pixel that a cutout with this `alpha` fills, its edge being
// where that's `cutoff`. Antialiased, that's how many samples are drawn; else
// any at all is the whole pixel.
fn coverage(alpha: f32, cutoff: f32) -> f32 {
  if frame.camera_position.w < 0.5 {
    return select(0.0, 1.0, alpha >= cutoff);
  }
  return saturate((alpha - cutoff) / max(fwidth(alpha), 1e-4) + 0.5);
}

// How open the pixel `at` is, `d` along the view axis, from the half-resolution
// pixels around it that show the same surface. 1 if there are none.
fn contact_openness(at: vec2<f32>, d: f32, allowed: f32) -> f32 {
  let last = vec2<i32>(textureDimensions(contact_map)) - 1;
  let x = (at - 0.5) * 0.5;
  let corner = floor(x);
  let f = x - corner;
  var total = vec2(0.0);
  for (var i = 0; i < 4; i++) {
    let offset = vec2(i & 1, i >> 1u);
    let there = textureLoad(contact_map, clamp(vec2<i32>(corner) + offset, vec2(0), last), 0).rg;
    let near = mix(1.0 - f, f, vec2<f32>(offset));
    total += (near.x * near.y + 0.01) * saturate(2.0 - abs(there.g - d) / allowed) * vec2(there.r, 1.0);
  }
  return select(total.x / max(total.y, 1e-6), 1.0, total.y < 0.005);
}

// Whether a surface at `p` (in the room's frame) facing `n` is in the room, and
// the share of what it sees that's the open doorway.
fn indoors(p: vec3<f32>, n: vec3<f32>) -> vec2<f32> {
  // Between the two skins of its walls, and of its door.
  const SKIN: f32 = 0.3;
  const SILL: f32 = 1.2;
  // Off the surface, so each skin is well on its own side.
  let q = p + 0.35 * n;
  let size = frame.room_size;
  let rise = max(q.y - size.y, 0.0) / (size.z - SKIN - size.y);
  let arch = pow(abs(q.z) / (size.x - SKIN), frame.room_door.z) + pow(rise, frame.room_door.z);
  if size.x <= 0.0 || arch > 1.0 || q.x < SKIN - size.w {
    return vec2(0.0);
  }
  // The floor carries on through the doorway, so it fades there while that's open:
  // over less than the front wall's thickness, or its ends would be lit from outside.
  let soft = 0.01 + 0.75 * (1.0 - abs(n.x)) * min(0.5 * frame.room_door.x, 1.0);
  // The slot the door slides into is open to the room, up to the wall's outer skin.
  // The floor and the doorway's top end at the shut door, whose three panels a side
  // stand on tracks of their own, the middle ones farthest in.
  let track = 1.625 - 0.525 * min(floor(abs(q.z) / 5.0), 2.0);
  let floor_sill = mix(track, SILL, min(0.5 * frame.room_door.x, 1.0));
  let sill = select(select(SILL, floor_sill, abs(n.y) > 0.5), 0.5, n.x < -0.5);
  let inside = 1.0 - smoothstep(-soft, soft, q.x + sill);
  // Lambert's form factor of the doorway, as the sum over its edges, and for one
  // partly behind the surface that of a sphere as big (Heitz et al. 2016).
  let depth = min(p.x + SILL, -0.05);
  let half = frame.room_door.x;
  if half < 0.01 {
    return vec2(inside, 0.0);
  }
  let a = normalize(vec3(-depth, -p.y - 0.05, -half - p.z));
  let b = normalize(vec3(-depth, -p.y - 0.05, half - p.z));
  let c = normalize(vec3(-depth, frame.room_door.y - p.y, half - p.z));
  let d = normalize(vec3(-depth, frame.room_door.y - p.y, -half - p.z));
  var f = (edge_factor(a, b) + edge_factor(b, c) + edge_factor(c, d) + edge_factor(d, a)) / (2.0 * PI);
  // Whichever way round its corners go, it's out of the room.
  f *= sign(f.x);
  let size_seen = length(f);
  return vec2(inside, saturate((size_seen * size_seen + dot(f, n)) / (size_seen + 1.0)));
}

fn edge_factor(a: vec3<f32>, b: vec3<f32>) -> vec3<f32> {
  let angle = acos(clamp(dot(a, b), -0.9999, 0.9999));
  return cross(a, b) * angle / sin(angle);
}

// Light that reaches a surface of color `albedo` that's `open` to this share of
// its surroundings, counting what bounces between it and what's closing it in
// (Jimenez et al. 2016).
fn with_bounces(open: f32, albedo: vec3<f32>) -> vec3<f32> {
  let a = 2.0404 * albedo - 0.3324;
  let b = -4.7951 * albedo + 0.6417;
  let c = 2.7552 * albedo + 0.6903;
  return max(vec3(open), ((open * a + b) * open + c) * open);
}

// Where the sun is this far below the horizon or less, the clouds' shade is
// its; further round, the moon's. Must match `clouds.wgsl`.
const SUN_SIDE: f32 = -0.15;

// Share of the light from `toward` that the clouds let through to `p` (from the
// planet's centre). The map is for sea level: from higher up, it's looked up
// where the light would reach the sea.
fn cloud_shadow(p: vec3<f32>, toward: vec3<f32>) -> f32 {
  let top = atmosphere.sunset.w;
  if top <= 0.0 { return 1.0; }
  let r = length(p);
  let height = r - ground_radius();
  if height >= top { return 1.0; }
  let mu = dot(p, toward) / r;
  let sea = p - toward * max(height, 0.0) / max(mu, 0.05);
  let clear = textureSampleLevel(cloud_shade, lut_sampler, unturned(normalize(sea)), 0.0).r;
  return mix(clear, 1.0, smoothstep(atmosphere.sunset.z, top, height));
}

fn shade(in: VertexOutput, front_facing: bool) -> vec4<f32> {
  look_through(in.world_position, in.clip_position.z);
  let view_distance = 1.0 / in.clip_position.w;
  let view_slope = fwidth(view_distance);
  // Sample occlusion and emissive maps up front in uniform control flow.
  let occlusion_sample = textureSample(occlusion_texture, tex_sampler, in.uv).r;
  let worn = object.wear.x != 0.0;
  let emissive_uv = select(in.uv, in.uv * object.wear.xy + object.wear.zw, worn);
  let emissive_sample = textureSample(emissive_texture, tex_sampler, emissive_uv).rgb;
  // Local units per pixel, for filtering procedural bump octaves.
  let local_dx = dpdx(in.local_position);
  let local_dy = dpdy(in.local_position);
  let footprint = max(length(local_dx), length(local_dy));
  // Triangle plane normal (local space), oriented like the vertex normal: faceted
  // shading without duplicating vertices per face.
  let face_raw = cross(local_dx, local_dy);
  let face_n = normalize(select(-face_raw, face_raw, dot(face_raw, in.local_normal) >= 0.0));

  let tri_scale = object.emissive.w;
  var base_sample: vec4<f32>;
  var mr_sample: vec4<f32>;
  var n: vec3<f32>;

  // Uniform branch: triplanar projection for seamless planetary surfaces vs standard mesh UVs.
  if tri_scale > 0.0 {
    let tri_n = select(normalize(in.local_normal), face_n, (u32(object.bump_shape.w) & OBJECT_FLAT) != 0u);
    let tri_n_ff = select(-tri_n, tri_n, front_facing);
    let w_raw = pow(abs(tri_n_ff), vec3(4.0));
    let blend = w_raw / max(w_raw.x + w_raw.y + w_raw.z, 1e-5);

    let textured = in.local_position + object.texture_origin.xyz;
    let p = textured * tri_scale;
    let uv_x = p.zy;
    let uv_y = p.xz;
    let uv_z = p.xy;

    base_sample =
        textureSample(base_color_texture, tex_sampler, uv_x) * blend.x
      + textureSample(base_color_texture, tex_sampler, uv_y) * blend.y
      + textureSample(base_color_texture, tex_sampler, uv_z) * blend.z;

    mr_sample =
        textureSample(metallic_roughness_texture, tex_sampler, uv_x) * blend.x
      + textureSample(metallic_roughness_texture, tex_sampler, uv_y) * blend.y
      + textureSample(metallic_roughness_texture, tex_sampler, uv_z) * blend.z;

    // From far away the tiles repeat in a pattern the eye picks out: as they
    // shrink on screen, give way to their mean color (the smallest mip).
    let tile_pixels = 1.0 / max(tri_scale * footprint, 1e-6);
    let near = smoothstep(TILE_FADE_PIXELS.x, TILE_FADE_PIXELS.y, tile_pixels);
    base_sample = mix(textureSampleLevel(base_color_texture, tex_sampler, vec2(0.5), 16.0), base_sample, near);
    mr_sample = mix(textureSampleLevel(metallic_roughness_texture, tex_sampler, vec2(0.5), 16.0), mr_sample, near);

    // Procedural 3D bump in local space: seamless, no tiling, no projection blend.
    var tri_local_n = tri_n_ff;
    if object.bump_shape.x > 0.0 {
      let share = select(1.0, in.surface.y, object.params.x == 0.0);
      tri_local_n = apply_bump(tri_n_ff, textured, footprint, select(-1.0, 1.0, front_facing), share);
    }
    n = normalize((object.model * vec4(tri_local_n, 0.0)).xyz);
  } else {
    base_sample = textureSample(base_color_texture, tex_sampler, in.uv);
    let normal_sample = textureSample(normal_texture, tex_sampler, in.uv).xyz;
    mr_sample = textureSample(metallic_roughness_texture, tex_sampler, in.uv);

    // Smooth shading using interpolated vertex normals, flipped on back faces so
    // double-sided surfaces (e.g. water from below) shade and reflect properly.
    let smooth_n = normalize(in.normal);
    let geometric_n = select(-smooth_n, smooth_n, front_facing);
    let t = in.tangent.xyz - geometric_n * dot(geometric_n, in.tangent.xyz);
    let has_tangent = dot(t, t) > 1e-12;
    let tangent = normalize(select(vec3(1.0, 0.0, 0.0), t, has_tangent));
    let bitangent = cross(geometric_n, tangent) * select(1.0, in.tangent.w, has_tangent);
    let local = (normal_sample * 2.0 - 1.0) * vec3(object.params.z, object.params.z, 1.0);
    let mapped_n = normalize(mat3x3(tangent, bitangent, geometric_n) * local);
    n = select(geometric_n, mapped_n, has_tangent);
  }

  let base = base_sample * object.base_color * vec4(in.color, 1.0);
  let albedo = base.rgb * select(vec3(1.0), emissive_sample, worn);
  let metallic = clamp(object.params.x * mr_sample.b * in.surface.y, 0.0, 1.0);
  let roughness = clamp(object.params.y * mr_sample.g * in.surface.x, 0.04, 1.0);
  let occlusion = mix(1.0, occlusion_sample, object.params.w);

  let world_dx = dpdx(in.world_position);
  let world_dy = dpdy(in.world_position);
  let normal_dx = dpdx(n);
  let normal_dy = dpdy(n);
  let v = normalize(frame.camera_position.xyz - in.world_position);
  let n_dot_v = max(dot(n, v), 1e-4);
  let f0 = mix(vec3(object.surface.x), albedo, metallic);
  let diffuse_color = albedo * (1.0 - metallic);

  let from_center = in.world_position - atmosphere.planet.xyz;
  let center_distance = length(from_center);
  let up = from_center / center_distance;
  let uneclipsed = outside_eclipse(from_center);

  // The sea from inside it. Only water reflects as little as this. Its top is for
  // the pixels that look at it from the air, its underside for the others.
  let is_sea = object.surface.x < 0.03;
  if is_sea && front_facing == eye_under() {
    return vec4(0.0);
  }
  if is_sea && eye_under() {
    let ice = smoothstep(1.0, 3.0, in.surface.x);
    let wave = Wave(in.world_position, from_center, n, world_dx, world_dy, normal_dx, normal_dy, in.tangent);
    return vec4(from_below(-v, wave, base.rgb, ice) * atmosphere.sun_light.w, 1.0);
  }
  let deep = select(0.0, depth_under(in.world_position), eye_under());

  // Direct lighting. The first sun is the sky's, the others (moonlight) cross
  // the same air. One of them is shadowed; the offset normal is the surface's
  // own (unbumped), facing the viewer on double-sided surfaces.
  var color = vec3(0.0);
  var sunlit = 1.0;
  for (var i = 0u; i < min(u32(frame.counts.x), MAX_SUNS); i++) {
    let sun = frame.suns[i];
    let l = -normalize(sun.direction.xyz);
    var sunlight = vec3(1.0);
    if dot(n, l) > 0.0 {
      sunlight = light_at(from_center, l);
      if i == 0u {
        sunlight *= uneclipsed;
      }
      // The clouds' shade is mapped for the sun, or the moon where the sun is down.
      if (i == 0u) == (dot(up, atmosphere.sun.xyz) > SUN_SIDE) {
        sunlight *= cloud_shadow(from_center, l);
      }
      if i == u32(frame.counts.w) {
        let surface_n = normalize(in.normal) * select(-1.0, 1.0, front_facing);
        let lit = max(sun_shadow(in.world_position, surface_n, in.clip_position.xy, 16u), scattered(deep));
        sunlight *= lit;
        // Ground turned away from the sun says nothing about what's around it.
        sunlit = mix(1.0, lit, smoothstep(0.0, 0.3, dot(n, l)));
      }
    }
    if deep > 0.0 && dot(n, l) > 0.0 {
      sunlight *= light_down(deep, dot(up, l)) * gathered(in.world_position, world_dx, world_dy, up, l, deep);
    }
    color += sunlight * direct(n, v, l, sun.color.rgb, albedo, metallic, roughness, f0);
  }
  // Whether it's in the hangar, and how much of what it sees is the doorway.
  var room = vec2(0.0);
  if tri_scale <= 0.0 && frame.room_size.x > 0.0 {
    let turn = mat3x3(frame.room[0].xyz, frame.room[1].xyz, frame.room[2].xyz);
    let at = (frame.room * vec4(in.world_position, 1.0)).xyz;
    // The surface's own normal: a bumped one could look through a wall.
    room = indoors(at, turn * normalize(in.normal) * select(-1.0, 1.0, front_facing));
  }
  for (var i = 0u; i < min(u32(frame.counts.y), MAX_LAMPS); i++) {
    let radiance = lamp_light(frame.lamps[i], in.world_position, room.x);
    if radiance.g > 0.0 {
      let l = normalize(frame.lamps[i].position.xyz - in.world_position);
      color += direct(n, v, l, radiance, albedo, metallic, roughness, f0);
    }
  }

  // Indirect lighting, darkened by occlusion.
  // The sky lights what faces up, the ground what faces down, less the farther
  // it is. Both are worked out at the surface, so each side of the planet gets
  // its own time of day.
  let full_sun = atmosphere.sun_light.rgb;
  let facing_up = 0.5 + 0.5 * dot(n, up);
  let sky = uneclipsed * sky_irradiance(center_distance - ground_radius(), dot(up, atmosphere.sun.xyz)) / PI * full_sun;
  let nearness = min(ground_radius() / center_distance, 1.0);
  var open = 1.0;
  var around_color: vec3<f32>;
  var around_sunlit = 1.0;
  if tri_scale > 0.0 && in.tangent.w >= 0.0 {
    // Land: what's around it hides part of the sky, and shines back in its own
    // color. In a shadow, part of that lies in the same shadow.
    open = 1.0 - in.tangent.w;
    around_color = in.tangent.rgb;
    around_sunlit = mix(SHADED_AROUND, 1.0, sunlit);
  } else {
    // Anything else sees wider the higher it is. An object's own shadow says
    // nothing about the ground, so near the player that's worked out apart.
    let height = max(center_distance - ground_radius(), 0.0);
    around_color = ground_color(up, 2.0 * height);
    if tri_scale <= 0.0 {
      let off = in.world_position - frame.place.xyz;
      let here = frame.place_color.w * (1.0 - smoothstep(PLACE.x, PLACE.y, length(off)));
      around_color = mix(around_color, frame.place_color.rgb, here);
      around_sunlit = mix(1.0, frame.place.w, here);
    }
  }
  let ground = around_color * ground_light(up, around_sunlit) * nearness * nearness * full_sun;
  let sky_share = facing_up * open;
  let starlight = atmosphere.shape.w * STARLIGHT;
  var diffuse_light = sky * sky_share + ground * (1.0 - sky_share) + starlight * open;

  // In the hangar, that all comes in by the door: the sky, and the paving before
  // it, which light the room, which lights itself.
  var room_light = vec3(0.0);
  if tri_scale <= 0.0 && frame.room_size.x > 0.0 {
    let paving = PAVING * ground_light(up, 1.0) * full_sun;
    let at_door = mix(paving, sky, 0.5) + starlight;
    room_light = at_door * frame.room_door.w;
    diffuse_light = mix(diffuse_light, room_light + (mix(paving, sky, facing_up) + starlight) * room.y, room.x);
  }

  // Reflections: rougher surfaces read blurrier mips of the environment.
  let r = reflect(-v, n);
  let around = textureSampleLevel(environment, env_sampler, r, roughness * frame.counts.z).rgb;
  let there = mix(ground, sky, smoothstep(-0.1, 0.1, dot(r, up)));
  let distance = length(frame.camera_position.xyz - in.world_position);
  let outside = open * mix(around, there, smoothstep(LOCAL_REFLECTIONS.x, LOCAL_REFLECTIONS.y, distance));
  let reflected = mix(outside, room_light, room.x);
  // Where things touch, less of the indirect light gets in. Less still is
  // reflected, unless the surface faces the opening (Lagarde & de Rousiers 2014).
  var contact = 1.0;
  if frame.camera_forward.w > 0.5 && object.base_color.a >= 1.0 {
    contact = contact_openness(in.clip_position.xy, view_distance, 0.01 * view_distance + 2.0 * view_slope);
  }
  if frame.ambient.w > 0.5 {
    // The ambient occlusion view, on every mesh: as the target encodes it,
    // the share that's open is the gray on screen.
    let lit = mix(open, saturate(room.y + frame.room_door.w), room.x);
    return vec4(undo_tone_map(vec3(pow(lit * contact * occlusion, 2.2))), base.a);
  }
  let mirrored = saturate(pow(n_dot_v + contact, exp2(-16.0 * roughness - 1.0)) - 1.0 + contact);
  let indirect = diffuse_light * diffuse_color * with_bounces(contact, diffuse_color)
    + reflected * mirrored * env_brdf(f0, roughness, n_dot_v);
  color += indirect * occlusion * light_down(deep, 1.0);

  color += select(emissive_sample, vec3(0.0), worn) * object.emissive.rgb;

  // The moon's in full sun: to eyes open for the night it would be a blank white disc.
  if length(from_center - atmosphere.moon.xyz) < 1.05 * atmosphere.moon.w {
    let shown = min(MOON_EXPOSURE / atmosphere.sun_light.w, 1.0);
    color = shown * mix(MOON_WHITE * dot(color, vec3(0.2126, 0.7152, 0.0722)), color, shown);
  }

  var haze = Crossing(in.haze_light, in.haze_clear, in.haze_clear);
  if atmosphere.camera.w < 0.5 {
    if center_distance > top_radius() {
      // Past the air: all of it is in front, as it is for the sky there.
      let p = atmosphere.camera.xyz;
      haze.light = sky_from_table(sky_view_lut, p, -v, false);
      haze.clear = transmittance_to_space(length(p), dot(p, -v) / length(p));
    } else {
      haze = haze_to(aerial_light_lut, aerial_clear_lut, distance, in.clip_position.xy);
    }
  }
  color = color * haze.clear + haze.light * full_sun;

  return vec4(color * atmosphere.sun_light.w, base.a);
}
