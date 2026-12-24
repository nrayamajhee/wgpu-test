// Wireframe overlay: each triangle's three edges as lines, drawn over the
// shaded surface. The vertex shader pulls corners straight from the mesh's
// index and position buffers, so meshes need no separate line buffers:
// vertex `v` is end `v % 2` of edge `(v % 6) / 2` of triangle `v / 6`.

// Only the leading view-projection of the PBR `Frame` block is read.
struct Frame {
  view_proj: mat4x4<f32>,
};

// Only the leading model matrix of the PBR `Object` block is read.
struct Object {
  model: mat4x4<f32>,
};

@group(0) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(0) var<uniform> object: Object;
@group(1) @binding(1) var<storage, read> indices: array<u32>;
// The interleaved PBR vertices; positions lead each one.
@group(1) @binding(2) var<storage, read> vertices: array<f32>;
// Must match PBR_VERTEX_FLOATS in src/renderer/mesh.rs.
const VERTEX_FLOATS: u32 = 17u;

// Lines sit this share of their distance nearer the camera, so they win the
// depth test against their own (rasterized slightly differently) triangles.
const LIFT: f32 = 0.001;

@vertex
fn vs_main(@builtin(vertex_index) v: u32) -> @builtin(position) vec4<f32> {
  let triangle = v / 6u;
  let edge = (v % 6u) / 2u;
  let corner = (edge + v % 2u) % 3u;
  let i = indices[triangle * 3u + corner];
  let at = VERTEX_FLOATS * i;
  let p = vec3(vertices[at], vertices[at + 1u], vertices[at + 2u]);
  var clip = frame.view_proj * object.model * vec4(p, 1.0);
  // Reversed-Z: larger depth is nearer.
  clip.z *= 1.0 + LIFT;
  return clip;
}

@fragment
fn fs_main() -> @location(0) vec4<f32> {
  return vec4(undo_tone_map(vec3(1.0)), 1.0);
}
