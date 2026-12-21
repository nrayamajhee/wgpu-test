// Hashes and gradient noise, prepended after `atmosphere.wgsl` to the shaders
// that need them (surfaces' bumps, clouds). The weather's copy in
// src/renderer/clouds.rs must match.

fn pcg3d(v_in: vec3<u32>) -> vec3<u32> {
  var v = v_in * 1664525u + 1013904223u;
  v.x += v.y * v.z;
  v.y += v.z * v.x;
  v.z += v.x * v.y;
  v ^= v >> vec3(16u);
  v.x += v.y * v.z;
  v.y += v.z * v.x;
  v.z += v.x * v.y;
  return v;
}

// Pseudo-random lattice gradient in [-1, 1]^3.
fn lattice_gradient(cell: vec3<i32>, seed: u32) -> vec3<f32> {
  let h = pcg3d(bitcast<vec3<u32>>(cell) ^ vec3(seed * 0x9E3779B9u, seed * 0x85EBCA6Bu, seed * 0xC2B2AE35u));
  return vec3<f32>(h >> vec3(8u)) * (2.0 / 16777215.0) - 1.0;
}

// 3D gradient noise (quintic) with analytic derivatives (Quilez):
// returns (value, d/dx, d/dy, d/dz), value roughly in [-0.8, 0.8].
fn gradient_noise_d(x: vec3<f32>, seed: u32) -> vec4<f32> {
  return gradient_noise_tiled(x, seed, 0);
}

// The lattice cell `c`, repeating every `cells` cells along each axis (never if
// `cells` is 0).
fn tile_cell(c: vec3<i32>, cells: i32) -> vec3<i32> {
  if cells <= 0 {
    return c;
  }
  return ((c % cells) + cells) % cells;
}

// `gradient_noise_d`, repeating every `cells` units along each axis (never if
// `cells` is 0): a whole number of repeats then changes nothing, which lets a
// surface far from the world's origin be sampled near it instead.
fn gradient_noise_tiled(x: vec3<f32>, seed: u32, cells: i32) -> vec4<f32> {
  let i = floor(x);
  let f = x - i;
  let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
  let du = 30.0 * f * f * (f * (f - 2.0) + 1.0);
  let c = vec3<i32>(i);

  let ga = lattice_gradient(tile_cell(c, cells), seed);
  let gb = lattice_gradient(tile_cell(c + vec3(1, 0, 0), cells), seed);
  let gc = lattice_gradient(tile_cell(c + vec3(0, 1, 0), cells), seed);
  let gd = lattice_gradient(tile_cell(c + vec3(1, 1, 0), cells), seed);
  let ge = lattice_gradient(tile_cell(c + vec3(0, 0, 1), cells), seed);
  let gf = lattice_gradient(tile_cell(c + vec3(1, 0, 1), cells), seed);
  let gg = lattice_gradient(tile_cell(c + vec3(0, 1, 1), cells), seed);
  let gh = lattice_gradient(tile_cell(c + vec3(1, 1, 1), cells), seed);

  let va = dot(ga, f);
  let vb = dot(gb, f - vec3(1.0, 0.0, 0.0));
  let vc = dot(gc, f - vec3(0.0, 1.0, 0.0));
  let vd = dot(gd, f - vec3(1.0, 1.0, 0.0));
  let ve = dot(ge, f - vec3(0.0, 0.0, 1.0));
  let vf = dot(gf, f - vec3(1.0, 0.0, 1.0));
  let vg = dot(gg, f - vec3(0.0, 1.0, 1.0));
  let vh = dot(gh, f - vec3(1.0, 1.0, 1.0));

  let k_xy = va - vb - vc + vd;
  let k_yz = va - vc - ve + vg;
  let k_zx = va - vb - ve + vf;
  let k_xyz = -va + vb + vc - vd + ve - vf - vg + vh;

  let value = va + u.x * (vb - va) + u.y * (vc - va) + u.z * (ve - va)
    + u.x * u.y * k_xy + u.y * u.z * k_yz + u.z * u.x * k_zx + u.x * u.y * u.z * k_xyz;
  let gradient = ga + u.x * (gb - ga) + u.y * (gc - ga) + u.z * (ge - ga)
    + u.x * u.y * (ga - gb - gc + gd) + u.y * u.z * (ga - gc - ge + gg)
    + u.z * u.x * (ga - gb - ge + gf) + u.x * u.y * u.z * (-ga + gb + gc - gd + ge - gf - gg + gh)
    + du * (vec3(vb - va, vc - va, ve - va)
      + u.yzx * vec3(k_xy, k_yz, k_zx)
      + u.zxy * vec3(k_zx, k_xy, k_yz)
      + u.yzx * u.zxy * k_xyz);
  return vec4(value, gradient);
}
