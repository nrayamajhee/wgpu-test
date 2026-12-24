# 3D model credits

## Space Shuttle Discovery

**File:** `Space Shuttle Discovery.glb`

"[Discovery Space Shuttle](https://sketchfab.com/3d-models/discovery-space-shuttle-23c579b845e841c9b6c6d59bd5725bb6)"
by [rsatenza](https://sketchfab.com/rsatenza) on Sketchfab, licensed under
[Creative Commons Attribution 4.0 International (CC BY 4.0)](https://creativecommons.org/licenses/by/4.0/).

**Changes:** re-exported from Blender as one mesh with three materials and JPEG
textures; landing gear added, its wheels in few triangles, flaps and rudder split off to move, the NASA,
"United States" and "Discovery" markings and the flags painted out, and the hatch's window glazed. The game scales it to the real shuttle's length (37.2 m) when it loads.

**Landing gear:** the doors are pieces cut out of the belly, with its heat
shield texture; the bays, legs and hubs were modeled for the game. The `Gear`
animation swings each part between two keys, up at its start and down at its end.
The tires are "[Old Tyre](https://polyhaven.com/a/old_tyre)" from
[Poly Haven](https://polyhaven.com) (CC0), widened, with its 4k textures reduced to 2k.

## Airfield

**File:** `Airfield.glb`

Made for the game: runway, taxiway, the floor the hangar and the buildings stand on, and markings,
with the shuttle's start on the runway as the origin, `-Z` down the runway. The nodes `digit_0` to
`digit_9` are what the game paints the runway's numbers with, for the way it runs. The two buildings
aren't in it: the game makes them, as plain blocks. The sizes are also in
`src/game/airfield.rs`, for what's solid.

**Materials:** three, `Runway` (dark), `Taxiway` (grayish white) and `Building_Floor` (white), 2 m to a tile.
Each has a color, a normal and a roughness map, all from one height map:

- Asphalt is stones in tar: cells of 4 to 12 mm, each of its own shade, with a flat worn top. What's low is
  tar: dark and rough.
- Concrete is brushed paste: fine lines across the taxiway and sand grain. The floor is
  brushed less and is glossier.

Nothing in them is wider than some 12 cm, or the tiles would show in rows from afar. The tyres' marks, the
rubber where wheels touch down and the tracks along the taxiway's lines, are in two more pictures, each
stretched once over all of the runway or all of the concrete: coarse, 12 cm by some 4 m a pixel on the
runway. They're in the emissive slot with an emissive factor of black, as glTF has no slot for them, and the
game multiplies the color by them. So the ground needs no more triangles than its outline and the planet's
curve do: a row every 8 m.

The colors themselves are in the vertices. Lines have no material of their own: they're the one they're on,
with its color and normal maps, in another vertex color.

## Hangar

**File:** `Hangar.glb`

Made for the game. The origin is the middle of its doorway's sill, `+X` out of it,
and its walls end at the ground it stands on. The `Door` animation slides each of the door's six panels
between two keys, shut at its start and open at its end. The sizes are also in
`src/game/airfield.rs`.

**Textures:** from [Poly Haven](https://polyhaven.com) ([CC0](https://creativecommons.org/publicdomain/zero/1.0/)):

| Where | Texture | By |
| --- | --- | --- |
| Outside walls and roof, and the door's outside | [Box Profile Metal Sheet](https://polyhaven.com/a/box_profile_metal_sheet) | Amal Kumar |
| Inside walls, and the door's inside | [Corrugated Iron 03](https://polyhaven.com/a/corrugated_iron_03) | Charlotte Baglioni |
| Ceiling | [Corrugated Iron](https://polyhaven.com/a/corrugated_iron) | Jenelle van Heerden, Dimitrios Savva |
| Foot of the walls, inside and out | [Plastered Wall 04](https://polyhaven.com/a/plastered_wall_04) | Rob Tuytel |
| Frames, arches, rails and flashings | [Green Metal Rust](https://polyhaven.com/a/green_metal_rust) | Rob Tuytel |

**Changes:** reduced to 1k and 512, their blotches evened out so the tiles don't show, and
recolored: the frames' blue and gray are in the mesh's vertex colors. The shade in the ribs is in
the color maps too, as the light inside comes evenly from all round and doesn't show normals.

## Moon

**File:** `Moon.glb`

"[Moon 3D Models for Web, AR, and Animation](https://science.nasa.gov/svs/moon-3d-models-for-web-ar-and-animation/)"
by **NASA's Scientific Visualization Studio** (visualization 14959), made from
imagery and elevation data of NASA's Lunar Reconnaissance Orbiter. Producer: Dan
Gallagher (eMITS). Data provider: Ernie Wright (USRA). Data analysts: Tuomas
Kankola, Josh Klint (Leadwerks Game Engine). Technical support: Aaron E. Lepsch
(ADNET Systems, Inc.).

**Changes:** the file is as downloaded (`moon_small.glb`). The game scales it to
the planet's moon (1.7 km in radius) and darkens its map when it loads.

## Character

**File:** `Character.glb`

"[Hight Quality Realistic Girl Character](https://sketchfab.com/3d-models/hight-quality-realistic-girl-character-baba4b0b710745ceabfea9a9aede7f42)"
by [hammer.gamedev](https://sketchfab.com/hammer.gamedev) on Sketchfab, licensed under
[Creative Commons Attribution 4.0 International (CC BY 4.0)](https://creativecommons.org/licenses/by/4.0/).

**Changes:** animations added; the rest of the file is as downloaded. The game
scales it to 2 m when it loads.

**Animations:** from [Mesh2Motion](https://mesh2motion.org) (CC0), fitted to
this character's skeleton there, then smoothed; the driving one's arms and legs
are moved to fit the car.

## Honda Civic Type R

**File:** `Civic.glb`

"[2023 Honda civic type r](https://sketchfab.com/3d-models/2023-honda-civic-type-r-84a92c8e57344dfc8ac175438267f51c)"
by [DRIVER-FIRE](https://sketchfab.com/DRIVER-FIRE) on Sketchfab, licensed under
[Creative Commons Attribution 4.0 International (CC BY 4.0)](https://creativecommons.org/licenses/by/4.0/).
It's based on "[2023 Honda Civic Type R](https://sketchfab.com/3d-models/2023-honda-civic-type-r-fe669d5461cd400a83c1393a9e1eef59)"
by [tonielpro520](https://sketchfab.com/tonielpro520), under the same license.

**Changes:** from the GLB with 2k textures: turned nose forward and scaled to
metres, its pieces merged by material and simplified (562,000 triangles to
208,000; the painted body is as it was), its specular-glossiness materials
converted to metallic-roughness and some adjusted, its lettering,
logos and plate numbers removed, parts that can't be seen from any side left out, and the cabin, wheels, brakes and lamps' insides simplified (208k triangles to 131k), its tail lights glossier, deeper red and less see-through, and the red of its emblem, some inside-out faces turned round, the black trim round its windows made
plain gloss plastic, a floor
added under it, the cabin mirrored for left-hand drive, its steering wheel made a part of its own, and each wheel and
brake placed at its hub. The game colors its white paint, and enlarges it by a fifth
when it loads, to suit its 2 m player.
