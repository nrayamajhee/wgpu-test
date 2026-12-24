// The light that waves gather under water. A grid of sunbeams goes down through a
// piece of wavy surface, bent by its slopes, and is drawn where it lands: as much
// brighter as its cells shrank. Where the surface folds the light over itself, the
// layers add up. See docs/rendering.md.

// Must match `WAVES`, `CELLS` and `MARGIN` in `caustics.rs`.
const WAVES: u32 = 24u;
const CELLS: u32 = 128u;
const MARGIN: u32 = 24u;

struct Surface {
  // x, y: how often it goes up and down across the piece, each way, w: where it is
  // (radians), z: its height (m), for a surface as curved as 1 m (RMS).
  waves: array<vec4<f32>, WAVES>,
  tile: vec4<f32>, // x: size (m) of the piece
};

@group(0) @binding(0) var<uniform> surface: Surface;

// How far down each channel of the texture is: how many metres a beam moves aside for
// a slope of 1. At 1 a wave as curved as usual gathers its light into a line. Must
// match `web_at` in `water.wgsl`.
const DEPTHS: vec4<f32> = vec4(0.4, 0.8, 1.3, 2.0);
// The most a cell can shrink: without it lines would be endlessly bright, and the
// texture's texels would show along them.
const SHARPEST: f32 = 0.1;

struct Beam {
  @builtin(position) position: vec4<f32>,
  // How much of its area is left there; less than 0 where it's been turned over.
  @location(0) area: f32,
  @location(1) @interpolate(flat) channel: u32,
};

@vertex
fn vs_main(@builtin(vertex_index) index: u32, @builtin(instance_index) channel: u32) -> Beam {
  let across = CELLS + 2u * MARGIN + 1u;
  let at = (vec2(f32(index % across), f32(index / across)) - f32(MARGIN)) / f32(CELLS);
  let turn = 6.28318531;
  var slope = vec2(0.0);
  var bend = vec3(0.0); // xx, yy, xy
  for (var i = 0u; i < WAVES; i++) {
    let wave = surface.waves[i];
    let k = wave.xy * turn / surface.tile.x;
    let angle = turn * dot(wave.xy, at) + wave.w;
    slope += wave.z * cos(angle) * k;
    bend -= wave.z * sin(angle) * vec3(k * k, k.x * k.y);
  }
  let depth = DEPTHS[channel];
  let lands = at - depth * slope / surface.tile.x;
  var out: Beam;
  out.position = vec4(lands.x * 2.0 - 1.0, 1.0 - lands.y * 2.0, 0.0, 1.0);
  let left = 1.0 - depth * bend.xy;
  out.area = left.x * left.y - depth * depth * bend.z * bend.z;
  out.channel = channel;
  return out;
}

@fragment
fn fs_main(in: Beam) -> @location(0) vec4<f32> {
  let light = 1.0 / max(abs(in.area), SHARPEST);
  return light * vec4<f32>(vec4(0u, 1u, 2u, 3u) == vec4(in.channel));
}

// The next smaller level of the texture, which is smoother too: a tent over 4 × 4
// texels. A box over 2 × 2 leaves stairs along the lines, so much brighter than what's
// around them.
@group(0) @binding(1) var larger: texture_2d<f32>;
@group(0) @binding(2) var larger_sampler: sampler;

@vertex
fn vs_smaller(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
  return vec4(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_smaller(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
  let texel = 1.0 / vec2<f32>(textureDimensions(larger));
  let at = position.xy * 2.0 * texel;
  var light = vec4(0.0);
  for (var i = 0u; i < 4u; i++) {
    let aside = vec2(f32(i & 1u), f32(i >> 1u)) * 1.5 - 0.75;
    light += 0.25 * textureSampleLevel(larger, larger_sampler, at + aside * texel, 0.0);
  }
  return light;
}
