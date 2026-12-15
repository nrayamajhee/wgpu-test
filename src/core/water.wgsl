// Reflective blue ocean water shader for the noise-displaced hydrosphere.
//
// Keeps the procedural Fbm/Perlin noise heightmap geometry as the ocean wave
// shell, layering animated capillary ripples, strong Fresnel skybox reflections,
// sharp sun specular glints, and depth-tinted blue translucency so submerged
// continental shelves and bathymetry subtly show through.

const PI: f32 = 3.14159265;
const MAX_SUNS: u32 = 4u;
const MAX_POINT_LIGHTS: u32 = 8u;

struct Sun {
  direction: vec4<f32>,
  color: vec4<f32>,
};

struct PointLight {
  position: vec4<f32>,
  color: vec4<f32>,
};

// Group 0: shared per-frame lighting & skybox environment (matches pbr.wgsl).
struct Frame {
  view_proj: mat4x4<f32>,
  camera_position: vec4<f32>,
  ambient: vec4<f32>,
  counts: vec4<f32>, // x: suns, y: points, z: env max mip, w: elapsed time (s)
  suns: array<Sun, MAX_SUNS>,
  points: array<PointLight, MAX_POINT_LIGHTS>,
};

// Group 1: water surface parameters.
struct Water {
  model: mat4x4<f32>,
  deep_color: vec4<f32>,
  shallow_color: vec4<f32>,
  // x: roughness, y: reflectivity boost, z: base opacity, w: ripple strength
  params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var env_sampler: sampler;
@group(0) @binding(2) var environment: texture_cube<f32>;

@group(1) @binding(0) var<uniform> water: Water;

struct VertexInput {
  @location(0) position: vec3<f32>,
  @location(1) normal: vec3<f32>,
  @location(2) color: vec3<f32>,
};

struct VertexOutput {
  @builtin(position) clip_position: vec4<f32>,
  @location(0) world_position: vec3<f32>,
  @location(1) world_normal: vec3<f32>,
  @location(2) local_pos: vec3<f32>,
  @location(3) color: vec3<f32>,
};

@vertex
fn vs_main(in: VertexInput) -> VertexOutput {
  let world = water.model * vec4(in.position, 1.0);
  var out: VertexOutput;
  out.clip_position = frame.view_proj * world;
  out.world_position = world.xyz;
  out.world_normal = normalize((water.model * vec4(in.normal, 0.0)).xyz);
  out.local_pos = in.position;
  out.color = in.color;
  return out;
}

fn distribution_ggx(n_dot_h: f32, a: f32) -> f32 {
  let a2 = a * a;
  let d = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
  return a2 / (PI * d * d);
}

fn geometry_smith(n_dot_v: f32, n_dot_l: f32, roughness: f32) -> f32 {
  let r = roughness + 1.0;
  let k = r * r / 8.0;
  let g_v = n_dot_v / (n_dot_v * (1.0 - k) + k);
  let g_l = n_dot_l / (n_dot_l * (1.0 - k) + k);
  return g_v * g_l;
}

fn fresnel_schlick(cos_theta: f32, f0: vec3<f32>) -> vec3<f32> {
  return f0 + (1.0 - f0) * pow(clamp(1.0 - cos_theta, 0.0, 1.0), 5.0);
}

fn attenuation(distance: f32, range: f32) -> f32 {
  let window = clamp(1.0 - pow(distance / range, 4.0), 0.0, 1.0);
  return window * window / max(distance * distance, 1e-4);
}

fn tone_map(x: vec3<f32>) -> vec3<f32> {
  return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), vec3(0.0), vec3(1.0));
}

// Smooth animated spherical micro-ripples layered over the noise-displaced mesh normals.
fn wave_ripple(p: vec3<f32>, time: f32) -> vec2<f32> {
  let w1 = sin(dot(p, vec3(37.0, 29.0, 41.0)) + time * 1.4);
  let w2 = cos(dot(p, vec3(-53.0, 47.0, 31.0)) - time * 1.1);
  let w3 = sin(dot(p, vec3(79.0, -67.0, 71.0)) + time * 2.1);
  let w4 = cos(dot(p, vec3(23.0, 83.0, -61.0)) - time * 1.7);
  return vec2(w1 * 0.45 + w3 * 0.25, w2 * 0.45 + w4 * 0.25);
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
  let base_n = normalize(in.world_normal);
  let dir = normalize(in.local_pos);
  let up = select(vec3(0.0, 1.0, 0.0), vec3(1.0, 0.0, 0.0), abs(base_n.y) > 0.95);
  let t_vec = normalize(cross(up, base_n));
  let b_vec = cross(base_n, t_vec);

  let ripple = wave_ripple(dir, frame.counts.w) * water.params.w;
  let n = normalize(base_n + t_vec * ripple.x + b_vec * ripple.y);

  let v = normalize(frame.camera_position.xyz - in.world_position);
  let n_dot_v = max(dot(n, v), 1e-4);

  let roughness = clamp(water.params.x, 0.02, 0.5);
  // Water dielectric F0 = 0.02, scaled by reflectivity control for crisp sky reflections.
  let f0 = vec3(0.03 * water.params.y);
  let fresnel = fresnel_schlick(n_dot_v, f0);

  // Blend deep-to-shallow ocean blue using noise crest vertex tint and grazing angle.
  let body_blue = mix(water.deep_color.rgb, water.shallow_color.rgb, clamp(in.color.b, 0.0, 1.0));
  let horizon_tint = vec3(0.04, 0.22, 0.45);
  let albedo = mix(body_blue, horizon_tint, fresnel.r * 0.35);

  var color = vec3(0.0);
  // Direct sunlight & point-light specular glints + subtle subsurface scatter.
  for (var i = 0u; i < min(u32(frame.counts.x), MAX_SUNS); i++) {
    let sun = frame.suns[i];
    let l = -normalize(sun.direction.xyz);
    let n_dot_l = max(dot(n, l), 0.0);
    if n_dot_l > 0.0 {
      let h = normalize(v + l);
      let f = fresnel_schlick(max(dot(h, v), 0.0), f0);
      let d = distribution_ggx(max(dot(n, h), 0.0), roughness * roughness);
      let g = geometry_smith(n_dot_v, n_dot_l, roughness);
      let spec = d * g * f / (4.0 * n_dot_v * n_dot_l + 1e-4);
      let k_d = 1.0 - f;
      color += (k_d * albedo / PI + spec * 1.4) * sun.color.rgb * n_dot_l;
    }
  }
  for (var i = 0u; i < min(u32(frame.counts.y), MAX_POINT_LIGHTS); i++) {
    let light = frame.points[i];
    let to_light = light.position.xyz - in.world_position;
    let dist = length(to_light);
    let l = to_light / dist;
    let n_dot_l = max(dot(n, l), 0.0);
    if n_dot_l > 0.0 {
      let radiance = light.color.rgb * attenuation(dist, light.position.w);
      let h = normalize(v + l);
      let f = fresnel_schlick(max(dot(h, v), 0.0), f0);
      let d = distribution_ggx(max(dot(n, h), 0.0), roughness * roughness);
      let g = geometry_smith(n_dot_v, n_dot_l, roughness);
      let spec = d * g * f / (4.0 * n_dot_v * n_dot_l + 1e-4);
      color += ((1.0 - f) * albedo / PI + spec) * radiance * n_dot_l;
    }
  }

  // Crisp mirror-like environment cubemap reflection driven by Fresnel.
  let max_mip = frame.counts.z;
  let r = reflect(-v, n);
  let env_refl = textureSampleLevel(environment, env_sampler, r, roughness * max_mip).rgb;
  let env_diff = textureSampleLevel(environment, env_sampler, n, max_mip).rgb;
  let sky_sheen = mix(vec3(0.05, 0.14, 0.28), env_refl * 1.35, 0.85);
  color += (env_diff + frame.ambient.rgb) * albedo * (1.0 - fresnel)
         + sky_sheen * clamp(fresnel * water.params.y, vec3(0.0), vec3(1.0));

  // Translucent looking straight down (shows seafloor/shelves), opaque mirror at grazing angles.
  let alpha = clamp(mix(water.params.z, 0.98, fresnel.r), 0.0, 1.0);
  return vec4(tone_map(color), alpha);
}
