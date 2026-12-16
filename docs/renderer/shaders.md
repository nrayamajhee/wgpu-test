# Shaders

Overview of the render pipelines. Details live in:

- [pbr-shader.md](pbr-shader.md): the default lit shader (glTF PBR).
- [cubemap-shader.md](cubemap-shader.md): the skybox shader.

## Pipelines

| Pipeline | File | Used for | Culling | Depth |
|---|---|---|---|---|
| PBR | `src/renderer/pbr.wgsl` | every mesh except the skybox | back faces (or none when `double_sided`) | `Less`, writes |
| Cube map | `src/renderer/shader_cube.wgsl` | skybox | front faces | `LessEqual`, no writes, drawn at depth 1 |
| Mipmap | `src/renderer/mipmap.wgsl` | internal: generates texture mip levels | none | none |

`Renderer::render` picks the pipeline per mesh from its `MaterialType`
(`Pbr` or `CubeMap`). Both drawing pipelines share one render pass and a
`Depth24plusStencil8` depth buffer.

## Color pipeline

- **Inputs:** color textures (base color, emissive, skybox) are
  `rgba8unorm-srgb`, so sampling returns linear values. Data textures
  (normal, metallic-roughness, occlusion) are `rgba8unorm`. All `Color`
  values in Rust are linear.
- **Lighting:** the PBR shader computes linear HDR radiance, then tone maps
  it with ACES.
- **Output:** the canvas is rendered through an `-srgb` view format, so the
  GPU gamma-encodes on write. Shaders never apply gamma themselves.

## Textures

- **Cache:** `Renderer::texture` caches uploads by source and color space.
  Materials that share a URL or an embedded image (`Rc<[u8]>`) share one GPU
  texture.
- **Mipmaps:** every sampled texture gets a full mip chain, generated on the
  GPU by the mipmap pipeline. The shared sampler is trilinear with 8×
  anisotropy.
- **Defaults:** a missing map binds a cached 1×1 texture: white, or flat
  (128, 128, 255) for normal maps.

## Lights

Lights live on scene nodes (`Group::with_light`) and are gathered every
frame into one uniform block (see `src/lights`):

| Light | Placement | Limit |
|---|---|---|
| `Ambient` | none; all ambients are summed | unlimited |
| `Sun` | direction rotated by the node | 4 |
| `PointLight` | node's world position; glTF range falloff | 8 |

Lights beyond the limits are ignored.

## Current scene

| Mesh | Material |
|---|---|
| Skybox (`Backdrop`) | cube map (`img/milkyway/`); also the environment every PBR surface reflects |
| Planet terrain (`Planet` LOD leaves) | vertex-color lowland/highland albedo (`Mesh::new_solid`), roughness 0.85 |
| Hydrosphere (`Planet`) | deep blue water sphere (`R = 1000`), roughness 0.2, double-sided |
| Space Shuttle (`Shuttle`) | glTF 2.0 metallic-roughness PBR materials (`orbiter_space_shuttle_ov-103_discovery.glb`) |
| Player capsule (`Player`) | solid PBR dielectric (body, head, nose), roughness 0.35 |

Lit by a warm sun (`Sun`) and a faint blue ambient (`Ambient`) attached under
the `"planet"` scene group.
