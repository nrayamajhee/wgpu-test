// The sea from inside it: how water swallows light, the light its waves gather
// on what's under them, its surface seen from below, and the pass that puts the
// water in front of everything. Appended to `pbr.wgsl`, whose `Frame` it reads.
// See docs/rendering.md.

// How much of the light crossing clear sea is lost (1/m), red first: on
// its way to the eye, where scattered light is lost too, and on its way down,
// where most of that still goes down.
const MURK: vec3<f32> = vec3(0.2, 0.085, 0.065);
const DIMMING: vec3<f32> = vec3(0.11, 0.042, 0.03);
// How much slower light is in water.
const WATER_INDEX: f32 = 1.33;

// The web of light under waves: the size of its cells is that of the ripples that
// focus it, two of them, crossing. Lines per metre, times REPEAT, must be whole.
// Must match `Underwater::REPEAT`.
const REPEAT: f32 = 80.0;
const RIPPLES: vec2<f32> = vec2(0.95, 1.6);
// What the web averages, so it moves light around without adding any.
const WEB_MEAN: f32 = 0.34;
// Depths (m) by which it's in focus, and over which the water blurs it away.
const FOCUS: f32 = 1.5;
const BLUR: f32 = 25.0;
// Most of the light that's in it.
const GATHERED: f32 = 0.5;
// Distances (m) over which it's too fine to draw.
const WEB_FAR: vec2<f32> = vec2(20.0, 60.0);

// Whether the eye's under water.
fn eye_under() -> bool {
  return frame.ripples[0].w > 0.5;
}

// How deep (m) `world` is, going by the surface over the eye. Worked out from the
// eye's own depth: from the planet's centre, 64 km away, it would come in steps
// of 4 mm, which the light under the waves would show as a grid.
fn depth_under(world: vec3<f32>) -> f32 {
  let off = world - frame.camera_position.xyz;
  let eye = frame.camera_position.xyz - atmosphere.planet.xyz;
  let higher = dot(off, normalize(eye));
  return frame.sea.w - higher - (dot(off, off) - higher * higher) / (2.0 * ground_radius());
}

// Light left `depth` metres down, of what comes in from `toward` (`mu`: its sine
// over the horizon). It comes in steeper than through the air.
fn light_down(depth: f32, mu: f32) -> vec3<f32> {
  return exp(-DIMMING * max(depth, 0.0) / sqrt(1.0 - (1.0 - mu * mu) / (WATER_INDEX * WATER_INDEX)));
}

// Share of the sunlight that comes round what's in its way, `depth` metres down:
// most of what water scatters goes on nearly the way it was going.
fn scattered(depth: f32) -> f32 {
  return 0.35 * (1.0 - exp(-max(depth, 0.0) / 6.0));
}

// Light from `l` at `world`, `depth` metres down, relative to an even surface's:
// brighter where the waves above gather it.
fn gathered(world: vec3<f32>, up: vec3<f32>, l: vec3<f32>, depth: f32) -> f32 {
  let distance = length(world - frame.camera_position.xyz);
  let shown = GATHERED * smoothstep(0.0, FOCUS, depth) * exp(-depth / BLUR)
    * (1.0 - smoothstep(WEB_FAR.x, WEB_FAR.y, distance));
  if shown < 0.01 {
    return 1.0;
  }
  // Where on the surface it came in.
  let mu = dot(l, up);
  let steeper = sqrt(1.0 - (1.0 - mu * mu) / (WATER_INDEX * WATER_INDEX));
  let along = up + (l - up * mu) / (WATER_INDEX * steeper);
  let at = unturned(world - frame.camera_position.xyz + along * depth);
  // The lines are where two noises cross zero. They're 3D, and drift through the
  // surface, so the web changes in place rather than only sliding along.
  let fine = gradient_noise_tiled((at + frame.ripples[1].xyz) * RIPPLES.y, 71u, i32(REPEAT * RIPPLES.y + 0.5)).x;
  let bent = (at + frame.ripples[0].xyz) * RIPPLES.x + fine * vec3(0.6, -0.6, 0.42);
  let wide = gradient_noise_tiled(bent, 72u, i32(REPEAT * RIPPLES.x + 0.5)).x;
  let web = pow(saturate(1.0 - 2.0 * abs(wide)), 8.0) + 0.6 * pow(saturate(1.0 - 2.0 * abs(fine + 0.35 * wide)), 8.0);
  return mix(1.0, web / WEB_MEAN, shown);
}

// Light that open water sends back from its surface at `p` (from the planet's
// centre), with no depth of it in the way.
fn sea_glow(p: vec3<f32>) -> vec3<f32> {
  let up = normalize(p);
  let mu = dot(up, atmosphere.sun.xyz);
  var light = outside_eclipse(p) * sky_irradiance(0.0, mu) * atmosphere.sun_light.rgb;
  for (var i = 0u; i < min(u32(frame.counts.x), MAX_SUNS); i++) {
    let l = -normalize(frame.suns[i].direction.xyz);
    if dot(up, l) > 0.0 {
      var let_in = light_at(p, l);
      if (i == 0u) == (mu > SUN_SIDE) {
        let_in *= cloud_shadow(p, l);
      }
      light += let_in * dot(up, l) * frame.suns[i].color.rgb;
    }
  }
  return frame.sea.rgb * (light / PI + atmosphere.shape.w * STARLIGHT);
}

// The sea's surface from below, looking along `d` at a wave facing down by `n`,
// `p` from the planet's centre. Water bends the whole sky into a window
// overhead; outside it the surface is a mirror, of the deep.
fn from_below(d: vec3<f32>, n: vec3<f32>, p: vec3<f32>, color: vec3<f32>, ice: f32) -> vec3<f32> {
  let up = normalize(p);
  let glow = sea_glow(p);
  let out = refract(d, n, WATER_INDEX);
  var seen = vec3(0.0);
  var mirrored = 1.0;
  if dot(out, out) > 0.0 {
    mirrored = 0.02 + 0.98 * pow(1.0 - saturate(-dot(out, n)), 5.0);
    seen = textureSampleLevel(environment, env_sampler, out, 1.0).rgb;
    for (var i = 0u; i < min(u32(frame.counts.x), MAX_SUNS); i++) {
      // The sun, spread by ripples too fine to be in the normal.
      let l = -normalize(frame.suns[i].direction.xyz);
      seen += light_at(p, l) * frame.suns[i].color.rgb * 6.0 * exp((dot(out, l) - 1.0) * 1500.0);
    }
  }
  // Ice lets a little light through, and no view.
  let lid = glow / max(frame.sea.rgb, vec3(1e-4)) * color * 0.15;
  return mix(mix(seen, glow, mirrored), lid, ice);
}

// --- The pass ---

@group(1) @binding(0) var scene_depth: texture_depth_2d;

// Must match `Viewport::NEAR`.
const NEAR_PLANE: f32 = 0.1;

@vertex
fn vs_murk(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
  return vec4(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

struct Ray {
  direction: vec3<f32>,
  distance: f32, // to what's drawn there (m)
};

fn ray_through(pixel: vec2<f32>) -> Ray {
  let x = pixel / vec2(atmosphere.right.w, atmosphere.up.w) * 2.0 - 1.0;
  let d = normalize(atmosphere.forward.xyz + x.x * atmosphere.right.xyz - x.y * atmosphere.up.xyz);
  let depth = textureLoad(scene_depth, vec2<i32>(pixel), 0);
  return Ray(d, min(NEAR_PLANE / max(depth, 1e-6) / dot(d, atmosphere.forward.xyz), 1e4));
}

// How much of what's drawn gets through the water before it: the frame is
// multiplied by it.
@fragment
fn fs_clear(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
  return vec4(exp(-MURK * ray_through(position.xy).distance), 1.0);
}

// The light the water itself sends to the eye, added over that. As much of it as
// open water shows from above, but darker with depth, so looking down the water
// goes black and looking up it glows: the sum along the ray of both falloffs.
@fragment
fn fs_glow(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
  let ray = ray_through(position.xy);
  let from_center = frame.camera_position.xyz - atmosphere.planet.xyz;
  let up = normalize(from_center);
  let fade = MURK - DIMMING * dot(ray.direction, up);
  let light = sea_glow(up * ground_radius()) * exp(-DIMMING * max(frame.sea.w, 0.0))
    * MURK / fade * (1.0 - exp(-fade * ray.distance));
  return vec4(light * atmosphere.sun_light.w, 0.0);
}
