// Grass culling: every clump of every tile around the eye, each frame. Thins
// them with distance past the land's finest ring, leaves out those outside the
// view, sorts the rest into the three ways grass is drawn, and counts them into
// the indirect draws. See
// src/renderer/grass.rs and the book's *Grass* chapter. Follows `noise.wgsl`.

// Must match GRASS_TILE_CAPACITY in src/renderer/grass.rs.
const TILE_CAPACITY: u32 = 1280u;
// How far (m) the distance a clump changes its look at is moved, either way, at
// random: so the changes don't draw lines on the ground.
const LOD_DITHER: f32 = 2.5;
// Tallest a clump stands at height 1 (m), bent over and leaning out included.
const CLUMP_REACH: f32 = 0.8;
// Wind gusts: cell size of their noise (m, a whole number of them in the
// 1024 m the places repeat over) and how fast they roll along (m/s).
const GUST_CELL: f32 = 16.0;
const GUST_CELLS: i32 = 64;
const GUST_SPEED: f32 = 5.0;

struct Cull {
  view_proj: mat4x4<f32>,    // eye-relative world → clip
  turn: array<vec4<f32>, 3>, // the planet's rotation, by column
  center: vec4<f32>,         // xyz: planet's centre, eye-relative; w: time (s)
  ranges: vec4<f32>,         // where full clumps, simple clumps and cards end (m), fade length (m)
  thin: vec4<f32>,           // x: where thinning starts (m), y: most a clump is widened
  wind: vec4<f32>,           // xyz: the planet's axis (world), w: wind strength
  capacity: vec4<u32>,       // room for each look, and in each tile
};

// A tile: xyz its origin (eye-relative), w its clump count; and its origin in
// the planet's frame, less whole 1024 m, for what moves with the land, w the
// share of the thickest grass it was scattered with.
struct Tile {
  origin: vec4<f32>,
  place: vec4<f32>,
};

// As scattered: position from the tile's origin (planet frame), and the bits
// of its look (`pack_clump` in grass.rs): the square root of its color in 8
// bits a channel, its height in 5, how open to the sky the ground is in 3.
struct Clump {
  a: vec4<f32>,
};

// Range of clump heights (m) the 5 bits hold; must match grass.rs.
const HEIGHTS = vec2(0.2, 2.0);

// As drawn: position (eye-relative), height; color (sqrt, packed), turn,
// width, sway in the wind.
struct Shown {
  a: vec4<f32>,
  color: u32,
  turn: f32,
  width: f32,
  sway: f32,
};

struct Draw {
  index_count: u32,
  instance_count: atomic<u32>,
  first_index: u32,
  base_vertex: i32,
  first_instance: u32,
};

@group(0) @binding(0) var<uniform> cull: Cull;
@group(0) @binding(1) var<storage, read> tiles: array<Tile>;
@group(0) @binding(2) var<storage, read> pool: array<Clump>;
@group(0) @binding(3) var<storage, read_write> draws: array<Draw, 3>;
@group(0) @binding(4) var<storage, read_write> shown: array<Shown>;

fn hash(n: u32) -> f32 {
  return f32(pcg3d(vec3(n, n ^ 0x5bd1e995u, 17u)).x >> 8u) / 16777216.0;
}

// Whether a ball at `p` (eye-relative) with `radius` is at least partly in view.
fn in_view(p: vec3<f32>, radius: f32) -> bool {
  let m = cull.view_proj;
  let row0 = vec4(m[0].x, m[1].x, m[2].x, m[3].x);
  let row1 = vec4(m[0].y, m[1].y, m[2].y, m[3].y);
  let row3 = vec4(m[0].w, m[1].w, m[2].w, m[3].w);
  let planes = array<vec4<f32>, 4>(row3 + row0, row3 - row0, row3 + row1, row3 - row1);
  for (var i = 0u; i < 4u; i++) {
    let plane = planes[i];
    if dot(plane.xyz, p) + plane.w < -radius * length(plane.xyz) {
      return false;
    }
  }
  return true;
}

@compute @workgroup_size(64)
fn cull_grass(@builtin(global_invocation_id) id: vec3<u32>) {
  let slot = id.y;
  let i = id.x;
  let tile = tiles[slot];
  let count = u32(tile.origin.w);
  if i >= count {
    return;
  }
  let index = slot * TILE_CAPACITY + i;
  let clump = pool[index];
  let bits = bitcast<u32>(clump.a.w);
  let tall = HEIGHTS.x + f32((bits >> 24u) & 31u) / 31.0 * (HEIGHTS.y - HEIGHTS.x);
  let turn = mat3x3(cull.turn[0].xyz, cull.turn[1].xyz, cull.turn[2].xyz);
  let p = tile.origin.xyz + turn * clump.a.xyz;
  let d = length(p);
  if d > cull.ranges.z {
    return;
  }
  // Its distance, moved at random a little clump by clump, says how it's
  // drawn. Past the land's finest ring, fewer are drawn the further off (as
  // the square, so it looks as thick on screen), wider to make up for it; a
  // tile scattered thinner has fewer to start with. They're in a random order,
  // so the first so many are spread evenly; the last of them shrinks away
  // rather than popping.
  let at = d + (hash(index) - 0.5) * 2.0 * LOD_DITHER;
  var look = 2u;
  if at < cull.ranges.x {
    look = 0u;
  } else if at < cull.ranges.y {
    look = 1u;
  }
  let keep = min(1.0, pow(cull.thin.x / max(at, 1.0), 2.0));
  let kept = min(keep / max(tile.place.w, 1e-6), 1.0) * f32(count) - f32(i);
  if kept <= 0.0 {
    return;
  }
  // The furthest shrink into the ground, which carries the grass on from there.
  let height = tall * min(kept, 1.0) * saturate((cull.ranges.z - d) / cull.ranges.w);
  if height < 0.03 {
    return;
  }
  let up = normalize(p - cull.center.xyz);
  if !in_view(p + up * 0.4 * CLUMP_REACH * height, CLUMP_REACH * height + 0.2) {
    return;
  }
  let k = atomicAdd(&draws[look].instance_count, 1u);
  if k >= cull.capacity[look] {
    return;
  }
  var base = 0u;
  if look > 0u {
    base += cull.capacity.x;
  }
  if look > 1u {
    base += cull.capacity.y;
  }
  // Gusts roll over the land: a noise in the planet's frame, moving.
  let place = tile.place.xyz + clump.a.xyz;
  let time = cull.center.w;
  let drift = vec3(1.0, 0.0, 0.6) * GUST_SPEED * time;
  let gust = gradient_noise_tiled((place - drift) / GUST_CELL, 7u, GUST_CELLS).x;
  let sway = cull.wind.w * (0.45 + 0.9 * max(gust + 0.3, 0.0));
  var out: Shown;
  out.a = vec4(p, height);
  // Its color as is; how open the ground is, from 3 bits to 8.
  out.color = (bits & 0xffffffu) | (u32(round(f32(bits >> 29u) / 7.0 * 255.0)) << 24u);
  out.turn = hash(index ^ 0x9e3779b9u) * 6.2831853;
  out.width = min(mix(1.0, inverseSqrt(keep), 0.6), cull.thin.y);
  out.sway = sway;
  shown[base + k] = out;
}

// Over-full draws are cut back to what their room holds.
@compute @workgroup_size(1)
fn clamp_draws() {
  for (var i = 0u; i < 3u; i++) {
    let n = atomicLoad(&draws[i].instance_count);
    atomicStore(&draws[i].instance_count, min(n, cull.capacity[i]));
  }
}
