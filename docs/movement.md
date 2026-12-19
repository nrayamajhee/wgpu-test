# Movement

The player on foot and the shuttle have separate controls but move through
the same physics (`src/game/motion.rs`). Each step, a body's controls give a
**push**, and then:

1. **Gravity** pulls it toward the planet's centre: 25 m/s² at sea level,
   falling off with the square of the distance.
2. **Lift** (shuttle only) turns its velocity toward the nose, at a rate
   proportional to the air's density, like wings do. Speed is kept.
3. **Thrust against resistance.** The push accelerates the body; resistance
   slows it. Resistance is drag from the medium it's in, proportional to
   that medium's density, plus friction on the along-ground part of the
   velocity while it touches the ground. The two are solved exactly over the
   step, so top speeds don't depend on the frame rate.

Nothing else stops a body. Its top speed is its thrust divided by its
resistance, and when the keys are released resistance brings it to rest. In
a vacuum nothing does: a body keeps its speed.

## Handling

Each body has its own numbers (`Handling`):

| | Walking | Shuttle |
|---|---|---|
| Thrust | 78 m/s² | 40 m/s² |
| Control off the ground | 10 % | 100 % |
| Drag in sea-level air | 0.42 /s | 0.3 /s |
| Ground friction | 10 /s | 1.5 /s |
| Lift | none | 1.2 rad/s in sea-level air |

So walking tops out at 7.5 m/s (11 m/s with Shift), and friction stops you in
about 0.3 s. A fall in air tops out at about 60 m/s. The shuttle tops out
near 130 m/s in sea-level air and has no limit in space.

## The medium

`Environment` gives the medium's density at a point, relative to sea-level
air:

- **Air** thins by a factor of *e* every half of its height, and ends at the
  height of the planet's highest possible peak (its Strength). Above that is
  space.
- **Water** below sea level is 25× as dense as air, so swimming and sinking
  are slow and a shuttle that ditches stops quickly.

The fields (`air_density`, `scale_height`, `top`, `water_density`) can be
changed at any time through `Player::environment_mut`. Every body feels the
change from the next step.

## Orbit

When the camera lands after the spawn choice, the shuttle is sent along its
nose at the speed of a circular orbit at its height, √(g·R²/r): about 500 m/s
just above the peaks. That's about two minutes per orbit. It starts above the
air, so nothing slows it, and it circles the planet on gravity alone.

The shuttle's attitude is held relative to the horizon: as it moves over the
curved planet, its orientation turns with the local up, so a nose pointed
along the orbit stays along it.

To come down, hold `S`. That thrusts against the motion, so the orbit dips
into the air. Drag then bleeds off speed, lift lets the wings fly, and `W`
and the arrows fly it like a plane. Thrust back up to about
500 m/s above the air to orbit again.

## Controls

| Input | On foot | In the shuttle |
|---|---|---|
| `W` / `S` | Walk forward / back, relative to the camera | Thrust along / against the nose |
| `A` / `D` | Walk left / right | Turn the nose left / right |
| `↑` / `↓` | — | Tilt the nose down / up (like a flight stick) |
| `←` / `→` | — | Bank left / right |
| `Shift` | Run (1.5×) | 1.5× thrust |
| `Space` | Jump (when on the ground) | — |
| `F` | Board the shuttle within 25 m | Step out beside it, moving with it |

The shuttle's turn rates ease toward their top values (pitch 1.0, turn 1.6,
roll 1.8 rad/s) and back to zero on release. Turning only points the nose: in
the air the wings then swing the path after it (at up to 1.2 rad/s in
sea-level air, so a hard turn skids), but in space the shuttle keeps going the
way it was, and only thrust changes that. Its collider sweeps between
steps, so orbital speed can't carry it through the ground.
