// The air: what it scatters and absorbs, and how light crosses it. Prepended to
// every shader that needs it (lookup tables, sky, surfaces), after Sébastien
// Hillaire, "A Scalable and Production Ready Sky and Atmosphere Rendering
// Technique" (EGSR 2020). See docs/atmosphere.md.
//
// Each including shader binds `atmosphere`, `lut_sampler`, `transmittance_lut`,
// `multiscatter_lut` and `irradiance_lut`. Positions here are relative to the
// planet's centre, in metres. Light is per unit of sunlight unless noted:
// multiply by `atmosphere.sun_light`.

const ATM_PI: f32 = 3.14159265;

// Must match `Atmosphere::uniforms` in src/renderer/atmosphere.rs.
struct Atmosphere {
  planet: vec4<f32>,          // xyz: centre (world), w: ground radius
  rayleigh: vec4<f32>,        // rgb: scattering at sea level (1/m), w: 1 / scale height
  mie: vec4<f32>,             // x: scattering, y: extinction (1/m), z: 1 / scale height, w: forward lean
  ozone: vec4<f32>,           // rgb: absorption at the layer's middle (1/m), w: middle height
  shape: vec4<f32>,           // x: top of the air (m), y: ozone half thickness, z: ground albedo, w: starlight
  sunset: vec4<f32>,          // x: air toward a setting sun, relative to this planet's, y: that air here, in overheads
  sun: vec4<f32>,             // xyz: toward the sun, w: sine of its softened radius
  sun_light: vec4<f32>,       // rgb: sunlight above the air, w: exposure
  camera: vec4<f32>,          // xyz: position, never below ground, w: 1 = above the air
  forward: vec4<f32>,         // view axis, w: reach of the aerial tables (m)
  right: vec4<f32>,           // half the view's width at distance 1, w: canvas width (px)
  up: vec4<f32>,              // half the view's height at distance 1, w: canvas height (px)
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

// Sunlight at radius `r`, where the cosine from straight up to the sun is `mu`,
// as a share of what's above the air.
//
// A small planet curves away from a low sun so fast that its light crosses much
// less air than on Earth, and would hardly redden. Rays toward the sun count as
// longer the lower it is (by Schüler's fit to the Chapman function), up to
// `sunset.x` times as long at the horizon.
fn sunlight_from(r: f32, mu: f32) -> vec3<f32> {
  let sine = min(ground_radius() / r, 1.0);
  let above = saturate(mu + sqrt(1.0 - sine * sine));
  let longer = atmosphere.sunset.x;
  let here = atmosphere.sunset.y;
  let stretch = longer * ((here - 1.0) * above + 1.0) / ((here * longer - 1.0) * above + 1.0);
  return sun_above_horizon(r, mu) * pow(transmittance_to_space(r, mu), vec3(stretch));
}

// Sunlight reaching `p`, as a share of what's above the air: reddened by the
// air it crossed, and none in the planet's shadow.
fn sunlight_at(p: vec3<f32>) -> vec3<f32> {
  let r = max(length(p), ground_radius() + 0.5);
  let mu = dot(p, atmosphere.sun.xyz) / r;
  if r < top_radius() {
    return sunlight_from(r, mu);
  }
  let lit = sun_above_horizon(r, mu);
  // Above the air, the sun can still shine through its edge.
  let through = ray_sphere(p, atmosphere.sun.xyz, top_radius());
  if through.x > through.y || through.x < 0.0 {
    return vec3(lit);
  }
  let entry = p + through.x * atmosphere.sun.xyz;
  return lit * transmittance_to_space(top_radius(), dot(entry, atmosphere.sun.xyz) / top_radius());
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
};

// Adds the stretch of `length` metres around `p` to `so_far`. Exact for air
// that's even along the stretch.
fn cross_stretch(so_far: Crossing, p: vec3<f32>, length_m: f32, phase_r: f32, phase_m: f32) -> Crossing {
  let r = length(p);
  let height = r - ground_radius();
  let air = air_at(height);
  let mu = dot(p, atmosphere.sun.xyz) / r;
  let scattered = sunlight_at(p) * (air.rayleigh * phase_r + air.mie * phase_m)
    + multiscatter_at(height, mu) * (air.rayleigh + air.mie);
  let depth = air.extinction * length_m;
  return Crossing(
    so_far.light + so_far.clear * scattered * mean_of_decay(depth) * length_m,
    so_far.clear * exp(-depth),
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
  var crossing = Crossing(vec3(0.0), vec3(1.0));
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
    crossing = cross_stretch(crossing, p + at * d, (span.y - span.x) * (after - before), phase_r, phase_m);
    before = after;
  }
  return crossing;
}

// Distance to the ground along a ray, or a very long way if it misses.
fn distance_to_ground(p: vec3<f32>, d: vec3<f32>) -> f32 {
  let ground = ray_sphere(p, d, ground_radius());
  return select(1e9, ground.x, ground.x <= ground.y && ground.x > 0.0);
}

// Light the ground under `up` reflects, as if it were all the average color.
fn ground_glow(up: vec3<f32>) -> vec3<f32> {
  let mu = dot(up, atmosphere.sun.xyz);
  let light = sunlight_at(up * (ground_radius() + 1.0)) * max(mu, 0.0) + sky_irradiance(0.0, mu);
  return atmosphere.shape.z * light / ATM_PI;
}

// ACES filmic tone mapping (Narkowicz fit): HDR -> [0, 1].
fn tone_map(x: vec3<f32>) -> vec3<f32> {
  return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), vec3(0.0), vec3(1.0));
}
