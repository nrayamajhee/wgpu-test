// Grass culling: every clump of every tile around the eye, each frame. Thins
// them over the rings of the land's detail, leaves out those outside the view,
// sorts the rest into the three ways grass is drawn, and counts them into the
// indirect draws. See
// src/renderer/grass.rs and the book's *Grass* chapter. Follows `noise.wgsl`.

// Must match GRASS_TILE_CAPACITY in src/renderer/grass.rs.
const TILE_CAPACITY: u32 = 768u;
// How far (m) the distance a clump changes ring at is moved, either way, at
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
  rings: vec4<f32>,          // where the rings of the land's detail end (m), finest first
  shares: vec4<f32>,         // xyz: share of clumps drawn in rings 2–4, w: fade length (m)
  wind: vec4<f32>,           // xyz: the planet's axis (world), w: wind strength
  capacity: vec4<u32>,       // room for each look, and in each tile
};

// A tile: xyz its origin (eye-relative), w its clump count; and its origin in
// the planet's frame, less whole 1024 m, for what moves with the land.
struct Tile {
  origin: vec4<f32>,
  place: vec4<f32>,
};

// As scattered: position from the tile's origin (planet frame), height; linear
// color, turn.
struct Clump {
  a: vec4<f32>,
  b: vec4<f32>,
};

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
  let turn = mat3x3(cull.turn[0].xyz, cull.turn[1].xyz, cull.turn[2].xyz);
  let p = tile.origin.xyz + turn * clump.a.xyz;
  let d = length(p);
  if d > cull.rings.w {
    return;
  }
  // The ring it's in (its edges moved at random a little, clump by clump), and
  // so how it's drawn: all the clumps in the finest ring, fewer in each after,
  // wider to make up for it. They're in a random order, so the first so many
  // are spread evenly; the last of them shrinks away rather than popping.
  let at = d + (hash(index) - 0.5) * 2.0 * LOD_DITHER;
  var keep = 1.0;
  var look = 0u;
  if at >= cull.rings.z {
    keep = cull.shares.z;
    look = 2u;
  } else if at >= cull.rings.y {
    keep = cull.shares.y;
    look = 1u;
  } else if at >= cull.rings.x {
    keep = cull.shares.x;
    look = 1u;
  }
  let kept = keep * f32(count) - f32(i);
  if kept <= 0.0 {
    return;
  }
  // The furthest shrink into the ground, which carries the grass on from there.
  let height = clump.a.w * min(kept, 1.0) * saturate((cull.rings.w - d) / cull.shares.w);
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
  out.color = pack4x8unorm(vec4(sqrt(saturate(clump.b.rgb)), 0.0));
  out.turn = clump.b.w;
  out.width = mix(1.0, inverseSqrt(keep), 0.6);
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
