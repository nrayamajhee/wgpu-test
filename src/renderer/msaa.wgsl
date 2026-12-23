// Copies the antialiased frame's depth (its first sample) to the plain depth
// buffer, which the clouds and contact shading read.

@group(0) @binding(0) var depth: texture_depth_multisampled_2d;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
  return vec4(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) at: vec4<f32>) -> @builtin(frag_depth) f32 {
  return textureLoad(depth, vec2<i32>(at.xy), 0);
}
