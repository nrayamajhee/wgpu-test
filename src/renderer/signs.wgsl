// Key prompts standing in the world, facing the camera, of quads from storage,
// six vertices to each: letters, and keys with their letter cut out.

// Only the leading view-projection of the PBR `Frame` block is read.
struct Frame {
  view_proj: mat4x4<f32>,
};

struct Quad {
  // Top left corner (eye-relative; w: opacity).
  corner: vec4<f32>,
  // Along its top (w: its width in keys, or 0 for a letter), and down its side
  // (w: width of the letter's cell in keys, for a key).
  across: vec4<f32>,
  down: vec4<f32>,
  // The letter's cell in the font: left, top, width, height.
  cell: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(0) var<storage, read> quads: array<Quad>;
@group(1) @binding(1) var font: texture_2d<f32>;
@group(1) @binding(2) var smooth_sampler: sampler;

struct Out {
  @builtin(position) clip: vec4<f32>,
  // Across the quad, 0..1 each way.
  @location(0) at: vec2<f32>,
  @location(1) @interpolate(flat) index: u32,
};

@vertex
fn vs_main(@builtin(vertex_index) v: u32) -> Out {
  var corners = array(vec2(0.0, 0.0), vec2(0.0, 1.0), vec2(1.0, 1.0), vec2(0.0, 0.0), vec2(1.0, 1.0), vec2(1.0, 0.0));
  let quad = quads[v / 6u];
  let c = corners[v % 6u];
  var out: Out;
  out.clip = frame.view_proj * vec4(quad.corner.xyz + quad.across.xyz * c.x + quad.down.xyz * c.y, 1.0);
  out.at = c;
  out.index = v / 6u;
  return out;
}

// How square a key is: 2 is a circle, and more is squarer.
const SQUARENESS: f32 = 4.5;
// How dark the shadow is that sets it off from bright ground.
const SHADOW: f32 = 0.5;

@fragment
fn fs_main(in: Out) -> @location(0) vec4<f32> {
  let quad = quads[in.index];
  let is_key = quad.across.w > 0.0;
  // Where in the letter's cell, which is in the middle of a key.
  let scale = select(1.0, quad.across.w / quad.down.w, is_key);
  let inside = (in.at - 0.5) * scale + 0.5;
  let distance = textureSample(font, smooth_sampler, quad.cell.xy + clamp(inside, vec2(0.0), vec2(1.0)) * quad.cell.zw).r;
  let blur = max(fwidth(distance), 1e-4);
  let letter = smoothstep(0.5 - 0.7 * blur, 0.5 + 0.7 * blur, distance);

  let p = abs(in.at - 0.5) * quad.across.w;
  let out_by = pow(pow(p.x, SQUARENESS) + pow(p.y, SQUARENESS), 1.0 / SQUARENESS) - 0.5;
  let edge = max(fwidth(out_by), 1e-4);

  var white = letter;
  var shadow = SHADOW * smoothstep(0.1, 0.5, distance);
  if (is_key) {
    white = (1.0 - smoothstep(-0.7 * edge, 0.7 * edge, out_by)) * (1.0 - letter);
    shadow = SHADOW * (1.0 - smoothstep(0.0, 0.1, out_by)) * (1.0 - letter) * step(-edge, out_by);
  }
  let alpha = white + (1.0 - white) * shadow;
  return vec4(vec3(white / max(alpha, 1e-4)), alpha * quad.corner.w);
}
