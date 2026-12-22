# Movement

The player on foot moves through simple shared physics.
The shuttle has its own flight model, with mass, engines, wings and wheels: see
[Flight](flight.md). Both feel the same gravity and the same air and water.

Each step, the walker's controls give a **push**, and then:

1. **Gravity** pulls it toward the planet's centre: 25 m/s² at sea level,
   falling off with the square of the distance.
2. **Thrust against resistance.** The push accelerates the body; resistance
   slows it. Resistance is drag from the medium it's in, proportional to
   that medium's density, plus friction on the along-ground part of the
   velocity while it touches the ground. The two are solved exactly over the
   step, so top speeds don't depend on the frame rate.

Nothing else stops a body. Its top speed is its thrust divided by its
resistance, and when the keys are released resistance brings it to rest. In
a vacuum nothing does: a body keeps its speed.

## Handling

Walking:

| | |
|---|---|
| Thrust | 78 m/s² |
| Control off the ground | 10 % |
| Drag in sea-level air | 0.42 /s |
| Ground friction | 10 /s |

So walking tops out at 7.5 m/s (11 m/s with Shift), and friction stops you in
about 0.3 s. A fall in air tops out at about 60 m/s.

## The medium

Medium density is measured relative to Earth's sea-level air:

- **Air** matches the sky's height (see [Atmosphere](atmosphere.md)). Launching
  a world syncs the air's top and scale height from the World Builder's
  **Atmosphere Height** setting: 4 km top and 500 m scale height by default,
  thinning by a factor of *e* every eighth of its height, with space above the
  top. Sea-level air density for movement and flight stays at 1× Earth,
  independent of the visual **Air Density** slider.
- **Water** below sea level is 25× as dense as sea-level air, so swimming and
  sinking are slow and a shuttle that ditches stops quickly.

## Orbit

From the spawn screen you can choose **Spawn on Ground** (`Enter`) or **Spawn
in Orbit** (`Shift + Enter`):

- **Spawn on Ground** sets the shuttle down at rest on the chosen spot with the
  player on foot beside it, facing it. Press `F` within 25 m to board.
- **Spawn in Orbit** starts aboard the shuttle with gear up and engines off, in
  a circular orbit 250 m above the higher of the atmosphere's top and the
  highest mountains.

Nothing stops a body in space, so a shuttle going fast enough sideways never
lands: a circular orbit at distance *r* from the centre needs √(g·R²/r), about
1.2 km/s just above the 4 km air, or about 5.8 minutes (nearly six minutes) per
orbit. How the shuttle flies (engines, fuel, wings, wheels, attitude hold), its
controls, the predicted path and the instrument panel are in [Flight](flight.md).

## Controls on foot

| Input | Action |
|---|---|
| `W` / `S` | Walk forward / back, relative to the camera |
| `A` / `D` | Walk left / right |
| `Shift` | Run (1.5×) |
| `Space` | Jump at 12 m/s (on the ground, or when wedged against a steep slope or wall) |
| `F` | Board the shuttle within 25 m, or disembark while aboard |
| `[` / `]` | Turn the time of day back / forward (works in the shuttle too) |

Pressing `F` while aboard steps out 14 m to the shuttle's right and 2 m up,
inheriting the shuttle's velocity — even in flight or orbit (EVA). For shuttle
controls, see [Flight](flight.md#controls).

## The body

The player is an animated character scaled to 2 m from soles to crown. The
[camera](rendering.md#camera) follows an eye-level point on the rig.

Walking animation blends the Idle, Walk and Run clips together and weights them
by speed, the way three.js's *skinning blending* example does:

| Speed | Plays |
|---|---|
| under 0.2 m/s | Idle |
| 0.2 to 2 m/s | Idle fading into Walk |
| 2 to 8 m/s | Walk |
| 8 to 10.5 m/s | Walk fading into Run |
| above 10.5 m/s (with Shift) | Run |

The weights follow the speed over about 0.1 s, so no change of gait jumps. Walk
and Run share one stride, lined up so the same foot leads in both. The legs
speed up with the body, up to 1.8× the clips' own pace. In the air they slow to
a fifth.

The clips have 30 keys a second, and the retargeted ones twitch: a toe folded by
50° between two keys and stopped dead. When the clips load, bone smoothing evens
out all looping rotation tracks except the thighs and calves, until no bone
changes its turning speed abruptly. Thighs and calves stay as recorded, since
together they hold the planted foot in place. Between keys the pose follows a
Catmull-Rom curve, which unlike a straight line doesn't change speed at every
key. The speed that drives the legs is eased too, as is whether the soles touch
the ground, so a small bump doesn't break the stride.

At this size and with these legs the feet hold the ground at 2.0 m/s (walk) and
5.1 m/s (run). The player moves at 7.5 and 11 m/s, so at full speed they slip.

See [Rendering](rendering.md#animated-meshes) for how vertices follow the bones.

## Collisions with the terrain

Terrain patches near the player and shuttle carry triangle-mesh colliders (see
[Planet LOD](planet-lod.md)). The player doesn't slide a physics shape over
them: every edge between two triangles would bump it. The feet follow the
ground instead. Each step a ray finds the ground where the body is about to be,
and the body rises or falls to meet it, so its speed is the same over bumps as
on a plain:

- **Slopes** up to 50° are walked at the same speed along the slope, and
  standing on one doesn't slide. Steeper ground is a wall going up and a slide
  coming down.
- **Walls** stop only the part of the motion into them.
- **Changing detail.** When a patch under the feet swaps to another level, the
  small height difference is closed over about 0.1 s.
- **The collider** is a frictionless capsule from 0.25 m above the soles up to
  the crown, so on walkable ground it touches nothing. It meets walls, steep
  slopes and the shuttle.

## The shuttle's shape

The shuttle's collider is built from its mesh, cut into 21 solid convex pieces
when it loads (about 0.1 s). They follow it to a few centimetres nearly
everywhere, so you can walk up to the fuselage or under the tail, and stand
on a wing. The player and the camera meet these pieces.

The ground doesn't. The hull lies over tens of thousands of ground triangles, and
testing them took the physics engine over 30 ms a step, twice what a frame has.
Some 100 hull sample points ("feelers") feel for the ground instead: the lowest
in every 3 m square under it, and the ones that stick out farthest in 40
directions. The ground never overhangs, so a ray straight down from each tells
how far it is, and velocity is adjusted just enough to keep them all above the
surface, with the wheels' friction: little along the nose, a strong grip
sideways (see [Flight](flight.md#turning)).

On the ground the shuttle tips over to lie flat on the plane closest to the
terrain under it. Settling pauses while you pitch up or roll (pitching down
does not stop it), and skips slopes steeper than 45°.

## Steps and safety nets

Physics runs at 60 steps a second whatever the frame rate. Frames draw bodies
interpolated between the last two steps, up to 1/60 s behind, so motion stays
even when frames and steps don't line up. Time is taken from the browser's
frame timestamp rather than when the callback begins running, which can be many
milliseconds later in a busy frame.

Three things keep bodies on top of the terrain:

- **Swept motion.** When the player on foot moves more than three quarters of
  the capsule's radius in a step, continuous collision detection (CCD) sweeps
  the capsule so a fast fall can't skip through the thin mesh between physics
  steps. Slower motion doesn't need it, and it's costly: it searches every
  collider again each step.
- **Waiting for ground.** A patch's collider can arrive a few frames after a
  body does, e.g. right after spawning, while the camera lands. A body on
  foot or parked, within 50 m of the ground with no collider below it, is
  held still until one loads.
- **Rescue.** A body that still ends up more than 4 m under the exact
  surface is lifted back on top of it.
