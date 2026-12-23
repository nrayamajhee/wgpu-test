# Movement

Walking uses simple force-and-drag physics, while the shuttle uses its own mass,
engines, wings, and wheels (see [Flight](flight.md)). Both share the same
planet [`Gravity`](api/wgpu_test/game/motion/struct.Gravity.html), atmosphere,
and ocean ([`Environment`](api/wgpu_test/game/motion/struct.Environment.html)).

Each physics [`step`](api/wgpu_test/game/motion/fn.step.html) applies control
thrust alongside gravity (25 m/s² at sea level, inverse-square falloff) and
medium resistance (fluid drag plus ground friction). Both are solved
analytically over the step, keeping top speeds frame-rate independent while
preserving momentum in vacuum.

## Handling

| Walking parameter ([`Handling`](api/wgpu_test/game/motion/struct.Handling.html)) | Value |
|---|---|
| Thrust / air control | 78 m/s² / 10 % |
| Sea-level air drag / ground friction | 0.42 /s / 10 /s |
| Top speed (walk / sprint) | 2.5 m/s / 11 m/s (`Shift`; [`MovementSpeed`](api/wgpu_test/game/player/enum.MovementSpeed.html)) |
| Stopping time / terminal fall | ~0.3 s on ground / ~60 m/s in air |

### Physics & geometry constants

| System | Key constants |
|---|---|
| **Gravity** ([`Gravity`](api/wgpu_test/game/motion/struct.Gravity.html)) | 25 m/s² at sea level, inverse-square `g·(R/r)²` |
| **Player capsule** ([`Player`](api/wgpu_test/game/player/struct.Player.html)) | 2 m tall (collider 0.25 m above soles to crown), 12 m/s jump, swept CCD above ¾ radius/step |
| **Shuttle contact** ([`Shuttle`](api/wgpu_test/game/shuttle/struct.Shuttle.html)) | 21 convex pieces (player/camera), ~100 feeler rays (terrain), 5 m ride height, 45° settle limit |
| **EVA disembark** | Exits 14 m right, standing on the ground if there is any below, inheriting shuttle velocity |
| **Orbit spawn** | +250 m above air top (or tallest peak), ~1.2 km/s circular speed, ~5.8 min period |

## The medium

Medium density in [`Environment`](api/wgpu_test/game/motion/struct.Environment.html)
is measured relative to Earth's sea-level air:

- **Air** syncs its top and scale height from **Atmosphere Height** (default
  4 km top, 500 m scale height, thinning by *e* every eighth; vacuum above; see
  [Atmosphere](atmosphere.md)). Sea-level density stays 1× Earth regardless of
  the visual **Air Density** slider.
- **Water** below sea level is 25× denser than sea-level air, keeping swimming
  slow and braking a ditched shuttle quickly.

<div class="shots">
<figure><a href="screenshots/48-ocean-spawn-seabed.png"><img src="screenshots/48-ocean-spawn-seabed.png" alt="Player and shuttle on the dark blue seabed" loading="lazy"></a><figcaption>Under the sea, on the seabed.</figcaption></figure>
</div>

## The runway

Spawning on the **Ground** builds a runway and a hangar where you land: 800 m by 60 m,
long enough to take off from, running the way the shuttle's nose points, with the hangar on its left. You see them
on the land under the hovering shuttle while you choose, and turning the view turns
the runway.

They lie along the land, so there has to be room for them. Where there isn't, the hint
at the top turns red and says why, and **Spawn** does nothing:

| Not allowed | Limit |
|---|---|
| Steep land | Slopes over 5° under the runway and hangar |
| Uneven land | More than 4 m between its bumps and dips |
| Water | Any of it under the sea |

About half the land of the default world will do, mostly plains and coasts. The
runway's top clears the highest ground under it, so on uneven land its edges stand
up to a few metres high: take the car off slowly. The hangar is solid for now. Both
stay where they are in saved games.

## Orbit

Choose **Ground** or **Orbit** (`Tab` switches), then **Spawn** (`Enter`).
**Ground** starts you beside the shuttle, parked on [a runway](#the-runway) (press
`F` within 25 m to board). **Orbit** starts you
aboard with gear up and engines off, 250 m
([`ORBIT_MARGIN`](api/wgpu_test/spawn/constant.ORBIT_MARGIN.html)) above the
atmosphere or tallest peaks (placed by
[`set_down`](api/wgpu_test/spawn/fn.set_down.html) using
[`SpawnPlace`](api/wgpu_test/ui/app_state/enum.SpawnPlace.html) and
[`orbit_altitude`](api/wgpu_test/spawn/fn.orbit_altitude.html)).

In vacuum, sideways speed prevents landing: a circular orbit at radius *r*
needs √(g·R²/r) (~1.2 km/s above 4 km air, ~5.8 min per orbit). See
[Flight](flight.md) for engines, fuel, wings, attitude hold, and telemetry.

![Circular orbit, suborbital arc, and escape velocity around the planet](diagrams/movement-orbit.svg)

<div class="shots">
<figure><a href="screenshots/47-spawn-in-orbit.png"><img src="screenshots/47-spawn-in-orbit.png" alt="Shuttle in orbit on the night side with full fuel" loading="lazy"></a><figcaption>Spawn in Orbit: already circling at 4.25 km with a full tank.</figcaption></figure>
</div>

## Controls on foot

| Input | Action |
|---|---|
| `W` / `S` | Walk forward / back, relative to the camera |
| `A` / `D` | Walk left / right |
| `Shift` | Run (about 11 m/s, against 2.5 m/s walking) |
| `C` | Crouch, or stand up again (1.9 m/s, overrides `Shift`); boarding the shuttle ends it |
| `Space` | Jump at 12 m/s (on ground, or wedged against a steep slope or wall) |
| `R` | Look behind you while held |
| `V` | Reset the camera behind you |
| `F` | [Get in](#getting-in): the car within 4.5 m, the shuttle within 25 m; get out again |
| `Z` | Flip the car back onto its wheels, looking at it |
| `G` | [Customize the car](#customizing-the-car) while looking at it |
| `[` / `]` | Turn time of day back / forward (works aboard the shuttle too) |

Pressing `F` while aboard puts you 14 m to the shuttle's right, standing on the
ground as when you spawn. You face the way the shuttle does
and keep its velocity, even in flight or orbit (EVA; handled by
[`Player`](api/wgpu_test/game/player/struct.Player.html) from
[`InputState`](api/wgpu_test/input/struct.InputState.html)). For flight
controls, see [Flight](flight.md#controls).

<div class="shots grid">
<figure><a href="screenshots/18-jumping.png"><img src="screenshots/18-jumping.png" alt="Player in mid-air above grass" loading="lazy"></a><figcaption>Jumping with <code>Space</code>.</figcaption></figure>
<figure><a href="screenshots/39-spacewalk.png"><img src="screenshots/39-spacewalk.png" alt="Player floating in space beside the shuttle" loading="lazy"></a><figcaption>Stepping out in orbit with <code>F</code>.</figcaption></figure>
</div>

### Getting in

Near enough to get in, a prompt stands in the world by the car or the shuttle: a
white key with what it does, **F** Enter, and at the car **G** Customize below it.
The keys work only on what you're looking at, whose prompt is bright; turn the camera
to choose. A dim prompt is in reach but not looked at.

## Driving

Landing on the ground, a car is parked a few steps to your right. `F` gets in
from within 4.5 m, and you can see yourself at the wheel through the windows, turning it as
you steer. `F` again
gets out at its left door, the driver's. Left moving, it rolls on by itself until it
stands, and then its brakes hold it. Spawning in orbit, the car's
[aboard the shuttle](#taking-the-car-along).

| Input | Action |
|---|---|
| `W` | Drive forward |
| `S` | Brake all four wheels evenly, then once stopped, back up (to 36 km/h) |
| `Space` | Handbrake: locks the back wheels only, to swing the tail out |
| `A` / `D` | Steer left / right |
| `H` | Next drive mode: FWD, RWD, AWD |
| `T` | Traction control on / off |
| `C` | Regen or Coast: what letting go does |
| `R` | Look behind while held |
| `V` | Reset the camera behind the car |
| `F` | Get out |

It reaches 100 km/h in about 2.5 s and 255 km/h (158 mph) at sea level, from where it
stops in some 130 m. That isn't a set limit: it's where air and ground take all of the
motor's 300 kW.

- **Air** is the shuttle's, as thick as Earth's at sea level, but half as thick every
  350 m up. In half the air it goes 300 km/h (190 mph).
- **Ground** resists by 5% of the car's weight, as grass and earth do, and gravity here is 2.5
  times Earth's.
- **Hills** count too: faster down, slower up.

Let go of the keys and it slows to a stop and holds itself there,
as it does parked, on slopes up to about 40°. Steeper ground is loose, and it slides.

On the level its tyres slide before it tips over, but across a steep slope, or tripped
by a bump, it can roll. On its side, steer toward the ground (`A` or `D`, as the prompt
says): the front wheel digs in and pushes it back onto its wheels. On its roof the wheels
face the sky and can't help: get out with `F`, look at it, and once it lies still, `Z`
flips it back. It can't be entered on its side or roof.

The [`Vehicle`](api/wgpu_test/game/vehicle/struct.Vehicle.html) shares only its
way of feeling the terrain with the shuttle. Everything else comes from its four
wheels:

```mermaid
flowchart LR
    Ray["Ray down from each wheel"] --> Spring["Spring and damper: holds up its corner"]
    Spring -- "load on the wheel" --> Tyre["Tyre: grips up to that load"]
    Keys["Engine, brakes, steering"] --> Tyre
    Spring --> Body["Car's speed and turning"]
    Tyre --> Body
```

- **Springs** sink 13 cm under the car's weight and settle after about one bob,
  so it leans out of turns, dives under braking and flies off crests.
- **Tyres** push along the ground with at most the load they carry. Braking and
  turning share that grip: ask for more and the car slides.
- **Steering** turns the wheels less the faster you go, so holding a key takes
  the tightest turn the tyres can hold instead of spinning you round.
- **Air and water** slow it as they do everything else; under water it manages
  about 50 km/h.

### Drive modes and traction control

| Mode | Driven wheels | How it drives |
|---|---|---|
| **FWD** | Front | Slowest away, as pulling off lifts the weight from them; runs wide under power |
| **RWD** | Rear | Quick away; the tail steps out if you give it too much in a turn |
| **AWD** | All four | Most grip, and best up hills; what it starts with |

**Traction control** (**TC**) holds back the motor so the driven tyres never
spin, and keeps their grip for steering first. Without it, asking for more than
they can hold spins them: they pull less and hardly steer until you ease off.

**Regen** and **Coast** say what letting go of `W` does. In **Regen**, which it
starts with, the motor slows the car by up to 2.5 m/s² and charges the battery
a little. In **Coast** only the air and the ground slow it, and it charges
nothing. Braking with `S` charges in both: the motor takes up to 60 kW,
and the brake pads do the rest. Slowing gently therefore puts back more than stopping hard.

The handbrake is for tight corners. Steer in, then pull it with `Space`: the back tyres
lock and slide, so the tail swings round, while the front wheels keep rolling and
steering. Let go and press `W` to pull out of it, steering into the slide to catch it.
It takes the motor off while it's on, and charges nothing. In a straight line it stops
the car far more slowly than `S`.

All three settings are kept in saved games. A save also keeps which way you, the car and
the shuttle face and how they're turning, and where the camera looks.

### The panel

The car is electric, so there are no gears or revs to watch. While you drive, the
card at the bottom left has power, speed, range, the drive mode, Regen / Coast and
traction control; the
one at the bottom right has heading and the battery:

| Reading | What it shows |
|---|---|
| **Pwr** | Share of the motor's 300 kW in use |
| **Speed** | In mph or km/h ([Units](world-builder.md#settings)), negative backing up |
| **Range** | How far (miles or km) the charge goes the way you've been driving; green while the battery is charging |
| Compass | Heading |
| **Bat** | Charge left, amber under 20%; light runs up it while it is charging |
| **FWD / RWD / AWD**, **Regen / Coast**, **TC** | The drive mode, what letting go does, and traction control (lit while on); click them or press `H`, `C` and `T` |

Pulling away uses little power, though the pull is strongest: power is pull times
speed, and reaches 100% at about 65 km/h. A full battery (20 kWh) lasts under 3
minutes flat out, or about 37 km (23 miles) at 70 km/h. Slowing by the motor puts
back up to 40% of the energy it takes out, at up to 60 kW. Nothing else
charges it but the shuttle: within 30 m of it, or aboard, it gains 2% a second. Run out
farther away and you walk back, or bring the shuttle to the car.

### Taking the car along

With the shuttle standing still on the ground and the car within 30 m of it, `X` stows
the car: on foot within 25 m of the shuttle, where its prompt says **Stow car**, or from
the pilot's seat, where **Stow Car** is lit on the flight panel. The car flies with you, charging,
keeps its paint, and stays aboard in saved games. It adds its 1.2 t to the shuttle's
mass, so you climb a little slower and get about 1% less out of a full tank.

After landing somewhere else, `X` again (**Drop car**), from the seat or on foot beside
the shuttle, puts it down ahead of the right wing. The panel's button is faint when
neither is possible: in the air, rolling, with the car too far off, or where the ground
beside the shuttle is too steep to park on.

### Customizing the car

`G`, beside the car and looking at it, takes the camera to it and frees the mouse:
drag to look around it, and `Cmd`/`Ctrl` + scroll or pinch to zoom. The **Car** card on
the left has buttons for Boost Blue, Red, Black, White and Orange, and a **Custom color**
picker for anything else, as on the World Builder's **Vehicle** tab. The world
goes on, but the driving and walking keys do nothing until `G` again goes
back to you. The choice is kept for new games, and each saved game keeps its own.

## The body

The player character stands 2 m tall from soles to crown, with the
[camera](rendering.md#camera)
([`Chase`](api/wgpu_test/game/chase/struct.Chase.html)) tracking an eye-level
point on the [`Rig`](api/wgpu_test/renderer/rig/struct.Rig.html).
[`Gait`](api/wgpu_test/game/gait/struct.Gait.html) blends the character's
[`Clip`](api/wgpu_test/renderer/rig/struct.Clip.html)s smoothly, by
what the player is doing:

| State | When | Clip |
|---|---|---|
| Idle | Under 0.2 m/s, fading into Walk up to 1.5 m/s | Idle |
| Walk | 1.5 to 3 m/s, fading into Run up to 5.5 m/s | Walk |
| Run | Above 5.5 m/s (with `Shift`) | Run Female |
| Crouch | After `C`, until `C` again | Crouch Idle, or Crouch Walk when moving |
| Jump | Jumping, or falling for over 0.15 s | Jump Start when standing or walking, Run Jump when running |
| Land | Landing with no direction key held, until you press one or crouch | Jump Land |

```mermaid
stateDiagram-v2
  state "On foot (Idle, Walk, Run)" as Foot
  Foot --> Crouch: C
  Crouch --> Foot: C
  state "Run Jump" as RunJump
  Foot --> Jump: Space or a fall, standing or walking
  Foot --> RunJump: Space or a fall, running
  Crouch --> Jump: Space or a fall
  Jump --> Land: no direction key held
  RunJump --> Land: no direction key held
  Land --> Foot: after 0.9 s, or a direction key
  Jump --> Foot: going on
  RunJump --> Foot: going on
```

Jump follows vertical speed, not a clock: it starts at take-off, is halfway
through at the top, and ends when the character comes down as fast as it left.
In a longer fall it holds its last pose. What you were doing at take-off picks
the clip, whatever your speed in the air.

The landing goes by what you want next, not by the jump. Hold a direction key and
the jump blends straight into the walk or run; let go and it blends into Jump
Land, however fast you were.

Blends ease in as well as out, over about a fifth of a second.

Crouching slows you to about 1.9 m/s. The collision capsule stays its full
height, so it doesn't fit you under anything lower.

Walk, Run, and Crouch Walk share aligned strides so the same foot always leads.
Legs speed up with the ground so the feet grip it, to at most two strides a
second. Walking stays within that; the run clip is of a slower run than 11.2 m/s,
so at full speed the feet slide a little rather than whirl. In the air they slow
to 0.2×.

Retargeted clips can twitch from one key to the next, so loading smooths
looping rotation tracks except thighs and calves, which anchor planted feet.
Catmull-Rom curves plus eased speed and ground contact keep bumps from breaking
stride (see [Rendering](rendering.md#animated-meshes)).

<div class="shots grid">
<figure><a href="screenshots/16-walking.png"><img src="screenshots/16-walking.png" alt="Player walking through grass" loading="lazy"></a><figcaption>Walking.</figcaption></figure>
<figure><a href="screenshots/17-sprinting.png"><img src="screenshots/17-sprinting.png" alt="Player running through grass" loading="lazy"></a><figcaption>Running with <code>Shift</code>.</figcaption></figure>
</div>

## Collisions with the terrain

Nearby terrain patches carry triangle-mesh colliders
([`LeafCollider`](api/wgpu_test/world/planet/enum.LeafCollider.html); see
[Planet LOD](planet-lod.md)). Rather than dragging a physics shape over noisy
triangle edges, a downward ray finds the upcoming ground height each step so
walking speed stays even over bumps.

| Terrain interaction | Behavior |
|---|---|
| **Slopes (≤ 50°)** | Walked at full speed without sliding; steeper slopes block ascent and slide downward |
| **Walls** | Cancels only the velocity component pointing into the surface |
| **LOD swaps** | Smoothly closes small height steps over ~0.1 s when terrain detail changes |
| **Body capsule** | Frictionless capsule (driven via [`Body`](api/wgpu_test/game/motion/struct.Body.html)) from 0.25 m above soles to crown; contacts walls, steep slopes, and the shuttle |

## The shuttle's shape

![Spherical walking mechanics and shuttle ground feelers](diagrams/sphere-movement-and-feelers.svg)

At load time (~0.1 s), [`Shuttle`](api/wgpu_test/game/shuttle/struct.Shuttle.html)
decomposes the shuttle mesh into 21 convex hull pieces accurate to a few
centimeters. The player and camera collide against these pieces so you can walk
under the tail or stand on a wing.

Testing the hull against thousands of terrain triangles took over 30 ms per
step. Instead, ~100 downward feeler rays
([`Felt`](api/wgpu_test/game/player/struct.Felt.html): lowest per 3 m square
plus farthest in 40 directions) maintain the 5 m ride height with wheel
friction (see [Flight](flight.md#turning)).

On the ground, the shuttle settles flat against the local terrain plane unless
pitching up, rolling, or sitting on a slope steeper than 45° (pitching down does
not pause settling).

<div class="shots">
<figure><a href="screenshots/27-approaching-shuttle.png"><img src="screenshots/27-approaching-shuttle.png" alt="Player standing in front of the shuttle nose" loading="lazy"></a><figcaption>The shuttle resting level on its wheels.</figcaption></figure>
</div>

## Steps and safety nets

Physics steps at a fixed 60 Hz in
[`run_loop`](api/wgpu_test/fn.run_loop.html) using the browser's frame
timestamp rather than callback start time. Rendering interpolates between the
last two steps (up to 1/60 s behind) so motion stays smooth at any refresh
rate.

| Safety net | Trigger & behavior |
|---|---|
| **Swept CCD** | Runs when an on-foot step exceeds ¾ capsule radius, preventing fast falls from tunneling thin meshes |
| **Waiting for ground** | Holds an on-foot or parked body within 50 m of ground until a terrain collider loads below |
| **Surface rescue** | Lifts any body more than 4 m under the exact [`TerrainSampler`](api/wgpu_test/world/planet/struct.TerrainSampler.html) surface back on top |
