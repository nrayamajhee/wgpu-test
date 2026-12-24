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
@group(2) @binding(6) var ground_colors: texture_cube<f32>; // not used here

// Brightness of the disc, and of the glare around it per unit of sunlight. The
// real disc is far brighter, but past this a red sun turns white on screen.
const SUN_DISC: f32 = 6.0;
const SUN_GLARE: f32 = 0.5;
// Brightness of the sun's own thin air, which only shows around an eclipse.
const SUN_CORONA: f32 = 0.03;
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

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
  // Sample the top mip: without explicit LOD, derivatives across the
  // cube's face seams would pick blurry mips.
  let star = textureSampleLevel(tex_cube, tex_sampler, unturned(in.direction), 0.0).rgb;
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
    air = sky_from_table(sky_view_lut, p, d, below);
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
  let corona = clear * sunlight * SUN_CORONA * exp(-max(off - SUN_RADIUS, 0.0) / 0.005);
  let sky = (air * sunlight + sun * glare + corona + disc_color * disc) * atmosphere.sun_light.w;

  // Eyes adjusted to a bright sky can't see stars in it.
  let brightness = dot(sky, vec3(0.2126, 0.7152, 0.0722));
  let stars = undo_tone_map(star_light(star)) * exp(-STAR_FADE * brightness);
  if below {
    return vec4(sky, 1.0);
  }
  return vec4(sky + stars, 1.0);
}
