// Grass: clumps of blades near the eye, simpler clumps further off, one
// instance per clump that `grass_cull.wgsl` kept. Bends in the wind and away from the player. Lit like the ground
// (sun, sky, shadows, the air in front) with light through the blades, and
// the colour of the ground it grows on. Follows `pbr.wgsl`, whose frame
// bindings (group 0) and light it shares. See src/renderer/grass.rs.

// Must match `Cull` in grass_cull.wgsl.
struct GrassCull {
  view_proj: mat4x4<f32>,
  turn: array<vec4<f32>, 3>,
  center: vec4<f32>,
  ranges: vec4<f32>,
  thin: vec4<f32>,
  wind: vec4<f32>,
  capacity: vec4<u32>,
};

// Must match `Shown` in grass_cull.wgsl.
struct GrassShown {
  a: vec4<f32>,
  color: u32,
  turn: f32,
  width: f32,
  sway: f32,
};

// Group 1 starts past `pbr.wgsl`'s bindings, which grass never uses.
@group(1) @binding(20) var<storage, read> grass_shown: array<GrassShown>;
@group(1) @binding(21) var<uniform> grass: GrassCull;
@group(1) @binding(22) var grass_albedo: texture_2d<f32>;
@group(1) @binding(23) var grass_normals: texture_2d<f32>;
@group(1) @binding(24) var grass_sampler: sampler;

// How much lighter than the ground (seen from afar: shadows, soil and blades
// blended) a lit blade is.
const GRASS_LIFT: f32 = 1.5;
// Share of sunlight through a blade, seen against the sun.
const GRASS_THROUGH: f32 = 0.35;
// How far (m) around the player blades are pushed aside, and the most.
const PUSH_REACH: f32 = 1.1;
const PUSH: f32 = 0.55;
// How much the blades' normals lean towards the sky: their light then changes
// softly across a clump, as it does across a lawn.
const SKYWARD: f32 = 0.4;
const GRASS_ROUGHNESS: f32 = 0.55;
// How light the level of detail view's colors are, as albedo.
const LOD_VIEW_ALBEDO: f32 = 0.7;

struct GrassVertex {
  @location(0) position: vec3<f32>, // in the clump: y up, metres at height 1
  @location(1) normal: vec3<f32>,
  @location(2) uv: vec2<f32>,
  @location(3) extra: vec2<f32>,    // x: the blade's own phase, y: how far up it (0..1)
  @location(4) lean: vec2<f32>,     // how much of the position's x and z is the blade leaning over
};

struct GrassOut {
  // Invariant: the near depth pass and the shading pass must find the same
  // depths for the same blade.
  @builtin(position) @invariant clip_position: vec4<f32>,
  @location(0) world_position: vec3<f32>,
  @location(1) normal: vec3<f32>,
  @location(2) across: vec3<f32>,
  @location(3) uv: vec2<f32>,
  @location(4) @interpolate(flat) color: vec3<f32>,
  @location(5) up: vec3<f32>,
  @location(6) rise: f32,
  // How open to the sky the ground under the clump is.
  @location(7) @interpolate(flat) ground_open: f32,
};

@vertex
fn vs_grass(in: GrassVertex, @builtin(instance_index) instance: u32) -> GrassOut {
  return grown(in, instance);
}

// For the wireframe overlay: nearer by as much as its other lines (`LIFT` in
// `wireframe.wgsl`).
@vertex
fn vs_grass_line(in: GrassVertex, @builtin(instance_index) instance: u32) -> @builtin(position) vec4<f32> {
  var clip = grown(in, instance).clip_position;
  clip.z *= 1.001;
  return clip;
}

@fragment
fn fs_grass_line() -> @location(0) vec4<f32> {
  grass_uses_the_frame();
  return vec4(undo_tone_map(vec3(1.0)), 1.0);
}

fn grown(in: GrassVertex, instance: u32) -> GrassOut {
  let g = grass_shown[instance];
  let root = g.a.xyz;
  let height = g.a.w;
  let up = normalize(root - atmosphere.planet.xyz);
  // The clump's frame: turned about the local up.
  let side = select(vec3(1.0, 0.0, 0.0), vec3(0.0, 0.0, 1.0), abs(up.x) > 0.9);
  let x0 = normalize(cross(up, side));
  let z0 = cross(x0, up);
  let x = x0 * cos(g.turn) + z0 * sin(g.turn);
  let z = cross(x, up);
  // Widened, blades are wider and further apart, but lean no further: they'd
  // lie down as slanted strokes.
  let grown = 0.6 + 0.4 * height;
  let flat_place = ((in.position.xz - in.lean) * g.width + in.lean) * grown;
  var p = x * flat_place.x + up * in.position.y * height + z * flat_place.y;

  // Bending: wind across the planet's axis, gusting, each blade fluttering
  // on its own; and away from where the player stands.
  var east = cross(grass.wind.xyz, up);
  east = select(x0, normalize(east), dot(east, east) > 1e-6);
  let time = grass.center.w;
  let flutter = sin(time * (2.1 + 1.3 * in.extra.x) + in.extra.x * 40.0 + g.turn * 3.0);
  var bend = east * g.sway * (1.0 + 0.25 * flutter) + (x * 0.6 + z * 0.8) * 0.08 * flutter * grass.wind.w;
  if frame.place_color.w > 0.5 {
    var away = root - frame.place.xyz;
    away -= up * dot(away, up);
    let far = length(away);
    if far < PUSH_REACH {
      let push = PUSH * (1.0 - far / PUSH_REACH) * (1.0 - far / PUSH_REACH);
      bend += select(x, away / far, far > 1e-3) * push / max(height, 0.3);
    }
  }
  // Higher parts bend more; the blade sinks as it bends, keeping its length.
  let reach = in.position.y * height;
  let bent = bend * in.extra.y * in.extra.y * reach;
  let over = min(length(bent), 0.9 * max(reach, 1e-3));
  p += bent * (over / max(length(bent), 1e-6)) - up * over * over / max(2.0 * reach, 1e-3);

  let world = root + p;
  var out: GrassOut;
  out.clip_position = frame.view_proj * vec4(world, 1.0);
  out.world_position = world;
  let n = x * in.normal.x + up * in.normal.y + z * in.normal.z;
  out.normal = normalize(n + bend * in.extra.y * 0.5);
  out.across = x;
  out.uv = in.uv;
  let color = unpack4x8unorm(g.color);
  out.color = color.rgb * color.rgb;
  out.ground_open = color.a;
  out.up = up;
  out.rise = in.extra.y;
  return out;
}

// Every frame binding, used or not, so that `pbr.wgsl`'s frame
// bind group fits its pipelines.
fn grass_uses_the_frame() {
  _ = frame;
  _ = env_sampler;
  _ = environment;
  _ = shadow_map;
  _ = shadow_sampler;
  _ = atmosphere;
  _ = lut_sampler;
  _ = transmittance_lut;
  _ = multiscatter_lut;
  _ = irradiance_lut;
  _ = aerial_light_lut;
  _ = aerial_clear_lut;
  _ = sky_view_lut;
  _ = ground_colors;
  _ = contact_map;
  _ = cloud_shade;
  _ = caustic_web;
}

fn grass_shade(in: GrassOut, front_facing: bool, albedo_sample: vec3<f32>, normal_sample: vec3<f32>) -> vec3<f32> {
  grass_uses_the_frame();
  // The ambient occlusion view: plain white, as the water is, so the shade
  // on the ground shows between and through the blades.
  if frame.ambient.w > 0.5 {
    return vec3(1.0);
  }
  var n = normalize(in.normal) * select(-1.0, 1.0, front_facing);
  let t = normalize(in.across - n * dot(n, in.across));
  let b = cross(n, t);
  n = normalize(mat3x3(t, b, n) * (normal_sample * 2.0 - 1.0));
  // The underside of a leaning blade faces the ground, but sees about as much
  // sky as its top: mirrored, it's lit like it.
  n -= 2.0 * min(dot(n, in.up), 0.0) * in.up;
  n = normalize(mix(n, in.up, SKYWARD));
  // In the level of detail view, the color the culling chose for it, lit as
  // grass is.
  var albedo = in.color * GRASS_LIFT * albedo_sample;
  if grass.thin.z > 0.5 {
    albedo = in.color * LOD_VIEW_ALBEDO;
  }
  let v = normalize(frame.camera_position.xyz - in.world_position);

  let from_center = in.world_position - atmosphere.planet.xyz;
  let center_distance = length(from_center);
  let up = in.up;
  let uneclipsed = outside_eclipse(from_center);
  // Low in the clump, the other blades hide the sky and the sun.
  let open = mix(0.35, 1.0, in.rise);
  // Near, contact shading: what's around within 2 m (the clumps nearby, the
  // player, the shuttle) hides some of the sky, as it does from the ground.
  var contact = 1.0;
  if frame.camera_forward.w > 0.5 {
    let view_distance = 1.0 / in.clip_position.w;
    contact = contact_openness(in.clip_position.xy, view_distance, 0.01 * view_distance + 2.0 * fwidth(view_distance));
  }

  var color = vec3(0.0);
  for (var i = 0u; i < min(u32(frame.counts.x), MAX_SUNS); i++) {
    let sun = frame.suns[i];
    let l = -normalize(sun.direction.xyz);
    if dot(up, l) < -0.1 {
      continue;
    }
    var sunlight = light_at(from_center, l);
    if i == 0u {
      sunlight *= uneclipsed;
    }
    if (i == 0u) == (dot(up, atmosphere.sun.xyz) > SUN_SIDE) {
      sunlight *= cloud_shadow(from_center, l);
    }
    if i == u32(frame.counts.w) {
      sunlight *= sun_shadow(in.world_position, up, in.clip_position.xy, u32(grass.ranges.w));
    }
    sunlight *= mix(open, 1.0, 0.5);
    color += sunlight * direct(n, v, l, sun.color.rgb, albedo, 0.0, GRASS_ROUGHNESS, vec3(0.04));
    // Light through the blade, towards the eye.
    let through = pow(saturate(dot(-v, l)), 4.0) * saturate(dot(-n, l) + 0.5);
    color += sunlight * sun.color.rgb * albedo * GRASS_THROUGH * through * in.rise;
  }

  for (var i = 0u; i < min(u32(frame.counts.y), MAX_LAMPS); i++) {
    let radiance = lamp_light(frame.lamps[i], in.world_position, 0.0) * mix(open, 1.0, 0.5);
    if radiance.g > 0.0 {
      let l = normalize(frame.lamps[i].position.xyz - in.world_position);
      color += direct(n, v, l, radiance, albedo, 0.0, GRASS_ROUGHNESS, vec3(0.04));
    }
  }

  let full_sun = atmosphere.sun_light.rgb;
  let sky = uneclipsed * sky_irradiance(center_distance - ground_radius(), dot(up, atmosphere.sun.xyz)) / PI * full_sun;
  let ground = in.color * ground_light(up, 1.0) * full_sun;
  // The land around (valley sides, canyon walls) hides some of the sky, as it
  // does from the ground under the clump, and shines back in its place.
  let sky_share = (0.5 + 0.5 * dot(n, up)) * in.ground_open;
  let starlight = atmosphere.shape.w * STARLIGHT;
  color += (sky * sky_share + ground * (1.0 - sky_share) + starlight * in.ground_open) * albedo * open
    * with_bounces(contact, albedo);

  if atmosphere.camera.w < 0.5 {
    let haze = haze_to(aerial_light_lut, aerial_clear_lut, length(frame.camera_position.xyz - in.world_position), in.clip_position.xy);
    color = color * haze.clear + haze.light * full_sun;
  }
  return color * atmosphere.sun_light.w;
}

// The near clumps' depth, ahead of the frame, for contact shading: their
// shade falls on the ground between them as the player's does.
@fragment
fn fs_grass_depth() {
  grass_uses_the_frame();
}

@fragment
fn fs_blade(in: GrassOut, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
  let albedo = textureSample(grass_albedo, grass_sampler, in.uv).rgb;
  let normal = textureSample(grass_normals, grass_sampler, in.uv).xyz;
  return vec4(grass_shade(in, front_facing, albedo, normal), 1.0);
}
