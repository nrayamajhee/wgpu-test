// The shuttle's predicted path: lines a few pixels wide that keep their width
// at any distance, round markers on them (highest, lowest, impact), and arrows
// along them. All are drawn from storage, six vertices (two triangles) to a
// segment, marker or piece of an arrow's outline,
// in eye-relative positions; depth tested so the planet hides what's behind it.

// Only the leading view-projection of the PBR `Frame` block is read.
struct Frame {
  view_proj: mat4x4<f32>,
};

struct Uniform {
  // xy: canvas size (px), z: line width (px), w: how far (m) lines fade out.
  screen: vec4<f32>,
};

// A segment's ends (eye-relative; w unused) and color.
struct Segment {
  a: vec4<f32>,
  b: vec4<f32>,
  color: vec4<f32>,
};

// A marker: where (eye-relative; w: size in px) and its color.
struct Mark {
  at: vec4<f32>,
  color: vec4<f32>,
};

// An arrow: where the middle of its cone's foot is (eye-relative; w: radius in m),
// the way it points, and its color.
struct Arrow {
  at: vec4<f32>,
  along: vec4<f32>,
  color: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(0) var<uniform> line: Uniform;
@group(1) @binding(1) var<storage, read> segments: array<Segment>;
@group(1) @binding(2) var<storage, read> marks: array<Mark>;
@group(1) @binding(3) var<storage, read> arrows: array<Arrow>;

struct LineOut {
  @builtin(position) clip: vec4<f32>,
  @location(0) color: vec4<f32>,
  // Across the line or marker, -1..1 each way.
  @location(1) across: vec2<f32>,
};

// Points this near the eye (m, along w) are cut off: behind the camera a
// projected point flips.
const NEAREST: f32 = 0.05;

// Reversed-Z: larger depth is nearer. Lines sit a little nearer than the
// ground they lie on, so the ground doesn't break them up.
const LIFT: f32 = 0.0005;

// The six corners of a quad: (along 0..1, across -1..1).
fn corner(v: u32) -> vec2<f32> {
  var corners = array(vec2(0.0, -1.0), vec2(1.0, -1.0), vec2(1.0, 1.0), vec2(0.0, -1.0), vec2(1.0, 1.0), vec2(0.0, 1.0));
  return corners[v % 6u];
}

@vertex
fn vs_line(@builtin(vertex_index) v: u32) -> LineOut {
  let s = segments[v / 6u];
  return stroke(s.a.xyz, s.b.xyz, s.color, line.screen.z, corner(v));
}

// An arrow is a cone drawn as its outline: the circle at its foot, of so many
// pieces, and the two edges from there to its point. Must match `trajectory.rs`.
const SIDES: u32 = 24u;
const EDGES: u32 = 2u;
// Its length, in radii of its foot.
const LONG: f32 = 3.0;

@vertex
fn vs_arrow(@builtin(vertex_index) v: u32) -> LineOut {
  let arrow = arrows[v / 6u / (SIDES + EDGES)];
  let piece = v / 6u % (SIDES + EDGES);
  let along = arrow.along.xyz;
  let right = normalize(cross(along, select(vec3(0.0, 1.0, 0.0), vec3(1.0, 0.0, 0.0), abs(along.y) > 0.7)));
  let over = cross(right, along);
  let point = arrow.at.xyz + along * arrow.at.w * LONG;
  var turn = f32(piece) * 6.2831853 / f32(SIDES);
  var end = point;
  if (piece < SIDES) {
    let next = f32(piece + 1u) * 6.2831853 / f32(SIDES);
    end = arrow.at.xyz + arrow.at.w * (right * cos(next) + over * sin(next));
  } else {
    // The edges are where the cone's side turns away from the eye: its normal, here
    // `LONG` parts outward and one along, is square to the way to its point. Seen from
    // within its own angle, there are none, only the circle.
    let seen = vec2(dot(point, right), dot(point, over));
    let away = -dot(point, along) / (LONG * max(length(seen), 1e-6));
    if (abs(away) >= 1.0) {
      var none: LineOut;
      none.clip = vec4(0.0, 0.0, -2.0, 1.0);
      return none;
    }
    turn = atan2(seen.y, seen.x) + select(-1.0, 1.0, piece == SIDES) * acos(away);
  }
  let start = arrow.at.xyz + arrow.at.w * (right * cos(turn) + over * sin(turn));
  return stroke(start, end, arrow.color, 0.5 * line.screen.z, corner(v));
}

// Corner `c` of a line from `start` to `end`, `width` pixels wide.
fn stroke(start: vec3<f32>, end: vec3<f32>, color: vec4<f32>, width: f32, c: vec2<f32>) -> LineOut {
  var a = frame.view_proj * vec4(start, 1.0);
  var b = frame.view_proj * vec4(end, 1.0);
  var out: LineOut;
  // Wholly behind the eye: nothing.
  if (a.w < NEAREST && b.w < NEAREST) {
    out.clip = vec4(0.0, 0.0, -2.0, 1.0);
    return out;
  }
  // Partly: cut at the near limit.
  if (a.w < NEAREST) {
    a = mix(a, b, (NEAREST - a.w) / (b.w - a.w));
  } else if (b.w < NEAREST) {
    b = mix(b, a, (NEAREST - b.w) / (a.w - b.w));
  }
  let size = line.screen.xy;
  let dir = normalize(((b.xy / b.w) - (a.xy / a.w)) * size + vec2(1e-6, 0.0));
  let normal = vec2(-dir.y, dir.x);
  var clip = mix(a, b, c.x);
  // Out by half the width, in pixels, whatever the distance.
  clip = vec4(clip.xy + normal * c.y * width / size * clip.w, clip.z * (1.0 + LIFT), clip.w);
  out.clip = clip;
  // Fading with distance.
  let far = length(mix(start, end, c.x));
  out.color = vec4(color.rgb, color.a * clamp(1.5 - far / line.screen.w, 0.25, 1.0));
  out.across = vec2(0.0, c.y);
  return out;
}

@vertex
fn vs_mark(@builtin(vertex_index) v: u32) -> LineOut {
  let m = marks[v / 6u];
  let clip = frame.view_proj * vec4(m.at.xyz, 1.0);
  var out: LineOut;
  if (clip.w < NEAREST) {
    out.clip = vec4(0.0, 0.0, -2.0, 1.0);
    return out;
  }
  let c = vec2(corner(v).x * 2.0 - 1.0, corner(v).y);
  let at = clip.xy + c * m.at.w / line.screen.xy * clip.w;
  out.clip = vec4(at, clip.z * (1.0 + 4.0 * LIFT), clip.w);
  out.color = m.color;
  out.across = c;
  return out;
}

@fragment
fn fs_line(in: LineOut) -> @location(0) vec4<f32> {
  // Soft edges.
  let edge = 1.0 - smoothstep(0.6, 1.0, abs(in.across.y));
  return vec4(in.color.rgb, in.color.a * edge);
}

@fragment
fn fs_mark(in: LineOut) -> @location(0) vec4<f32> {
  // A ring with a dark rim, so it shows on bright ground and sky alike.
  let r = length(in.across);
  if (r > 1.0) {
    discard;
  }
  let rim = smoothstep(0.65, 0.8, r);
  return vec4(mix(in.color.rgb, vec3(0.05), rim), in.color.a * (1.0 - smoothstep(0.9, 1.0, r)));
}
