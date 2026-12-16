# Backdrop (`src/world/backdrop.rs`)

`Backdrop` builds the `"skybox"` scene group surrounding the planet.

## Construction

- **Geometry:** `IcoSphere::subdivide(3)` scaled uniformly by `10000.0`.
- **Material:** `Material::cubemap` loaded from six face textures under
  `img/milkyway/` in WebGPU cube-layer order:
  1. `posx.jpg` (`+X`)
  2. `negx.jpg` (`-X`)
  3. `posy.jpg` (`+Y`)
  4. `negy.jpg` (`-Y`)
  5. `posz.jpg` (`+Z`)
  6. `negz.jpg` (`-Z`)

## Dual Role in Rendering

1. **Background sky:** Drawn by the cube map pipeline
   (`src/renderer/shader_cube.wgsl`) with translation stripped from the view
   matrix (`Viewport::view_cube`) and clip depth forced to `1.0` (`position.xyww`),
   so the Milky Way sits at infinity behind all geometry.
2. **PBR environment map:** `Renderer::render` adopts the skybox's 6-layer
   mipped cube texture into PBR bind group 0, providing indirect specular
   reflections (sampled at `roughness * max_mip`) and diffuse ambient irradiance
   (smallest mip) for every PBR mesh in the scene.

For shader-level details, see [Cube Map (Skybox) Shader](../renderer/cubemap-shader.md).
