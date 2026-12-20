// Bakes the clouds' 3D noise once, at start: the shapes they billow in, and the
// finer detail that wears away their edges. Both tile, so that they repeat
// without a seam. After Andrew Schneider, "The Real-time Volumetric Cloudscapes
// of Horizon Zero Dawn" (SIGGRAPH 2015). Follows `noise.wgsl`. See
// docs/clouds.md.

@group(0) @binding(0) var shape_out: texture_storage_3d<rgba8unorm, write>;
@group(0) @binding(1) var detail_out: texture_storage_3d<rgba8unorm, write>;
@group(0) @binding(2) var mip_in: texture_3d<f32>;
@group(0) @binding(3) var mip_out: texture_storage_3d<rgba8unorm, write>;

// Cells across the shape texture for its largest Perlin and Worley noise.
const SHAPE_CELLS: f32 = 4.0;
// The same for the detail.
const DETAIL_CELLS: f32 = 2.0;

// A point in the unit cube for `cell`, the same in every tile.
fn feature(cell: vec3<f32>, period: f32, seed: u32) -> vec3<f32> {
  let wrapped = vec3<u32>((cell % period + period) % period);
  let h = pcg3d(wrapped + vec3(seed * 0x9E3779B9u, seed * 0x85EBCA6Bu, seed * 0xC2B2AE35u));
  return vec3<f32>(h >> vec3(8u)) / 16777216.0;
}

// 1 at a cell's point, falling to 0 a cell away: round lumps (`p` in tiles).
fn worley(p: vec3<f32>, period: f32, seed: u32) -> f32 {
  let x = p * period;
  let cell = floor(x);
  let f = x - cell;
  var nearest = 1.0;
  for (var z = -1; z <= 1; z++) {
    for (var y = -1; y <= 1; y++) {
      for (var i = -1; i <= 1; i++) {
        let offset = vec3(f32(i), f32(y), f32(z));
        let to = offset + feature(cell + offset, period, seed) - f;
        nearest = min(nearest, dot(to, to));
      }
    }
  }
  return 1.0 - saturate(sqrt(nearest));
}

// Three octaves of `worley`, the largest `period` cells across.
fn worley_fbm(p: vec3<f32>, period: f32, seed: u32) -> f32 {
  return worley(p, period, seed) * 0.625 + worley(p, period * 2.0, seed + 1u) * 0.25
    + worley(p, period * 4.0, seed + 2u) * 0.125;
}

// Gradient noise that repeats every `period` cells, about -1..1.
fn tiled_gradient(p: vec3<f32>, period: f32, seed: u32) -> f32 {
  let x = p * period;
  let i = floor(x);
  let f = x - i;
  let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
  var corners: array<f32, 8>;
  for (var k = 0; k < 8; k++) {
    let offset = vec3(f32(k & 1), f32((k >> 1u) & 1), f32((k >> 2u) & 1));
    let cell = vec3<i32>((i + offset) % period);
    corners[k] = dot(lattice_gradient(cell, seed), f - offset);
  }
  let x0 = mix(mix(corners[0], corners[1], u.x), mix(corners[2], corners[3], u.x), u.y);
  let x1 = mix(mix(corners[4], corners[5], u.x), mix(corners[6], corners[7], u.x), u.y);
  return mix(x0, x1, u.z) * 1.4;
}

fn perlin_fbm(p: vec3<f32>, period: f32, seed: u32) -> f32 {
  var sum = 0.0;
  var amplitude = 1.0;
  var total = 0.0;
  var cells = period;
  for (var o = 0u; o < 4u; o++) {
    sum += tiled_gradient(p, cells, seed + o) * amplitude;
    total += amplitude;
    amplitude *= 0.5;
    cells *= 2.0;
  }
  return sum / total;
}

fn remap(x: f32, from_low: f32, from_high: f32, to_low: f32, to_high: f32) -> f32 {
  return to_low + (x - from_low) / (from_high - from_low) * (to_high - to_low);
}

// Shape: R the cloud shape (Perlin-Worley worn by coarse Worley), G the
// Perlin-Worley alone, B the coarse Worley.
@compute @workgroup_size(4, 4, 4)
fn shape(@builtin(global_invocation_id) id: vec3<u32>) {
  let size = textureDimensions(shape_out);
  if any(id >= size) { return; }
  let p = (vec3<f32>(id) + 0.5) / vec3<f32>(size);
  // Billows: Perlin noise, its low points lifted into Worley's round lumps.
  let perlin = saturate(perlin_fbm(p, SHAPE_CELLS, 11u) * 0.5 + 0.5);
  let lumps = worley_fbm(p, SHAPE_CELLS, 20u);
  let billows = remap(perlin, 0.0, 1.0, lumps, 1.0);
  let coarse = worley(p, SHAPE_CELLS * 2.0, 30u) * 0.625 + worley(p, SHAPE_CELLS * 4.0, 31u) * 0.25
    + worley(p, SHAPE_CELLS * 8.0, 32u) * 0.125;
  let cloud = saturate(remap(billows, coarse - 1.0, 1.0, 0.0, 1.0));
  textureStore(shape_out, id, vec4(cloud, billows, coarse, 1.0));
}

@compute @workgroup_size(4, 4, 4)
fn detail(@builtin(global_invocation_id) id: vec3<u32>) {
  let size = textureDimensions(detail_out);
  if any(id >= size) { return; }
  let p = (vec3<f32>(id) + 0.5) / vec3<f32>(size);
  textureStore(detail_out, id, vec4(worley_fbm(p, DETAIL_CELLS, 40u), 0.0, 0.0, 1.0));
}

// Halves one mip level.
@compute @workgroup_size(4, 4, 4)
fn halve(@builtin(global_invocation_id) id: vec3<u32>) {
  if any(id >= textureDimensions(mip_out)) { return; }
  var sum = vec4(0.0);
  for (var k = 0u; k < 8u; k++) {
    sum += textureLoad(mip_in, id * 2u + vec3(k & 1u, (k >> 1u) & 1u, (k >> 2u) & 1u), 0);
  }
  textureStore(mip_out, id, sum * 0.125);
}
