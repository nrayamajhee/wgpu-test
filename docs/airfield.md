# Airfield

Every new game has one [`Airfield`](api/wgpu_test/game/airfield/struct.Airfield.html),
and starting one begins by finding a place for it. While dragging over the
planet in Spawn Select, the airfield previews under the hovering shuttle: the
hangar goes right there, and the runway rotates to whichever heading is flat
enough, as near as possible to the shuttle's nose. Turn it yourself with `R`
(`Shift` + `R` the other way), and it runs just that way wherever the land allows
it, even if another heading is flatter. **Place runway** (`Enter`)
puts it down; then pick [where to start](#where-to-start).

```text
                [B] [hangar] [B]
     _______________|______|_______________
    /               taxiway                \
 ==[===================||=====================]==  runway
```

- **Runway:** asphalt, 2 km by 60 m (46 m between its white edge lines). The
  shuttle lifts off after ~650 m, so there is room from the middle too. Past each
  threshold lie 70 m yellow-chevron overrun zones (not for landing on), followed
  by 80 m ramps curving gently down into the ground. The runway follows the
  planet's curvature, so the far end drops out of sight.
- **Taxiway:** concrete, 44 m wide like the hangar, running along the runway's
  left side and joining it at both ends (level with the thresholds) plus a 44 m
  center link straight across from the hangar. The hangar sits halfway along,
  equally close from either landing direction. Follow the yellow centerline to
  the hangar; the yellow-and-black hold-short line marks where to wait before
  entering the runway.
- **Hangar:** 56 m long, 44 m wide, and 25 m high, fitting both the shuttle and
  the car.
- **Buildings:** flanking the hangar—seen from the runway, a 34 m tower on the
  right and a long low building on the left—with 24 m of concrete between them,
  40 m in front, and 8 m around the outside so you can drive all the way round.

## Where to start

Once the runway is placed, choose a starting spot (`Tab` cycles), then **Spawn**
(`Enter`). **Back** (`Esc`) lets you reposition the runway.

| Start | You | The car |
|---|---|---|
| **Hangar** (default) | On foot, facing the shut door (walk up to it and press `E`); shuttle beside you, nose to the door (`F` boards) | Out, beside you |
| **Runway** | Aboard the shuttle at the runway threshold, ready to take off | Stowed |
| **Orbit** | Aboard, already [in orbit](movement.md#orbit) over the runway | Stowed |

## Where it fits and terrain grading

An airfield requires dry, reasonably level ground. Where a spot fails, the top
prompt turns red with the reason and **Place runway** stays disabled:

| Not allowed | Limit |
|---|---|
| Steep land | Slopes over 5° under any part of the footprint |
| Uneven land | More than 24 m between highs and lows (after planet curvature) |
| Water | Any part below sea level |

About half the land on the default world qualifies, mostly plains and coasts.
When choosing among valid headings, the placement search prefers one with under
4 m of relief.

Once placed, the planet applies a [`Grading`](api/wgpu_test/world/planet/grading/struct.Grading.html)
cut-and-fill to the terrain sampler ([Terrain Generation](terrain.md#airfield-grading))
so the ground sits flush under the runway, taxiway, and hangar apron, stays
flat for 12 m past their edges, then eases back to natural terrain in an S-curve
over up to 300 m (gentle enough to drive off), rounding the airfield's corners. Grass is also cleared from all paved areas and exposed
overrun ramps ([Grass](grass.md#clearings)). Placed airfields persist in saved
games.

## The hangar door

The doorway is 30 m wide and 16.8 m high. Six panels—three per side—slide apart
and stack inside the front wall over 6 seconds. `E` opens or shuts it: on foot
within 8 m (flipping an overturned car takes priority, and looking at the
shuttle takes priority while the door is open), from the car within 50 m, and
from the shuttle within 150 m (within 9 m vertically of the sill, taking
priority over stowing or dropping the car), so you can open it while still
turning in off the runway. It doesn't stop for anything in the doorway, so make
sure it's clear.

To park the shuttle inside, taxi slowly: it needs a 40 m turn radius, matching
the yellow centerline curve. Hold `S` at idle to back out.

## Refueling

The shuttle refuels automatically at 5 %/s (20 s empty to full) when stopped
with engines off within 100 m of the runway, taxiway, or hangar—and nowhere
else. Land elsewhere and whatever remains in the tank is all you have to get
back.

## Reading the runway

From either end, in the order you pass them when landing:

| Marking | From the end | Meaning |
|---|---:|---|
| Long white stripes | 6–52 m | Threshold: touch down past these |
| Number | 73 m | Landing compass heading in tens of degrees (`09` = east, `36` = north) |
| Three bars each side | 152 m | Touchdown zone |
| One big block each side | 311 m | Aiming point |
| Two bars each side | 457 m | Touchdown zone |
| One bar each side | 610 m | End of touchdown zone; centerline dashes only from here to the other end's |

Opposite ends always differ by 18 (180°).

## Finding it from the air

Aboard the shuttle, a label floats over the airfield with its distance
(`Runway 09/27 20 km`), visible through terrain (dimly through the planet
itself). Closer in, it splits into one label per threshold and one for the
hangar, fading as you arrive. Fly toward the threshold number closest to your
compass heading. The labels show unless [**Marker**](#lines-to-fly-along) is off.

## Lines to fly along

The **Marker** switch on top of the right flight card, or `M`, points the
airfield out from the shuttle (saved with games):

| Marker | Labels | Lines |
|---|---|---|
| **Off** | None | None |
| **Orbit** | Shown | Up to orbit and down from it, with wide loops |
| **Air** (default) | Shown | Up to 600 m (2,000 ft) and down from it, with loops close by |

One thin pale line starts at the middle of the runway and runs out over both
ends: along the ground to the aiming blocks, then up at 3.5°, arching over to
level. Follow it out to take off and climb, or in to land; it's the same line
from either end. It shows through clouds, but hills hide it.

Small arrows, outlined cones, show the way along it. They point the way
you're flying the nearest line, and lead on from there: out over the far end,
round the loops, and back down onto the runway. Turn round and they turn with
you; while you cross a line, or stand beside the runway, they stay as they were.
They look about as big from any distance, with fewer of them far away.

An oval loop leaves it on either side. To land from beside the runway, or after
coming in too high or too fast, fly along the loop's straight side, then bank
round its half turn and down onto the line.

| | Air | Orbit |
|---|---:|---:|
| Line levels off, over the sea | 600 m, ~18 km out (to 20 km) | 16,500 m, 120 km out |
| Loop's highest | 600 m | 1,100 m |
| Loop's turns start | 2.5 km out | 10 km out |
| Turn radius | 3 km | 10 km |
| Bank for it | 40° at 250 m/s (900 km/h) | 39° at 450 m/s (1,600 km/h) |

![The line and loops from above, and from the side](diagrams/movement-landing.svg)

**Down from orbit:** where the line starts to fall, hold `S` until about 1,000 m/s
(3,600 km/h), then follow it in, up to 11° down: the thick air takes off the rest, and
you pass the loop's turns at some 280 m/s (1,000 km/h). A little throttle from there
carries you to the runway; from half a tank, ~40 % is left. Coasting all the way arrives
far too fast; go round a loop. **Up to orbit:** full throttle along the line reaches orbital
speed before it levels off. That's a gentler and longer climb than the
orbit guide's, whose pitch cues don't follow it.

The Orbit line ends 500 m over the higher of the air's top and the highest
mountain, as high as the [orbit guide](flight.md#the-guide) aims. Near a high
runway the Air line still climbs at least 300 m over it, and the Orbit line at
least 700 m. Lines climb over hills in the way, gently where there's room and at
up to 20° where there isn't. Only over mountains too steep for that does the line
stop short, or a loop go missing.
