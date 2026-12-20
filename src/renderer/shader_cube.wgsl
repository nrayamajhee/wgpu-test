// The sky: stars, the sun, and the air in front of them. Follows
// `atmosphere.wgsl`. See docs/atmosphere.md.
//
// The matrix has no camera translation, so the mesh stays centred on the eye.
// Depth is forced to 0 (Reversed-Z far plane): the sky is drawn only where nothing else is.

@group(0) @binding(0)
var<uniform> view_proj: mat4x4<f32>;

@group(1) @binding(0)
var tex_sampler: sampler;

@group(1) @binding(1)
var tex_cube: texture_cube<f32>;

@group(2) @binding(0) var<uniform> atmosphere: Atmosphere;
@group(2) @binding(1) var lut_sampler: sampler;
@group(2) @binding(2) var transmittance_lut: texture_2d<f32>;
@group(2) @binding(3) var multiscatter_lut: texture_2d<f32>;
@group(2) @binding(4) var irradiance_lut: texture_2d<f32>;
@group(2) @binding(5) var sky_view_lut: texture_2d<f32>;

// Apparent radius of the sun's disc (radians): a little over the real one, to
// read as a disc rather than a dot.
const SUN_RADIUS: f32 = 0.0065;
// Brightness of the disc, and of the glare around it per unit of sunlight. The
// real disc is far brighter, but past this a red sun turns white on screen.
const SUN_DISC: f32 = 6.0;
const SUN_GLARE: f32 = 0.5;
// How fast a bright sky hides the stars behind it.
const STAR_FADE: f32 = 40.0;

struct VertexOutput {
  @builtin(position) position: vec4<f32>,
  @location(0) direction: vec3<f32>,
};

@vertex
fn vs_main(@location(0) position: vec3<f32>) -> VertexOutput {
  var out: VertexOutput;
  let clip = view_proj * vec4(position, 1.0);
  // z = 0 gives depth 0 (Reversed-Z far plane) after the perspective divide.
  out.position = vec4(clip.xy, 0.0, clip.w);
  out.direction = position;
  return out;
}

// The sky along `d`, from the table `sky_view` filled.
fn sky_from_table(p: vec3<f32>, d: vec3<f32>, below: bool) -> vec3<f32> {
  let size = vec2<f32>(textureDimensions(sky_view_lut));
  let r = length(p);
  let up = p / r;
  let d_up = clamp(dot(d, up), -1.0, 1.0);
  let angle = acos(d_up);
  let horizon = acos(-sqrt(max(1.0 - (ground_radius() / r) * (ground_radius() / r), 0.0)));
  let half = size.y * 0.5;
  var row: f32;
  if below {
    row = half + sqrt(saturate((angle - horizon) / (ATM_PI - horizon))) * (half - 1.0);
  } else {
    row = (half - 1.0) * (1.0 - sqrt(saturate(1.0 - angle / horizon)));
  }
  let sun = atmosphere.sun.xyz;
  let d_side = d - d_up * up;
  let sun_side = sun - dot(sun, up) * up;
  let azimuth_cos = dot(d_side, sun_side) / max(length(d_side) * length(sun_side), 1e-6);
  let column = sqrt(saturate(0.5 - 0.5 * azimuth_cos)) * (size.x - 1.0);
  return textureSampleLevel(sky_view_lut, lut_sampler, (vec2(column, row) + 0.5) / size, 0.0).rgb;
}

// HDR light that tone maps to `x`: the star images are already display colors.
fn undo_tone_map(x_in: vec3<f32>) -> vec3<f32> {
  let x = min(x_in, vec3(0.97));
  let a = 2.51 - 2.43 * x;
  let b = 0.03 - 0.59 * x;
  return (-b + sqrt(b * b + 4.0 * a * 0.14 * x)) / (2.0 * a);
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
  // Sample the top mip: without explicit LOD, derivatives across the
  // cube's face seams would pick blurry mips.
  let star = textureSampleLevel(tex_cube, tex_sampler, in.direction, 0.0).rgb;
  let d = normalize(in.direction);
  let p = atmosphere.camera.xyz;
  let to_ground = distance_to_ground(p, d);
  let below = to_ground < 1e8;
  let sunlight = atmosphere.sun_light.rgb;

  // The air, and how much of what's behind it gets through.
  var air = vec3(0.0);
  var clear = vec3(1.0);
  if atmosphere.camera.w > 0.5 {
    let crossing = cross_air(p, d, to_ground, 32u, below);
    air = crossing.light;
    clear = crossing.clear;
  } else {
    air = sky_from_table(p, d, below);
    clear = transmittance_to_space(length(p), dot(p, d) / length(p));
  }
  if below {
    clear = vec3(0.0);
  }

  // The sun, dimmer toward its edge, and red through enough air.
  let off = length(d - atmosphere.sun.xyz);
  let edge = saturate(1.0 - (off / SUN_RADIUS) * (off / SUN_RADIUS));
  let disc = (0.4 + 0.6 * sqrt(edge)) * smoothstep(1.06, 0.94, off / SUN_RADIUS);
  let glare = SUN_GLARE * (exp(-off / 0.008) + 0.03 * exp(-off / 0.05));
  let sun = select(sunlight_at(p), vec3(0.0), below) * sunlight;
  let strongest = max(sun.r, max(sun.g, sun.b));
  let disc_color = sun / max(strongest, 1e-4) * SUN_DISC * saturate(strongest * 2.0);
  let sky = (air * sunlight + sun * glare + disc_color * disc) * atmosphere.sun_light.w;

  // Eyes adjusted to a bright sky can't see stars in it.
  let brightness = dot(sky, vec3(0.2126, 0.7152, 0.0722));
  let stars = undo_tone_map(star) * clear * exp(-STAR_FADE * brightness);
  let color = tone_map(sky + stars);

  // Half a display step of noise keeps the smooth gradients from banding.
  let noise = fract(52.9829189 * fract(dot(in.position.xy, vec2(0.06711056, 0.00583715)))) - 0.5;
  let display = pow(color, vec3(1.0 / 2.2)) + noise / 255.0;
  return vec4(pow(max(display, vec3(0.0)), vec3(2.2)), 1.0);
}
