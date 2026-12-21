// Bakes grass's textures once, at startup: colour (linear, a multiplier of the
// ground's colour) and tangent-space normals, each with two layers:
//   0. One blade, `u` across it and `v` from its foot to its tip.
//   1. A card of many blades, for grass far off: alpha is where they are.
// Each mip level is worked out from the shapes themselves, averaging many
// samples a texel, rather than from the level above. Follows `noise.wgsl`.
// See src/renderer/grass.rs.

@group(0) @binding(0) var albedo_out: texture_storage_2d_array<rgba8unorm, write>;
@group(0) @binding(1) var normal_out: texture_storage_2d_array<rgba8unorm, write>;

// Must match GRASS_TEXTURE_SIZE in src/renderer/grass.rs.
const SIZE: f32 = 256.0;
const CARD_BLADES: u32 = 18u;

struct Texel {
  albedo: vec4<f32>,
  normal: vec3<f32>, // tangent space, unit
};

fn random(n: u32, k: u32) -> f32 {
  return f32(pcg3d(vec3(n, k, 0x68e31da4u)).x >> 8u) / 16777216.0;
}

// The blade's colour and normal at `uv`. Lighter along the midrib, fine veins,
// a paler foot and a drier tip, streaks along its length.
fn blade(uv: vec2<f32>, seed: u32) -> Texel {
  let across = uv.x * 2.0 - 1.0;
  let streaks = gradient_noise_d(vec3(uv.x * 22.0, uv.y * 1.5, f32(seed)), seed).x;
  let veins = cos(uv.x * 6.2831853 * 7.0);
  let midrib = 1.0 - smoothstep(0.0, 0.12, abs(across));
  var color = vec3(0.78, 0.86, 0.66);
  color *= 1.0 + 0.10 * midrib - 0.05 * veins * veins + 0.18 * streaks;
  // Pale at the foot, out of the light; dry towards the tip.
  color = mix(vec3(0.82, 0.80, 0.52), color, smoothstep(0.0, 0.25, uv.y));
  color = mix(color, vec3(0.95, 0.88, 0.55), smoothstep(0.75, 1.0, uv.y) * 0.55);
  // Folded along the midrib, ridged along the veins.
  let n = vec3(-across * 0.45 + 0.06 * sin(uv.x * 6.2831853 * 7.0), 0.0, 1.0);
  return Texel(vec4(saturate(color), 1.0), normalize(n));
}

// The card at `uv` (`v` up): the frontmost of its blades there, darker
// towards the ground where they shade each other.
fn card(uv: vec2<f32>) -> Texel {
  var out = Texel(vec4(0.62, 0.70, 0.48, 0.0), vec3(0.0, 0.0, 1.0));
  for (var b = 0u; b < CARD_BLADES; b++) {
    let foot = 0.06 + 0.88 * random(b, 1u);
    let tall = 0.5 + 0.48 * random(b, 2u);
    let width = 0.03 + 0.03 * random(b, 3u);
    let lean = (random(b, 4u) - 0.5) * 0.5;
    let t = uv.y / tall;
    if t >= 1.0 {
      continue;
    }
    let middle = foot + lean * t * t;
    let half = 0.5 * width * pow(1.0 - t, 0.7);
    let across = (uv.x - middle) / max(half, 1e-4);
    if abs(across) >= 1.0 {
      continue;
    }
    let one = blade(vec2(across * 0.5 + 0.5, t), b);
    let shade = (0.8 + 0.25 * random(b, 5u)) * (0.5 + 0.5 * smoothstep(0.0, 0.6, uv.y));
    // Leaning blades face a little sideways.
    let n = normalize(one.normal + vec3(-lean * 2.0 * t, 0.0, 0.0));
    out = Texel(vec4(one.albedo.rgb * shade, 1.0), n);
  }
  return out;
}

@compute @workgroup_size(8, 8)
fn bake(@builtin(global_invocation_id) id: vec3<u32>) {
  let size = textureDimensions(albedo_out);
  if any(id.xy >= size) {
    return;
  }
  let layer = id.z;
  let level = log2(SIZE / f32(size.x));
  // Enough samples to see every blade a texel covers.
  let n = u32(min(4.0 * exp2(level), 24.0));
  var albedo = vec4(0.0);
  var normal = vec3(0.0);
  for (var j = 0u; j < n; j++) {
    for (var i = 0u; i < n; i++) {
      let uv = (vec2<f32>(id.xy) + (vec2(f32(i), f32(j)) + 0.5) / f32(n)) / vec2<f32>(size);
      // Textures have v down: the blades' feet are at the bottom.
      let up = vec2(uv.x, 1.0 - uv.y);
      var t: Texel;
      if layer == 0u {
        t = blade(up, 0u);
      } else {
        t = card(up);
      }
      albedo += t.albedo;
      normal += t.normal * t.albedo.a + vec3(0.0, 0.0, 1.0 - t.albedo.a);
    }
  }
  albedo /= f32(n * n);
  // Covered texels shrink as they're averaged, and the far cards would wear
  // thin: lower levels are made fuller.
  albedo.a = saturate(albedo.a * (1.0 + 0.45 * level));
  let normal_unit = normalize(normal);
  textureStore(albedo_out, id.xy, layer, albedo);
  textureStore(normal_out, id.xy, layer, vec4(normal_unit * 0.5 + 0.5, 1.0));
}
