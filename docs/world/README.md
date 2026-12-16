# World (`src/world/`)

Builds the planetary environment: procedural terrain with dynamic LOD,
hydrosphere, global lighting, and the surrounding space skybox.

## Submodules

| File | Key Types | Doc Page | Summary |
|---|---|---|---|
| `src/world/planet.rs` | `Planet`, `QuadNode`, `TerrainSampler`, `LeafCache` | [Planet Terrain LOD](planet.md) | 20-root geodesic triangle quadtree terrain (`R = 1000 m`), hydrosphere, sun & ambient lights, LRU cache, and `rescue_underground` |
| `src/world/backdrop.rs` | `Backdrop` | [Backdrop (Skybox)](backdrop.md) | Milky Way cube-map skybox rendered at infinite depth and reused as the PBR environment map |

## World Scene Hierarchy

`Planet::new` returns a static `"planet"` `Group` alongside the `Planet`
controller; `Planet::preload` and `Planet::update` stream active terrain leaf
patches (`"planet_q_{key:x}"`) directly as root nodes in `Scene`:

```mermaid
flowchart TD
    Scene["Scene Root"]
    Scene --> PlanetGrp["Group: 'planet'"]
    Scene --> Leaf0["Group: 'planet_q_...' (Active LOD Leaves)"]
    Scene --> LeafN["Group: 'planet_q_...' (each = Mesh + fixed Body + trimesh Collider)"]

    PlanetGrp --> Skybox["'skybox' (Backdrop cubemap, scale 10000)"]
    PlanetGrp --> Sun["'sun' (Sun light)"]
    PlanetGrp --> Ambient["'ambient' (Ambient light)"]
    PlanetGrp --> Hydro["'hydrosphere' (IcoSphere subdiv 4, R = 1000)"]
```
