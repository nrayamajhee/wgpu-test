# Scene (`src/scene/`)

`Scene` (`src/scene/mod.rs`) combines a hierarchical node graph with a
**Rapier3D** physics world, while `Group` (`src/scene/group.rs`) provides a
detached builder API for assembling and moving subtrees cleanly.

## Architecture: ID-Keyed Side Tables

Rather than packing optional components into a heavyweight node struct, `Scene`
stores topology (`nodes: HashMap<String, SceneNode>`) separately from component
tables keyed by unique string node IDs:

```mermaid
flowchart LR
    ID["Node ID (String)"] --> Nodes["nodes: SceneNode\n(parent + children)"]
    ID --> Transforms["transforms: Similarity3&lt;f32&gt;\n(local transform)"]
    ID --> Meshes["meshes: Mesh\n(WebGPU buffers)"]
    ID --> Lights["lights: Light\n(Ambient / Sun / Point)"]
    ID --> RHandles["r_handles -> RigidBodySet"]
    ID --> CHandles["c_handles -> ColliderSet"]
```

## Detached Subtrees with `Group`

Every content builder (`Planet`, `Backdrop`, `Player`, `Shuttle`) constructs a
`Group` tree up front using fluent builders (`with_transform`, `with_scale`,
`with_mesh`, `with_body`, `with_collider`, `with_light`, `with_child`) and hands
it to `Scene`:

- **`Scene::add_group` / `add_group_to`**: recursively registers nodes,
  attaches colliders to their parent rigid body when present, and derives local
  transforms from world-space rigid bodies.
- **`Scene::take_group`**: atomically removes a node and its entire subtree
  from all tables and Rapier sets, refreshes `QueryPipeline`, and returns the
  detached `Group` intact (preserving GPU buffers and physics objects for later
  re-insertion). Used by:
  - [`Planet`](../world/planet.md)'s LRU `LeafCache` during quadtree splits/merges.
  - [`Player`](../game/README.md) when stashing the on-foot capsule while piloting the shuttle.

## Physics Stepping & Spatial Queries

- **`Scene::physics()`**: advances Rapier3D with **zero global gravity**
  (`vector![0., 0., 0.]`) because planetary gravity is radial toward
  `Planet::CENTER` and applied per dynamic body in `game::Player`. Immediately
  updates `QueryPipeline` afterwards.
- **`Scene::sync_transforms()`**: copies rigid body poses back into `transforms`
  in parent-before-child depth order so nested hierarchies stay consistent.
- **Queries & contact checks**:
  - `Scene::has_contact(key)` — narrow-phase active contact check used for
    ground/jump detection.
  - `Scene::cast_ray(...)` — raycast with optional excluded collider.
  - `Scene::cast_sphere(...)` — ball shape-cast used by `Viewport::resolve_collision`
    to keep the camera clear of terrain.
