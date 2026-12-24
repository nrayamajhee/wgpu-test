// Collision view: the edges of the physics shapes, as lines. Each shape's
// edges are a vertex buffer in its own space; the instance index picks where
// it is and its color.

// Only the leading view-projection of the PBR `Frame` block is read.
struct Frame {
  view_proj: mat4x4<f32>,
};

struct Shape {
  // Shape space to eye-relative world space.
  model: mat4x4<f32>,
  color: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var<storage, read> shapes: array<Shape>;

struct LineOut {
  @builtin(position) clip: vec4<f32>,
  @location(0) color: vec3<f32>,
};

// As the wireframe's: lines sit this share of their distance nearer the
// camera, to win the depth test against the surface they lie on.
const LIFT: f32 = 0.001;
// How strongly lines show through what's in front of them.
const BEHIND: f32 = 0.3;

@vertex
fn vs_main(@location(0) at: vec3<f32>, @builtin(instance_index) i: u32) -> LineOut {
  let shape = shapes[i];
  var out: LineOut;
  out.clip = frame.view_proj * shape.model * vec4(at, 1.0);
  // Reversed-Z: larger depth is nearer.
  out.clip.z *= 1.0 + LIFT;
  out.color = shape.color.rgb;
  return out;
}

@fragment
fn fs_seen(in: LineOut) -> @location(0) vec4<f32> {
  return vec4(undo_tone_map(in.color), 1.0);
}

@fragment
fn fs_behind(in: LineOut) -> @location(0) vec4<f32> {
  return vec4(undo_tone_map(in.color), BEHIND);
}
