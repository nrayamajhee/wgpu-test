// Contact shading: how much of its surroundings each pixel sees past what's
// within `RADIUS` of it, from the depth buffer alone. Ground-truth ambient
// occlusion (Jimenez et al., "Practical Real-Time Strategies for Accurate
// Indirect Occlusion", 2016), at half resolution. See docs/rendering.md.
//
// Both passes write the share that's open (r) and the distance along the view
// axis it's for (g), by which `pbr.wgsl` matches it to its own pixels.

struct View {
  size: vec4<f32>, // xy: canvas, zw: this map (pixels)
  lens: vec4<f32>, // xy: half the view's size at distance 1, z: near plane (m), w: reach (m)
};

@group(0) @binding(0) var<uniform> view: View;
@group(0) @binding(1) var depth: texture_depth_2d;
@group(0) @binding(2) var open_in: texture_2d<f32>;
@group(0) @binding(3) var open_out: texture_storage_2d<rgba16float, write>;

const PI: f32 = 3.14159265;
// How far (m) things shade each other.
const RADIUS: f32 = 2.0;
// Share of that over which the shade stays whole.
const WHOLE: f32 = 0.4;
// Widest the radius gets on screen, in canvas heights.
const WIDEST: f32 = 0.2;
const SLICES: u32 = 2u;
const STEPS: u32 = 5u;

// Distance along the view axis; far beyond reach where nothing was drawn.
fn distance_at(pixel: vec2<i32>) -> f32 {
  let z = textureLoad(depth, clamp(pixel, vec2(0), vec2<i32>(view.size.xy) - 1), 0);
  return view.lens.z / max(z, 1e-6);
}

// Where a pixel `d` away is, with x right, y up and the camera looking along −z.
fn place(pixel: vec2<i32>, d: f32) -> vec3<f32> {
  let at = (vec2<f32>(pixel) + 0.5) / view.size.xy * 2.0 - 1.0;
  return vec3(at.x * view.lens.x, -at.y * view.lens.y, -1.0) * d;
}

fn place_at(pixel: vec2<i32>) -> vec3<f32> {
  return place(pixel, distance_at(pixel));
}

// The smaller step to a neighbour: the other may be past an edge.
fn step_along(pixel: vec2<i32>, p: vec3<f32>, along: vec2<i32>) -> vec3<f32> {
  let next = place_at(pixel + along) - p;
  let last = p - place_at(pixel - along);
  return select(last, next, abs(next.z) < abs(last.z));
}

// Cosine-weighted share of a slice that's open up to the horizon `h`.
fn arc(h: f32, gamma: f32) -> f32 {
  return 0.25 * (cos(gamma) + 2.0 * h * sin(gamma) - cos(2.0 * h - gamma));
}

@compute @workgroup_size(8, 8)
fn occlusion(@builtin(global_invocation_id) id: vec3<u32>) {
  if any(vec2<f32>(id.xy) >= view.size.zw) { return; }
  let pixel = vec2<i32>(id.xy) * 2;
  let d = distance_at(pixel);
  let pixels = RADIUS / (d * view.lens.y) * view.size.y * 0.5;
  if d > view.lens.w || pixels < 2.0 {
    textureStore(open_out, id.xy, vec4(1.0, min(d, 6e4), 0.0, 0.0));
    return;
  }
  let p = place(pixel, d);
  let n = normalize(cross(step_along(pixel, p, vec2(0, 1)), step_along(pixel, p, vec2(1, 0))));
  let v = normalize(-p);
  let reach = min(pixels, WIDEST * view.size.y);

  // Turned and shifted over 4 × 4 pixels, which `smooth_out` averages.
  let turned = f32((((id.x + id.y) & 3u) << 2u) + (id.x & 3u)) / 16.0;
  let shifted = f32((id.y - id.x) & 3u) / 4.0 + 0.125;
  var open = 0.0;
  for (var s = 0u; s < SLICES; s++) {
    let phi = (f32(s) + turned) * PI / f32(SLICES);
    let across = vec2(cos(phi), sin(phi));
    let direction = vec3(across.x, -across.y, 0.0);
    // The normal, flattened into the slice that `direction` and `v` span.
    let sideways = direction - dot(direction, v) * v;
    let axis = normalize(cross(sideways, v));
    let flat_n = n - axis * dot(n, axis);
    let flat_length = max(length(flat_n), 1e-4);
    let gamma = sign(dot(sideways, flat_n)) * acos(clamp(dot(flat_n, v) / flat_length, -1.0, 1.0));
    // The horizons start at the surface's own.
    let own = vec2(cos(gamma + PI * 0.5), cos(gamma - PI * 0.5));
    var horizon = own;
    for (var k = 0u; k < STEPS; k++) {
      let t = (f32(k) + shifted) / f32(STEPS);
      let offset = vec2<i32>(round(across * max(t * t * reach, f32(k) + 1.5)));
      let to = array(place_at(pixel + offset) - p, place_at(pixel - offset) - p);
      for (var side = 0u; side < 2u; side++) {
        let away = length(to[side]);
        let near = 1.0 - smoothstep(WHOLE * RADIUS, RADIUS, away);
        horizon[side] = max(horizon[side], mix(own[side], dot(to[side], v) / max(away, 1e-4), near));
      }
    }
    open += flat_length * (arc(-acos(clamp(horizon.y, -1.0, 1.0)), gamma) + arc(acos(clamp(horizon.x, -1.0, 1.0)), gamma));
  }
  open = saturate(open / f32(SLICES));
  open = mix(open, 1.0, smoothstep(0.6, 1.0, d / view.lens.w));
  textureStore(open_out, id.xy, vec4(open, d, 0.0, 0.0));
}

// Averages the neighbours on the same surface.
@compute @workgroup_size(8, 8)
fn smooth_out(@builtin(global_invocation_id) id: vec3<u32>) {
  let last = vec2<i32>(view.size.zw) - 1;
  let at = vec2<i32>(id.xy);
  if any(at > last) { return; }
  let here = textureLoad(open_in, at, 0).rg;
  if here.g > view.lens.w {
    textureStore(open_out, id.xy, vec4(here, 0.0, 0.0));
    return;
  }
  // How fast the distance changes across the surface itself.
  let x = vec2(textureLoad(open_in, max(at - vec2(1, 0), vec2(0)), 0).g, textureLoad(open_in, min(at + vec2(1, 0), last), 0).g);
  let y = vec2(textureLoad(open_in, max(at - vec2(0, 1), vec2(0)), 0).g, textureLoad(open_in, min(at + vec2(0, 1), last), 0).g);
  let slope = vec2(min(abs(x.x - here.g), abs(x.y - here.g)), min(abs(y.x - here.g), abs(y.y - here.g)));
  var total = vec2(0.0);
  for (var i = -2; i <= 2; i++) {
    for (var j = -2; j <= 2; j++) {
      let there = textureLoad(open_in, clamp(at + vec2(i, j), vec2(0), last), 0).rg;
      // The outermost count half: together they cover the 4 × 4 pattern.
      let share = select(1.0, 0.5, abs(i) == 2) * select(1.0, 0.5, abs(j) == 2);
      let allowed = 0.01 * here.g + 1.5 * dot(slope, vec2(f32(abs(i)), f32(abs(j))));
      total += share * saturate(2.0 - abs(there.g - here.g) / allowed) * vec2(there.r, 1.0);
    }
  }
  textureStore(open_out, id.xy, vec4(total.x / total.y, here.g, 0.0, 0.0));
}
