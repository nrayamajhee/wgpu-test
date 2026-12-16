# Renderer (`src/renderer/`)

Owns the WebGPU canvas, device, render pipelines, GPU resource caches, glTF
importer, and orbit camera.

## Submodules

| File | Key Types | Responsibility |
|---|---|---|
| `src/renderer/mod.rs` | `Renderer` | WebGPU initialization, swap-chain / depth targets (`Depth24plusStencil8`), PBR & cubemap render pipelines, per-frame uniform gathering, and draw dispatch |
| `src/renderer/geometry.rs` | `Geometry` | CPU-side indexed triangle mesh (`vertices`, `normals`, `tangents`, `indices`), `genmesh` conversion, `cuboid`/`plane`/`capsule` primitives, area-weighted smooth normals, and MikkTSpace-style tangents |
| `src/renderer/mesh.rs` | `Mesh` | GPU vertex/index/uniform buffers and bind group 1; `Mesh::new` (async textured/cubemap upload) and `Mesh::new_solid` (synchronous upload for runtime-streamed terrain LOD leaves) |
| `src/renderer/material.rs` | `Material`, `MaterialType`, `TextureSource`, `Color` | Linear RGB colors and glTF 2.0 metallic-roughness or cubemap material descriptors |
| `src/renderer/textures.rs` | `TextureCache`, `Mipmapper` | URL / embedded-byte texture deduplication, 1×1 fallback textures, and GPU mipmap generation (`mipmap.wgsl`) |
| `src/renderer/gltf.rs` | `Geometry::from_gltf` | Parses `.glb` / `.gltf` binaries into `(Geometry, Material, Similarity3)` primitives (used for the Space Shuttle) |
| `src/renderer/viewport.rs` | `Viewport` | Collision-aware perspective orbit camera (`FOV = 72°`, `NEAR = 0.1`, `FAR = 100000`) |

## Render Pass Data Flow

```mermaid
flowchart LR
    Scene["Scene::meshes() & Scene::lights()"] --> Renderer["Renderer::render()"]
    Viewport["Viewport\nview-proj + eye pos"] --> Renderer
    Renderer --> FrameBG["Bind Group 0 (Per-Frame)\nFrame uniforms + env sampler + skybox cube"]
    FrameBG --> PBR["PBR Pipeline (pbr.wgsl)\nback-face culled & double-sided"]
    FrameBG --> Cube["Cubemap Pipeline (shader_cube.wgsl)\nfront-face culled, depth 1"]
    Mesh["Mesh Bind Group 1\nmodel matrix + 5 PBR maps"] --> PBR
```

## Orbit Camera (`Viewport`)

`Viewport` tracks an active world-space target (`target: Isometry3<f32>`) with
final matrix `proj * view * target⁻¹`:

- **Minimal-twist parallel transport (`Viewport::follow`):** aligns the orbit
  frame's `+Y` up axis with the target's local planetary radial up without
  inheriting character yaw, so turning on foot or flying over the poles never
  spins the camera.
- **Terrain collision avoidance (`Viewport::resolve_collision`):** sweeps a
  sphere (`COLLISION_RADIUS = 0.45 m`) via `Scene::cast_sphere` from slightly
  above the target (`COLLISION_ORIGIN_UP = 0.4 m`) toward the desired eye
  position, pulling the camera forward down to `collision_min_distance` when
  terrain blocks the view.

## Shader Documentation

- [Shaders Overview](shaders.md)
- [PBR Shader](pbr-shader.md)
- [Cube Map (Skybox) Shader](cubemap-shader.md)
