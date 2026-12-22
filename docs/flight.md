# Flight

The shuttle flies by its own controls, separate from walking: `Player` only
boards and leaves it with `F`, and while you're aboard it hands the keys to the
shuttle's `Flight` (`src/game/flight.rs`). Everything it does is a force over
its mass, or a turning force over its inertia: nothing is set directly.

## Controls

| Input | Action |
|---|---|
| `W` | Open the throttle |
| `S` | Close the throttle. On the ground: brake, then, once stopped, reverse the engines and back up |
| `A` / `D` | Turn the nose left / right (yaw: the weakest turn) |
| `↓` / `↑` | Nose up / down, like a flight stick |
| `←` / `→` | Bank left / right |
| `T` | Stability assist on / off |
| `G` | Gear down / up (can't be raised while standing on it) |
| `M`, or the panel's toggle | Arcade / Manual throttle |
| `F` | Step out beside the shuttle |

### Throttle modes

The panel's **Throttle** toggle (or `M`) picks how `W` and `S` work it. The
choice is remembered in the browser.

- **Arcade** (the default): holding `W` opens the throttle (fully in 2 s).
  Let go and it eases back to idle, so the shuttle slows down by itself.
  Holding `S` closes it quickly.
- **Manual**: `W` and `S` move the throttle, and it stays wherever you leave
  it. Flying means setting it and adjusting it.

In both, `S` on the ground brakes while rolling forward. Held once stopped with
the throttle closed, it reverses the engines (up to 15% of full thrust) and
backs the shuttle up. Stopped on the ground at idle, the brakes hold it still,
even on a slope.

## Engines and fuel

| | |
|---|---|
| Mass | 80 t empty, 145 t with full tanks (65 t of fuel) |
| Full thrust | 1.15 × the full shuttle's weight at sea level (gravity is 25 m/s²) |
| A full tank lasts | About a minute at full throttle |
| Change in speed from full tanks | About 2.4 km/s |

With full tanks, flying straight up is slow: it climbs at about 4 m/s².
The usual way up is a run along the ground, a lift-off, and a climb at an
angle. As fuel burns, the shuttle gets lighter and speeds up faster. When the
tanks run dry the engines stop. The panel warns below 10%.

Landed, stopped, at idle, the tanks refill (5% a second), wherever it is.

Low orbit over this planet needs about 1.2 km/s (4,300 km/h), and escaping it
for good 1.8 km/s. The thick low air and gravity take their share on the way up.
A climb that turns toward the horizon reaches orbit with about a quarter of the
fuel left, enough to come back down. Climbing straight up wastes most of it.
One way up:

1. Full throttle along the ground; at about 450 km/h pull the nose up (`↓`).
2. Raise the gear (`G`), and climb at about 40°, lowering the nose as you climb.
3. When the path's **Highest** reads about 20 km, close the throttle and level
   the nose. Coast up.
4. Near the top, open the throttle along the horizon until the panel reads
   **In orbit**.

## Wings

The air's push grows with its density and the speed squared (pressure
q = ½ρv²). Air is 1.225 kg/m³ at sea level, thinning by *e* every kilometre, and
ends 8 km up (the [sky's](atmosphere.md) air).

- **Lift** = q × 250 m² × C<sub>L</sub>, across the airflow. C<sub>L</sub> grows
  with the angle of attack (3.5 per radian) up to the stall at 18°. Past it the flow
  breaks away, and lift falls to about half within 9°, then to a flat plate's.
- **Drag** = q × 250 m² × (0.08 + 0.03 with the gear down + 0.17 C<sub>L</sub>² +
  1.2 sin² of how far the hull is turned across the air). Lifting costs drag, and
  so does flying sideways or tail first.
- **Side force**: the fin and hull push back against sideslip.

So taking off needs speed. At full throttle the shuttle lifts off after a run
of about 650 m, at around 620 km/h, once its nose is up. Pulling the nose too
far stalls it: the panel's AoA turns red and **STALL** lights up.

## Turning

Each axis turns at its control's turning force over the shuttle's inertia:

| | Pitch | Yaw | Roll |
|---|---|---|---|
| Control surfaces at 540 km/h at sea level (rad/s²) | 1.2 | 0.35 | 2.2 |
| Thrusters, anywhere (rad/s²) | 0.25 | 0.1 | 0.35 |

The surfaces bite as the air pressure grows (up to three times that at more
pressure), so they're sluggish when slow, firm when fast, and do nothing in
space. There only the small thrusters turn it. In the air it also:

- **Damps its own turning**, more the faster it flies.
- **Weathervanes**: the tail swings the nose into the airflow, in pitch and
  yaw.

On the ground the wheels steer the nose (`A`/`D`), keep it from banking or
tipping nose-down, and hold it against the wind. They roll freely along the
nose (1.5% of the weight as friction) and grip sideways (90%). The brakes
take 35%. With the gear up it slides on its belly (50%).

### Stability assist

With stability assist on (`T`, on by default) the shuttle holds the attitude it
was in when you let go of the keys, relative to the horizon. As it moves over
the curved planet that attitude turns with the local up, so a nose pointed
along an orbit stays along it. It works with the same surfaces and thrusters,
and no harder than they can. In thick air at a steep angle the air can win, and
the nose drops. While you steer on one axis, it stops turning on the others.

Off, nothing holds it. In the air the nose weathervanes into the airflow. In
space it keeps whatever spin it had, fixed among the stars.

## The predicted path

About ten times a second (`FlightWatch`), the same physics runs ahead from where
the shuttle is, without the pilot (`Flight::predict`). Steps are short near the
ground and in the air, and long above it. It stops after going once round the
planet, on meeting the ground, or after an hour. It's drawn as lines that keep
their width on screen, hidden by the ground in front of them
(`trajectory.wgsl`):

- **Blue**: coasting from now with the engines cut. With assist on, the
  attitude is held to the horizon; off, the nose follows the airflow. In
  vacuum it's the exact orbit.
- **Orange**: holding the current throttle along the nose for 30 s (or until
  the tanks run dry), then coasting. Shown while the engines push.
- **Markers** on the blue line: highest (blue), lowest (white), and where it meets the
  ground (red).

Low in thick air, with assist holding the nose, the prediction lands within
about 10% of where the flight actually does. Coasting freely, or in vacuum, it's
closer. Prediction and panel take about 0.2 ms a frame.

## The panel

While you're in the shuttle, its instruments sit at the bottom centre
(`FlightPanel`):

| | |
|---|---|
| THR | Throttle, with reverse below the line |
| Speed | In km/h: through the air (the planet doesn't turn, so also relative to the ground), along the ground at sea level, climb rate (m/s), and what an orbit at this height needs |
| Altitude | Above sea level, and above the ground under it; the mass now |
| Attitude | Pitch and bank against the horizon, heading from north (the planet's +Y pole), angle of attack, and g-load along the shuttle's up (in surface gravities; 1 standing still on the ground) |
| Path | Highest and lowest points of the coasting path and when, impact time, **In orbit** once it goes round without coming down, **Escaping** once it's fast enough to leave for good |
| FUEL | What's left |

Below them are the switch lights (assist, gear, brakes, stall, low fuel) and
the throttle mode toggle. The mouse is captured while flying: pause (`Esc`) to
click the toggle, or press `M`.

Near a pole, heading changes quickly; crossing one swings it by 180°.
