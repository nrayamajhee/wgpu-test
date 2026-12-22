# Flight

The shuttle flies by its own controls, separate from walking: press `F` to
board or step out beside it, and while you're aboard the flight controls take
over. Everything it does is a force over its mass, or a turning force over its
inertia: nothing is set directly.

## Controls

| Input | Action |
|---|---|
| `W` | Open the throttle |
| `S` | Close the throttle. Once closed: reverse thrust, to slow down (on the ground, in the air or in space), then on the ground back up |
| `C` | Wheel brakes, on the ground |
| `A` / `D` | Turn the nose left / right (yaw: the weakest turn) |
| `↓` / `↑` | Nose up / down, like a flight stick |
| `←` / `→` | Bank left / right |
| `H`, or the panel's attitude hold control | Attitude hold mode: Off → Hold → Prograde → Retrograde → Inertial → Off |
| `Q` / `E`, `R` / `V` | Thrusters off the ground: strafe left / right, up / down |
| `G` | Gear down / up (can't be raised while standing on it) |
| `T`, or the panel's throttle button | Auto / Hold throttle |
| `L`, or the panel's Path button | Show / hide the predicted path |
| `F` | Step out beside the shuttle |

### Throttle modes

The panel's throttle button (**Auto Thr** or **Hold Thr**, or `T`) picks how
`W` and `S` work it. It's lit blue on **Hold** and gray on **Auto**. The choice
is remembered in the browser.

- **Auto** (the default): holding `W` opens the throttle (fully in 2 s).
  Let go and it eases back to idle, so the shuttle slows down by itself.
  Holding `S` closes it quickly.
- **Hold**: `W` and `S` move the throttle, and it stays wherever you leave
  it. Flying means setting it and adjusting it.

In both, `S` held with the throttle closed fires reverse thrust (up to 15% of
full thrust), pushing back along the nose, anywhere. On the ground it slows
the roll, as an airliner's thrust reversers do after landing, and once
stopped backs the shuttle up. In flight, in the air or in space, it slows
down without turning round.

The wheel brakes are their own key, `C`, held, on the ground: they stop the
shuttle without reverse thrust, so it stays stopped. Stopped on the ground
at idle, the brakes hold it still by themselves, even on a slope.

Reverse thrust burns fuel as the engines do,
and the throttle gauge shows it in red below the line. For a big slowdown,
turning tail first (**Retro**) and opening the throttle is almost seven times
stronger.

## Engines and fuel

| | |
|---|---|
| Mass | 80 t empty, 180 t with full tanks (100 t of fuel) |
| Full thrust | 1.15 × the full shuttle's weight at sea level (gravity is 25 m/s²) |
| Wing | 310 m², 580 kg on each with full tanks, as the real shuttle |
| A full tank lasts | About 80 s at full throttle |
| Change in speed from full tanks | About 3.2 km/s |

The empty mass is about a space shuttle orbiter's (78 t). The engines and
the wing are sized for the shuttle with full tanks, so a bigger tank needs a
bigger push and a bigger wing, and gets them: with full tanks it speeds up,
climbs and takes off just as it would with a smaller one, and only goes
further. A tidy climb from lift-off (600 km/h, 200 m up) that turns toward
the horizon reaches orbit with about two fifths of the fuel left (about
1.7 km/s), enough to come back down or to try again. With 65 t, it had about
a quarter (0.8 km/s), which the run along the ground and a less tidy climb
used up before orbit.

With full tanks, flying straight up is slow: it climbs at about 4 m/s².
The usual way up is a run along the ground, a lift-off, and a climb at an
angle. As fuel burns, the shuttle gets lighter and speeds up faster. When the
tanks run dry the engines stop. The fuel gauge turns amber below 20%.

Landed, stopped, at idle, the tanks refill (5% a second), wherever it is.

Low orbit over this planet needs about 1.2 km/s (4,300 km/h), and escaping it
for good 1.8 km/s. The thick low air and gravity take their share on the way up.
A climb that turns toward the horizon reaches orbit with about two fifths
(~40 %) of the fuel left, enough to come back down. Climbing straight up wastes
most of it. (To start in space right away, choose **Spawn in Orbit** with
`Shift + Enter` on the spawn screen — see [Movement](movement.md#orbit).)
One way up:

1. Full throttle along the ground; at about 450 km/h pull the nose up (`↓`).
2. Raise the gear (`G`), and climb at about 40°, lowering the nose as you climb.
3. When the path's **Highest** reads a few kilometres over the panel's
   Orbit **Lowest** (4 km by default), close the throttle and level
   the nose. Coast up.
4. Near the top, open the throttle along the horizon until the panel reads
   **In orbit**.

Don't overdo it. From 90% of the speed that leaves the planet for good
(escape speed; a circular orbit is about 71% of it), a card at the top
centre, as the stall note, reads **NEAR ESCAPE** in amber, and past it
**ESCAPING** in red, with the `H` key: pick **Retro** with it and open the
throttle to slow back into orbit. It stays while it lasts, going again under 88%.

## Wings

The air's push grows with its density and the speed squared (pressure
q = ½ρv²). Air density at sea level is fixed at Earth's value (1.225 kg/m³),
independent of the visual **Air Density** slider; its top and scale height
follow the World Builder's **Atmosphere Height** setting (4 km top and 500 m
scale height by default, thinning by *e* every eighth of its height — see
[Atmosphere](atmosphere.md)). The planet is at
1:100 but the shuttle at 1:1: this is about four times as deep as Earth's
air would be at 1:100, so that the wings fly. Holding level takes about
850 km/h over the highest mountains (319 m) and about 1,700 km/h at 1 km.
Above 2 km or so the wings barely help; it's a spacecraft there.

- **Lift** = q × 310 m² × C<sub>L</sub>, across the airflow. C<sub>L</sub> grows
  with the angle of attack (3.5 per radian) up to the stall at 18°. Past it the flow
  breaks away, and lift falls to about half within 9°, then to a flat plate's.
- **Drag** = q × 310 m² × (0.08 + 0.03 with the gear down + 0.17 C<sub>L</sub>² +
  1.2 sin² of how far the hull is turned across the air). Lifting costs drag, and
  so does flying sideways or tail first.
- **Side force**: the fin and hull push back against sideslip.

So taking off needs speed. At full throttle the shuttle lifts off after a run
of about 650 m, at around 620 km/h, once its nose is up. Pulling the nose too
far stalls it: the panel's AoA and **Stall** line turn red, and for 2 s a
note in a card at the top centre, like the spawn point prompt and the
climate map legends, reads
**STALLING** with the `↑` `↓` pitch keys: `↑` pushes the nose down, out of it.

## Turning

Each axis turns at its control's turning force over the shuttle's inertia:

| | Pitch | Yaw | Roll |
|---|---|---|---|
| Control surfaces at 540 km/h at sea level (rad/s²) | 1.2 | 0.35 | 2.2 |
| Thrusters, off the ground (rad/s²) | 0.25 | 0.1 | 0.35 |

The surfaces bite as the air pressure grows (up to three times that at more
pressure), so they're sluggish when slow, firm when fast, and do nothing in
space. There only the small thrusters turn it, gently: a fifth of the
surfaces' pitch and roll, under a third of the rudder's yaw. The panel's
**RCS** row (under AoA) names the axes the thrusters are turning, in amber
(**Pitch · Yaw · Roll**), whenever control torque exceeds 10 % of that axis's
authority and the thrusters supply at least 50 % of the turning force there: in
space, or slow and high where the air is thin.

Off the ground the thrusters also **strafe**: `Q` / `E` push left / right
and `R` / `V` up / down, along the shuttle's own axes, about 0.6 m/s² (~1.3
m/s² with the tanks dry), for lining up rather than changing orbit. They burn
fuel, and the RCS row shows **Strafe** while they push. In the air it also:

- **Damps its own turning**, more the faster it flies.
- **Weathervanes**: the tail swings the nose into the airflow, in pitch and
  yaw.

On the ground the wheels steer the nose (`A`/`D`), keep it from banking or
tipping nose-down, and hold it against the wind. They roll freely along the
nose (1.5% of the weight as friction) and grip sideways (90%). The brakes
take 35%. With the gear up it slides on its belly (50%).

The nose wheel steers like a car's: it turns the shuttle only while it rolls,
and no tighter than a 40 m radius. Standing still it can't turn at all; at
20 km/h it yaws at most about 8°/s; faster, the steering's own strength
(1.5 rad/s²) limits it. Rolling backwards on reverse thrust, `A` swings the
nose right, as a car backing up does. The thrusters don't work on the ground,
and with the gear up nothing steers it but the rudder, once fast enough.

### Attitude hold

Attitude hold (`H`, or the panel's **Off | Hold | Pro | Retro | Inert**
control) keeps the shuttle pointed somewhere once you let go of the keys. It
has five modes; `H` steps through them in that order, round to Off again. A
new flight starts on **Hold**, and saved games keep the mode.

Every mode but Off works the same way, and only what it points at differs.
On each axis you aren't steering it pulls toward its target and stops the
spin, with the same surfaces and thrusters you have, and no harder than they
can: in thick air at a steep angle the air can win. While you steer on one
axis it stops turning on the others; let go and it takes up its target again.
On the ground the wheels hold the shuttle, in every mode alike.

| Mode | Holds | For |
|---|---|---|
| **Off** | Nothing. In the air the nose weathervanes into the airflow; in space it keeps whatever spin it had | Flying by hand |
| **Hold** | The attitude you let go at, relative to the horizon, with the wing leveler | Cruising |
| **Pro**grade | The nose along the velocity, wings level with the horizon | Climbing, and raising an orbit |
| **Retro**grade | The nose against the velocity, wings level with the horizon | Braking for re-entry |
| **Inert**ial | The attitude you let go at, fixed among the stars | Pointing somewhere fixed in space |

**Hold** carries its attitude with the local horizon: as the shuttle moves over
the curved planet the horizon turns, and the held attitude turns with it, so a
nose pointed along an orbit stays along it. Like a light aircraft's autopilot,
it also levels the wings. Let go of roll (`←`/`→`) in the air with the shuttle
banked less than 10°, and it rolls back to wings level with the horizon,
keeping the pitch and heading. It rolls at up to 3°/s, easing off as the wings
come level, so it never snaps or overshoots: from 6° it's within a degree in
about 2 s. A steeper bank is held as it is, as an airliner's attitude hold
does. Steering roll stops the leveling until you let go again; steering pitch
or yaw doesn't. It doesn't level on the ground, or with the nose within 15° of
straight up or down, where the bank means little. Only Hold levels the wings
this way.

**Prograde** and **Retrograde** aim along the velocity relative to the planet
(which doesn't turn): the nose along it or straight against it, and the
wings level with the horizon. With the velocity within 5° of straight up or
down, where level means little, they keep the roll the shuttle has. As
gravity and the air bend the path the aim turns, and the hold turns with it
rather than lagging behind. Slower than 1 m/s, where the velocity points
nowhere much, they hold as Hold does. Prograde puts the engines' push all
into speed along the path; in the air it flies at no angle of attack, so the
wings don't lift. Retrograde puts it all into slowing down. In vacuum it
swings the shuttle round in under a minute; in thick air the airflow, which
swings the nose the other way, can win.

**Inertial** holds the attitude you let go at fixed among the stars: it isn't
carried with the horizon, and the wings aren't leveled. A quarter of the way
round an orbit, a nose let go along the horizon points straight up from the
ground.

## The predicted path

![Shuttle aerodynamic forces and predicted trajectory](diagrams/flight-forces.svg)

About ten times a second, the same physics runs ahead from where the shuttle
is, without the pilot. Steps are short near the ground and in the air, and long
above it. It stops after going once round the planet, on meeting the ground, or
after an hour. Lines are computed only when airborne or rolling faster than
40 m/s, and drawn at a fixed screen width, hidden by the ground in front of
them:

- **Blue**: coasting from now with the engines cut. The attitude is as the
  attitude hold mode holds it, taken as reached at once: held to the horizon
  (Hold), fixed among the stars (Inertial), along or against the predicted
  velocity (Prograde, Retrograde); Off, the nose follows the airflow. In
  vacuum it's the exact orbit.
- **Orange**: holding the current throttle along the nose (or the reverse
  thrusters against it) for 30 s, or until the tanks run dry, then coasting.
  Shown whenever throttle or reverse thrust exceeds 2 % and fuel remains.
- **Markers** on the blue line: highest (blue), lowest (white, omitted when the
  path impacts the ground), and where it meets the ground (red). Highest and
  lowest markers less than 1 s ahead are skipped so they don't sit on top of
  the shuttle. On a path that leaves for good (ending neither down nor round,
  fast enough there that gravity can't bring it back), a violet dot marks where
  the hour's prediction ends, in place of the highest marker, which is the same
  point.

Whenever **Path** (`L`) is toggled on, a key to the lines sits at the bottom
centre of the screen, between the flight panel's cards (shifting up whenever
the `Shift + scroll` FOV readout shows there): a short bar for each line
(Coasting, Powered) and a dot for each marker (Highest, Lowest, Impact,
Escape), in the colors drawn.

Low in thick air, with attitude hold keeping the nose (Hold or Prograde), the
prediction lands within about 10% of where the flight actually does. Inertial
hold falling into thick air loses to it, and there the prediction is no
guide. Coasting freely, or in vacuum, it's
closer. Prediction and panel take about 0.2 ms a frame.

## The panel

While you're in the shuttle, its instruments sit in two cards
in the bottom corners, the middle left clear for the shuttle. The left card is
for flying it: the throttle gauge down its full height, as the fuel gauge's,
the attitude indicator beside it, then Speed, Altitude and Orbit with lines
between them, the attitude hold control along the top and the switches along
the bottom. The right card mirrors
it: where it's going, how it's flying and what it has left, Path, Attitude
and Status with lines between them, then the heading indicator, and the fuel
gauge down its full height. The two cards are always the same height, the
taller one's: the other's sections keep to the top, a gap under them, and
its gauge runs the full height, so the throttle and fuel gauges match.
The sections are key/value lines, all one size
(gray names, white values). The cards stay while paused, showing the last
reading.

| | |
|---|---|
| Thr | Throttle, with reverse below the line |
| Fuel | What's left of the fuel (amber below 20%) |
| Speed | In km/h: through the air (the planet doesn't turn, so also relative to the ground), along the ground at sea level, and climb rate (m/s) |
| Altitude | Above sea level, and above the ground under it |
| Attitude | Angle of attack, and **RCS**: firing thrusters in amber (shown on an axis when control torque exceeds 10 % of authority and thrusters supply at least 50 % of it, plus **Strafe** while strafing; pitch and bank are on the attitude indicator, heading on the heading indicator) |
| Path | Highest and lowest points of the coasting path and when, then one line for how it ends: impact time, **In orbit** once it goes round without coming down, or **Escaping** once it's fast enough to leave for good. Rows don't come and go, so the panel keeps its size |
| Orbit | The speed a circular orbit at this height needs, and the **Lowest** height an orbit can go round at: the top of the air, or the highest ground if that's higher (below it drag or the mountains bring it down). Beside Speed and Altitude, to compare |
| Status | Mass now, g-load along the shuttle's up (in surface gravities; 1 standing still on the ground), and **Stall**, red while airborne past 18° AoA above 50 Pa dynamic pressure (so thin air and space don't trigger false stalls) |

The attitude indicator is a small artificial horizon, after a Cessna 172's.
Pitch and bank are read from it:

- The ball, blue sky over brown ground with a white horizon, moves down as
  the nose comes up and turns against the bank: right wing down, the
  horizon's right side goes up. Its pitch ladder has a short line every 5°
  and a longer, labelled one every 10°. It shows up to ±25°; past that the
  ball stops, a sliver of the horizon still in view.
- The scale at the top is fixed, with ticks at 10°, 20°, 30° (long), 45°
  (small) and 60° (long) each side, and a white triangle at 0°. The amber
  sky pointer under it turns with the ball, so it always points up to the
  sky; read the bank where it points.
- The amber miniature airplane in the middle is fixed: it's the shuttle.

The heading indicator is a compass card, after a Cessna's: it turns so the
heading flown, from north (the planet's north pole), is under the amber
index at the top, which the fixed amber airplane in the middle points at.
It has a tick every 5°, a longer one every 10°, and N, 3, 6, E, 12 … 33
every 30° (tens of degrees: 3 is 30°).

The left card holds the switches and status indicators. Across its top, above
the attitude indicator and the Speed / Altitude / Orbit column and lined up
with the left card's right edge, sits attitude hold: a compact segmented
control, **Off | Hold | Pro | Retro | Inert** with its `H` key at the end, the
active mode lit blue (Off lit dim); a click picks a mode, and hovering explains
them. Along the bottom sit compact controls, always in the same order: the
clickable throttle mode button, **Auto Thr** or **Hold Thr** (`T`), lit blue on
Hold and gray on Auto; the clickable **Path** button (`L`), which shows or
hides the predicted path lines and key and is remembered from flight to flight;
and two read-only status indicators — **Gear** (`G`), lit while it's down, and
**Brakes** (`C`), lit while they're on (on the ground only). Because the mouse
is captured while flying and pausing (`P`) covers the panel with the pause
overlay, clicking the interactive panel buttons works only when the pointer is
unlocked without the pause menu up (for example, after pressing `Esc` from the
pause menu into the "Click to play" state); otherwise press their keys while
flying.

Near a pole, heading changes quickly; crossing one swings the card round by
180°.
