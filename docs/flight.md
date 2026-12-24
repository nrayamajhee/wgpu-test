# Flight

Press `F` beside the [`Shuttle`](api/wgpu_test/game/shuttle/struct.Shuttle.html)
to board and hand over to [`Flight`](api/wgpu_test/game/flight/struct.Flight.html)
controls. Every motion is pure rigid-body physics—force over mass and torque
over inertia—with nothing faked or set directly.

```mermaid
flowchart TD
    In["Pilot input & Attitude Hold"] --> Forces["Engines + Wings + Drag + RCS + Wheels"]
    Forces --> Accel["Force / Mass (80–180 t)"]
    Accel --> Body["Rigid body motion (60 Hz)"]
    Body --> HUD["Telemetry, HUD & Predicted Path"]
    Body --> In
```

## Controls & landing gear

See [Controls](introduction.md#controls) for the complete key map (`W`/`S`
throttle & reverse, `↑`/`↓` pitch, `←`/`→` roll, `A`/`D` yaw,
`Q`/`E`/`Space`/`Left Shift` off-ground RCS strafe, `H` attitude hold, `T`
throttle mode, `G` gear, `L` predicted path, `M`
[airfield marker](airfield.md#lines-to-fly-along), `N` orbit note, `B` orbit
guide, `E` car/door near the airfield, `F` disembark).

### Landing gear

`G` swings the gear out or back in over ~4 seconds (locked while standing on
it): bay doors open first, then legs swing down and back; pressing `G` mid-cycle
reverses direction. With gear down, the shuttle rides on its wheels with its
belly 1.8 m off the ground—lower it a few seconds before touchdown. With gear
up, it belly-lands and slides; lowering gear on the ground lifts it back onto
its wheels.

### Throttle modes

| Mode / control | Key | Behavior |
|---|---|---|
| **Auto Thr** (default) | `T` (gray) | `W` opens to full in 2 s; releasing eases back to idle; `S` closes quickly |
| **Hold Thr** | `T` (blue) | `W` and `S` adjust throttle and leave it where set |
| **Reverse thrust** | `S` at idle | Up to 15 % thrust backward along the nose anywhere (slows roll and reverses on ground; burns fuel; red below gauge line). Turning **Retro** + main engines is ~7× stronger |
| **Wheel brakes** | `Space` (hold) | Stops the shuttle on the ground without reversing; auto-holds still at idle even on slopes |
| **Leaving it** | `F` | Engines and attitude mode stay as left—close throttle first if you want it to wait |

## Engines and fuel

| Specification | Value |
|---|---|
| Mass | 80 t empty (~78 t real orbiter), 180 t full (100 t fuel); +1.2 t with [the car aboard](movement.md#taking-the-car-along) |
| Full thrust | 1.15 × full sea-level weight (g = 25 m/s²; ~4 m/s² vertical climb full) |
| Wing area & loading | 310 m², 580 kg/m² full (matches the real shuttle) |
| Full-throttle burn / Δv | ~80 s / ~3.2 km/s |
| Fuel warning & refill | Gauge turns amber below 20 %; refills at 5 %/s when stopped at idle within 100 m of [the airfield](airfield.md#refueling). Orbit starts with half a tank |

A tidy gravity turn from the runway reaches orbit with ~29 % fuel (~1.2 km/s)
left for re-entry. Climbing straight up wastes most fuel,
whereas burning fuel lightens the shuttle and boosts acceleration until dry
tanks cut the engines. Low orbit needs ~1.1 km/s (4,050 km/h, ~71 % of escape)
and escape needs 1.8 km/s (or [spawn in **Orbit**](airfield.md#where-to-start)).

### Reaching orbit

Press `N` for a short note of the whole ascent. Its heights follow the world's
atmosphere in your chosen [units](world-builder.md#settings); for the default
16 km air in metric:

1. Hold `W` to 450 km/h, then pitch up (`↓`) to ~12° (steeper than 18° stalls the wings).
2. Gear up (`G`), then raise the nose to 30° as speed builds.
3. From 4.8 km, ease the nose down to 10°.
4. When **Highest** reads 16.5 km, release `W` and tap `S`.
5. `H` to **Pro**, and coast to the top.
6. Burn (`W`) until **Lowest** is above 16 km; the panel reads **In orbit**.
7. Optional trim: `W` at **Highest** raises Lowest; `S` at **Lowest** lowers Highest.

An orbit is sideways speed, not height: the climb gets you out of the air, and
the burn at the top keeps you from falling back. Burning too little leaves
**Lowest** in the air (**Decaying**); burning too much escapes.

### How high you'll orbit

The note and guide both display **Orbit at**—the expected orbit if you follow
the guide from the current moment:

| Phase | Orbit at |
|---|---|
| On ground & climbing | Climb target, 500 m above lowest safe orbit (16.5 km default), or **Highest** once higher |
| Coasting & burning | **Highest**, where the circularization burn takes place |
| In orbit | Actual lowest–highest range, e.g. `16.3–16.6 km` |
| Insufficient fuel, escaping, or returning | Dash (`—`) |

### The guide

The guide (`B`) watches the flight and shows one instruction at a time at the
top of the screen with the key to press, while the note highlights the same
step. Because it infers phase from current flight state, it picks up cleanly
from loaded games or aborted climbs. It starts enabled, turns off automatically
once you complete and trim an orbit, and persists in
[saved games](world-builder.md#saving-games).

```mermaid
flowchart LR
    Roll["Run & pitch up"] --> Climb["Climb<br/>30° → 10°"]
    Climb -->|"Highest 500 m above air"| Coast["Cut engines, Pro, coast"]
    Coast -->|"countdown"| Burn["Burn at the top"]
    Burn -->|"Lowest above air"| Orbit["Orbit reached"]
    Orbit --> Trim["Round it off<br/>(optional)"]
    Climb -.->|"Highest too low"| Climb
    Burn -.->|"Will fall back"| Coast
    Coast -.->|"Sank too deep"| Climb
```

The burn countdown leads apogee by half the required burn time (computed from
remaining Δv, thrust, and mass), and **Release** cues early to account for
throttle spool-down. Active warnings replace the step until resolved:

| Guide warning | Trigger | What to do |
|---|---|---|
| **TOO STEEP** / **TOO FLAT** | Nose > 10° off target climb pitch for 5 s | Pitch to the angle shown |
| **TOO HIGH** | Engines on with **Highest** > 2× lowest safe orbit + 500 m while climbing/coasting (> 5× + 500 m during the orbit burn) | Release `W`, tap `S` |
| **WILL FALL BACK** | Goes round, but **Lowest** sits inside air | Burn (`W`) when countdown to **Highest** ends |
| **FALLING** (red) | Past apogee and sinking short of orbit | Burn (`W`) immediately |
| **NOT ENOUGH FUEL** (red) | Remaining Δv cannot reach orbit | Land at [the runway](airfield.md#refueling) to refuel |

<div class="shots">
<figure><a href="screenshots/49-orbit-guide-climb.png"><img src="screenshots/49-orbit-guide-climb.png" alt="The note open at the top left and the guide giving the nose angle" loading="lazy"></a><figcaption>The note (N) at the top left, its current step lit, and the guide (B) at the top.</figcaption></figure>
<figure><a href="screenshots/50-orbit-guide-warning.png"><img src="screenshots/50-orbit-guide-warning.png" alt="The guide warning Will fall back while the panel reads Decaying" loading="lazy"></a><figcaption>Lowest is still in the air: the panel reads Decaying, and the guide counts down to the burn that fixes it.</figcaption></figure>
</div>

Once you reach orbit, the guide stays quiet while flying **Retro** or descending
back below lowest safe orbit to return. The critical flight warning cards below
always show (hiding the guide while active):

<div class="shots grid">
<figure><a href="screenshots/29-takeoff-roll.png"><img src="screenshots/29-takeoff-roll.png" alt="Shuttle rolling through grass at 452 km/h" loading="lazy"></a><figcaption>1. Rolling at full throttle, about to pitch up.</figcaption></figure>
<figure><a href="screenshots/30-liftoff.png"><img src="screenshots/30-liftoff.png" alt="Shuttle climbing away from the ground with gear up" loading="lazy"></a><figcaption>2. Airborne, with the gear up.</figcaption></figure>
<figure><a href="screenshots/32-coast-prograde.png"><img src="screenshots/32-coast-prograde.png" alt="Shuttle coasting in space with engines off" loading="lazy"></a><figcaption>3. Engines off, coasting up in Prograde.</figcaption></figure>
<figure><a href="screenshots/33-orbit-burn.png"><img src="screenshots/33-orbit-burn.png" alt="Shuttle burning its engines near the top of its path" loading="lazy"></a><figcaption>4. Burning along the horizon near the top.</figcaption></figure>
<figure><a href="screenshots/34-in-orbit.png"><img src="screenshots/34-in-orbit.png" alt="Flight panel reading In orbit" loading="lazy"></a><figcaption>5. The panel reads In orbit, with 37 % fuel left.</figcaption></figure>
</div>

| Flight warning card | Trigger | Recovery |
|---|---|---|
| **STALLING** (red, 2 s) | Airborne, AoA > 18° and dynamic pressure > 50 Pa | Pitch nose down (`↑`) out of the stall |
| **NEAR ESCAPE** (amber) | Speed ≥ 90 % of escape velocity (clears < 88 %) | Select **Retro** (`H`) and burn to brake |
| **ESCAPING** (red) | Speed ≥ 100 % of escape velocity | Select **Retro** (`H`) and burn to recapture |

<div class="shots grid">
<figure><a href="screenshots/44-near-escape-warning.png"><img src="screenshots/44-near-escape-warning.png" alt="Amber Near Escape warning" loading="lazy"></a><figcaption>NEAR ESCAPE at 5,395 km/h.</figcaption></figure>
<figure><a href="screenshots/45-escaping-warning.png"><img src="screenshots/45-escaping-warning.png" alt="Red Escaping warning" loading="lazy"></a><figcaption>ESCAPING at 6,044 km/h.</figcaption></figure>
</div>

## Wings

Dynamic pressure scales with density and speed squared (`q = ½ρv²`). Sea-level
density stays fixed at 1.225 kg/m³ regardless of the visual **Air** slider,
while height and scale follow **Atmosphere Height** (default 16 km top, 2 km
scale; see [Atmosphere](atmosphere.md)). Level flight takes ~670 km/h over the
highest peaks (319 m), ~780 km/h at 1 km and ~980 km/h at 2 km; above ~8 km it handles
like a spacecraft.

| Aerodynamic force | Formula & behavior |
|---|---|
| **Lift** | `q × 310 m² × C_L` across airflow; `C_L` rises at 3.5 / rad to an 18° stall, drops ~half over the next 9°, then behaves like a flat plate |
| **Drag** | `q × 310 m² × (0.08 + 0.03 gear + 0.17 C_L² + 1.2 sin² hull angle)`; lifting and flying sideways or tail-first cost heavy drag |
| **Side force** | Vertical fin and hull oppose sideslip |

Takeoff requires roughly a 650 m ground run, lifting off around 620 km/h once
the nose rises. Pulling past 18° AoA stalls the wings, turning AoA and **Stall**
red and raising the **STALLING** card.

## Turning

| Rotational authority (rad/s²) | Pitch | Yaw | Roll |
|---|---|---|---|
| Control surfaces (540 km/h, sea level) | 1.2 | 0.35 | 2.2 |
| RCS thrusters (off ground) | 0.25 | 0.1 | 0.35 |

Control surfaces scale with dynamic pressure (up to 3× baseline) and vanish in
space, leaving gentle RCS thrusters. The **RCS** row highlights active axes in
amber (**Pitch · Yaw · Roll**) when torque exceeds 10 % authority and thrusters
supply at least 50 %.

Off the ground, `Q`/`E` and `Space`/`Shift` strafe along shuttle axes at
~0.6 m/s² full (~1.3 m/s² dry), burning fuel and showing **Strafe**. Air also
damps rotation with speed and weathervanes the nose into airflow in pitch and
yaw.

| Ground handling | Value / behavior |
|---|---|
| Wheel friction | 1.5 % rolling along nose, 90 % sideways grip, 35 % wheel brakes |
| Gear-up belly slide | 50 % friction; only the aerodynamic rudder steers at speed |
| Nose-wheel steering | Active only while rolling (min 40 m radius, ~8°/s at 20 km/h, max 1.5 rad/s²); reverses while backing up; RCS disabled on ground |

### Flaps and rudder

Wing elevons and the tail rudder follow pilot inputs and attitude-hold
corrections visually (both elevons up for pitch, differential for roll, rudder
toward yaw); in space, RCS thrusters perform the turning.

### Attitude hold

Attitude hold (`H` or panel) holds orientation once keys are released; new
flights start on **Off** and saves keep the mode. It uses normal surfaces and
thrusters on unsteered axes (thick air can overpower it), while wheels hold
ground attitude in every mode.

| Mode | Target orientation | Special behavior & limits |
|---|---|---|
| **Off** | None (manual flying) | Weathervanes in air; preserves spin in space |
| **Hold** | Attitude at key release, relative to local horizon | Tracks planet curvature; levels wings (< 10° bank) at up to 3°/s when roll is released (disabled on ground or within 15° of vertical); holds steeper banks |
| **Prograde** | Nose along planet-relative velocity, wings level | 0° AoA in air (no wing lift); holds current roll within 5° of vertical and acts like **Hold** below 1 m/s |
| **Inertial** | Attitude fixed among the stars | Ignores local horizon and never levels wings (points straight up after 90° of orbit) |
| **Retrograde** | Nose opposite velocity, wings level | Turns tail-first in < 1 min in vacuum (thick air can win); same 5° vertical and 1 m/s rules as **Prograde** |

<div class="shots">
<figure><a href="screenshots/38-retrograde-hold.png"><img src="screenshots/38-retrograde-hold.png" alt="Shuttle flying tail-first with Retro selected" loading="lazy"></a><figcaption>Turning tail-first after selecting Retro; the RCS row shows Yaw working.</figcaption></figure>
</div>

## The predicted path

![Shuttle aerodynamic forces and predicted trajectory](diagrams/flight-forces.svg)

Roughly 10 times a second, [`FlightWatch`](api/wgpu_test/game/flight_watch/struct.FlightWatch.html)
simulates a forward trajectory without pilot input (short steps in air, long
steps in space) and uploads it to the renderer (~0.2 ms/frame including HUD
updates):

| Prediction rule | Detail |
|---|---|
| **Activation & horizon** | Runs airborne or rolling > 40 m/s; stops after 1 full orbit, ground impact, or 1 hour. Fixed screen width, terrain-occluded |
| **Cyan line** | Current-throttle path: holds burn for 30 s (or until dry), then coasts; below 2 % throttle/reverse it coasts all the way |
| **Coasting accuracy** | Assumes instant Attitude Hold orientation (follows airflow in **Off**). Exact in vacuum; within ~10 % low in thick air for **Hold** / **Pro** |
| **Panel readings** | The **Path** section and orbit guide always assume engines cut now, so you know when to stop burning |
| **Path markers** | **Highest** (blue), **Lowest** (white, hidden on impact), **Impact** (red), **Escape** (violet at 1 h end, replacing Highest); markers within 1 s ahead are skipped |
| **Legend** | Shown at bottom center when **Path** (`L`) is on (shifts up when the FOV readout appears) |

<div class="shots">
<figure><a href="screenshots/36-orbit-other-side.png"><img src="screenshots/36-orbit-other-side.png" alt="Predicted path curving behind the shuttle with a white marker" loading="lazy"></a><figcaption>The coasting path in orbit, with the white Lowest marker behind the shuttle.</figcaption></figure>
</div>

## The panel

Two equal-height bottom-corner cards in
[`FlightPanel`](api/wgpu_test/ui/flight_panel/struct.FlightPanel.html) keep the
center clear for the shuttle and stay visible with their last readings while
paused. Left holds flight controls, throttle, attitude indicator, and Speed /
Altitude / Orbit; right holds Path / Attitude / Status, heading, and fuel.

| Readout | What it shows |
|---|---|
| **Thr** | Throttle level; red below the line during reverse thrust |
| **Fuel** | Remaining propellant; amber below 20 % |
| **Speed** | Airspeed (ground-relative), sea-level ground speed, and climb rate |
| **Altitude** | Height above sea level and above terrain directly underneath |
| **Attitude** | Angle of attack and amber **RCS** axes (> 10 % authority and ≥ 50 % thruster share, plus **Strafe**) |
| **Path** | Coasting highest/lowest heights and times, plus outcome: impact time (red), **In orbit** (green), **Decaying** (amber), or **Escaping** (amber) |
| **Orbit** | Circular orbital speed at current altitude and **Lowest** safe orbital altitude (higher of air top or tallest mountain) |
| **Status** | Current mass, up-axis g-load (1 g parked), and red **Stall** warning |

<div class="shots">
<figure><a href="screenshots/28-aboard-hud.png"><img src="screenshots/28-aboard-hud.png" alt="Flight panel with the shuttle parked" loading="lazy"></a><figcaption>Both cards just after boarding: gear down, brakes holding, full tank.</figcaption></figure>
</div>

Both dials follow Cessna 172 conventions:

- **Attitude indicator:** blue-over-brown ball drops as nose rises and tilts
  against bank, with 5°/10° pitch lines (±25° clamp) and 10°–60° bank ticks
  read via the rotating amber sky pointer above the fixed airplane.
- **Heading indicator:** rotating compass card puts north-referenced heading
  under the top amber index, with 5°/10° ticks and 30° labels (`N`, `3`, `6`,
  `E` … `33`). Near a pole heading swings rapidly and flips 180° on crossing.

| Panel control | Key | Type & state |
|---|---|---|
| **Off \| Hold \| Pro \| Inert \| Retro** | `H` | Clickable segmented bar (top of left card) |
| **Auto Thr** / **Hold Thr** | `T` | Clickable button; blue on **Hold**, gray on **Auto** (saved) |
| **Path** | `L` | Clickable button; toggles path lines and legend (saved) |
| **Marker** | `M` | Clickable segmented bar (top of right card): Off / Orbit / Air [runway labels and lines to fly along](airfield.md#lines-to-fly-along) (saved) |
| **Note** / **Guide** | `N` / `B` | Clickable buttons (bottom of right card): toggle the orbit note and live orbit guide (saved) |
| **Lights** | `K` | Clickable button: the shuttle's [lamps](rendering.md#lamps), two ahead and four along its sides and tail (saved) |
| **Gear** / **Brakes** | `G` / `Space` | Read-only status indicators |

Clicking panel controls works when the pointer is unlocked with no pause
overlay (e.g. pressing `Esc` from pause into **Click to play**); otherwise use
hotkeys.
