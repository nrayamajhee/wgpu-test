# Flight

Press `F` beside the shuttle to board and hand over to flight controls. Every
motion is pure rigid-body physics—force over mass and torque over inertia—with
nothing faked or set directly.

```mermaid
flowchart LR
    In["Pilot input & Attitude Hold"] --> Forces["Engines + Wings + Drag + RCS + Wheels"]
    Forces --> Accel["Force / Mass (80–180 t)"]
    Accel --> Body["Rigid body motion (60 Hz)"]
    Body --> HUD["Telemetry, HUD & Predicted Path"]
    Body --> In
```

## Controls

| Input | Action |
|---|---|
| `W` | Open throttle |
| `S` | Close throttle; once closed, fire reverse thrust (ground, air, or space) and back up on ground |
| `C` | Wheel brakes (ground only) |
| `A` / `D` | Yaw nose left / right (weakest axis) |
| `↓` / `↑` | Pitch nose up / down (flight stick) |
| `←` / `→` | Roll left / right |
| `H` (or panel) | Cycle Attitude Hold: Off → Hold → Prograde → Retrograde → Inertial → Off |
| `Q` / `E`, `R` / `V` | RCS strafe off the ground: left / right, up / down |
| `G` | Landing gear down / up (locked while standing on it) |
| `T` (or panel) | Toggle Auto / Hold throttle |
| `L` (or panel) | Show / hide predicted path |
| `F` | Disembark beside the shuttle |

### Throttle modes

| Mode / control | Key | Behavior |
|---|---|---|
| **Auto Thr** (default) | `T` (gray) | `W` opens to full in 2 s; releasing eases back to idle; `S` closes quickly. Saved in browser |
| **Hold Thr** | `T` (blue) | `W` and `S` adjust throttle and leave it where set. Saved in browser |
| **Reverse thrust** | `S` at idle | Up to 15 % thrust backward along the nose anywhere (slows roll and reverses on ground; burns fuel; red below gauge line). Turning **Retro** + main engines is ~7× stronger |
| **Wheel brakes** | `C` (hold) | Stops the shuttle on the ground without reversing; auto-holds still at idle even on slopes |

## Engines and fuel

| Specification | Value |
|---|---|
| Mass | 80 t empty (~78 t real orbiter), 180 t full (100 t fuel) |
| Full thrust | 1.15 × full sea-level weight (g = 25 m/s²; ~4 m/s² vertical climb full) |
| Wing area & loading | 310 m², 580 kg/m² full (matches the real shuttle) |
| Full-throttle burn / Δv | ~80 s / ~3.2 km/s |
| Fuel warning & refill | Gauge turns amber below 20 %; refills at 5 %/s anywhere when landed, stopped, and at idle |

Engines and wings scale with full-tank mass, preserving takeoff and climb feel
while extending range. A tidy gravity turn from lift-off (600 km/h, 200 m)
reaches orbit with ~40 % fuel (~1.7 km/s) left for re-entry; 65 t tanks left
only ~25 % (0.8 km/s).

Climbing straight up wastes most fuel, whereas burning fuel lightens the shuttle
and boosts acceleration until dry tanks cut the engines. Low orbit needs
~1.2 km/s (4,300 km/h, ~71 % of escape) and escape needs 1.8 km/s (or press
`Shift + Enter` to [Spawn in Orbit](movement.md#orbit)).

1. Accelerate at full throttle along the ground; at ~450 km/h pitch up (`↓`).
2. Retract gear (`G`) and climb at ~40°, pitching down smoothly as altitude builds.
3. Once **Highest** clears Orbit **Lowest** (default 4 km) by a few km, cut throttle, level out, and coast.
4. Near the top, burn along the horizon until the panel reads **In orbit**.

| Flight warning card | Trigger | Recovery |
|---|---|---|
| **STALLING** (red, 2 s) | Airborne, AoA > 18° and dynamic pressure > 50 Pa | Pitch nose down (`↑`) out of the stall |
| **NEAR ESCAPE** (amber) | Speed ≥ 90 % of escape velocity (clears < 88 %) | Select **Retro** (`H`) and burn to brake |
| **ESCAPING** (red) | Speed ≥ 100 % of escape velocity | Select **Retro** (`H`) and burn to recapture |

## Wings

Dynamic pressure scales with density and speed squared (`q = ½ρv²`). Sea-level
density stays fixed at 1.225 kg/m³ regardless of the visual **Air Density**
slider, while height and scale follow **Atmosphere Height** (default 4 km top,
500 m scale; see [Atmosphere](atmosphere.md)).

Because the planet is 1:100 while the shuttle is 1:1, the atmosphere is ~4×
deeper than scaled Earth air so wings fly. Level flight takes ~850 km/h over
the highest peaks (319 m) and ~1,700 km/h at 1 km; above ~2 km it handles like
a spacecraft.

| Aerodynamic force | Formula & behavior |
|---|---|
| **Lift** | `q × 310 m² × C_L` across airflow; `C_L` rises at 3.5 / rad to an 18° stall, drops ~half over the next 9°, then behaves like a flat plate |
| **Drag** | `q × 310 m² × (0.08 + 0.03 gear + 0.17 C_L² + 1.2 sin² hull angle)`; lifting and flying sideways or tail-first cost heavy drag |
| **Side force** | Vertical fin and hull oppose sideslip |

Takeoff requires roughly a 650 m ground run, lifting off around 620 km/h once
the nose rises. Pulling past 18° AoA stalls the wings, turning AoA and **Stall**
red and popping the **STALLING** card with `↑` `↓` hints.

## Turning

| Rotational authority (rad/s²) | Pitch | Yaw | Roll |
|---|---|---|---|
| Control surfaces (540 km/h, sea level) | 1.2 | 0.35 | 2.2 |
| RCS thrusters (off ground) | 0.25 | 0.1 | 0.35 |

Control surfaces scale with dynamic pressure (up to 3× baseline) and vanish in
space, leaving gentle RCS thrusters. The **RCS** row highlights active axes in
amber (**Pitch · Yaw · Roll**) when torque exceeds 10 % authority and thrusters
supply at least 50 %.

Off the ground, `Q`/`E` and `R`/`V` strafe along shuttle axes at ~0.6 m/s² full
(~1.3 m/s² dry), burning fuel and showing **Strafe**. Air also damps rotation
with speed and weathervanes the nose into the airflow in pitch and yaw.

| Ground handling | Value / behavior |
|---|---|
| Wheel friction | 1.5 % rolling along nose, 90 % sideways grip, 35 % wheel brakes |
| Gear-up belly slide | 50 % friction; only the aerodynamic rudder steers at speed |
| Nose-wheel steering | Active only while rolling (min 40 m radius, ~8°/s at 20 km/h, max 1.5 rad/s²); reverses while backing up; RCS disabled on ground |

### Attitude hold

Attitude hold (`H` or panel) holds orientation once keys are released; new
flights start on **Hold** and saves keep the mode. It uses normal surfaces and
thrusters on unsteered axes (thick air can overpower it), while wheels hold
ground attitude in every mode.

| Mode | Target orientation | Special behavior & limits |
|---|---|---|
| **Off** | None (manual flying) | Weathervanes in air; preserves spin in space |
| **Hold** | Attitude at key release, relative to local horizon | Tracks planet curvature; levels wings (< 10° bank) at up to 3°/s (6° to < 1° in ~2 s) when roll is released (pitch/yaw don't pause leveling); disabled on ground or within 15° of vertical; holds steeper banks |
| **Prograde** | Nose along planet-relative velocity, wings level | 0° AoA in air (no wing lift); holds current roll within 5° of vertical and acts like **Hold** below 1 m/s |
| **Retrograde** | Nose opposite velocity, wings level | Turns tail-first in < 1 min in vacuum (thick air can win); same 5° vertical and 1 m/s rules as **Prograde** |
| **Inertial** | Attitude fixed among the stars | Ignores local horizon and never levels wings (points straight up after 90° of orbit) |

## The predicted path

![Shuttle aerodynamic forces and predicted trajectory](diagrams/flight-forces.svg)

Roughly 10 times a second, the flight integrator simulates forward without pilot
input using short steps in air and long steps in space. Prediction and panel
updates together cost ~0.2 ms per frame.

| Prediction rule | Detail |
|---|---|
| **Activation & horizon** | Runs airborne or rolling > 40 m/s; stops after 1 full orbit, ground impact, or 1 hour. Fixed screen width, terrain-occluded |
| **Blue line (Coasting)** | Engines cut; assumes instant Attitude Hold orientation (follows airflow in **Off**). Exact in vacuum; within ~10 % low in thick air for **Hold** / **Pro** (unreliable for **Inertial** re-entry) |
| **Orange line (Powered)** | Shown when throttle or reverse > 2 % with fuel left; holds current burn for 30 s (or until dry), then coasts |
| **Path markers (blue line)** | **Highest** (blue), **Lowest** (white, hidden on impact), **Impact** (red), **Escape** (violet at 1 h end, replacing Highest). Highest and Lowest within 1 s ahead are skipped |
| **Legend** | Shown at bottom center when **Path** (`L`) is on (shifts up when `Shift + scroll` FOV readout appears) |

## The panel

![Flight instrument panel layout](diagrams/flight-hud-layout.svg)

Two equal-height bottom-corner cards keep the center clear for the shuttle and
stay visible with their last readings while paused. The left card holds flight
controls, throttle, attitude indicator, and Speed / Altitude / Orbit; the right
holds Path / Attitude / Status, heading, and fuel.

| Readout | What it shows |
|---|---|
| **Thr** | Throttle level; red below the line during reverse thrust |
| **Fuel** | Remaining propellant; amber below 20 % |
| **Speed** | Airspeed (equals ground-relative speed), sea-level ground speed (km/h), and climb rate (m/s) |
| **Altitude** | Height above sea level and above terrain directly underneath |
| **Attitude** | Angle of attack and amber **RCS** axes (> 10 % authority and ≥ 50 % thruster share, plus **Strafe**) |
| **Path** | Coasting highest/lowest heights and times, plus outcome: impact time, **In orbit**, or **Escaping** (fixed row count) |
| **Orbit** | Circular orbital speed at current altitude and **Lowest** safe orbital altitude (higher of air top or tallest mountain) |
| **Status** | Current mass, up-axis g-load (1 g parked), and red **Stall** (airborne, > 18° AoA, > 50 Pa dynamic pressure) |

Both dials follow Cessna 172 conventions:

- **Attitude indicator:** Blue-over-brown ball drops as the nose rises and tilts
  against bank, with 5° short / 10° labelled pitch lines clamped at ±25°. Top
  ticks mark 10°, 20°, 30°, 45°, and 60° around a 0° triangle, read via the
  rotating amber sky pointer above the fixed airplane.
- **Heading indicator:** Rotating compass card puts current north-referenced
  heading under the top amber index, with 5°/10° ticks and 30° labels (`N`, `3`,
  `6`, `E`, `12` … `33`). Near a pole heading swings rapidly and flips 180° upon
  crossing.

| Bottom / top control | Key | Type & state |
|---|---|---|
| **Off \| Hold \| Pro \| Retro \| Inert** | `H` | Clickable segmented bar (top of left card); active lit blue (**Off** dim); hover tooltips |
| **Auto Thr** / **Hold Thr** | `T` | Clickable button; blue on **Hold**, gray on **Auto** (remembered in browser) |
| **Path** | `L` | Clickable button; toggles path lines and legend (remembered between flights) |
| **Gear** | `G` | Read-only status indicator; lit while gear is down |
| **Brakes** | `C` | Read-only status indicator; lit while wheel brakes engage (ground only) |

Pointer lock captures the mouse during flight, and `P` covers the HUD with the
pause menu. Clicking panel controls works only with an unlocked pointer and no
pause overlay (e.g., pressing `Esc` from pause into "Click to play"); otherwise
use hotkeys.
