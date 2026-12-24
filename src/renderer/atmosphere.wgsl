// The air: what it scatters and absorbs, and how light crosses it. Prepended to
// every shader that needs it (lookup tables, sky, surfaces), after Sébastien
// Hillaire, "A Scalable and Production Ready Sky and Atmosphere Rendering
// Technique" (EGSR 2020). See docs/atmosphere.md.
//
// Each including shader binds `atmosphere`, `lut_sampler`, `transmittance_lut`,
// `multiscatter_lut`, `irradiance_lut` and `ground_colors`. Positions here are relative to the
// planet's centre, in metres. Light is per unit of sunlight unless noted:
// multiply by `atmosphere.sun_light`.

const ATM_PI: f32 = 3.14159265;
// Apparent radius of the sun's disc (radians): a little over the real one, to
// read as a disc rather than a dot. Must match `Atmosphere::SUN_RADIUS`.
const SUN_RADIUS: f32 = 0.01;

// Must match `Atmosphere::uniforms` in src/renderer/atmosphere.rs.
struct Atmosphere {
  planet: vec4<f32>,          // xyz: centre (world), w: ground radius
  rayleigh: vec4<f32>,        // rgb: scattering at sea level (1/m), w: 1 / scale height
  mie: vec4<f32>,             // x: scattering, y: extinction (1/m), z: 1 / scale height, w: forward lean
  ozone: vec4<f32>,           // rgb: absorption at the layer's middle (1/m), w: middle height
  shape: vec4<f32>,           // x: top of the air (m), y: ozone half thickness, z: ground albedo, w: starlight
  sunset: vec4<f32>,          // x: air toward a setting sun, relative to this planet's, y: that air here, in overheads,
                              // z, w: height of the bottom and top of the clouds (w = 0: none)
  sun: vec4<f32>,             // xyz: toward the sun, w: sine of its softened radius
  sun_light: vec4<f32>,       // rgb: sunlight above the air, w: exposure, that everything drawn is multiplied by
  camera: vec4<f32>,          // xyz: position, never below ground, w: 1 = above the air
  forward: vec4<f32>,         // view axis, w: reach of the aerial tables (m)
  right: vec4<f32>,           // half the view's width at distance 1, w: canvas width (px)
  up: vec4<f32>,              // half the view's height at distance 1, w: canvas height (px)
  moon: vec4<f32>,            // xyz: position, w: radius (0 = none)
  turn: vec4<f32>,            // quaternion from the world to the planet's own frame
};

fn ground_radius() -> f32 { return atmosphere.planet.w; }
fn top_radius() -> f32 { return atmosphere.planet.w + atmosphere.shape.x; }

// Distances along the ray `p + t * d` to a sphere around the origin, as
// (near, far); near > far when it misses. Written around the ray's closest
// point: the textbook form cancels out at planet scale.
fn ray_sphere(p: vec3<f32>, d: vec3<f32>, radius: f32) -> vec2<f32> {
  let middle = -dot(p, d);
  let closest = length(p + middle * d);
  if closest > radius {
    return vec2(1.0, -1.0);
  }
  let half = sqrt((radius - closest) * (radius + closest));
  return vec2(middle - half, middle + half);
}

struct Air {
  rayleigh: vec3<f32>,   // scattering (1/m)
  mie: f32,              // scattering (1/m)
  extinction: vec3<f32>, // scattering and absorption (1/m)
};

fn air_at(height: f32) -> Air {
  let h = max(height, 0.0);
  let rayleigh = atmosphere.rayleigh.rgb * exp(-h * atmosphere.rayleigh.w);
  let haze = exp(-h * atmosphere.mie.z);
  let ozone = max(0.0, 1.0 - abs(h - atmosphere.ozone.w) / atmosphere.shape.y);
  return Air(rayleigh, atmosphere.mie.x * haze,
    rayleigh + atmosphere.mie.y * haze + atmosphere.ozone.rgb * ozone);
}

// How much sunlight molecules and haze send toward the viewer, by the angle
// between them. Haze leans strongly forward: the glow around the sun.
fn rayleigh_phase(c: f32) -> f32 {
  return 3.0 / (16.0 * ATM_PI) * (1.0 + c * c);
}

fn mie_phase(c: f32) -> f32 {
  let g = atmosphere.mie.w;
  let k = 3.0 / (8.0 * ATM_PI) * (1.0 - g * g) / (2.0 + g * g);
  return k * (1.0 + c * c) / pow(max(1.0 + g * g - 2.0 * g * c, 1e-4), 1.5);
}

// 0..1 to the centres of the first and last of `size` texels, and back.
fn to_texel_centres(x: f32, size: f32) -> f32 { return (x * (size - 1.0) + 0.5) / size; }
fn from_texel_centres(u: f32, size: f32) -> f32 { return saturate((u * size - 0.5) / (size - 1.0)); }

// Table coordinates of the light crossing the air from radius `r` along a ray
// whose cosine to straight up is `mu` (Bruneton's mapping: fine at the horizon).
fn transmittance_uv(r: f32, mu: f32) -> vec2<f32> {
  let ground = ground_radius();
  let top = top_radius();
  let horizon_at_top = sqrt((top - ground) * (top + ground));
  let horizon = sqrt(max((r - ground) * (r + ground), 0.0));
  let to_top = max(0.0, -r * mu + sqrt(max(r * r * (mu * mu - 1.0) + top * top, 0.0)));
  let nearest = top - r;
  let farthest = horizon + horizon_at_top;
  let size = vec2<f32>(textureDimensions(transmittance_lut));
  return vec2(
    to_texel_centres(saturate((to_top - nearest) / (farthest - nearest)), size.x),
    to_texel_centres(saturate(horizon / horizon_at_top), size.y),
  );
}

// Share of light that crosses the air from `r` along `mu` out to space, for a
// ray that misses the ground.
fn transmittance_to_space(r: f32, mu: f32) -> vec3<f32> {
  let inside = clamp(r, ground_radius(), top_radius());
  return textureSampleLevel(transmittance_lut, lut_sampler, transmittance_uv(inside, mu), 0.0).rgb;
}

// Share of the sun's disc above the horizon seen from radius `r`, where the
// cosine from straight up to the sun is `mu`.
fn sun_above_horizon(r: f32, mu: f32) -> f32 {
  let sine = min(ground_radius() / r, 1.0);
  let cosine = -sqrt(1.0 - sine * sine);
  let soft = atmosphere.sun.w * sine;
  return smoothstep(-soft, soft, mu - cosine);
}

// How many times as long as it is a way through the air counts for sunset colors, by
// the sine of its angle to level.
//
// A small planet curves away from a low sun so fast that its light crosses much
// less air than on Earth, and would hardly redden. It counts as longer the lower
// it is (by Schüler's fit to the Chapman function), up to `sunset.x` times as long.
fn times_longer(sine: f32) -> f32 {
  let longer = atmosphere.sunset.x;
  let here = atmosphere.sunset.y;
  return longer * ((here - 1.0) * sine + 1.0) / ((here * longer - 1.0) * sine + 1.0);
}

// Light from the sky at radius `r`, where the cosine from straight up to its source is
// `mu`, as a share of what's above the air.
fn light_from(r: f32, mu: f32) -> vec3<f32> {
  let sine = min(ground_radius() / r, 1.0);
  // How low its source is counts from halfway between the horizon and level. The
  // horizon dips from high up in tall air: counted from there, light stays pale at
  // sunset, and from level, sunsets seen from orbit are dark.
  let above = saturate(mu + 0.5 * sqrt(1.0 - sine * sine));
  return sun_above_horizon(r, mu) * pow(transmittance_to_space(r, mu), vec3(times_longer(above)));
}

// Share of the sun's disc that the moon leaves uncovered, seen from `p`.
fn outside_eclipse(p: vec3<f32>) -> f32 {
  let to_moon = atmosphere.moon.xyz - p;
  let distance = length(to_moon);
  let moon_radius = atmosphere.moon.w / distance;
  let apart = length(to_moon / distance - atmosphere.sun.xyz);
  return smoothstep(abs(moon_radius - SUN_RADIUS), moon_radius + SUN_RADIUS, apart);
}

// Sunlight reaching `p`, as a share of what's above the air.
fn sunlight_at(p: vec3<f32>) -> vec3<f32> {
  return outside_eclipse(p) * light_at(p, atmosphere.sun.xyz);
}

// Light reaching `p` from far away in the direction `toward`, as a share of
// what's above the air: reddened by the air it crossed, and none in the
// planet's shadow.
fn light_at(p: vec3<f32>, toward: vec3<f32>) -> vec3<f32> {
  let r = max(length(p), ground_radius() + 0.5);
  let mu = dot(p, toward) / r;
  if r < top_radius() {
    return light_from(r, mu);
  }
  let lit = sun_above_horizon(r, mu);
  // Above the air, the sun can still shine through its edge.
  let through = ray_sphere(p, toward, top_radius());
  if through.x > through.y || through.x < 0.0 {
    return vec3(lit);
  }
  let entry = p + through.x * toward;
  return lit * transmittance_to_space(top_radius(), dot(entry, toward) / top_radius());
}

// Table coordinates by height and the sun's cosine to straight up.
fn sun_height_uv(height: f32, mu: f32, size: vec2<f32>) -> vec2<f32> {
  return vec2(
    to_texel_centres(saturate(mu * 0.5 + 0.5), size.x),
    to_texel_centres(saturate(height / atmosphere.shape.x), size.y),
  );
}

// Light scattered twice or more that each unit of scattering sends on.
fn multiscatter_at(height: f32, mu: f32) -> vec3<f32> {
  let size = vec2<f32>(textureDimensions(multiscatter_lut));
  return textureSampleLevel(multiscatter_lut, lut_sampler, sun_height_uv(height, mu, size), 0.0).rgb;
}

// Light from the whole sky on a surface facing up at `height`.
fn sky_irradiance(height: f32, mu: f32) -> vec3<f32> {
  let size = vec2<f32>(textureDimensions(irradiance_lut));
  return textureSampleLevel(irradiance_lut, lut_sampler, sun_height_uv(height, mu, size), 0.0).rgb;
}

// (1 - exp(-x)) / x, which divides zero by zero in thin air.
fn mean_of_decay(x: vec3<f32>) -> vec3<f32> {
  return select((1.0 - exp(-x)) / max(x, vec3(1e-3)), 1.0 - 0.5 * x, x < vec3(1e-3));
}

struct Crossing {
  light: vec3<f32>, // scattered toward the viewer along the way
  clear: vec3<f32>, // share of what's behind that still gets through
  reddened: vec3<f32>, // the same for light scattered there: less at sunset
};

// Adds the stretch of `length` metres around `p` along `d` to `so_far`. Exact for air
// that's even along the stretch.
//
// Light scattered toward the viewer goes on through the air as low as it came, so at
// sunset that way counts as longer too, or the sky would be paler the taller the air.
// Not under a high sun, nor for what's behind: hills would sink into the haze.
fn cross_stretch(so_far: Crossing, p: vec3<f32>, d: vec3<f32>, length_m: f32, phase_r: f32, phase_m: f32) -> Crossing {
  let r = length(p);
  let height = r - ground_radius();
  let air = air_at(height);
  let mu = dot(p, atmosphere.sun.xyz) / r;
  let scattered = outside_eclipse(p) * (light_at(p, atmosphere.sun.xyz) * (air.rayleigh * phase_r + air.mie * phase_m)
    + multiscatter_at(height, mu) * (air.rayleigh + air.mie));
  let depth = air.extinction * length_m;
  let longer = depth * times_longer(saturate(max(mu, abs(dot(p, d)) / r)));
  return Crossing(
    so_far.light + so_far.reddened * scattered * mean_of_decay(longer) * length_m,
    so_far.clear * exp(-depth),
    so_far.reddened * exp(-longer),
  );
}

// The part of the ray `p + t * d`, up to `reach`, that's in the air, as (start,
// end); end <= start when none is.
fn stretch_in_air(p: vec3<f32>, d: vec3<f32>, reach: f32) -> vec2<f32> {
  let air = ray_sphere(p, d, top_radius());
  return vec2(max(air.x, 0.0), min(air.y, reach));
}

// Crosses the air from `p` along `d` as far as `reach`, in `steps` stretches.
// With `toward_ground` they shorten toward the far end, where the air is thick.
fn cross_air(p: vec3<f32>, d: vec3<f32>, reach: f32, steps: u32, toward_ground: bool) -> Crossing {
  var crossing = Crossing(vec3(0.0), vec3(1.0), vec3(1.0));
  let span = stretch_in_air(p, d, reach);
  if span.y <= span.x {
    return crossing;
  }
  let c = dot(d, atmosphere.sun.xyz);
  let phase_r = rayleigh_phase(c);
  let phase_m = mie_phase(c);
  var before = 0.0;
  for (var i = 0u; i < steps; i++) {
    let x = f32(i + 1u) / f32(steps);
    let after = select(x, 1.0 - (1.0 - x) * (1.0 - x), toward_ground);
    let at = span.x + (span.y - span.x) * 0.5 * (before + after);
    crossing = cross_stretch(crossing, p + at * d, d, (span.y - span.x) * (after - before), phase_r, phase_m);
    before = after;
  }
  return crossing;
}

// Distance to the ground along a ray, or a very long way if it misses.
fn distance_to_ground(p: vec3<f32>, d: vec3<f32>) -> f32 {
  let ground = ray_sphere(p, d, ground_radius());
  return select(1e9, ground.x, ground.x <= ground.y && ground.x > 0.0);
}

// Light that white ground under `up` would reflect, with a share `sunlit` of it
// in the sun.
fn ground_light(up: vec3<f32>, sunlit: f32) -> vec3<f32> {
  let mu = dot(up, atmosphere.sun.xyz);
  let p = up * (ground_radius() + 1.0);
  let sun = light_at(p, atmosphere.sun.xyz) * max(mu, 0.0) * sunlit;
  return outside_eclipse(p) * (sun + sky_irradiance(0.0, mu)) / ATM_PI;
}

// The stars as they're shown, from their picture's color: at least as bright as it is,
// and brighter the wider eyes have opened. On screen, whatever the exposure. What's
// fainter than a star in the picture is mostly its compression's grain, and stays.
fn star_light(star: vec3<f32>) -> vec3<f32> {
  let opened = clamp(pow(atmosphere.sun_light.w / DAY_EXPOSURE, 0.25), 1.0, 4.0);
  return star * mix(1.0, opened, smoothstep(0.002, 0.015, dot(star, vec3(0.2126, 0.7152, 0.0722))));
}

// Exposure of sunlit ground. Must match `Eyes::DAY` in `exposure.rs`.
const DAY_EXPOSURE: f32 = 0.6;

// A direction in the planet's own frame, which the stars share.
fn unturned(d: vec3<f32>) -> vec3<f32> {
  let q = atmosphere.turn;
  return d + 2.0 * cross(q.xyz, cross(q.xyz, d) + q.w * d);
}

// Average color of the ground (or water) under `up`, `width` metres across.
fn ground_color(up: vec3<f32>, width: f32) -> vec3<f32> {
  let texel = ground_radius() * ATM_PI * 0.5 / f32(textureDimensions(ground_colors).x);
  return textureSampleLevel(ground_colors, lut_sampler, unturned(up), log2(max(width / texel, 1.0))).rgb;
}

// The sky along `d` from `p` in the air, from the `table` that `sky_view` filled.
fn sky_from_table(table: texture_2d<f32>, p: vec3<f32>, d: vec3<f32>, below: bool) -> vec3<f32> {
  let size = vec2<f32>(textureDimensions(table));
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
  return textureSampleLevel(table, lut_sampler, (vec2(column, row) + 0.5) / size, 0.0).rgb;
}

// The air between the camera, itself in the air, and something `distance` away
// at `pixel` on the canvas, per unit of sunlight, from the tables `aerial` filled.
fn haze_to(light_table: texture_3d<f32>, clear_table: texture_3d<f32>, distance: f32, pixel: vec2<f32>) -> Crossing {
  // Slice k ends at ((k + 0.5) / slices)² of the reach.
  let slices = f32(textureDimensions(light_table).z);
  let w = sqrt(saturate(distance / atmosphere.forward.w));
  let at = vec3(pixel / vec2(atmosphere.right.w, atmosphere.up.w), w);
  // Nearer than the first slice: fade to no air at all.
  let near = saturate(w * slices * 2.0);
  let part = near * near;
  let clear = mix(vec3(1.0), textureSampleLevel(clear_table, lut_sampler, at, 0.0).rgb, part);
  return Crossing(textureSampleLevel(light_table, lut_sampler, at, 0.0).rgb * part, clear, clear);
}
