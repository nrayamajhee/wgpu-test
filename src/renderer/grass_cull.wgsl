// Grass culling: every clump of every tile around the eye, each frame. Thins
// them with distance from the eye, leaves out those outside the view, sorts
// the rest into the four ways grass is drawn by their tile's layer, and
// counts them into the indirect draws. See
// src/renderer/grass.rs and the book's *Grass* chapter. Follows `noise.wgsl`.

// Must match GRASS_TILE_CAPACITY in src/renderer/grass.rs.
const TILE_CAPACITY: u32 = 1280u;
// Tallest a clump stands at height 1 (m), bent over and leaning out included.
const CLUMP_REACH: f32 = 0.8;
// Edge (m) of the smallest tiles, scattered thickest: a tile scattered with a
// quarter as many is twice as wide. Its origin is its middle, so a ball this
// wide around it holds it all.
const FINEST_EDGE: f32 = 8.3;
// Tallest a clump stands (m), widened included: what a tile's ball adds.
const TALLEST: f32 = 2.0;
// Wind gusts: cell size of their noise (m, a whole number of them in the
// 1024 m the places repeat over) and how fast they roll along (m/s).
const GUST_CELL: f32 = 16.0;
const GUST_CELLS: i32 = 64;
const GUST_SPEED: f32 = 5.0;

struct Cull {
  view_proj: mat4x4<f32>,    // eye-relative world → clip
  turn: array<vec4<f32>, 3>, // the planet's rotation, by column
  center: vec4<f32>,         // xyz: planet's centre, eye-relative; w: time (s)
  ranges: vec4<f32>,         // x: how far grass reaches (m), y: how far before it the last shrink away (m), z: how far full clumps reach (m), w: shadow samples
  thin: vec4<f32>,           // x: where thinning starts (m), y: most a clump is widened, z: 1 = layer view
  wind: vec4<f32>,           // xyz: the planet's axis (world), w: wind strength
  capacity: vec4<u32>,       // room for each look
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
// The layer view: a color for each layer, nearest first, far apart from each
// other and from grass green. Linear; must match the key in
// src/ui/world_generator.rs.
const LAYER_COLORS = array<vec3<f32>, 4>(
  vec3(1.0, 0.0, 0.0),   // red
  vec3(0.0, 0.1, 1.0),   // blue
  vec3(1.0, 1.0, 0.0),   // yellow
  vec3(0.45, 0.0, 1.0),  // purple
);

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
@group(0) @binding(3) var<storage, read_write> draws: array<Draw, 4>;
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
  // The whole tile first, the same for all its clumps: passed over if it's
  // out of view or reach, and its clumps past the most any of it draws.
  let share = max(tile.place.w, 1e-6);
  let edge = FINEST_EDGE * inverseSqrt(share);
  let nearest = max(length(tile.origin.xyz) - edge, 1.0);
  if nearest > cull.ranges.x || !in_view(tile.origin.xyz, edge + TALLEST) {
    return;
  }
  let most = min(1.0, pow(cull.thin.x / nearest, 2.0));
  if f32(i) >= ceil(min(most / share, 1.0) * f32(count)) {
    return;
  }
  let index = slot * TILE_CAPACITY + i;
  let clump = pool[index];
  let bits = bitcast<u32>(clump.a.w);
  let tall = HEIGHTS.x + f32((bits >> 24u) & 31u) / 31.0 * (HEIGHTS.y - HEIGHTS.x);
  let turn = mat3x3(cull.turn[0].xyz, cull.turn[1].xyz, cull.turn[2].xyz);
  let p = tile.origin.xyz + turn * clump.a.xyz;
  let d = length(p);
  if d > cull.ranges.x {
    return;
  }
  // Its tile's layer, from the share it was scattered with (1 in the nearest,
  // a quarter for each further), says how it's drawn: full clumps, simple
  // clumps, crossed cards, one card.
  var layer = min(u32(round(log(share) / log(0.25))), 3u);
  // Simple clumps may take over before the nearest tiles end: here and there at
  // first, by a chance of each clump's own, so there's no edge to see.
  if layer == 0u && d > cull.ranges.z * (0.7 + 0.3 * hash(index)) {
    layer = 1u;
  }
  // Past the thickest, fewer are drawn the further off (as the square, so
  // they look as many on screen), wider by as much (both ways, so the ground
  // is as covered from above); a tile scattered thinner has fewer to start
  // with. They're in a random order, so the first so many are spread evenly;
  // the last of them shrinks away rather than popping.
  let keep = min(1.0, pow(cull.thin.x / max(d, 1.0), 2.0));
  let kept = min(keep / share, 1.0) * f32(count) - f32(i);
  if kept <= 0.0 {
    return;
  }
  // The furthest shrink into the ground, which carries the grass on from there.
  let height = tall * min(kept, 1.0) * saturate((cull.ranges.x - d) / cull.ranges.y);
  if height < 0.03 {
    return;
  }
  let up = normalize(p - cull.center.xyz);
  if !in_view(p + up * 0.4 * CLUMP_REACH * height, CLUMP_REACH * height + 0.2) {
    return;
  }
  let k = atomicAdd(&draws[layer].instance_count, 1u);
  if k >= cull.capacity[layer] {
    return;
  }
  var base = 0u;
  for (var l = 0u; l < layer; l++) {
    base += cull.capacity[l];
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
  if cull.thin.z > 0.5 {
    // Its layer's color in place of its own (square roots, as packed); how
    // open the ground is stays.
    out.color = (pack4x8unorm(vec4(sqrt(LAYER_COLORS[layer]), 0.0)) & 0xffffffu) | (out.color & 0xff000000u);
  }
  out.turn = hash(index ^ 0x9e3779b9u) * 6.2831853;
  if layer == 3u {
    // One card: turned about the up to face the eye, in the frame the
    // drawing builds (`vs_grass` in grass.wgsl).
    let side = select(vec3(1.0, 0.0, 0.0), vec3(0.0, 0.0, 1.0), abs(up.x) > 0.9);
    let x0 = normalize(cross(up, side));
    let z0 = cross(x0, up);
    let across = cross(up, -p);
    out.turn = atan2(dot(across, z0), dot(across, x0));
  }
  out.width = clamp(inverseSqrt(keep), 1.0, cull.thin.y);
  out.sway = sway;
  shown[base + k] = out;
}

// Over-full draws are cut back to what their room holds.
@compute @workgroup_size(1)
fn clamp_draws() {
  for (var i = 0u; i < 4u; i++) {
    let n = atomicLoad(&draws[i].instance_count);
    atomicStore(&draws[i].instance_count, min(n, cull.capacity[i]));
  }
}
