// The sea from inside it: how water swallows light, the light its waves gather
// on what's under them, its surface seen from below, and the pass that puts the
// water in front of everything. Appended to `pbr.wgsl`, whose `Frame` it reads.
// See docs/rendering.md.

// How much of the light crossing the sea is lost (1/m), red first: on its way to the
// eye, and on its way down. To the eye it's a quarter of what the clearest real sea
// takes, or there'd be nothing to see but fog past 40 m.
const MURK: vec3<f32> = vec3(0.05, 0.02, 0.016);
const DIMMING: vec3<f32> = vec3(0.11, 0.042, 0.03);
// Near the surface it dims as real light does, but like that it would be nothing but
// blue below. So over this depth (m) it stops losing one color more than another, and
// only gets darker from there: a fiftieth is left at 100 m.
const TINTED: f32 = 15.0;
const DEEP_DIMMING: f32 = 0.03;
// Deep water's clearer too, and paler: what's lost to the eye there, over what depth
// (m) of the eye it comes to that, and what share of its color goes gray-green.
const DEEP_MURK: vec3<f32> = vec3(0.017, 0.013, 0.012);
const DEEPENS: f32 = 30.0;
const PALE: f32 = 0.85;
const PALE_COLOR: vec3<f32> = vec3(0.7, 1.05, 1.1);
// How much slower light is in water.
const WATER_INDEX: f32 = 1.33;

// The web of light under waves, from `caustics.wgsl`: the size (m) of the piece that's
// in the texture, and after which it all repeats. Must match `Caustics` in caustics.rs.
const WEB_TILE: f32 = 10.0;
const WEB_REPEAT: f32 = 80.0;
// So that nobody sees the piece repeat, it's laid out twice, the second time turned by
// 36° and a little smaller (cosine and sine, over its size: eighths, or it would have a
// seam), and patches of this many to WEB_REPEAT have the one or the other.
const WEB_TURNED: vec2<f32> = vec2(0.875, 0.625);
const WEB_PATCHES: f32 = 14.0;
// How far down (m) light goes for each metre of `DEPTHS` in `caustics.wgsl`: 4 for
// waves as curved as there, as water bends light by a quarter of the slope. These are
// calmer, so the lines are sharpest 4 to 6 m down, where shallows are, and split in two
// below.
const WEB_DEPTH: f32 = 5.0;
// How finely (m) to look the web up for each metre down: half as wide as the light of a
// point gets, the sun's disc being half a degree across; and at least (m): three
// texels, as the first level of the texture has stairs along the lines.
const SUN_BLUR: f32 = 0.0035;
const WEB_FINEST: f32 = 0.03;
// Depth (m) over which what's in the water blurs the web away.
const BLUR: f32 = 25.0;
// Most of the light that's in it.
const GATHERED: f32 = 0.8;
// Distances (m) over which it's too fine to draw.
const WEB_FAR: vec2<f32> = vec2(35.0, 90.0);

// Whether this pixel looks out from under water: with the eye at the surface, some
// do and some don't. Set by `look_through`.
var<private> under_water: bool = false;

fn eye_under() -> bool {
  return under_water;
}

// How far (m) under the surface a pixel's view starts: `off` the eye, on the near
// plane. That's so close that the triangle of the sea there is all there is of it.
fn wet_at(off: vec3<f32>) -> f32 {
  return frame.sea.w - dot(off, frame.waterline.xyz);
}

// Finds on which side of the surface the pixel starts that shows `world` at
// `depth`. Depth being the near plane's distance over what's there, that's also
// how far along the way to it the near plane is.
fn look_through(world: vec3<f32>, depth: f32) {
  under_water = wet_at((world - frame.camera_position.xyz) * depth) > 0.0;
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
  let way = max(depth, 0.0) / sqrt(1.0 - (1.0 - mu * mu) / (WATER_INDEX * WATER_INDEX));
  return exp(-DIMMING * TINTED * (1.0 - exp(-way / TINTED)) - DEEP_DIMMING * way);
}

// How deep the eye is, for the water around it: 0 at the surface to 1.
fn eye_deep() -> f32 {
  return 1.0 - exp(-max(frame.sea.w, 0.0) / DEEPENS);
}

// What's lost on the way to the eye (1/m).
fn murk() -> vec3<f32> {
  return mix(MURK, DEEP_MURK, eye_deep());
}

// Share of the light that the water sends back.
fn sea_color() -> vec3<f32> {
  return mix(frame.sea.rgb, dot(frame.sea.rgb, vec3(0.2126, 0.7152, 0.0722)) * PALE_COLOR, PALE * eye_deep());
}

// Share of the sunlight that comes round what's in its way, `depth` metres down:
// most of what water scatters goes on nearly the way it was going.
fn scattered(depth: f32) -> f32 {
  return 0.35 * (1.0 - exp(-max(depth, 0.0) / 6.0));
}

// The web at `at` (m), `down` metres of light's way under the surface, where a pixel
// is `dx` and `dy` across.
fn web_at(at: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>, down: f32) -> f32 {
  let web = textureSampleGrad(caustic_web, tex_sampler, at / WEB_TILE, dx / WEB_TILE, dy / WEB_TILE);
  // Even light at the surface, then the web at each of `DEPTHS`.
  let bent = down / WEB_DEPTH;
  var light = mix(1.0, web.x, saturate(bent / 0.4));
  light = mix(light, web.y, saturate((bent - 0.4) / 0.4));
  light = mix(light, web.z, saturate((bent - 0.8) / 0.5));
  return mix(light, web.w, saturate((bent - 1.3) / 0.7));
}

// Light from `l` at `world`, `depth` metres down, relative to an even surface's:
// brighter where the waves above gather it. A pixel is `dx` and `dy` across there.
fn gathered(world: vec3<f32>, dx: vec3<f32>, dy: vec3<f32>, up: vec3<f32>, l: vec3<f32>, depth: f32) -> f32 {
  let mu = dot(l, up);
  let steeper = sqrt(1.0 - (1.0 - mu * mu) / (WATER_INDEX * WATER_INDEX));
  let down = max(depth, 0.0) / steeper;
  let distance = length(world - frame.camera_position.xyz);
  let shown = GATHERED * exp(-down / BLUR) * (1.0 - smoothstep(WEB_FAR.x, WEB_FAR.y, distance));
  if shown < 0.01 {
    return 1.0;
  }
  // Where on the surface it came in, along the web's two sides.
  let along = up + (l - up * mu) / (WATER_INDEX * steeper);
  let sides = mat2x3(frame.web[0].xyz, frame.web[1].xyz);
  let at = (world - frame.camera_position.xyz + along * depth) * sides + vec2(frame.web[0].w, frame.web[1].w);
  // At least as wide as the light's blurred there.
  let blur = max(SUN_BLUR * down, WEB_FINEST);
  var across = (dx - along * dot(up, dx)) * sides;
  var other = (dy - along * dot(up, dy)) * sides;
  across *= max(1.0, blur / max(length(across), 1e-6));
  other *= max(1.0, blur / max(length(other), 1e-6));
  let turn = mat2x2(WEB_TURNED.x, WEB_TURNED.y, -WEB_TURNED.y, WEB_TURNED.x);
  let patches = gradient_noise_tiled(vec3(at * WEB_PATCHES / WEB_REPEAT, 0.5), 71u, i32(WEB_PATCHES)).x;
  let web = mix(web_at(at, across, other, down), web_at(turn * at, turn * across, turn * other, down), smoothstep(-0.08, 0.08, patches));
  return mix(1.0, web, shown);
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
  return sea_color() * (light / PI + atmosphere.shape.w * STARLIGHT);
}

// The sea's surface as a pixel sees it from below.
struct Wave {
  world: vec3<f32>,
  p: vec3<f32>,        // the same from the planet's centre
  normal: vec3<f32>,   // facing down
  world_dx: vec3<f32>, // how much `world` and `normal` change to the next pixels
  world_dy: vec3<f32>,
  normal_dx: vec3<f32>,
  normal_dy: vec3<f32>,
  floor: vec4<f32>,    // the ground below: its color, and its height over calm water less one (m)
};

// Least a mirrored ray goes down for each metre of its way. More level, or up into the
// next wave, it's lost in the water long before it gets anywhere.
const LEVEL: f32 = 0.02;

// Way from a pixel to the next on the floor, at the end of the ray mirrored to `r`,
// `way` metres long: what waves this fine do to it is most of that.
fn mirrored_step(wave: Wave, d: vec3<f32>, r: vec3<f32>, way: f32, up: vec3<f32>, moved: vec3<f32>, tilted: vec3<f32>) -> vec3<f32> {
  let turned = (moved - d * dot(moved, d)) / max(length(wave.world - frame.camera_position.xyz), NEAR_PLANE);
  let n = wave.normal;
  let off = moved + way * (turned - 2.0 * (n * dot(turned, n) + n * dot(d, tilted) + tilted * dot(d, n)));
  return off + r * dot(off, up) / max(-dot(r, up), LEVEL);
}

struct Mirrored {
  floor: vec3<f32>,
  glow: vec3<f32>, // `sea_glow` there, worked out on the way
};

// What the surface mirrors, looking along `d` at it: the sea floor, taken as level from
// here on, in the light that gets down there, through the water on the way to it. That
// from the surface to the eye is the pass's.
fn mirrored_floor(wave: Wave, d: vec3<f32>, up: vec3<f32>) -> Mirrored {
  let r = reflect(d, wave.normal);
  let down = max(-dot(r, up), LEVEL);
  let depth = max(-1.0 - wave.floor.w, 0.0);
  let way = depth / down;
  let clear = exp(-murk() * way);
  let world = wave.world + r * way;
  let dx = mirrored_step(wave, d, r, way, up, wave.world_dx, wave.normal_dx);
  let dy = mirrored_step(wave, d, r, way, up, wave.world_dy, wave.normal_dy);
  let mu = dot(up, atmosphere.sun.xyz);
  let eclipse = outside_eclipse(wave.p);
  // On the surface, and what of it's left on the floor.
  var light = eclipse * sky_irradiance(0.0, mu) * atmosphere.sun_light.rgb;
  let starlight = atmosphere.shape.w * STARLIGHT;
  var below = (light / PI + starlight) * light_down(depth, 1.0);
  for (var i = 0u; i < min(u32(frame.counts.x), MAX_SUNS); i++) {
    let l = -normalize(frame.suns[i].direction.xyz);
    let high = dot(up, l);
    if high > 0.0 {
      var let_in = light_at(wave.p, l);
      if (i == 0u) == (mu > SUN_SIDE) {
        let_in *= cloud_shadow(wave.p, l);
      }
      let sunlight = let_in * high * frame.suns[i].color.rgb;
      light += sunlight;
      if clear.b > 0.01 {
        below += sunlight * select(1.0, eclipse, i == 0u) / PI * light_down(depth, high) * gathered(world, dx, dy, up, l, depth);
      }
    }
  }
  let glow = sea_color() * (light / PI + starlight);
  // The same sums as in `fs_glow`, from just under the surface.
  let fade = murk() + min(DIMMING + DEEP_DIMMING, 0.8 * murk()) * down;
  let water = glow * murk() / fade * (1.0 - exp(-fade * way));
  return Mirrored(wave.floor.rgb * below * clear + water, glow);
}

// The sea's surface from below, looking along `d` at a `wave`. Water bends the whole sky
// into a window overhead; outside it the surface is a mirror, of the sea floor.
fn from_below(d: vec3<f32>, wave: Wave, color: vec3<f32>, ice: f32) -> vec3<f32> {
  let p = wave.p;
  let n = wave.normal;
  let up = normalize(p);
  let mirror = mirrored_floor(wave, d, up);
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
  let lid = mirror.glow / max(sea_color(), vec3(1e-4)) * color * 0.15;
  return mix(mix(seen, mirror.floor, mirrored), lid, ice);
}

// --- The waterline ---

struct SplitOutput {
  // Must match `VertexOutput`'s exactly.
  @builtin(position) @invariant clip_position: vec4<f32>,
  @location(0) above: f32, // the eye, going by the surface there (m)
};

// The sea's depth pre-passes while the eye's at the surface: its top, and the seam
// skirts under it, are only for the pixels that start above it, and its underside
// and the skirts over it for the others. Either would be a wall to the wrong ones.
@vertex
fn vs_split(@location(0) position: vec3<f32>) -> SplitOutput {
  let world = object.model * vec4(position, 1.0);
  var out: SplitOutput;
  out.clip_position = frame.view_proj * world;
  out.above = dot(world.xyz - frame.camera_position.xyz, frame.waterline.xyz);
  return out;
}

@fragment
fn fs_split(in: SplitOutput, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
  if front_facing == (frame.sea.w - in.above * in.clip_position.z > 0.0) {
    discard;
  }
  return vec4(0.0);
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
  wet: f32,      // 1 for a pixel that starts under water, or 0
};

fn ray_through(pixel: vec2<f32>) -> Ray {
  let x = pixel / vec2(atmosphere.right.w, atmosphere.up.w) * 2.0 - 1.0;
  let ahead = atmosphere.forward.xyz + x.x * atmosphere.right.xyz - x.y * atmosphere.up.xyz;
  let d = normalize(ahead);
  let depth = textureLoad(scene_depth, vec2<i32>(pixel), 0);
  // As sharp as what's drawn is split (`look_through`): `exposure.wgsl` smooths both.
  let wet = select(0.0, 1.0, wet_at(ahead * NEAR_PLANE) > 0.0);
  return Ray(d, min(NEAR_PLANE / max(depth, 1e-6) / dot(d, atmosphere.forward.xyz), 1e4), wet);
}

// How much of what's drawn gets through the water before it: the frame is
// multiplied by it.
@fragment
fn fs_clear(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
  let ray = ray_through(position.xy);
  return vec4(mix(vec3(1.0), exp(-murk() * ray.distance), ray.wet), 1.0);
}

// The light the water itself sends to the eye, added over that. As much of it as
// open water shows from above, but darker with depth, so looking down the water
// goes black and looking up it glows: the sum along the ray of both falloffs.
@fragment
fn fs_glow(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
  let ray = ray_through(position.xy);
  let from_center = frame.camera_position.xyz - atmosphere.planet.xyz;
  let up = normalize(from_center);
  // How fast the light dims at the eye's depth.
  // Less than what's lost to the eye, or looking up it would add up without end.
  let dimming = min(DIMMING * exp(-max(frame.sea.w, 0.0) / TINTED) + DEEP_DIMMING, 0.8 * murk());
  let fade = murk() - dimming * dot(ray.direction, up);
  let light = sea_glow(up * ground_radius()) * light_down(frame.sea.w, 1.0)
    * murk() / fade * (1.0 - exp(-fade * ray.distance));
  return vec4(light * ray.wet * atmosphere.sun_light.w, 0.0);
}
