# Real Earth

The land doesn't have to be made up. On the World Builder's **Terrain** tab,
**Land → Source** switches between **Generated**, the plates and noise of
[Terrain Generation](terrain.md), and **Real Earth**, measured heights of the
continents and the sea floor. Everything else works on both: biomes, grass, clouds,
runways and saved games. Each keeps its settings while you're at the other, and worlds
saved before there was a choice stay generated.

<figure><a href="screenshots/51-real-earth.png"><img src="screenshots/51-real-earth.png" alt="Africa and Europe on the globe in the World Builder" loading="lazy"></a><figcaption>The real Earth in the World Builder.</figcaption></figure>

## Its settings

| Setting | What it does |
|---|---|
| **Exaggeration** | How much taller than to scale everything is. The planet is 1:100, where Everest would be 88 m high; the default of 3.5 makes it about 300 m, like the mountains of the generated planet. |
| **Fine Detail** | Bumps of 6 to 24 m across and up to 1.5 m high, too small for the data. None along the shore, so coasts stay where they are. |
| **Shading** | Smooth or flat, as for generated land. |

**Plates** isn't among the ground views, as the data has none.

## Where the heights come from

Six files in `img/earth`, one for each face of a cube around the planet, hold GEBCO's
map of the whole Earth in five levels of detail. Each file starts with a list of its
tiles, so any one of them can be fetched by itself: about 100 KB, a small part of the
220 MB in all.

![Five levels of tiles and the ones a patch takes](diagrams/real-earth-levels.svg)

A patch takes the level whose texels are as fine as its triangles, and blends between
them with curves rather than straight lines, or the land would show the grid. Finer
than 12 m it's the curves and **Fine Detail** alone: from the ground the real Earth is
smoother than the generated one.

## Fetching as you go

The coarsest level is fetched first and kept, six tiles in all. Nothing is built
before it's here. The rest comes in as you near it:

```mermaid
flowchart LR
  P["A patch, grass or runway<br/>needs tiles"] --> B{"All here?"}
  B -->|yes| W["Build it"]
  B -->|no| F["Fetch, nearest first"]
  F --> V["What was there stays in view"]
  V --> B
  F -->|"can't be had"| C["Build it from coarser tiles"]
  C -->|"it comes after all"| W
```

- **No holes:** a patch splits only when all four of its parts are built, so land that's
  still on its way just stays coarse.
- **Solid ground:** you're held where you are until the ground under you is as good as it
  gets. A runway can be placed once all the land around it is here, and a saved game
  waits for the land it's on.
- **Without a connection** the land is built from what's there, and again when the rest
  comes: it's asked for every 15 seconds. Without the coarsest level the planet you had
  stays, with a notice under the top bar.
- **Workers** ([Performance](performance.md)) fetch and unpack the tiles. If the browser
  won't run any, the page does it itself, one tile a frame.

The server has to be able to send parts of files (HTTP `Range`); most do.

## Seas and lakes

All below sea level that joins an ocean is open sea, with waves. Land lower than the sea,
such as Death Valley or the Qattara, stays dry, and about 40 big lakes stand at their own
heights: Titicaca at 3,800 m, the Dead Sea 414 m below the sea, both times the
exaggeration. They come from a list with a point on each lake and its height, filled up to
its shores in cells of 200 m, so small lakes are missing and shores are rough.

<figure><a href="screenshots/52-great-lakes.png"><img src="screenshots/52-great-lakes.png" alt="The Great Lakes from above" loading="lazy"></a><figcaption>The Great Lakes, each at its own height.</figcaption></figure>

## Climate

Temperature follows latitude, season and height as on any planet
([Climate](climate.md)). Rain can't: what makes Florida wet and the Sahara dry at the same
latitude is winds and currents. It comes from a list of some 350 places and their yearly
rain instead, spread over the land between them. **Equator**, **Desert Belts** and the other settings
on the **Biomes** tab still turn it up and down.

## Credit

GEBCO Compilation Group (2025) GEBCO 2025 Grid. It's in the public domain, and isn't to be
used for navigation.
