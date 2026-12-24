// Compute passes that fill the atmosphere's lookup tables. Follows
// `atmosphere.wgsl`. Only `transmittance`, `multiscatter` and `irradiance`
// depend on the air alone, so they run when its settings change; the rest
// depend on the camera and sun, and run every frame.

@group(0) @binding(0) var<uniform> atmosphere: Atmosphere;
@group(0) @binding(1) var lut_sampler: sampler;
@group(0) @binding(2) var transmittance_lut: texture_2d<f32>;
@group(0) @binding(3) var multiscatter_lut: texture_2d<f32>;
@group(0) @binding(4) var irradiance_lut: texture_2d<f32>;
@group(0) @binding(5) var stars: texture_cube<f32>;
@group(0) @binding(6) var transmittance_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(7) var multiscatter_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(8) var irradiance_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(9) var sky_view_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(10) var aerial_light_out: texture_storage_3d<rgba16float, write>;
@group(0) @binding(11) var aerial_clear_out: texture_storage_3d<rgba16float, write>;
@group(0) @binding(12) var environment_out: texture_storage_2d_array<rgba16float, write>;
@group(0) @binding(13) var mip_in: texture_2d_array<f32>;
@group(0) @binding(14) var mip_out: texture_storage_2d_array<rgba16float, write>;
@group(0) @binding(15) var ground_colors: texture_cube<f32>;

// Light crossing the air from every height, in every direction, out to space.
@compute @workgroup_size(8, 8)
fn transmittance(@builtin(global_invocation_id) id: vec3<u32>) {
  let size = textureDimensions(transmittance_out);
  if any(id.xy >= size) { return; }
  let ground = ground_radius();
  let top = top_radius();
  // Inverse of `transmittance_uv`.
  let x = vec2<f32>(id.xy) / vec2<f32>(size - 1u);
  let horizon_at_top = sqrt((top - ground) * (top + ground));
  let horizon = horizon_at_top * x.y;
  let r = sqrt(horizon * horizon + ground * ground);
  let nearest = top - r;
  let farthest = horizon + horizon_at_top;
  let to_top = nearest + x.x * (farthest - nearest);
  let mu = select((horizon_at_top * horizon_at_top - horizon * horizon - to_top * to_top) / (2.0 * r * to_top), 1.0, to_top < 1e-3);
  let p = vec3(0.0, r, 0.0);
  let d = vec3(sqrt(max(1.0 - mu * mu, 0.0)), clamp(mu, -1.0, 1.0), 0.0);

  const STEPS = 64u;
  var depth = vec3(0.0);
  for (var i = 0u; i < STEPS; i++) {
    let at = (f32(i) + 0.5) / f32(STEPS) * to_top;
    depth += air_at(length(p + at * d) - ground).extinction;
  }
  textureStore(transmittance_out, id.xy, vec4(exp(-depth * to_top / f32(STEPS)), 1.0));
}

// The `i`th of `n` directions spread evenly over the sphere (Fibonacci spiral).
fn spread_direction(i: u32, n: u32) -> vec3<f32> {
  let y = 1.0 - (f32(i) + 0.5) / f32(n) * 2.0;
  let angle = f32(i) * 2.39996323;
  let ring = sqrt(max(1.0 - y * y, 0.0));
  return vec3(ring * cos(angle), y, ring * sin(angle));
}

// Light scattered more than once, taken as equal from all sides (the paper's
// key idea): the share that comes back each time, `again`, repeats forever, so
// the sum of all orders is `twice / (1 - again)`.
@compute @workgroup_size(8, 8)
fn multiscatter(@builtin(global_invocation_id) id: vec3<u32>) {
  let size = textureDimensions(multiscatter_out);
  if any(id.xy >= size) { return; }
  let x = vec2<f32>(id.xy) / vec2<f32>(size - 1u);
  let mu = x.x * 2.0 - 1.0;
  let sun = vec3(sqrt(max(1.0 - mu * mu, 0.0)), mu, 0.0);
  let ground = ground_radius();
  let p = vec3(0.0, ground + clamp(x.y * atmosphere.shape.x, 0.5, atmosphere.shape.x - 0.5), 0.0);

  const DIRECTIONS = 64u;
  const STEPS = 20u;
  var twice = vec3(0.0);
  var again = vec3(0.0);
  for (var i = 0u; i < DIRECTIONS; i++) {
    let d = spread_direction(i, DIRECTIONS);
    let to_ground = distance_to_ground(p, d);
    let reach = stretch_in_air(p, d, to_ground).y;
    let step = reach / f32(STEPS);
    var clear = vec3(1.0);
    for (var k = 0u; k < STEPS; k++) {
      let at = p + (f32(k) + 0.5) * step * d;
      let r = length(at);
      let air = air_at(r - ground);
      let scattering = air.rayleigh + air.mie;
      let sun_mu = dot(at, sun) / r;
      let sunlight = light_from(r, sun_mu);
      let depth = air.extinction * step;
      let arriving = clear * scattering * mean_of_decay(depth) * step;
      twice += arriving * sunlight / (4.0 * ATM_PI);
      again += arriving;
      clear *= exp(-depth);
    }
    if to_ground < 1e8 {
      let sun_mu = dot(normalize(p + to_ground * d), sun);
      let sunlight = light_from(ground + 0.5, sun_mu);
      twice += clear * sunlight * max(sun_mu, 0.0) * atmosphere.shape.z / ATM_PI;
    }
  }
  twice /= f32(DIRECTIONS);
  again /= f32(DIRECTIONS);
  textureStore(multiscatter_out, id.xy, vec4(twice / (1.0 - min(again, vec3(0.99))), 1.0));
}

// Light of the whole sky on a surface facing up, by height and sun.
@compute @workgroup_size(8, 8)
fn irradiance(@builtin(global_invocation_id) id: vec3<u32>) {
  let size = textureDimensions(irradiance_out);
  if any(id.xy >= size) { return; }
  let x = vec2<f32>(id.xy) / vec2<f32>(size - 1u);
  let mu = x.x * 2.0 - 1.0;
  let sun = vec3(sqrt(max(1.0 - mu * mu, 0.0)), mu, 0.0);
  let ground = ground_radius();
  let p = vec3(0.0, ground + clamp(x.y * atmosphere.shape.x, 0.5, atmosphere.shape.x - 0.5), 0.0);

  const DIRECTIONS = 64u;
  const STEPS = 20u;
  var total = vec3(0.0);
  for (var i = 0u; i < DIRECTIONS; i++) {
    // Cosine-weighted: a point on the ball standing on the surface.
    let d = normalize(spread_direction(i, DIRECTIONS) + vec3(0.0, 1.0001, 0.0));
    let reach = stretch_in_air(p, d, 1e9).y;
    let step = reach / f32(STEPS);
    let phase_r = rayleigh_phase(dot(d, sun));
    let phase_m = mie_phase(dot(d, sun));
    var clear = vec3(1.0);
    for (var k = 0u; k < STEPS; k++) {
      let at = p + (f32(k) + 0.5) * step * d;
      let r = length(at);
      let air = air_at(r - ground);
      let sun_mu = dot(at, sun) / r;
      let sunlight = light_from(r, sun_mu);
      let scattered = sunlight * (air.rayleigh * phase_r + air.mie * phase_m)
        + multiscatter_at(r - ground, sun_mu) * (air.rayleigh + air.mie);
      let depth = air.extinction * step;
      total += clear * scattered * mean_of_decay(depth) * step;
      clear *= exp(-depth);
    }
  }
  textureStore(irradiance_out, id.xy, vec4(total * ATM_PI / f32(DIRECTIONS), 1.0));
}

// The whole sky from the camera, while it's in the air: azimuth from the sun
// across (both sides mirror each other), height above and below the horizon
// up and down, finest at the horizon. Read back by `sky_from_table`.
@compute @workgroup_size(8, 8)
fn sky_view(@builtin(global_invocation_id) id: vec3<u32>) {
  let size = textureDimensions(sky_view_out);
  if any(id.xy >= size) { return; }
  let p = atmosphere.camera.xyz;
  let r = length(p);
  let up = p / r;
  let sun_mu = clamp(dot(up, atmosphere.sun.xyz), -1.0, 1.0);

  let half = size.y / 2u;
  let below = id.y >= half;
  // 0 at the horizon, 1 straight up or down.
  let away = f32(select(half - 1u - id.y, id.y - half, below)) / f32(half - 1u);
  let horizon = acos(-sqrt(max(1.0 - (ground_radius() / r) * (ground_radius() / r), 0.0)));
  let angle = select(horizon * (1.0 - away * away), horizon + (ATM_PI - horizon) * away * away, below);
  let across = f32(id.x) / f32(size.x - 1u);
  let azimuth_cos = 1.0 - 2.0 * across * across;

  // Work in a frame with the sun's azimuth as x and up as y, turned to match
  // the world so that the shared functions see the real sun.
  var side = atmosphere.sun.xyz - sun_mu * up;
  if dot(side, side) < 1e-8 {
    side = cross(up, select(vec3(1.0, 0.0, 0.0), vec3(0.0, 1.0, 0.0), abs(up.x) > 0.9));
  }
  side = normalize(side);
  let other = cross(side, up);
  let azimuth_sin = sqrt(max(1.0 - azimuth_cos * azimuth_cos, 0.0));
  let d = cos(angle) * up + sin(angle) * (azimuth_cos * side + azimuth_sin * other);

  let to_ground = select(1e9, distance_to_ground(p, d), below);
  let crossing = cross_air(p, d, to_ground, 40u, false);
  textureStore(sky_view_out, id.xy, vec4(crossing.light, 1.0));
}

// Air between the camera and every point in view, out to a fixed distance, in
// slices that get thicker with distance. Read back by `haze_to`.
@compute @workgroup_size(8, 8)
fn aerial(@builtin(global_invocation_id) id: vec3<u32>) {
  let size = textureDimensions(aerial_light_out);
  if any(id.xy >= size.xy) { return; }
  let across = (vec2<f32>(id.xy) + 0.5) / vec2<f32>(size.xy) * 2.0 - 1.0;
  let d = normalize(atmosphere.forward.xyz + across.x * atmosphere.right.xyz - across.y * atmosphere.up.xyz);
  let p = atmosphere.camera.xyz;
  let c = dot(d, atmosphere.sun.xyz);
  let phase_r = rayleigh_phase(c);
  let phase_m = mie_phase(c);

  var crossing = Crossing(vec3(0.0), vec3(1.0), vec3(1.0));
  var before = 0.0;
  for (var k = 0u; k < size.z; k++) {
    let w = (f32(k) + 0.5) / f32(size.z);
    let after = w * w * atmosphere.forward.w;
    crossing = cross_stretch(crossing, p + 0.5 * (before + after) * d, d, after - before, phase_r, phase_m);
    textureStore(aerial_light_out, vec3(id.xy, k), vec4(crossing.light, 1.0));
    textureStore(aerial_clear_out, vec3(id.xy, k), vec4(crossing.clear, 1.0));
    before = after;
  }
}

// What shiny surfaces reflect: sky, ground and stars all around the camera, in
// real light (not per unit of sunlight), without the sun itself.
@compute @workgroup_size(8, 8)
fn environment(@builtin(global_invocation_id) id: vec3<u32>) {
  let size = textureDimensions(environment_out);
  if any(id.xy >= size) { return; }
  let at = (vec2<f32>(id.xy) + 0.5) / vec2<f32>(size) * 2.0 - 1.0;
  var d: vec3<f32>;
  switch id.z {
    case 0u: { d = vec3(1.0, -at.y, -at.x); }
    case 1u: { d = vec3(-1.0, -at.y, at.x); }
    case 2u: { d = vec3(at.x, 1.0, at.y); }
    case 3u: { d = vec3(at.x, -1.0, -at.y); }
    case 4u: { d = vec3(at.x, -at.y, 1.0); }
    default: { d = vec3(-at.x, -at.y, -1.0); }
  }
  d = normalize(d);
  let level = log2(f32(textureDimensions(stars).x) / f32(size.x));
  let star = textureSampleLevel(stars, lut_sampler, unturned(d), max(level, 0.0)).rgb;
  let p = atmosphere.camera.xyz;
  let to_ground = distance_to_ground(p, d);
  let grounded = to_ground < 1e8;
  let crossing = cross_air(p, d, to_ground, 16u, grounded);
  var light = crossing.light * atmosphere.sun_light.rgb;
  if grounded {
    let there = normalize(p + to_ground * d);
    // Ground that a texel here covers, longer the lower it's seen.
    let slant = max(-dot(d, there), 0.05);
    let color = ground_color(there, to_ground * ATM_PI * 0.5 / f32(size.x) / slant);
    light += crossing.clear * color * ground_light(there, 1.0) * atmosphere.sun_light.rgb;
  } else {
    // Stars look as bright whatever the exposure.
    light += star_light(star) / atmosphere.sun_light.w;
  }
  textureStore(environment_out, id.xy, id.z, vec4(light, 1.0));
}

// Halves one mip level of the environment cube, all six faces.
@compute @workgroup_size(8, 8)
fn halve(@builtin(global_invocation_id) id: vec3<u32>) {
  if any(id.xy >= textureDimensions(mip_out)) { return; }
  let at = id.xy * 2u;
  let sum = textureLoad(mip_in, at, id.z, 0) + textureLoad(mip_in, at + vec2(1u, 0u), id.z, 0)
    + textureLoad(mip_in, at + vec2(0u, 1u), id.z, 0) + textureLoad(mip_in, at + vec2(1u, 1u), id.z, 0);
  textureStore(mip_out, id.xy, id.z, sum * 0.25);
}
