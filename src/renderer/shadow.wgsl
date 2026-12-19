// Shadow cascade depth pass: positions only, through the cascade's
// world → shadow-map matrix. No fragment stage: depth is all it writes.

struct Cascade {
  view_proj: mat4x4<f32>,
};

// Only the leading model matrix of the PBR `Object` block is read.
struct Object {
  model: mat4x4<f32>,
};

@group(0) @binding(0) var<uniform> cascade: Cascade;
@group(1) @binding(0) var<uniform> object: Object;

@vertex
fn vs_main(@location(0) position: vec3<f32>) -> @builtin(position) vec4<f32> {
  return cascade.view_proj * object.model * vec4(position, 1.0);
}
