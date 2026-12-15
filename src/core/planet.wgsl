// Cubemapped Earth topography + bathymetry heightmap shader.
//
// Samples a 6-layer R16float cubemap texture (signed elevation normalized by
// 8000 m: -1.0 = -8000 m Mariana Trench, 0.0 = sea level, +0.8 = +6400 m
// Himalayas), displaces vertices radially in the vertex shader, derives
// seamless tangent-frame normals across all six cube faces in the fragment
// shader, and shades terrain + seafloor with the engine's PBR lighting.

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

// Group 1: per-planet heightmap configuration.
struct Planet {
  model: mat4x4<f32>,
  // x: radial displacement scale for +/-8000 m (in unit-sphere radii)
  // y: angular finite-difference step on unit sphere (~2.0 / face_size)
  // z: sea level offset in signed height units (0.0)
  // w: base roughness
  params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var env_sampler: sampler;
@group(0) @binding(2) var environment: texture_cube<f32>;

@group(1) @binding(0) var<uniform> planet: Planet;
@group(1) @binding(1) var height_sampler: sampler;
@group(1) @binding(2) var height_cube: texture_cube<f32>;

struct VertexOutput {
  @builtin(position) clip_position: vec4<f32>,
  @location(0) world_position: vec3<f32>,
  @location(1) direction: vec3<f32>,
};

@vertex
fn vs_main(@location(0) position: vec3<f32>) -> VertexOutput {
  let dir = normalize(position);
  let h = textureSampleLevel(height_cube, height_sampler, dir, 0.0).r;
  let displaced = dir * (1.0 + (h - planet.params.z) * planet.params.x);
  let world = planet.model * vec4(displaced, 1.0);
  var out: VertexOutput;
  out.clip_position = frame.view_proj * world;
  out.world_position = world.xyz;
  out.direction = dir;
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

fn env_brdf(f0: vec3<f32>, roughness: f32, n_dot_v: f32) -> vec3<f32> {
  let c0 = vec4(-1.0, -0.0275, -0.572, 0.022);
  let c1 = vec4(1.0, 0.0425, 1.04, -0.04);
  let r = roughness * c0 + c1;
  let a004 = min(r.x * r.x, exp2(-9.28 * n_dot_v)) * r.x + r.y;
  let ab = vec2(-1.04, 1.04) * a004 + r.zw;
  return f0 * ab.x + ab.y;
}

fn direct(
  n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, radiance: vec3<f32>,
  albedo: vec3<f32>, roughness: f32, f0: vec3<f32>,
) -> vec3<f32> {
  let n_dot_l = max(dot(n, l), 0.0);
  if n_dot_l <= 0.0 {
    return vec3(0.0);
  }
  let h = normalize(v + l);
  let n_dot_v = max(dot(n, v), 1e-4);
  let f = fresnel_schlick(max(dot(h, v), 0.0), f0);
  let d = distribution_ggx(max(dot(n, h), 0.0), roughness * roughness);
  let g = geometry_smith(n_dot_v, n_dot_l, roughness);
  let specular = d * g * f / (4.0 * n_dot_v * n_dot_l + 1e-4);
  let k_d = 1.0 - f;
  return (k_d * albedo / PI + specular) * radiance * n_dot_l;
}

fn attenuation(distance: f32, range: f32) -> f32 {
  let window = clamp(1.0 - pow(distance / range, 4.0), 0.0, 1.0);
  return window * window / max(distance * distance, 1e-4);
}

fn tone_map(x: vec3<f32>) -> vec3<f32> {
  return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), vec3(0.0), vec3(1.0));
}

// Hypsometric linear-RGB albedo for combined bathymetry (-8000..0 m) and
// topography (0..+6400 m), with rock exposure on steep slopes and polar ice.
fn terrain_albedo(elev_m: f32, slope: f32, abs_lat: f32) -> vec3<f32> {
  if elev_m < 0.0 {
    // Seafloor: abyssal trench -> ocean basin -> sandy continental shelf.
    let t = clamp((elev_m + 8000.0) / 8000.0, 0.0, 1.0);
    let abyss = vec3(0.015, 0.032, 0.065);
    let basin = vec3(0.035, 0.085, 0.135);
    let shelf = vec3(0.16, 0.20, 0.17);
    let mid = mix(abyss, basin, smoothstep(0.0, 0.80, t));
    return mix(mid, shelf, smoothstep(0.86, 1.0, t));
  }

  let t = clamp(elev_m / 6400.0, 0.0, 1.0);
  let coast = vec3(0.14, 0.19, 0.09);
  let lowland = vec3(0.045, 0.14, 0.035);
  let highland = vec3(0.22, 0.21, 0.08);
  let rock = vec3(0.19, 0.13, 0.085);
  let alpine = vec3(0.32, 0.30, 0.28);
  let snow = vec3(0.82, 0.85, 0.90);

  var c = mix(coast, lowland, smoothstep(0.0, 0.04, t));
  c = mix(c, highland, smoothstep(0.08, 0.28, t));
  c = mix(c, rock, smoothstep(0.26, 0.52, t));
  c = mix(c, alpine, smoothstep(0.50, 0.72, t));
  c = mix(c, snow, smoothstep(0.68, 0.88, t));

  // Steep cliffs expose bare rock.
  c = mix(c, rock, smoothstep(0.18, 0.55, slope) * 0.65);

  // Polar ice sheets (Antarctica & Greenland).
  let polar = smoothstep(0.84, 0.94, abs_lat) * smoothstep(0.01, 0.10, t);
  return mix(c, snow, polar * 0.85);
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
  let dir = normalize(in.direction);
  let h = textureSampleLevel(height_cube, height_sampler, dir, 0.0).r;
  let elev_m = (h - planet.params.z) * 8000.0;

  // Seamless tangent-frame finite differences on the unit sphere.
  let up = select(vec3(0.0, 1.0, 0.0), vec3(1.0, 0.0, 0.0), abs(dir.y) > 0.95);
  let t_vec = normalize(cross(up, dir));
  let b_vec = cross(dir, t_vec);
  let eps = planet.params.y;

  let hx_p = textureSampleLevel(height_cube, height_sampler, normalize(dir + t_vec * eps), 0.0).r;
  let hx_m = textureSampleLevel(height_cube, height_sampler, normalize(dir - t_vec * eps), 0.0).r;
  let hy_p = textureSampleLevel(height_cube, height_sampler, normalize(dir + b_vec * eps), 0.0).r;
  let hy_m = textureSampleLevel(height_cube, height_sampler, normalize(dir - b_vec * eps), 0.0).r;

  // Exaggerate micro-relief slightly so continents and ocean ridges read clearly from orbit.
  let normal_gain = planet.params.x * 2.2;
  let dh_dt = (hx_p - hx_m) * normal_gain / (2.0 * eps);
  let dh_db = (hy_p - hy_m) * normal_gain / (2.0 * eps);
  let local_n = normalize(dir - t_vec * dh_dt - b_vec * dh_db);
  let n = normalize((planet.model * vec4(local_n, 0.0)).xyz);

  let slope = 1.0 - clamp(dot(local_n, dir), 0.0, 1.0);
  let albedo = terrain_albedo(elev_m, slope, abs(dir.y));

  // Snow/ice is slightly smoother than rocky terrain and seafloor.
  let snow_mask = smoothstep(4200.0, 5600.0, elev_m);
  let roughness = clamp(mix(planet.params.w, 0.45, snow_mask), 0.25, 0.95);
  let f0 = vec3(0.04);

  let v = normalize(frame.camera_position.xyz - in.world_position);
  let n_dot_v = max(dot(n, v), 1e-4);

  var color = vec3(0.0);
  for (var i = 0u; i < min(u32(frame.counts.x), MAX_SUNS); i++) {
    let sun = frame.suns[i];
    color += direct(n, v, -normalize(sun.direction.xyz), sun.color.rgb, albedo, roughness, f0);
  }
  for (var i = 0u; i < min(u32(frame.counts.y), MAX_POINT_LIGHTS); i++) {
    let light = frame.points[i];
    let to_light = light.position.xyz - in.world_position;
    let dist = length(to_light);
    let radiance = light.color.rgb * attenuation(dist, light.position.w);
    color += direct(n, v, to_light / dist, radiance, albedo, roughness, f0);
  }

  let max_mip = frame.counts.z;
  let r = reflect(-v, n);
  let env_specular = textureSampleLevel(environment, env_sampler, r, roughness * max_mip).rgb;
  let env_diffuse = textureSampleLevel(environment, env_sampler, n, max_mip).rgb;
  color += (env_diffuse + frame.ambient.rgb) * albedo + env_specular * env_brdf(f0, roughness, n_dot_v);

  return vec4(tone_map(color), 1.0);
}
