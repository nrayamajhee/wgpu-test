// Measures how bright the view is, and shows it. Follows `tone.wgsl`. See
// docs/rendering.md.

@group(0) @binding(0) var scene: texture_2d<f32>; // light times the exposure it was drawn with
@group(0) @binding(1) var<uniform> drawn: vec4<f32>; // x: that exposure
@group(0) @binding(2) var depth: texture_depth_2d;
@group(0) @binding(3) var<storage, read_write> bins: array<atomic<u32>, BINS>;

// The histogram's bins, two to a stop (a doubling of light) from 2^DARKEST up.
// Must match `exposure.rs`.
const BINS: u32 = 64u;
const PER_STOP: f32 = 2.0;
const DARKEST: f32 = -20.0;
// Points looked at, across and down.
const GRID: vec2<u32> = vec2(128u, 72u);
// A sky darker than this on screen is stars, which are always drawn as bright.
const STARRY: f32 = 0.1;

const LUMINANCE: vec3<f32> = vec3(0.2126, 0.7152, 0.0722);

@compute @workgroup_size(8, 8)
fn measure(@builtin(global_invocation_id) id: vec3<u32>) {
  let share = (vec2<f32>(id.xy) + 0.5) / vec2<f32>(GRID);
  let at = vec2<u32>(share * vec2<f32>(textureDimensions(scene)));
  let light = dot(textureLoad(scene, at, 0).rgb, LUMINANCE);
  if textureLoad(depth, at, 0) <= 0.0 && light < STARRY {
    return;
  }
  let bin = (log2(max(light / drawn.x, 1e-9)) - DARKEST) * PER_STOP;
  // What's in the middle is what's being looked at.
  let off = share * 2.0 - 1.0;
  let weight = 1u + u32(3.0 * exp(-3.0 * dot(off, off)) + 0.5);
  atomicAdd(&bins[u32(clamp(bin, 0.0, f32(BINS - 1u)))], weight);
}

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
  return vec4(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

// Light (log2) under which eyes see no color, and over which they see all of it:
// starlit ground is at -13, moonlit at -10.
const COLORLESS: f32 = -13.0;
const COLORFUL: f32 = -6.0;
// Most of the color that goes.
const FADED: f32 = 0.8;
// What eyes see by in the dark (rods) is keener on blue than on red.
const RODS: vec3<f32> = vec3(0.06, 0.6, 0.34);
const NIGHT_TINT: vec3<f32> = vec3(0.8, 0.95, 1.2);

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
  let light = max(textureLoad(scene, vec2<i32>(position.xy), 0).rgb, vec3(0.0));
  let bright = log2(max(dot(light, LUMINANCE) / drawn.x, 1e-9));
  // Not in the sky: the stars are shown as they are in their picture.
  let sky = textureLoad(depth, vec2<i32>(position.xy), 0) <= 0.0;
  let faded = select(FADED * (1.0 - smoothstep(COLORLESS, COLORFUL, bright)), 0.0, sky);
  let color = tone_map(mix(light, dot(light, RODS) * NIGHT_TINT, faded));
  // Half a display step of noise keeps smooth gradients from banding.
  let noise = fract(52.9829189 * fract(dot(position.xy, vec2(0.06711056, 0.00583715)))) - 0.5;
  let display = pow(color, vec3(1.0 / 2.2)) + noise / 255.0;
  return vec4(pow(max(display, vec3(0.0)), vec3(2.2)), 1.0);
}
