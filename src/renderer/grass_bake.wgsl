// Bakes grass's textures once, at startup: colour (linear, a multiplier of the
// ground's colour) and tangent-space normals of one blade, `u` across it and `v`
// from its foot to its tip. Each mip level is worked out from the blade itself,
// averaging many samples a texel, rather than from the level above. Follows `noise.wgsl`.
// See src/renderer/grass.rs.

@group(0) @binding(0) var albedo_out: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(1) var normal_out: texture_storage_2d<rgba8unorm, write>;

// Must match GRASS_TEXTURE_SIZE in src/renderer/grass.rs.
const SIZE: f32 = 256.0;

struct Texel {
  albedo: vec3<f32>,
  normal: vec3<f32>, // tangent space, unit
};

// The blade's colour and normal at `uv`. Lighter along the midrib, fine veins,
// a paler foot and a drier tip, streaks along its length.
fn blade(uv: vec2<f32>) -> Texel {
  let across = uv.x * 2.0 - 1.0;
  let streaks = gradient_noise_d(vec3(uv.x * 22.0, uv.y * 1.5, 0.0), 0u).x;
  let veins = cos(uv.x * 6.2831853 * 7.0);
  let midrib = 1.0 - smoothstep(0.0, 0.12, abs(across));
  var color = vec3(0.78, 0.86, 0.66);
  color *= 1.0 + 0.10 * midrib - 0.05 * veins * veins + 0.18 * streaks;
  // Pale at the foot, out of the light; dry towards the tip.
  color = mix(vec3(0.82, 0.80, 0.52), color, smoothstep(0.0, 0.25, uv.y));
  color = mix(color, vec3(0.95, 0.88, 0.55), smoothstep(0.75, 1.0, uv.y) * 0.55);
  // Folded along the midrib, ridged along the veins.
  let n = vec3(-across * 0.45 + 0.06 * sin(uv.x * 6.2831853 * 7.0), 0.0, 1.0);
  return Texel(saturate(color), normalize(n));
}

@compute @workgroup_size(8, 8)
fn bake(@builtin(global_invocation_id) id: vec3<u32>) {
  let size = textureDimensions(albedo_out);
  if any(id.xy >= size) {
    return;
  }
  let level = log2(SIZE / f32(size.x));
  // Enough samples to see all a texel covers.
  let n = u32(min(4.0 * exp2(level), 24.0));
  var albedo = vec3(0.0);
  var normal = vec3(0.0);
  for (var j = 0u; j < n; j++) {
    for (var i = 0u; i < n; i++) {
      let uv = (vec2<f32>(id.xy) + (vec2(f32(i), f32(j)) + 0.5) / f32(n)) / vec2<f32>(size);
      // Textures have v down: the blade's foot is at the bottom.
      let t = blade(vec2(uv.x, 1.0 - uv.y));
      albedo += t.albedo;
      normal += t.normal;
    }
  }
  let normal_unit = normalize(normal);
  textureStore(albedo_out, id.xy, vec4(albedo / f32(n * n), 1.0));
  textureStore(normal_out, id.xy, vec4(normal_unit * 0.5 + 0.5, 1.0));
}
