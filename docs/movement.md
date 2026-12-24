# Movement

Walking uses simple force-and-drag physics, the car runs on four spring-damper
wheels, and the shuttle uses full rigid-body aerodynamics and rocketry (see
[Flight](flight.md)). All three share the same spherical
[`Gravity`](api/wgpu_test/game/motion/struct.Gravity.html) (25 m/s² at sea
level, inverse-square falloff) and medium
([`Environment`](api/wgpu_test/game/motion/struct.Environment.html)).

Each 60 Hz physics step solves control thrust, gravity, and fluid/ground
resistance analytically, keeping top speeds frame-rate independent while
preserving momentum in vacuum.

## Handling & constants

| System | Key constants |
|---|---|
| **Walking** ([`Player`](api/wgpu_test/game/player/struct.Player.html)) | 2.5 m/s walk, 11 m/s sprint, 1.9 m/s crouch; 78 m/s² thrust (10 % in air), ~0.3 s stop, ~60 m/s terminal fall, 12 m/s jump |
| **Player capsule** | 2 m tall (collider 0.25 m above soles to crown); swept CCD above ¾ radius/step |
| **Gravity** | 25 m/s² at sea level, inverse-square `g·(R/r)²` |
| **Shuttle contact** ([`Shuttle`](api/wgpu_test/game/shuttle/struct.Shuttle.html)) | 9 convex hull pieces (player/camera/car), ~100 feeler rays (terrain), 5 m ride height, 45° settle limit |
| **EVA disembark** | Exits 14 m right, standing on ground if present, inheriting shuttle velocity |
| **Orbit spawn** | +250 m above air top (or tallest peak), ~1.1 km/s circular speed, ~7.4 min period |

## The medium

Medium density is measured relative to Earth's sea-level air:

- **Air** syncs its top and scale height from **Atmosphere Height** (default
  16 km top, 2 km scale height; vacuum above; see [Atmosphere](atmosphere.md)).
  Sea-level density stays 1× Earth regardless of the visual **Air** slider.
- **Water** below sea level is 25× denser than sea-level air, keeping swimming
  slow and braking a ditched shuttle quickly.

<div class="shots">
<figure><a href="screenshots/48-ocean-spawn-seabed.png"><img src="screenshots/48-ocean-spawn-seabed.png" alt="Player and shuttle on the dark blue seabed" loading="lazy"></a><figcaption>Under the sea, on the seabed.</figcaption></figure>
</div>

## Orbit

Starting in [**Orbit**](airfield.md#where-to-start) places you aboard with gear
up, engines off, and half a tank of fuel, 250 m above the atmosphere or tallest
peaks over [the airfield](airfield.md).

In vacuum, sideways speed prevents falling back: a circular orbit at radius *r*
needs √(g·R²/r) (~1.1 km/s above 16 km air, ~7.4 min per lap). See
[Flight](flight.md) for engines, fuel, wings, attitude hold, and telemetry.

![Circular orbit, suborbital arc, and escape velocity around the planet](diagrams/movement-orbit.svg)

<div class="shots">
<figure><a href="screenshots/47-spawn-in-orbit.png"><img src="screenshots/47-spawn-in-orbit.png" alt="Shuttle in orbit on the night side" loading="lazy"></a><figcaption>Spawn in Orbit: already circling at 4.25 km with half a tank.</figcaption></figure>
</div>

## On foot

See the [Controls](introduction.md#controls) table for all bindings. Key on-foot
behaviors:

- **Jumping (`Space`)** launches at 12 m/s on level ground or when wedged
  against a steep slope or wall.
- **Crouching (`C`)** toggles a 1.9 m/s walk (overriding `Shift`) and ends when
  entering the car or shuttle; the collision capsule stays full height.
- **Boarding (`F`)** enters the car within 4.5 m or the shuttle within 25 m.
  Exiting the shuttle places you 14 m to its right, inheriting its velocity even
  in flight or orbit (EVA).
- **World prompts:** within reach of the car, shuttle, or hangar door, a
  floating prompt (`F` Enter, `G` Customize, `E` Open/Close door, Stow/Drop car,
  or Flip) marks what is available. Actions fire only on the highlighted prompt
  you are looking at; dim prompts are in range but out of view.

<div class="shots grid">
<figure><a href="screenshots/18-jumping.png"><img src="screenshots/18-jumping.png" alt="Player in mid-air above grass" loading="lazy"></a><figcaption>Jumping with <code>Space</code>.</figcaption></figure>
<figure><a href="screenshots/39-spacewalk.png"><img src="screenshots/39-spacewalk.png" alt="Player floating in space beside the shuttle" loading="lazy"></a><figcaption>Stepping out in orbit with <code>F</code>.</figcaption></figure>
</div>

### First person

`X` moves the camera into the character's head and back out to where it was.
Scrolling does the same: once zoomed in as far as it goes, one more notch enters,
and scrolling out leaves. Your body stays visible below you and faces where you
look, so `A`, `D` and `S` sidestep and back up instead of turning around.

- **Steady view:** the eye follows the head as you walk, crouch, jump, and land,
  but not its tilting or side-to-side sway. What is left of the bob is about a
  tenth.
- **Eye position:** it sits 14 cm in front of the character's eyes, clear of the
  collar. Beside a wall it moves back so it never looks through it, and the body is
  drawn as much farther back.
- **Your head** is left out of the view only: its shadow stays, and it is back as
  soon as the camera is outside.
- **Keys:** `R` looks behind while held and `V` levels the view. The view does not
  re-center by itself.

The car and shuttle are still seen from outside; getting out returns to first
person if you were in it. Saved games remember it.

## Driving

Starting in the hangar parks the car beside you; starting on the runway or in
orbit starts with it [stowed aboard the shuttle](#taking-the-car-along). `F`
enters within 4.5 m (showing your character steering through the windows) and
exits at the left door. Left rolling, it coasts to a stop and holds its brakes.
See [Controls](introduction.md#controls) for driving keys (`W`/`S`, `A`/`D`,
`Space` handbrake, `H` drive mode, `T` traction control, `C` regen/coast).

The car reaches 100 km/h in ~2.5 s and 255 km/h (158 mph) at sea level,
stopping in ~130 m. Top speed is not capped—it is where air drag and rolling
resistance absorb all 300 kW of motor power:

- **Air** shares the shuttle's atmosphere (half as dense every 1.4 km up,
  reaching ~300 km/h at half density).
- **Ground** resists by 5 % of weight under 2.5× Earth gravity; hills help or
  hinder accordingly.
- **Parking & rollovers:** releasing throttle slows and holds the car on slopes
  up to ~40° (grip softens past 35°, so steeper ground is loose). On its side,
  steer toward the ground (`A` or `D`) so the front wheel pushes it upright. On
  its roof, exit (`F`), look at it once still, and press `E` to flip it;
  overturned cars cannot be entered.

[`Vehicle`](api/wgpu_test/game/vehicle/struct.Vehicle.html) shares terrain
ray-casting with the shuttle, with dynamics driven by four wheels:

```mermaid
flowchart LR
    Ray["Ray down from each wheel"] --> Spring["Spring & damper: supports its corner"]
    Spring -- "wheel load" --> Tyre["Tyre: grips up to load"]
    Keys["Motor, brakes, steering"] --> Tyre
    Spring --> Body["Car velocity & rotation"]
    Tyre --> Body
```

- **Springs** compress 13 cm under static weight and damp in roughly one bounce,
  creating realistic body roll, brake dive, and crest airtime.
- **Tyres** split available grip between braking, acceleration, and cornering;
  exceeding load causes slip.
- **Steering** narrows max lock with speed so full input takes the tightest
  grippy turn rather than spinning out.
- **Water** slows the car to ~50 km/h underwater.

### Drive modes, traction control & handbrake

| Mode (`H`) | Driven wheels | Handling |
|---|---|---|
| **FWD** | Front | Slowest launch as weight transfers rearward; understeers under power |
| **RWD** | Rear | Quick launch; tail steps out under heavy throttle in turns |
| **AWD** (default) | All four | Best traction and hill climb |

- **Traction control (`T`):** caps motor torque so driven tyres do not spin and
  preserves grip for steering. Off, excessive power breaks traction until you
  lift.
- **Regen / Coast (`C`):** in **Regen** (default), lifting off `W` slows by up
  to 2.5 m/s² while recharging; in **Coast**, only air and rolling resistance
  slow the car. Braking with `S` regenerates up to 60 kW in either mode before
  friction brakes take over, so gentle stops recover more energy.
- **Handbrake (`Space`):** locks only the rear wheels (cutting motor and regen)
  to swing the tail through tight turns while the front wheels keep steering.

Drive mode, regen/coast, traction control, orientation, and camera angle all
persist in saved games.

### The panel

The electric car has no gears. While driving, the bottom-left card shows power,
speed, range, and mode switches (`H`, `C`, `T` or click); the bottom-right card
shows compass heading and battery. `K` turns the two wide headlights off and on:

| Reading | What it shows |
|---|---|
| **Pwr** | Share of the motor's 300 kW in use (peaks at ~65 km/h) |
| **Speed** | mph or km/h ([Units](world-builder.md#settings)); negative in reverse (to 36 km/h) |
| **Range** | Estimated distance at recent consumption; green while charging |
| **Bat** | Remaining charge (amber below 20 %; animated while charging) |

A 20 kWh battery lasts under 3 minutes flat out or ~37 km (23 mi) at 70 km/h;
regen recovers up to 40 % of braking energy (max 60 kW). Only the shuttle
charges the car—at 2 %/s while stowed or parked within 30 m.

### Taking the car along

With the shuttle stopped on the ground and the car within 30 m, `E` stows it
(from the cockpit or on foot within 25 m). It flies aboard while charging, keeps
its paint and save state, and adds 1.2 t to shuttle mass (~1 % less range on a
full tank). After landing on flat enough ground, `E` (**Drop car**) sets it
ahead of the right wing. Near the hangar door from the cockpit, `E` works the
door instead.

### Customizing the car

Pressing `G` beside an upright car focuses the camera on it with a free mouse
(drag to orbit, `Cmd`/`Ctrl` + scroll or pinch to zoom) and opens the **Car**
paint card (five presets plus a **Custom color** picker, identical to the World
Builder's **Vehicle** tab). The world keeps running while walking/driving keys
pause until `G` exits. Paint persists for new games and per saved game.

## The body

The character stands 2 m tall, with the [camera](rendering.md#camera) tracking
eye level on the [`Rig`](api/wgpu_test/renderer/rig/struct.Rig.html).
[`Gait`](api/wgpu_test/game/gait/struct.Gait.html) blends animation clips over
~0.2 s by state:

| State | When | Clip |
|---|---|---|
| Idle | < 0.2 m/s, blending into Walk up to 1.5 m/s | Idle |
| Walk | 1.5–3 m/s, blending into Run up to 5.5 m/s | Walk |
| Run | > 5.5 m/s (`Shift`) | Run Female |
| Crouch | Toggled with `C` | Crouch Idle / Crouch Walk |
| Jump | Jumping or falling > 0.15 s | Jump Start (standing/walking) or Run Jump (running) |
| Land | Landing uncrouched with no direction key held | Jump Land (0.9 s, or until input or crouch) |

```mermaid
stateDiagram-v2
  state "On foot (Idle, Walk, Run)" as Foot
  Foot --> Crouch: C
  Crouch --> Foot: C
  state "Run Jump" as RunJump
  Foot --> Jump: Space or fall (standing/walking)
  Foot --> RunJump: Space or fall (running)
  Crouch --> Jump: Space or fall
  Jump --> Land: no direction key held
  RunJump --> Land: no direction key held
  Land --> Foot: after 0.9 s, or direction key
  Jump --> Foot: moving
  RunJump --> Foot: moving
```

Jump playback tracks vertical velocity rather than elapsed time (midway at apex,
holding the final pose during long falls), chosen by takeoff state. Landing
blends directly into walk/run if a direction key is held, or into Jump Land
otherwise.

Walk, Run, and Crouch Walk align stride phases so the same foot leads; cadence
scales with ground speed up to two strides/s (slowing to 0.2× in air). Looping
rotation tracks are smoothed on load—except thighs and calves so planted feet
stay anchored—and Catmull-Rom interpolation keeps uneven ground from breaking
stride (see [Animated meshes](rendering.md#animated-meshes)).

<div class="shots grid">
<figure><a href="screenshots/16-walking.png"><img src="screenshots/16-walking.png" alt="Player walking through grass" loading="lazy"></a><figcaption>Walking.</figcaption></figure>
<figure><a href="screenshots/17-sprinting.png"><img src="screenshots/17-sprinting.png" alt="Player running through grass" loading="lazy"></a><figcaption>Running with <code>Shift</code>.</figcaption></figure>
</div>

## Collisions with the terrain

Nearby terrain patches carry triangle-mesh colliders (see
[Planet LOD](planet-lod.md#streaming-without-hitches-or-holes)). Rather than
dragging a capsule across noisy triangle edges, a downward ray samples upcoming
ground height each step so walking stays smooth:

| Interaction | Behavior |
|---|---|
| **Slopes (≤ 50°)** | Walked at full speed; steeper slopes block ascent and slide downward |
| **Walls** | Cancels only the velocity component into the surface |
| **LOD swaps** | Smooths small height steps over ~0.1 s as detail changes |
| **Body capsule** | Frictionless capsule from 0.25 m above soles to crown; hits walls, steep slopes, car, airfield, and shuttle |

## The shuttle's shape

![Spherical walking mechanics and shuttle ground feelers](diagrams/sphere-movement-and-feelers.svg)

[`Shuttle`](api/wgpu_test/game/shuttle/struct.Shuttle.html) uses nine convex
hull pieces (nose, fuselage, wing roots, wings, engine pods, tail fin, engines)
matching the mesh within 25 cm for player, camera, and car collisions (you can
walk under the belly or stand on a wing; landing gear is non-solid).

Testing the full hull against thousands of terrain triangles took > 30 ms/step,
so ~100 downward feeler rays maintain the 5 m ride height with wheel friction
(see [Flight](flight.md#turning)). On the ground, the shuttle settles flat to
the local terrain unless pitching up, rolling, or resting on a slope steeper
than 45°.

<div class="shots">
<figure><a href="screenshots/27-approaching-shuttle.png"><img src="screenshots/27-approaching-shuttle.png" alt="Player standing in front of the shuttle nose" loading="lazy"></a><figcaption>The shuttle resting level on its wheels.</figcaption></figure>
</div>

## Steps and safety nets

Physics steps at a fixed 60 Hz using the browser frame timestamp, with
rendering interpolating between the last two steps. Swept CCD activates whenever
an on-foot step exceeds ¾ capsule radius; terrain-loading holds and underground
rescues are detailed in [Planet LOD](planet-lod.md#keeping-bodies-above-ground).
