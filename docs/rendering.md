# Rendering & Shaders

WebGPU rendering lives under `src/renderer/`, paired with scene lights in
`src/lights/` and the Milky Way skybox in `src/world/backdrop.rs`.

---

## Pipelines & Render Pass (`src/renderer/mod.rs`)

`Renderer` builds five render pipelines sharing a `Depth24plusStencil8` depth
buffer and an `-srgb` swap-chain view:

| Pipeline | Shader | Used For | Culling | Depth | Blending |
|---|---|---|---|---|---|
| `pipeline_pbr` | `pbr.wgsl` | Opaque PBR meshes (terrain, player, shuttle) | Back | `Less`, writes | None |
| `pipeline_pbr_double_sided` | `pbr.wgsl` | Opaque double-sided PBR meshes | None | `Less`, writes | None |
| `pipeline_pbr_transparent` | `pbr.wgsl` | Translucent PBR meshes (planet ocean water) | None | `Less`, no writes | `SrcAlpha` / `OneMinusSrcAlpha` |
| `pipeline_cubemap` | `shader_cube.wgsl` | Milky Way skybox (`Backdrop`) | Front | `LessEqual`, no writes | None |
| `Mipmapper` | `mipmap.wgsl` | Internal GPU mip chain generation | None | None | None |

```mermaid
flowchart LR
    Scene["Scene.meshes() and Scene.lights()"] --> Renderer["Renderer.render()"]
    Viewport["Viewport<br/>view-proj + view_cube + eye"] --> Renderer
    Renderer --> Pass1["Pass Order 1: Opaque + Skybox<br/>(depth writes on for PBR)"]
    Renderer --> Pass2["Pass Order 2: Transparent PBR<br/>(alpha blend, no depth writes)"]
    Pass1 --> Out["-srgb Canvas View<br/>(GPU gamma-encodes linear output)"]
    Pass2 --> Out
```

- **Draw Ordering:** `Renderer::render` executes a single render pass, drawing
  all opaque meshes and the skybox first, then alpha-blended transparent meshes
  (such as the water quadtree) on top.
- **Color Pipeline:** Color textures (base color, emissive, skybox) are uploaded
  as `rgba8unorm-srgb` (sampled as linear); data maps (normal,
  metallic-roughness, occlusion) are `rgba8unorm`. All Rust `Color` values and
  PBR math are linear HDR, tone-mapped with ACES Narkowicz filmic tone mapping
  and gamma-encoded automatically by the `-srgb` canvas view.

---

## PBR Shader (`src/renderer/pbr.wgsl`)

Implements glTF 2.0 metallic-roughness PBR with Cook-Torrance direct lighting
and split-sum cubemap image-based lighting (IBL).

### Material Inputs & Vertex Layout

| Input | Texture & Factor | Channels | Space | Default (1×1) |
|---|---|---|---|---|
| Base color | `base_color_texture × base_color × vertex_color` | RGBA | sRGB | White |
| Normal | `normal_texture`, XY scaled by `normal_scale` | RGB (tangent) | Linear | Flat `(128, 128, 255)` |
| Roughness | `metallic_roughness_texture.g × roughness × surface.x` (clamped `≥ 0.04`) | G | Linear | White |
| Metallic | `metallic_roughness_texture.b × metallic × surface.y` | B | Linear | White |
| Occlusion | `occlusion_texture`, mixed by `occlusion_strength` | R | Linear | White |
| Emissive | `emissive_texture × emissive.rgb` (`emissive.w = triplanar_scale`) | RGB | sRGB | White (black factor) |

Every PBR mesh binds six full-length vertex buffers (`0: position`, `1: normal`,
`2: tangent` with `w = bitangent sign`, `3: uv`, `4: color`, `5: surface` for
per-vertex `[roughness, metallic]`) and two bind groups:

- **Group 0 (per-frame, owned by `Renderer`):** `Frame` uniform (`496` bytes:
  `view_proj`, `camera_position`, `ambient`, counts & `max_mip`, up to 4 suns
  and 8 point lights), `env_sampler`, and `environment` (`texture_cube`).
- **Group 1 (per-mesh, owned by `Mesh`):** `Object` uniform (`112` bytes:
  uniform-scale `model` matrix, `base_color`, `[metallic, roughness,
  normal_scale, occlusion_strength]`, `[emissive.rgb, triplanar_scale]`),
  `tex_sampler`, and the five material textures.

### Fragment Shading Stages

1. **Up-front sampling & Triplanar branch:** `occlusion_texture` and
   `emissive_texture` are sampled up front in uniform control flow. When
   `triplanar_scale > 0.0` (used by both planet Terrain and Water; see
   [World Builder & Procedural Terrain](world-builder.md)),
   `base_color_texture`, `metallic_roughness_texture`, and `normal_texture` are
   sampled across three orthogonal local planes (`p.zy`, `p.xz`, `p.xy`) blended
   by `|local_normal|⁴` with **Whiteout triplanar normal blending**—eliminating
   UV seams across all 20 icosahedron faces.
2. **Standard UV smooth normal & TBN (`triplanar_scale == 0`):** Interpolated
   `in.normal` is flipped when `!front_facing`, and Gram-Schmidt
   orthogonalization builds a TBN basis whenever a non-zero tangent is present.
3. **Direct lighting (Cook-Torrance):** Loops over active `Sun` and `PointLight`
   entries using **GGX** (`D`), **Smith–Schlick-GGX** (`G`), and **Schlick
   Fresnel** (`F`) with `F0 = mix(0.04, albedo, metallic)`. Point lights use
   glTF `KHR_lights_punctual` inverse-square falloff windowed to zero at `range`.
4. **Indirect lighting (IBL):** Multiplied by `occlusion`:
   - *Diffuse:* `frame.ambient` plus the environment cube's smallest mip sampled
     along `n`.
   - *Specular:* Environment cube sampled along `reflect(-v, n)` at mip
     `roughness × max_mip`, weighted by Karis's analytic split-sum BRDF fit (no
     LUT texture needed).
5. **Output:** Adds `emissive`, applies ACES tone mapping, and outputs
   `vec4(tone_map(color), base.a)`.

> **Current approximations:** Environment reflections use the box-filtered mip
> chain rather than a GGX prefiltered cube; shadows are not yet implemented;
> glTF `alphaMode` is not parsed (alpha blending is driven by `Material::with_alpha`).

---

## Cube Map Skybox & IBL (`shader_cube.wgsl`, `world/backdrop.rs`)

`Backdrop` creates an `IcoSphere::subdivide(3)` scaled by `10,000` using six
Milky Way face images (`img/milkyway/{posx,negx,posy,negy,posz,negz}.jpg`)
uploaded into a 6-layer mipped `rgba8unorm-srgb` cube texture:

- **Infinite depth:** `Viewport::view_cube()` strips camera translation so the
  skybox stays centered on the eye; the vertex shader outputs `position.xyww`
  pinning every sky fragment to clip depth `1.0`, rendered with `LessEqual` and
  no depth writes.
- **Seam-free sampling:** The fragment shader samples the cube map at explicit
  mip `0` (`textureSampleLevel`) to prevent face-boundary derivative artifacts.
- **PBR Environment Adoption:** `Renderer::render` adopts the first cube map
  mesh's texture into PBR bind group 0, powering specular reflections and
  ambient irradiance for every PBR surface in the scene (falling back to a
  1×1 black cube before load).

---

## Lights, Meshes, Textures & Orbit Camera

### Lights (`src/lights/`)

Attached to scene nodes via `Group::with_light` and gathered each frame into
the PBR `Frame` uniform block:

| Type | Transform Behavior | Limit |
|---|---|---|
| `Ambient` | Summed across all ambient nodes | Unlimited |
| `Sun` | Direction rotated by node world rotation | `MAX_SUNS = 4` |
| `PointLight` | Position from node world translation; windowed `range` falloff | `MAX_POINT_LIGHTS = 8` |

`Planet::new_environment` attaches the default warm `Sun` (`[-0.4, -1.0, -0.6]`,
intensity `3.0`) and cool `Ambient` (`[0.6, 0.7, 1.0]`, intensity `0.05`) under
the `"planet"` group.

### Meshes, Texture Cache & glTF (`mesh.rs`, `textures.rs`, `gltf.rs`)

- **`Mesh::new` vs. `Mesh::new_solid`:** `Mesh::new` handles async URL/glTF and
  cubemap uploads; `Mesh::new_solid` synchronously builds GPU vertex/index/bind
  groups for runtime-streamed quadtree leaves and preview spheres, supporting
  synchronous `TextureSource::Rgba` procedural maps alongside 1×1 fallbacks.
- **`TextureCache` & `Mipmapper`:** Deduplicates GPU textures by source
  (`Url`, embedded `Bytes`, or pointer-keyed `Rgba`) and color space, generates
  full GPU mip chains (`mipmap.wgsl`), and shares one trilinear 8× anisotropic
  repeating sampler.
- **glTF (`Geometry::from_gltf`):** Parses `.glb`/`.gltf` binaries into
  `(Geometry, Material, Similarity3)` primitives with smooth normals and
  tangents (used to load Space Shuttle Discovery `OV-103`).

### Orbit Camera (`src/renderer/viewport.rs`)

`Viewport` is a perspective orbit camera (`FOV = 72°`, `NEAR = 0.1`,
`FAR = 100,000`) with view-projection `proj * view * target⁻¹`:

- **Minimal-twist parallel transport (`Viewport::follow`):** Aligns the orbit
  frame's `+Y` up axis with the target's local planetary radial up without
  inheriting character yaw, preventing camera spin when turning or crossing the
  poles.
- **Terrain collision avoidance (`Viewport::resolve_collision`):** Sweeps a
  `0.45 m` radius sphere (`Scene::cast_sphere`) from `0.4 m` above the target
  toward the desired eye position (excluding the active body), pulling the
  camera inward down to `collision_min_distance` (`1.5 m` on foot / `10.0 m`
  in the shuttle) whenever terrain blocks the view.
