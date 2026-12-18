# Terrain Generation

The whole planet comes from one function: give it a direction from the planet's
center, and it returns the ground height, color and surface finish there. It has
no stored heightmap and no mesh it depends on. That one property drives the rest
of the design:

- **The preview and the game agree.** Both call the same function, just at
  different resolutions.
- **Patches are independent.** The quadtree can build any patch at any detail
  level without knowing its neighbors (see [Planet LOD](planet-lod.md)).
- **Everything is deterministic.** Saving a world means saving its parameters,
  which are only a few kilobytes.

The land is built from plate tectonics rather than plain noise, so mountain
ranges, trenches and coastlines follow a believable logic.

```mermaid
flowchart TD
    D["Direction on the sphere"] --> W["Twist: warp the lookup point"]
    W --> P["Plates: which plates are near, and how strongly"]
    P --> T["Tilt: slope each plate by what its edges do"]
    P --> B["Boundaries: mountains, rifts, trenches<br/>from relative plate motion"]
    T --> H["Height"]
    B --> R["Ridged noise breaks belts into peaks"] --> H
    H --> C["Soft clamp, then × Strength (metres)"]
    C --> Bio["Biome color, roughness, metallic"]
```

## 1. Plates

Plate centers start as evenly spread points on a Fibonacci sphere. Each point
is jittered, and the whole set gets a random rotation, so no seed produces a
visible pattern or a fixed pole.

Each plate gets:

- **A spin axis:** an Euler pole, as in real plate tectonics. A plate's surface
  velocity at any point is its rotation about that axis, so motion varies
  smoothly across the plate.
- **A crust type:** continental or oceanic. A seeded shuffle picks which plates
  are land. Raising **Land Ratio** only adds land plates and never reshuffles
  the existing ones, so the slider feels continuous.

Continental plates start at a base height above sea level and oceanic plates
well below it.

## 2. Twisted edges

Pure Voronoi cells have perfectly straight edges. To bend them, the point used
for the plate lookup is nudged sideways by a smooth noise field (a *domain
warp*) before the lookup. The real geometry never moves; only the question
"which plate am I on?" changes, so plate edges meander.

**Edge Twist** sets how far the lookup point moves. The width of each bend is
tied to the average plate spacing, so the same twist looks equally twisted
with 8 plates or 40.

## 3. Soft plate membership

A point belongs mostly to its nearest plate, but not exclusively. Each nearby
plate gets a smooth weight that falls off with distance, and the weights sum
to one. Heights blend through these weights, so seams are always continuous.
That matters both for shading and for the physics colliders.

## 4. Boundaries: relative motion decides the landform

At each boundary, the two plates' velocities are compared:

- **Converging:** moving toward each other.
- **Diverging:** moving apart.
- **Sliding** (transform): moving past each other.

The combination of crust types decides what forms:

| Boundary | Converging | Diverging |
|---|---|---|
| Land / land | Wide mountain belt, like the Himalayas | Rift valley with raised shoulders |
| Land / ocean | Ocean trench offshore and a volcanic arc inland, like the Andes | Quiet margin |
| Ocean / ocean | Trench and a volcanic island arc on the overriding plate | Mid-ocean ridge with a central rift |

Sliding boundaries of any type get a fault scarp texture.

Each feature has a smooth cross-section profile. **Boundary Size** sets how
wide these belts are, and **Mountain Height** and **Rift Depth** scale them.
Boundary features then pass through **ridged noise**, which folds ordinary
noise into sharp crests. Each finer octave mostly adds detail where the coarser
octaves already peaked, so belts break into ranges of distinct peaks instead of
uniform walls.

## 5. Tilt: coastlines inside plates

If every plate were flat, each coastline would sit exactly on a plate boundary.
Real coasts mostly don't. A continent slopes from its active edge down to a
quiet one and meets the sea partway across.

So each plate leans toward each of its edges, depending on what happens there:

| Plate side | Colliding edge | Sliding edge | Separating edge |
|---|---|---|---|
| Land next to land | Rises | Slight dip | Sinks into a rift sea |
| Land next to ocean | Rises | Sinks to a shelf | Sinks to a shelf |
| Ocean next to land | Deepens | Rises to a shelf | Rises to a shelf |
| Ocean next to ocean | Deepens | Flat | Rises toward the ridge |

Inside a plate, these edge offsets are blended by closeness to each edge, so the
plate grades smoothly from one edge to the next. A continent that collides on
one side and slides along another ends up with mountains on the first and a
gentle, drowned coastline running through its interior. **Tilt** scales the
effect; at 0, plates are flat.

## 6. Height to metres

The combined height passes through a soft clamp (`tanh`). Stacked features can
approach the limit but never shear off at it. The clamped height is then
multiplied by **Strength**, the planet's maximum relief in metres. Mountain
Height and Rift Depth are fractions of that range, so one slider rescales the
whole planet without changing its shape.

## Earth-like defaults

The default settings are fitted to Earth's *hypsometric curve*, the share of the
surface at each elevation. Earth's curve has two humps: low continents
averaging under 1 km, and a deep ocean floor around 4–5 km, with only a thin
tail of high mountains and deep trenches.

A test sweeps the plate settings and compares the resulting elevation bands
with Earth's. The best fit is:

- **16 plates:** Earth has about 15 major and minor plates.
- **45% continental crust:** tilt drowns its shelves, leaving 29% dry land, as
  on Earth.
- **Narrow, modest mountain belts** and **shallow trenches.**
- **Biome stops** at Earth's elevation bands: snow above about 40% of Strength
  (about 4.4 km on Earth's scale).

Only the *shape* is Earth's, not the scale. Earth's relief is about 0.2% of its
radius; on a 10 km planet that would be 17 m, too flat to explore. Strength
stays a separate gameplay choice.

## 7. Surface: biomes and finish

Color comes from six biome stops (deep ocean, underwater, shoreline, green,
highland, snow), each placed at a percentage of Strength. Each stop also has
its own **roughness** and **metallic** values, so snowcaps can be glossy while
highlands stay matte. A contrast control sharpens or softens each
transition. All of this is stored per vertex.

Two detail layers sit on top, both evaluated on the GPU (see
[Rendering](rendering.md)):

- **Albedo noise:** a tileable texture that lightens and darkens patches. It's
  generated from 4D noise sampled around a torus, which makes it seamless in
  both directions.
- **Normal map:** a procedural bump that adds fine relief no mesh could hold.

## Water

The ocean is a second, separate shell with its own gentle noise displacement
(waves) and a single deep-blue color. It's translucent, so the seabed shows
through: shallow coastal shelves read as aqua and deep basins as dark blue,
with no extra coloring logic.

## Noise controls

Every noise layer uses the same five controls:

| Control | Meaning |
|---|---|
| **Seed** | Which random pattern |
| **Size** | Feature scale, shown as a real distance (centimetres up to planet scale) |
| **Details** | Number of octaves (layers of finer detail) |
| **Persistence** | How strong each finer octave is relative to the last |
| **Lacunarity** | How much finer each octave is than the last |

## Plate debug view

**Plates: On** in the Land stage replaces biome colors with the plate
structure:

- Green: continental plates.
- Blue: oceanic plates.
- White: converging boundaries.
- Teal: diverging boundaries.
- Red: sliding boundaries.

It shows the tectonic layout directly, without terrain shading in the way.
