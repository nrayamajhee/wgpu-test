# World Builder

The World Builder is where a planet is designed. It runs in two stages,
**Water** then **Land**, shown in the breadcrumb as
`Moksha / Create / Water | Land`. Every change appears on the globe as you
make it.

## Panels

| Stage | Left | Right |
|---|---|---|
| Water | Displacement (wave noise, strength, smooth or flat shading), Normal | Material (roughness, transparency) |
| Land | Plate Boundaries (seed, plate count, land ratio, edge twist, boundary size, tilt), Boundary Ridges (ridged noise, mountain height, rift depth), Displacement (strength, shading), Normal | Albedo (biome palette), Albedo Texture (noise), Roughness, Metallic |

The bottom bar has **Save**, which stores the whole world, and **Randomize**
and **Reset**, which apply to the current stage only. In the Land stage it
also has **Hide Water** and the **Plates** debug toggle. The rightmost button is **Next** in the Water stage
and **Launch** in the Land stage. [Terrain Generation](terrain.md) explains
what each land control does.

## The preview is not the game planet

The game planet streams detail around a moving player, but in the builder the
whole globe is visible from orbit, and every part needs the same detail. So the
preview is two fixed icospheres:

- **Water:** 5,120 triangles.
- **Land:** 81,920 triangles, built the first time the Land stage opens.

Both are built from the same terrain functions as the game planet, so the
preview shows exactly what you'll launch, at lower resolution.

## Doing only the work a change needs

Most changes never touch the geometry. Each edit is compared with the previous
settings, and only the affected work is redone:

| Change | Work redone |
|---|---|
| Plate layout, ridges, tilt, land strength | Resample the land sphere's heights |
| Wave noise, wave strength | Resample the water sphere |
| Biome colors, roughness, metallic | Recolor the cached vertices from their stored heights |
| Albedo noise | Regenerate the albedo texture |
| Bump, transparency, shading mode | Rebuild only the material |
| Plates debug view | Compute the plate colors once and cache them |

Two tricks keep a land resample fast:

- **Mesh normals.** The land sphere samples each vertex once and derives
  normals from the resulting triangles. The game planet instead uses five
  samples per vertex for finite-difference normals.
- **Shader flat shading.** Flat shading comes from screen-space derivatives in
  the shader, so the mesh never duplicates vertices per face.

## Saving worlds

A world (water and land settings together) is saved under a name in the
browser's local storage:

- **Save** offers the current world's name, so saving again updates it.
- **Launching** saves automatically. If the settings exactly match a saved
  world, that world is reused. If you edited a named world, it's saved as a new
  world, so launching never silently overwrites one.

The main menu lists saved worlds with **Load**, which launches straight into
the game, and **Delete**. The world launched most recently is highlighted and
shown behind the menu.

Older saves are upgraded when they load. Presets from earlier height and warp
formats are converted, and the last world launched under the old storage
scheme comes back as **Last World**.

## Launch and return

**Launch** hands the preview's settings, and the albedo texture it already
generated, to the game planet. A loading screen covers the rest: loading the
shuttle and player and building the patches around the spawn point.

From the game, **Esc → Create** discards the running world and rebuilds the
preview from the same settings, ready to edit and relaunch.
