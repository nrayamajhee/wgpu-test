// Clouds: the weather, the shade they cast, and the clouds themselves, marched
// through at half resolution and smoothed over the frames. Follows
// `atmosphere.wgsl` and `noise.wgsl`. See docs/clouds.md.
//
// Each entry point uses some of the bindings below; src/renderer/clouds.rs binds
// just those. Positions are relative to the planet's centre (m). The weather
// and the shade are maps in the planet's own frame, like the ground's colors.

// Must match `Clouds::uniforms` in src/renderer/clouds.rs.
struct Clouds {
  axis: vec4<f32>,       // xyz: the planet's axis (its own frame), w: cover, relative to the usual
  layer: vec4<f32>,      // x: radius of the bottom, y: of the top, z: 1 / thickness, w: extinction (1/m)
  phase_a: vec4<f32>,    // x: wind run from the middle of the phase (m), y: weight, z: seed
  phase_b: vec4<f32>,
  drift: vec4<f32>,      // quaternion from the planet's frame to the shapes' noise
  moon: vec4<f32>,       // xyz: toward the moon (world), w: how much the weather swirls (0: not at all)
  moon_light: vec4<f32>, // rgb: moonlight, as the sun's `sun_light`, w: the weather's size (m)
  view: vec4<f32>,       // x: frame, y: clear around the camera (m), z: first face to update, w: 1 = history
  detail: vec4<f32>,     // x: length of the steps along a ray, against the finest, y: most of them, z: steps toward the light
  before: mat4x4<f32>,   // from now (relative to the centre) to where it was on screen last frame
};

@group(0) @binding(0) var<uniform> atmosphere: Atmosphere;
@group(0) @binding(1) var lut_sampler: sampler;
@group(0) @binding(2) var transmittance_lut: texture_2d<f32>;
@group(0) @binding(3) var multiscatter_lut: texture_2d<f32>;
@group(0) @binding(4) var irradiance_lut: texture_2d<f32>;
@group(0) @binding(5) var ground_colors: texture_cube<f32>;
@group(0) @binding(6) var<uniform> clouds: Clouds;
@group(0) @binding(7) var noise_sampler: sampler;
@group(0) @binding(8) var shape_noise: texture_3d<f32>;
@group(0) @binding(9) var detail_noise: texture_3d<f32>;
@group(0) @binding(10) var usual_clouds: texture_cube<f32>;
@group(0) @binding(11) var weather_map: texture_cube<f32>;
@group(0) @binding(12) var weather_out: texture_storage_2d_array<rgba8unorm, write>;
@group(0) @binding(13) var shade_out: texture_storage_2d_array<rgba8unorm, write>;
@group(0) @binding(14) var depth_texture: texture_depth_2d;
@group(0) @binding(15) var aerial_light_lut: texture_3d<f32>;
@group(0) @binding(16) var aerial_clear_lut: texture_3d<f32>;
@group(0) @binding(17) var march_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(18) var march_info_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(19) var march_in: texture_2d<f32>;
@group(0) @binding(20) var march_info_in: texture_2d<f32>;
@group(0) @binding(21) var history_in: texture_2d<f32>;
@group(0) @binding(22) var history_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(23) var resolved: texture_2d<f32>;

// --- The weather ---------------------------------------------------------
//
// How much of the moving pattern turns into cloud is up to the usual clouds of
// each place, so they grow over wet land and dissolve over the desert. The
// pattern is a share of the time: anywhere it's below the usual cover just as
// often as that is. Must match `weather` in src/renderer/clouds.rs.

// The pattern's octaves. The wavelength of the largest, the size of weather
// systems, is a setting: `clouds.moon_light.w`.
const WEATHER_OCTAVES: u32 = 5u;
const WEATHER_LACUNARITY: f32 = 2.03;
const WEATHER_PERSISTENCE: f32 = 0.55;
// Spread of the octaves' sum: dividing by it leaves a spread of 1.
const WEATHER_SPREAD: f32 = 0.2305;
// Turns a pattern with a spread of 1 into a share of the time (a logistic
// curve nearly the normal distribution's).
const WEATHER_LOGISTIC: f32 = 1.702;
// Amount of cloud where the pattern meets the usual cover, and over what share
// of the time it grows from nothing to as much as it gets.
const WEATHER_EDGE: f32 = 0.2;
const WEATHER_SOFT: f32 = 0.5;
// Swirls: the pattern flows along the contours of a noise in a few short steps,
// which curls it into eddies. Their wavelength and how far each step moves it,
// both relative to the weather's size, and how much further it goes with the
// wind's run.
const SWIRL_WAVELENGTH: f32 = 0.65;
const SWIRL_STEPS: u32 = 3u;
const SWIRL_TWIST: f32 = 0.08;
const SWIRL_SPEED: f32 = 0.12;
// The polar vortex: from where (sine of the latitude) to the pole, each ring
// of latitude turns further, by up to this many radians, which winds the
// pattern into spiral arms.
const VORTEX_START: f32 = 0.55;
const VORTEX_TWIST: f32 = 2.6;
// Where the usual clouds are read: their edges wander through the same swirls
// as the pattern (not moving), like the biomes' borders.
const USUAL_SEED: u32 = 977u;
// Cover above the usual nears all of the sky but never closes it.
const MOST_COVER: f32 = 0.85;
// The Cover setting acts unevenly, by a noise that stands still: in some places
// it counts as up to this power of itself, in others as little as its inverse.
// At 1 it does nothing anywhere. Its wavelength, relative to the weather's size,
// and its spread over the sum of two octaves.
const COVER_NOISE: f32 = 0.6;
const COVER_NOISE_WAVELENGTH: f32 = 2.5;
const COVER_NOISE_SPREAD: f32 = 0.25;
// Top of flat clouds, as a share of the layer.
const FLAT_TOP: f32 = 0.35;

// `v` turned `angle` radians about the unit `axis`.
fn turn_about(v: vec3<f32>, axis: vec3<f32>, angle: f32) -> vec3<f32> {
  let c = cos(angle);
  return v * c + cross(axis, v) * sin(angle) + axis * dot(axis, v) * (1.0 - c);
}

// `v` turned by the quaternion `q`.
fn turn_by(q: vec4<f32>, v: vec3<f32>) -> vec3<f32> {
  return v + 2.0 * cross(q.xyz, cross(q.xyz, v) + q.w * v);
}

// Unit direction of the texel `at` of `face` of a cube `size` texels wide.
fn cube_direction(face: u32, at: vec2<u32>, size: vec2<u32>) -> vec3<f32> {
  let x = (vec2<f32>(at) + 0.5) / vec2<f32>(size) * 2.0 - 1.0;
  var d: vec3<f32>;
  switch face {
    case 0u: { d = vec3(1.0, -x.y, -x.x); }
    case 1u: { d = vec3(-1.0, -x.y, x.x); }
    case 2u: { d = vec3(x.x, 1.0, x.y); }
    case 3u: { d = vec3(x.x, -1.0, -x.y); }
    case 4u: { d = vec3(x.x, -x.y, 1.0); }
    default: { d = vec3(-x.x, -x.y, -1.0); }
  }
  return normalize(d);
}

// `direction` carried along the swirls: a few steps along the contours of a
// noise, which keep the pattern's area (it flows without bunching up) and
// curl it into eddies, then the polar vortex. All of it scales with the
// setting `clouds.moon.w`; at 0 there's none.
fn swirled(direction: vec3<f32>, seed: u32, twist_m: f32) -> vec3<f32> {
  let amount = clouds.moon.w;
  if amount <= 0.0 { return direction; }
  let twist = twist_m * amount;
  let radius = ground_radius();
  let wavelength = SWIRL_WAVELENGTH * clouds.moon_light.w;
  var p = direction;
  for (var i = 0u; i < SWIRL_STEPS; i++) {
    let big = gradient_noise_d(p * radius / wavelength, seed * 7u + 101u).yzw;
    let small = gradient_noise_d(p * radius / (0.4 * wavelength), seed * 7u + 102u).yzw;
    p = normalize(p - cross(p, big + 0.5 * small) * twist / radius);
  }
  let axis = clouds.axis.xyz;
  let s = dot(p, axis);
  let vortex = smoothstep(VORTEX_START, 1.0, abs(s));
  return turn_about(p, axis, sign(s) * VORTEX_TWIST * amount * vortex * vortex);
}

// One phase of the moving pattern in `direction`, with a spread of about 1.
// The wind blows west near the equator (trade winds) and east further out
// (westerlies): the pattern is taken from upwind of here.
fn weather_pattern(direction: vec3<f32>, phase: vec4<f32>) -> f32 {
  let axis = clouds.axis.xyz;
  let radius = ground_radius();
  let run = phase.x;
  let seed = u32(phase.z);
  let s = dot(direction, axis);
  let upwind = turn_about(direction, axis, (4.0 * s * s - 1.0) * run / radius);
  let size = clouds.moon_light.w;
  var x = swirled(upwind, seed, SWIRL_TWIST * size + SWIRL_SPEED * run / f32(SWIRL_STEPS)) * radius / size;
  var sum = 0.0;
  var amplitude = 1.0;
  for (var o = 0u; o < WEATHER_OCTAVES; o++) {
    sum += gradient_noise_d(x, seed * 7u + o).x * amplitude;
    x *= WEATHER_LACUNARITY;
    amplitude *= WEATHER_PERSISTENCE;
  }
  return sum / WEATHER_SPREAD;
}

// Fills faces of the weather map: R how much cloud there is, G the top of the
// clouds as a share of the layer.
@compute @workgroup_size(8, 8)
fn weather(@builtin(global_invocation_id) id: vec3<u32>) {
  let size = textureDimensions(weather_out).xy;
  if any(id.xy >= size) { return; }
  let face = id.z + u32(clouds.view.z);
  let direction = cube_direction(face, id.xy, size);
  let usual = textureSampleLevel(usual_clouds, lut_sampler, swirled(direction, USUAL_SEED, SWIRL_TWIST * clouds.moon_light.w), 0.0);
  // The setting, more here and less there.
  let x = direction * ground_radius() / (COVER_NOISE_WAVELENGTH * clouds.moon_light.w);
  let uneven = (gradient_noise_d(x, 61u).x + 0.5 * gradient_noise_d(2.03 * x, 62u).x) / COVER_NOISE_SPREAD;
  let setting = pow(max(clouds.axis.w, 1e-4), max(1.0 + COVER_NOISE * clamp(uneven, -1.5, 1.5), 0.1));
  // Up to the usual cover as it is; past it, toward [`MOST_COVER`].
  let more = max(setting - 1.0, 0.0);
  let cover = mix(min(usual.r * setting, usual.r), MOST_COVER, (1.0 - exp(-3.0 * more)) * sqrt(usual.r / MOST_COVER));
  let a = clouds.phase_a;
  let b = clouds.phase_b;
  var pattern = 0.0;
  if a.y > 0.0 { pattern += a.y * weather_pattern(direction, a); }
  if b.y > 0.0 { pattern += b.y * weather_pattern(direction, b); }
  // Two patterns blended keep the spread of one.
  pattern /= sqrt(a.y * a.y + b.y * b.y);
  let share = 1.0 / (1.0 + exp(-WEATHER_LOGISTIC * pattern));
  let amount = saturate(WEATHER_EDGE + (cover - share) / WEATHER_SOFT) * smoothstep(0.0, 0.05, cover);
  let top = mix(FLAT_TOP, 1.0, usual.g * saturate(amount * 1.5));
  textureStore(weather_out, id.xy, face, vec4(amount, top, usual.b, 1.0));
}

// --- What the clouds are made of -----------------------------------------

// Width (m) of the tiles of the shapes' noise and of the detail's.
const SHAPE_TILE: f32 = 6400.0;
const DETAIL_TILE: f32 = 900.0;
// How much the detail wears away of the edges.
const DETAIL: f32 = 0.3;
// From how far up a cloud (a share of its height) less and less of the sky is
// cloud, and how much thinner its top is than its base.
const TAPER_FROM: f32 = 0.25;
const TOP_THINNING: f32 = 0.7;

// Cloud at `q` (the planet's own frame), 0 to 1, from the weather and the shapes,
// worn by the detail as much as `detail` (0 to 1). `lod`: how blurry the noise may be.
fn cloud_density(q: vec3<f32>, lod: f32, detail: f32) -> f32 {
  let r = length(q);
  let h = (r - clouds.layer.x) * clouds.layer.z;
  if h <= 0.0 || h >= 1.0 { return 0.0; }
  let here = textureSampleLevel(weather_map, lut_sampler, q / r, 0.0).rgb;
  if here.r < 0.01 { return 0.0; }
  // How far up this place's clouds it is: 0 at the base, 1 at their top.
  let rise = h / max(here.g, 0.05);
  if rise >= 1.0 { return 0.0; }
  // Flat bases. Higher up, less and less of the sky is cloud, so only the
  // shapes' strongest billows reach the top: tops are rounded and uneven
  // instead of all ending at one height.
  let covered = here.r * smoothstep(0.0, 0.07, h) * (1.0 - smoothstep(TAPER_FROM, 1.0, rise));
  if covered <= 0.0 { return 0.0; }
  let n = turn_by(clouds.drift, q);
  let shape = textureSampleLevel(shape_noise, noise_sampler, n / SHAPE_TILE, lod).r;
  var d = saturate((shape - (1.0 - covered)) / covered);
  if d <= 0.0 { return 0.0; }
  // And thinner toward the top, so that even dense clouds fade there rather
  // than end in a flat lid.
  d *= 1.0 - TOP_THINNING * rise * rise;
  if detail > 0.0 {
    let fine = textureSampleLevel(detail_noise, noise_sampler, n / DETAIL_TILE, lod * 0.5).r;
    // Wisps at the base, billows higher up.
    let wear = mix(fine, 1.0 - fine, saturate(h * 6.0)) * DETAIL * detail;
    d = saturate((d - wear) / (1.0 - wear));
  }
  // Cold air holds little water: its clouds are thinner.
  return d * here.b * MOST_WATER;
}

// --- The shade of the clouds ---------------------------------------------

// Where the sun is this far below the horizon or less, its shade is mapped;
// further round, the moon's. Must match `pbr.wgsl`.
const SUN_SIDE: f32 = -0.15;

// Fills faces of the map of how much light gets through the clouds to each
// place at sea level, from the sun or the moon.
@compute @workgroup_size(8, 8)
fn shade(@builtin(global_invocation_id) id: vec3<u32>) {
  let size = textureDimensions(shade_out).xy;
  if any(id.xy >= size) { return; }
  let face = id.z + u32(clouds.view.z);
  let direction = cube_direction(face, id.xy, size);
  let sun = unturned(atmosphere.sun.xyz);
  let moon = unturned(normalize(clouds.moon.xyz));
  let toward = select(moon, sun, dot(direction, sun) > SUN_SIDE);
  let p = direction * ground_radius();
  let start = max(ray_sphere(p, toward, clouds.layer.x).y, 0.0);
  let span = ray_sphere(p, toward, clouds.layer.y).y - start;
  const STEPS = 8u;
  var depth = 0.0;
  for (var i = 0u; i < STEPS; i++) {
    let t = start + span * (f32(i) + 0.5) / f32(STEPS);
    depth += cloud_density(p + toward * t, 1.0, 0.0);
  }
  let clear = exp(-depth * span / f32(STEPS) * clouds.layer.w);
  textureStore(shade_out, id.xy, face, vec4(clear, 0.0, 0.0, 1.0));
}

// --- Marching through them -------------------------------------------------

// Must match `Viewport::NEAR`.
const NEAR: f32 = 0.1;
// Which pixel of each 2 × 2 is marched, frame after frame.
const JITTER = array<vec2<u32>, 4>(vec2(0u, 0u), vec2(1u, 1u), vec2(1u, 0u), vec2(0u, 1u));
// Steps along a ray: at least, and the length each would like (m) at a distance
// of 0 and per metre away. `clouds.detail` makes them longer and fewer.
const MIN_STEPS: f32 = 12.0;
const STEP: f32 = 80.0;
const STEP_PER_DISTANCE: f32 = 0.01;
// The first step toward the light's length (m), where there are 5, and how much
// longer each next one is.
const LIGHT_STEP: f32 = 120.0;
const LIGHT_GROWTH: f32 = 1.8;
// Water in a cloud at its most, against a mild one, as the map holds it as a
// share of this. Must match `Climate::MOST_WATER`.
const MOST_WATER: f32 = 1.25;

// Beyond this distance (m) the clouds are drawn with less care: they're a few
// pixels across, and from orbit there are a lot of them.
const FAR: f32 = 30000.0;
const FAR_STEPS: f32 = 6.0;
const FAR_LIGHT_STEPS: u32 = 3u;
// Light a droplet scatters rather than absorbs.
const ALBEDO: f32 = 0.98;
// Light scattered many times, as fainter, wider copies of the once scattered
// (Wrenninge et al. 2013): each copy's strength, reach and lean, relative to the last.
const COPIES: u32 = 3u;
const COPY_STRENGTH: f32 = 0.8;
const COPY_REACH: f32 = 0.4;
const COPY_LEAN: f32 = 0.5;
// Light that bounces about inside thick clouds many times before it leaves,
// which the copies leave out: real ones reflect most of the sunlight.
const BOUNCES: f32 = 1.8;
// How much light droplets send forward, and back toward the light.
const FORWARD: f32 = 0.75;
const BACKWARD: f32 = -0.25;
const FORWARD_SHARE: f32 = 0.7;
// Further distance stored for rays that meet nothing (km).
const FAR_KM: f32 = 60000.0;

fn henyey_greenstein(c: f32, g: f32) -> f32 {
  return (1.0 - g * g) / (4.0 * ATM_PI * pow(max(1.0 + g * g - 2.0 * g * c, 1e-4), 1.5));
}

fn cloud_phase(c: f32, lean: f32) -> f32 {
  return mix(henyey_greenstein(c, BACKWARD * lean), henyey_greenstein(c, FORWARD * lean), FORWARD_SHARE);
}

fn luminance(c: vec3<f32>) -> f32 {
  return dot(c, vec3(0.2126, 0.7152, 0.0722));
}

// Cloud between `q` and the light toward `toward` (optical depth).
fn toward_light(q: vec3<f32>, toward: vec3<f32>, lod: f32, steps: u32, detail: f32) -> f32 {
  var depth = 0.0;
  var t = 0.0;
  // Fewer steps reach as far: 3, or 2.
  var step = LIGHT_STEP * select(select(1.0, 3.0, steps < 5u), 7.0, steps < 3u);
  for (var k = 0u; k < steps; k++) {
    depth += cloud_density(q + toward * (t + 0.5 * step), lod + f32(k) * 0.5, select(0.0, detail, k < 2u)) * step;
    t += step;
    step *= LIGHT_GROWTH;
  }
  return depth * clouds.layer.w;
}

// The camera's direction through `pixel` (canvas pixels).
fn view_direction(pixel: vec2<f32>) -> vec3<f32> {
  let x = pixel / vec2(atmosphere.right.w, atmosphere.up.w) * 2.0 - 1.0;
  return normalize(atmosphere.forward.xyz + x.x * atmosphere.right.xyz - x.y * atmosphere.up.xyz);
}

// Distance (m) along `d` to what's drawn at `at`, very far for the sky.
fn scene_distance(at: vec2<u32>, d: vec3<f32>) -> f32 {
  let depth = textureLoad(depth_texture, at, 0);
  if depth <= 0.0 { return FAR_KM * 1000.0; }
  return min(NEAR / depth / dot(d, atmosphere.forward.xyz), FAR_KM * 1000.0);
}

struct Marched {
  light: vec4<f32>, // rgb: light toward the camera (per unit of sunlight's exposure), a: share of what's behind that gets through
  distance: f32,    // to the clouds' bulk (m)
};

// Light from the clouds along `d` from `p` (the camera), up to `limit` metres.
fn march_ray(p: vec3<f32>, d: vec3<f32>, limit: f32, pixel: vec2<f32>, noise: f32) -> Marched {
  var out = Marched(vec4(0.0, 0.0, 0.0, 1.0), limit);
  if clouds.layer.y <= clouds.layer.x { return out; }
  let outer = ray_sphere(p, d, clouds.layer.y);
  if outer.x > outer.y || outer.y <= 0.0 { return out; }
  let inner = ray_sphere(p, d, clouds.layer.x);
  let r = length(p);
  let through_inner = inner.x <= inner.y && inner.x > 0.0;
  // Up to two stretches inside the layer: before and after the space under it.
  var a = vec2(0.0, -1.0);
  var b = vec2(0.0, -1.0);
  if r < clouds.layer.x {
    a = vec2(inner.y, outer.y);
  } else {
    let enter = max(outer.x, 0.0);
    if through_inner {
      a = vec2(enter, inner.x);
      b = vec2(inner.y, outer.y);
    } else {
      a = vec2(enter, outer.y);
    }
  }
  let end = min(limit, distance_to_ground(p, d));
  let la = max(min(a.y, end) - a.x, 0.0);
  let lb = max(min(b.y, end) - b.x, 0.0);
  let total = la + lb;
  if total <= 0.0 { return out; }

  // Light, from the sun or else the moon, as at the first point in the clouds.
  let first = p + d * select(b.x, a.x, la > 0.0);
  let up = normalize(first);
  let sunlight = sunlight_at(first) * atmosphere.sun_light.rgb;
  let moon = normalize(clouds.moon.xyz);
  let moonlight = light_at(first, moon) * clouds.moon_light.rgb;
  let by_sun = luminance(sunlight) >= luminance(moonlight);
  let light = select(moonlight, sunlight, by_sun);
  let toward = unturned(select(moon, atmosphere.sun.xyz, by_sun));
  let c = dot(d, select(moon, atmosphere.sun.xyz, by_sun));
  var phases: array<f32, COPIES>;
  var lean = 1.0;
  for (var o = 0u; o < COPIES; o++) {
    phases[o] = cloud_phase(c, lean);
    lean *= COPY_LEAN;
  }
  // The sky above and the ground below light them all round.
  let height = length(first) - ground_radius();
  let mu = dot(up, atmosphere.sun.xyz);
  let sky = outside_eclipse(first) * sky_irradiance(height, mu) * atmosphere.sun_light.rgb / ATM_PI
    + vec3(atmosphere.shape.w);
  let ground = ground_color(up, 4000.0) * ground_light(up, 1.0) * atmosphere.sun_light.rgb;

  // Marched in the planet's frame, which the maps are in.
  let q = unturned(p);
  let e = unturned(d);
  let ideal = max(STEP, STEP_PER_DISTANCE * (a.x + 0.5 * total)) * clouds.detail.x;
  let fewest = mix(MIN_STEPS, FAR_STEPS, smoothstep(FAR, 3.0 * FAR, a.x)) / clouds.detail.x;
  // Not a whole number: rounded, the count would jump along circles around the
  // point under the camera, and so would the clouds. The last step is short.
  let steps = clamp(total / ideal, fewest, clouds.detail.y);
  // From inside the layer, steps start short and lengthen.
  let curve = select(1.0, 2.0, a.x <= 0.0 && la > 0.0);
  let light_steps = u32(clouds.detail.z);
  let pixel_angle = 4.0 * length(atmosphere.up.xyz) / atmosphere.up.w;
  let clear_around = clouds.view.y;
  var clear = 1.0;
  var light_sum = vec3(0.0);
  var where_sum = 0.0;
  var weight_sum = 0.0;
  var before = 0.0;
  for (var i = 0.0; i < steps; i += 1.0) {
    let after = pow(min((i + 1.0) / steps, 1.0), curve);
    let u = total * mix(before, after, noise);
    let dt = total * (after - before);
    before = after;
    let t = select(b.x + u - la, a.x + u, u < la);
    var density = 0.0;
    let x = q + e * t;
    let lod = log2(max(t * pixel_angle / (SHAPE_TILE / 128.0), 1.0));
    // Detail fades out toward FAR, and the light's steps thin out about
    // there, at a distance that differs from pixel to pixel: either one
    // switching at once would draw a circle around the camera.
    let detail = 1.0 - smoothstep(0.5 * FAR, FAR, t);
    let near = t < FAR * (0.6 + 0.8 * noise);
    density = cloud_density(x, lod, detail);
    if clear_around > 0.0 {
      density *= smoothstep(0.5 * clear_around, clear_around, t);
    }
    if density > 0.0 {
      let extinction = density * clouds.layer.w;
      let depth = toward_light(x, toward, lod, select(min(FAR_LIGHT_STEPS, light_steps), light_steps, near), detail);
      var direct = 0.0;
      var strength = 1.0;
      var reach = 1.0;
      for (var o = 0u; o < COPIES; o++) {
        direct += strength * phases[o] * exp(-reach * depth);
        strength *= COPY_STRENGTH;
        reach *= COPY_REACH;
      }
      let h = saturate((length(x) - clouds.layer.x) * clouds.layer.z);
      let around = sky * mix(0.35, 1.0, h) + ground * 0.3 * (1.0 - h);
      let step_clear = exp(-extinction * dt);
      let taken = clear * (1.0 - step_clear);
      light_sum += taken * ALBEDO * (light * direct * BOUNCES + around);
      where_sum += taken * t;
      weight_sum += taken;
      clear *= step_clear;
      if clear < 0.01 { break; }
    }
  }
  if weight_sum <= 0.0 { return out; }
  let distance = where_sum / weight_sum;
  let alpha = 1.0 - clear;
  var haze: Crossing;
  if atmosphere.camera.w > 0.5 {
    haze = cross_air(p, d, distance, 8u, false);
  } else {
    haze = haze_to(aerial_light_lut, aerial_clear_lut, distance, pixel);
  }
  out.light = vec4(light_sum * haze.clear + haze.light * atmosphere.sun_light.rgb * alpha, clear);
  out.distance = distance;
  return out;
}

// Interleaved gradient noise (Jimenez 2014): 0..1, different next door.
fn pixel_noise(pixel: vec2<f32>) -> f32 {
  return fract(52.9829189 * fract(dot(pixel, vec2(0.06711056, 0.00583715))));
}

// Marches one pixel of each 2 × 2, a different one each frame.
@compute @workgroup_size(8, 8)
fn march(@builtin(global_invocation_id) id: vec3<u32>) {
  let size = textureDimensions(march_out);
  if any(id.xy >= size) { return; }
  let full = vec2<u32>(u32(atmosphere.right.w), u32(atmosphere.up.w));
  let frame = u32(clouds.view.x);
  let at = min(id.xy * 2u + JITTER[frame % 4u], full - 1u);
  let pixel = vec2<f32>(at) + 0.5;
  let d = view_direction(pixel);
  let limit = scene_distance(at, d);
  let noise = fract(pixel_noise(vec2<f32>(id.xy)) + f32(frame % 64u) * 0.618034);
  let marched = march_ray(atmosphere.camera.xyz, d, limit, pixel, noise);
  textureStore(march_out, id.xy, marched.light);
  textureStore(march_info_out, id.xy, vec4(marched.distance * 0.001, limit * 0.001, 0.0, 0.0));
}

// --- Smoothing over the frames -------------------------------------------

// How much of each new frame goes into the smoothed clouds.
const BLEND: f32 = 0.1;
// How far (in spreads of the pixels around) the old may differ from the new.
const SPREAD_ALLOWED: f32 = 1.25;

// Each canvas pixel: last frame's clouds there, moved to where they are now,
// kept within what the marched pixels around show now, with some of the new.
@compute @workgroup_size(8, 8)
fn resolve(@builtin(global_invocation_id) id: vec3<u32>) {
  let size = textureDimensions(history_out);
  if any(id.xy >= size) { return; }
  let pixel = vec2<f32>(id.xy) + 0.5;
  let d = view_direction(pixel);
  let limit = scene_distance(id.xy, d) * 0.001;
  let half_size = vec2<i32>(textureDimensions(march_in));
  let offset = vec2<f32>(JITTER[u32(clouds.view.x) % 4u]);
  let centre = vec2<i32>(id.xy / 2u);
  var sum = vec4(0.0);
  var weight = 0.0;
  var distance = 0.0;
  var moments = vec4(0.0);
  var squares = vec4(0.0);
  var count = 0.0;
  var empty = true;
  for (var y = -1; y <= 1; y++) {
    for (var x = -1; x <= 1; x++) {
      let at = clamp(centre + vec2(x, y), vec2(0), half_size - 1);
      let marched = textureLoad(march_in, at, 0);
      empty = empty && marched.a >= 1.0;
      let info = textureLoad(march_info_in, at, 0);
      let off = vec2<f32>(at) * 2.0 + offset + 0.5 - pixel;
      // The same surface (or sky) behind: its clouds count. Another surface's
      // count only if they're in front of this one: those behind a nearer
      // hill must not show on it.
      let same = abs(info.g - limit) <= 0.05 * min(info.g, limit) + 0.002;
      let in_front = marched.a < 1.0 && info.r < limit;
      if !(same || in_front) { continue; }
      let w = exp(-0.5 * dot(off, off)) * select(0.1, 1.0, same);
      sum += marched * w;
      distance += info.r * w;
      weight += w;
      if same {
        moments += marched;
        squares += marched * marched;
        count += 1.0;
      }
    }
  }
  // No clouds anywhere near, or none in front of what's here: nothing to smooth.
  if empty || weight <= 0.0 {
    textureStore(history_out, id.xy, vec4(0.0, 0.0, 0.0, 1.0));
    return;
  }
  let now = sum / weight;
  var result = now;
  let back = clouds.before * vec4(atmosphere.camera.xyz + d * (distance / weight * 1000.0), 1.0);
  let uv = back.xy / back.w * vec2(0.5, -0.5) + 0.5;
  if clouds.view.w > 0.5 && back.w > 0.0 && all(uv > vec2(0.0)) && all(uv < vec2(1.0)) && count > 0.0 {
    let mean = moments / count;
    let spread = sqrt(max(squares / count - mean * mean, vec4(0.0))) * SPREAD_ALLOWED;
    let old = clamp(textureSampleLevel(history_in, lut_sampler, uv, 0.0), mean - spread, mean + spread);
    result = mix(old, now, BLEND);
  }
  textureStore(history_out, id.xy, result);
}

// --- Over the scene ----------------------------------------------------------

@vertex
fn vs_composite(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
  let x = f32(i & 1u) * 4.0 - 1.0;
  let y = f32(i >> 1u) * 4.0 - 1.0;
  return vec4(x, y, 0.0, 1.0);
}

// Blended over the scene: what's behind keeps the share in alpha.
@fragment
fn fs_composite(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
  let c = textureLoad(resolved, vec2<i32>(position.xy), 0);
  let alpha = saturate(1.0 - c.a);
  if alpha < 1.0 / 512.0 { discard; }
  let color = tone_map(max(c.rgb, vec3(0.0)) / alpha * atmosphere.sun_light.w) * alpha;
  // Half a display step of noise keeps soft gradients from banding.
  let noise = (pixel_noise(position.xy) - 0.5) / 255.0;
  return vec4(max(color + noise * alpha, vec3(0.0)), 1.0 - alpha);
}
