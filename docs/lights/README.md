# Lights (`src/lights/`)

Defines scene light sources attached to nodes via `Group::with_light`. Every
frame, `Renderer::render` calls `Scene::lights()`, transforms each light by its
node's world transform, and packs them into the PBR `Frame` uniform block
(bind group 0).

## Submodules

| File | Type | Placement from Node | Shader Limit |
|---|---|---|---|
| `src/lights/ambient.rs` | `Ambient` | None — all ambients in the scene are summed | Unlimited |
| `src/lights/sun.rs` | `Sun` | Direction vector rotated by the node's world rotation | `MAX_SUNS = 4` |
| `src/lights/point.rs` | `PointLight` | Position taken from the node's world translation; glTF inverse-square falloff windowed to `range` | `MAX_POINT_LIGHTS = 8` |
| `src/lights/mod.rs` | `Light` | Enum wrapper (`Ambient`, `Sun`, `Point`) with `From` impls and uniform limit constants | — |

Lights exceeding `MAX_SUNS` or `MAX_POINT_LIGHTS` are ignored (both constants
must match `src/renderer/pbr.wgsl`).

## Default Planet Lighting

`Planet::new` (`src/world/planet.rs`) attaches two lights under the `"planet"`
group:
- **`"sun"`**: `Sun::new(vector![-0.4, -1.0, -0.6], Color::rgb(1.0, 0.95, 0.85), 3.0)`
- **`"ambient"`**: `Ambient::new(Color::rgb(0.6, 0.7, 1.0), 0.05)`
