// Measures how bright the view is, and shows it. Follows `tone.wgsl`. See
// docs/rendering.md.

@group(0) @binding(0) var scene: texture_2d<f32>; // light times the exposure it was drawn with
@group(0) @binding(1) var<uniform> drawn: Drawn;
@group(0) @binding(2) var depth: texture_depth_2d;
@group(0) @binding(3) var<storage, read_write> bins: array<atomic<u32>, BINS>;
@group(0) @binding(4) var scene_sampler: sampler;

struct Drawn {
  exposure: f32, // that it was drawn with
  // Where the sea's surface crosses the view, from `Underwater::waterline`:
  at: f32,         // how far (px) the canvas's top left is under that line
  down: vec2<f32>, // the way into the water on the canvas (unit length)
  rim: f32,        // height of the rim under the line (px)
  shown: f32,      // how much of it there is, 0 to 1
};

// The histogram's bins, two to a stop (a doubling of light) from 2^DARKEST up.
// Must match `exposure.rs`.
const BINS: u32 = 64u;
const PER_STOP: f32 = 2.0;
const DARKEST: f32 = -20.0;
// Points looked at, across and down.
const GRID: vec2<u32> = vec2(128u, 72u);
// A sky darker than this on screen is stars, which are always drawn as bright.
const STARRY: f32 = 0.1;

const LUMINANCE: vec3<f32> = vec3(0.2126, 0.7152, 0.0722);

@compute @workgroup_size(8, 8)
fn measure(@builtin(global_invocation_id) id: vec3<u32>) {
  let share = (vec2<f32>(id.xy) + 0.5) / vec2<f32>(GRID);
  let at = vec2<u32>(share * vec2<f32>(textureDimensions(scene)));
  let light = dot(textureLoad(scene, at, 0).rgb, LUMINANCE);
  if textureLoad(depth, at, 0) <= 0.0 && light < STARRY {
    return;
  }
  let bin = (log2(max(light / drawn.exposure, 1e-9)) - DARKEST) * PER_STOP;
  // What's in the middle is what's being looked at.
  let off = share * 2.0 - 1.0;
  let weight = 1u + u32(3.0 * exp(-3.0 * dot(off, off)) + 0.5);
  atomicAdd(&bins[u32(clamp(bin, 0.0, f32(BINS - 1u)))], weight);
}

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
  return vec4(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

// Light (log2) under which eyes see no color, and over which they see all of it:
// starlit ground is at -13, moonlit at -10.
const COLORLESS: f32 = -13.0;
const COLORFUL: f32 = -6.0;
// Most of the color that goes.
const FADED: f32 = 0.8;
// What eyes see by in the dark (rods) is keener on blue than on red.
const RODS: vec3<f32> = vec3(0.06, 0.6, 0.34);
const NIGHT_TINT: vec3<f32> = vec3(0.8, 0.95, 1.2);

// What's seen at a point: its light, and in alpha how much of it is the ground's and
// not the sky's.
fn seen_at(pixel: vec2<f32>) -> vec4<f32> {
  let ground = select(0.0, 1.0, textureLoad(depth, vec2<i32>(pixel), 0) > 0.0);
  return vec4(max(textureLoad(scene, vec2<i32>(pixel), 0).rgb, vec3(0.0)), ground);
}

// The same between pixels, and at the edge past it.
fn seen_near(at: vec2<f32>) -> vec4<f32> {
  let size = vec2<f32>(textureDimensions(scene));
  let on = clamp(at, vec2(0.5), size - 0.5);
  let ground = select(0.0, 1.0, textureLoad(depth, vec2<i32>(on), 0) > 0.0);
  return vec4(max(textureSampleLevel(scene, scene_sampler, on / size, 0.0).rgb, vec3(0.0)), ground);
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
  return on_screen(seen_at(position.xy), position.xy);
}

// How far (px) from the line a pixel is all water or all air.
const CLEAR_OF_LINE: f32 = 1.5;
// How much of the view over the line the rim shows, in its own heights.
const SQUEEZED: f32 = 2.0;
// It's blurrier the further in: how much of the way up to what it shows goes into a
// pixel, either way, and how many looks at that.
const BLURRED: f32 = 0.8;
const RIM_LOOKS: i32 = 8;

// The same with the sea's surface in view. Water climbs the lens there, and its rounded
// edge bends the view: under the line it shows what's above, squeezed and upside down,
// and that blurs and melts into the water further down. Upside down, it starts as what's
// right over the line, so there's no edge there; the right way up there would be one.
@fragment
fn fs_waterline(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
  let pixel = position.xy;
  let below = dot(pixel, drawn.down) + drawn.at;
  if below < -CLEAR_OF_LINE || below > drawn.rim {
    return on_screen(seen_at(pixel), pixel);
  }
  // Those the line goes through are some of each, so they're made from their neighbors.
  let air = seen_near(pixel - drawn.down * max(CLEAR_OF_LINE + below, 0.0));
  let water = seen_near(pixel + drawn.down * max(CLEAR_OF_LINE - below, 0.0));
  // How far (px) it is up from the line to the canvas's edge, past which there's nothing
  // to show: near it the rim shows less, and goes.
  let on_line = pixel - drawn.down * below;
  let to_edge = select(vec2<f32>(textureDimensions(scene)) - on_line, on_line, drawn.down > vec2(0.0));
  let ways = to_edge / max(abs(drawn.down), vec2(1e-3));
  let room = min(ways.x, ways.y) - CLEAR_OF_LINE;
  let shows = clamp(room / (1.0 + BLURRED), 0.0, SQUEEZED * drawn.rim) * saturate(below / drawn.rim);
  var rim = vec4(0.0);
  for (var i = 0; i < RIM_LOOKS; i++) {
    let along = 1.0 + BLURRED * ((f32(i) + 0.5) / f32(RIM_LOOKS) * 2.0 - 1.0);
    rim += seen_near(on_line - drawn.down * (CLEAR_OF_LINE + shows * along)) / f32(RIM_LOOKS);
  }
  let kept = drawn.shown * (1.0 - smoothstep(0.0, drawn.rim, below)) * smoothstep(0.0, drawn.rim, room);
  let under = mix(water, rim, kept);
  return on_screen(mix(air, under, saturate(below + 0.5)), pixel);
}

// Colors on screen for what's `seen` at a pixel.
fn on_screen(seen: vec4<f32>, pixel: vec2<f32>) -> vec4<f32> {
  let light = seen.rgb;
  let bright = log2(max(dot(light, LUMINANCE) / drawn.exposure, 1e-9));
  // Not in the sky: the stars are shown as they are in their picture.
  let faded = seen.a * FADED * (1.0 - smoothstep(COLORLESS, COLORFUL, bright));
  let color = tone_map(mix(light, dot(light, RODS) * NIGHT_TINT, faded));
  // Half a display step of noise keeps smooth gradients from banding.
  let noise = fract(52.9829189 * fract(dot(pixel, vec2(0.06711056, 0.00583715)))) - 0.5;
  let display = pow(color, vec3(1.0 / 2.2)) + noise / 255.0;
  return vec4(pow(max(display, vec3(0.0)), vec3(2.2)), 1.0);
}
