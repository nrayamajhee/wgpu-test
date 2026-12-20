// Skinning: moves a mesh's vertices with its bones, once per frame, writing
// them into the mesh's own vertex buffer. Every pass that draws the mesh
// (shading, shadows, wireframe) then sees it posed, with no changes of its own.

struct Influence {
  joints: vec4<u32>,
  weights: vec4<f32>,
};

// Per joint: mesh space → posed model space (bone pose × inverse bind).
@group(0) @binding(0) var<storage, read> joints: array<mat4x4<f32>>;
@group(0) @binding(1) var<storage, read> influences: array<Influence>;
// Interleaved PBR vertices: as modelled, and posed.
@group(0) @binding(2) var<storage, read> source: array<f32>;
@group(0) @binding(3) var<storage, read_write> posed: array<f32>;

// Must match PBR_VERTEX_FLOATS in src/renderer/mesh.rs. Position, normal and
// tangent (with its sign) lead each vertex; the rest isn't touched.
const VERTEX_FLOATS: u32 = 17u;

fn load(at: u32) -> vec3<f32> {
  return vec3(source[at], source[at + 1u], source[at + 2u]);
}

fn store(at: u32, v: vec3<f32>) {
  posed[at] = v.x;
  posed[at + 1u] = v.y;
  posed[at + 2u] = v.z;
}

// Unit length, or zero for a missing tangent.
fn direction(v: vec3<f32>) -> vec3<f32> {
  return v / max(length(v), 1e-12);
}

// Must match WORKGROUP in src/renderer/skin.rs.
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
  let i = id.x;
  if (i >= arrayLength(&influences)) {
    return;
  }
  let influence = influences[i];
  let m = joints[influence.joints.x] * influence.weights.x
    + joints[influence.joints.y] * influence.weights.y
    + joints[influence.joints.z] * influence.weights.z
    + joints[influence.joints.w] * influence.weights.w;
  let at = i * VERTEX_FLOATS;
  store(at, (m * vec4(load(at), 1.0)).xyz);
  store(at + 3u, direction((m * vec4(load(at + 3u), 0.0)).xyz));
  store(at + 6u, direction((m * vec4(load(at + 6u), 0.0)).xyz));
}
