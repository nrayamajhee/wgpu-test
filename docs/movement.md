# Movement

Walking uses simple force-and-drag physics, while the shuttle uses its own mass,
engines, wings, and wheels (see [Flight](flight.md)). Both share the same
planet gravity, atmosphere, and ocean.

Each physics step applies control thrust alongside gravity (25 m/s² at sea
level, inverse-square falloff) and medium resistance (fluid drag plus ground
friction). Both are solved analytically over the step, keeping top speeds
frame-rate independent while preserving momentum in vacuum.

## Handling

| Walking parameter | Value |
|---|---|
| Thrust / air control | 78 m/s² / 10 % |
| Sea-level air drag / ground friction | 0.42 /s / 10 /s |
| Top speed (walk / sprint) | 7.5 m/s / 11 m/s (`Shift`, 1.5×) |
| Stopping time / terminal fall | ~0.3 s on ground / ~60 m/s in air |

### Physics & geometry constants

| System | Key constants |
|---|---|
| **Gravity** | 25 m/s² at sea level, inverse-square `g·(R/r)²` |
| **Player capsule** | 2 m tall (collider 0.25 m above soles to crown), 12 m/s jump, 1.5× sprint, swept CCD above ¾ radius/step |
| **Shuttle contact** | 21 convex pieces (player/camera), ~100 feeler rays (terrain), 5 m ride height, 45° settle limit |
| **EVA disembark** | Exits 14 m right and 2 m up, inheriting shuttle velocity |
| **Orbit spawn** | +250 m above air top (or tallest peak), ~1.2 km/s circular speed, ~5.8 min period |

## The medium

Medium density is measured relative to Earth's sea-level air:

- **Air** syncs its top and scale height from **Atmosphere Height** (default
  4 km top, 500 m scale height, thinning by *e* every eighth; vacuum above; see
  [Atmosphere](atmosphere.md)). Sea-level density stays 1× Earth regardless of
  the visual **Air Density** slider.
- **Water** below sea level is 25× denser than sea-level air, keeping swimming
  slow and braking a ditched shuttle quickly.

## Orbit

Choose **Spawn on Ground** (`Enter`) to start beside the parked shuttle (press
`F` within 25 m to board), or **Spawn in Orbit** (`Shift + Enter`) to start
aboard with gear up and engines off, 250 m above the atmosphere or tallest
peaks.

In vacuum, sideways speed prevents landing: a circular orbit at radius *r*
needs √(g·R²/r) (~1.2 km/s above 4 km air, ~5.8 min per orbit). See
[Flight](flight.md) for engines, fuel, wings, attitude hold, and telemetry.

```mermaid
stateDiagram-v2
    state "On Foot (Ground / Air / EVA)" as Foot {
        [*] --> GroundWalk: Spawn on Ground (Enter)
        GroundWalk --> AirWalk: Jump (Space) or fall
        AirWalk --> GroundWalk: Land on terrain
        AirWalk --> EVA: Above atmosphere
        EVA --> AirWalk: Re-enter air
    }
    state "Boarded Shuttle (Ground / Air / Orbit)" as Shuttle {
        [*] --> OrbitFlight: Spawn in Orbit (Shift+Enter)
        GroundRoll --> AirFlight: Liftoff
        AirFlight --> GroundRoll: Touchdown
        AirFlight --> OrbitFlight: Reach orbital speed in vacuum
        OrbitFlight --> AirFlight: Re-entry burn
    }
    Foot --> Shuttle: Press F within 25 m
    Shuttle --> Foot: Press F (14 m right, 2 m up; inherits velocity)
```

## Controls on foot

| Input | Action |
|---|---|
| `W` / `S` | Walk forward / back, relative to the camera |
| `A` / `D` | Walk left / right |
| `Shift` | Run (1.5×) |
| `Space` | Jump at 12 m/s (on ground, or wedged against a steep slope or wall) |
| `F` | Board the shuttle within 25 m, or disembark while aboard |
| `[` / `]` | Turn time of day back / forward (works aboard the shuttle too) |

Pressing `F` while aboard steps out 14 m right and 2 m up, inheriting the
shuttle's velocity even in flight or orbit (EVA). For flight controls, see
[Flight](flight.md#controls).

## The body

The player character stands 2 m tall from soles to crown, with the
[camera](rendering.md#camera) tracking an eye-level point on the rig. Idle,
Walk, and Run clips blend smoothly by speed over ~0.1 s:

| Speed | Plays |
|---|---|
| Under 0.2 m/s | Idle |
| 0.2 to 2 m/s | Idle fading into Walk |
| 2 to 8 m/s | Walk |
| 8 to 10.5 m/s | Walk fading into Run |
| Above 10.5 m/s (with `Shift`) | Run |

Walk and Run share aligned strides so the same foot always leads. Legs scale up
to 1.8× clip speed on ground and 0.2× in air; feet grip naturally at 2.0 m/s
(walk) and 5.1 m/s (run), slipping at top speed.

Raw 30 key/s retargeted clips had twitchy toes (50° jumps), so loading smooths
looping rotation tracks except thighs and calves, which anchor planted feet.
Catmull-Rom curves plus eased speed and ground contact keep bumps from breaking
stride (see [Rendering](rendering.md#animated-meshes)).

## Collisions with the terrain

Nearby terrain patches carry triangle-mesh colliders (see
[Planet LOD](planet-lod.md)). Rather than dragging a physics shape over noisy
triangle edges, a downward ray finds the upcoming ground height each step so
walking speed stays even over bumps.

| Terrain interaction | Behavior |
|---|---|
| **Slopes (≤ 50°)** | Walked at full speed without sliding; steeper slopes block ascent and slide downward |
| **Walls** | Cancels only the velocity component pointing into the surface |
| **LOD swaps** | Smoothly closes small height steps over ~0.1 s when terrain detail changes |
| **Body capsule** | Frictionless capsule from 0.25 m above soles to crown; contacts walls, steep slopes, and the shuttle |

## The shuttle's shape

![Spherical walking mechanics and shuttle ground feelers](diagrams/sphere-movement-and-feelers.svg)

At load time (~0.1 s), the shuttle mesh is decomposed into 21 convex hull pieces
accurate to a few centimeters. The player and camera collide against these
pieces so you can walk under the tail or stand on a wing.

Testing the hull against thousands of terrain triangles took over 30 ms per
step. Instead, ~100 downward feeler rays (lowest per 3 m square plus farthest in
40 directions) maintain the 5 m ride height with wheel friction (see
[Flight](flight.md#turning)).

On the ground, the shuttle settles flat against the local terrain plane unless
pitching up, rolling, or sitting on a slope steeper than 45° (pitching down does
not pause settling).

## Steps and safety nets

Physics steps at a fixed 60 Hz using the browser's frame timestamp rather than
callback start time. Rendering interpolates between the last two steps (up to
1/60 s behind) so motion stays smooth at any refresh rate.

| Safety net | Trigger & behavior |
|---|---|
| **Swept CCD** | Runs when an on-foot step exceeds ¾ capsule radius, preventing fast falls from tunneling thin meshes |
| **Waiting for ground** | Holds an on-foot or parked body within 50 m of ground until a terrain collider loads below |
| **Surface rescue** | Lifts any body more than 4 m under the exact surface back on top |
