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

## Controls

| Input ([`Controls`](api/wgpu_test/game/flight/struct.Controls.html)) | Action |
|---|---|
| `W` | Open throttle |
| `S` | Close throttle; once closed, fire reverse thrust (ground, air, or space) and back up on ground |
| `C` | Wheel brakes (ground only) |
| `A` / `D` | Yaw nose left / right (weakest axis) |
| `↓` / `↑` | Pitch nose up / down (flight stick) |
| `←` / `→` | Roll left / right |
| `H` (or panel) | Cycle [`AttitudeMode`](api/wgpu_test/game/flight/enum.AttitudeMode.html): Off → Hold → Prograde → Retrograde → Inertial → Off |
| `Q` / `E`, `R` / `V` | RCS strafe off the ground: left / right, up / down |
| `G` | Landing gear down / up (locked while standing on it) |
| `T` (or panel) | Toggle Auto / Hold [`ThrottleMode`](api/wgpu_test/game/flight/enum.ThrottleMode.html) |
| `L` (or panel) | Show / hide predicted path |
| `F` | Disembark beside the shuttle |

### Throttle modes

| Mode / control | Key | Behavior |
|---|---|---|
| **Auto Thr** (default) | `T` (gray) | `W` opens to full in 2 s; releasing eases back to idle; `S` closes quickly. Saved in browser |
| **Hold Thr** | `T` (blue) | `W` and `S` adjust throttle and leave it where set. Saved in browser |
| **Reverse thrust** | `S` at idle | Up to 15 % thrust ([`REVERSE_SHARE`](api/wgpu_test/game/flight/constant.REVERSE_SHARE.html)) backward along the nose anywhere (slows roll and reverses on ground; burns fuel; red below gauge line). Turning **Retro** + main engines is ~7× stronger |
| **Wheel brakes** | `C` (hold) | Stops the shuttle on the ground without reversing; auto-holds still at idle even on slopes |

## Engines and fuel

| Specification | Value |
|---|---|
| Mass | 80 t empty ([`DRY_MASS`](api/wgpu_test/game/flight/constant.DRY_MASS.html), ~78 t real orbiter), 180 t full (100 t [`FUEL_MASS`](api/wgpu_test/game/flight/constant.FUEL_MASS.html)) |
| Full thrust | 1.15 × full sea-level weight ([`THRUST`](api/wgpu_test/game/flight/constant.THRUST.html); g = 25 m/s²; ~4 m/s² vertical climb full) |
| Wing area & loading | 310 m² ([`WING`](api/wgpu_test/game/flight/constant.WING.html)), 580 kg/m² full (matches the real shuttle) |
| Full-throttle burn / Δv | ~80 s / ~3.2 km/s |
| Fuel warning & refill | Gauge turns amber below 20 %; refills at 5 %/s ([`REFUEL`](api/wgpu_test/game/flight/constant.REFUEL.html)) anywhere when landed, stopped, and at idle |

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
| **ESCAPING** (red; [`Escape`](api/wgpu_test/ui/flight_panel/enum.Escape.html)) | Speed ≥ 100 % of escape velocity | Select **Retro** (`H`) and burn to recapture |

<div class="shots grid">
<figure><a href="screenshots/44-near-escape-warning.png"><img src="screenshots/44-near-escape-warning.png" alt="Amber Near Escape warning" loading="lazy"></a><figcaption>NEAR ESCAPE at 5,395 km/h.</figcaption></figure>
<figure><a href="screenshots/45-escaping-warning.png"><img src="screenshots/45-escaping-warning.png" alt="Red Escaping warning" loading="lazy"></a><figcaption>ESCAPING at 6,044 km/h.</figcaption></figure>
</div>

## Wings

Dynamic pressure in [`Air`](api/wgpu_test/game/flight/struct.Air.html) scales
with density and speed squared (`q = ½ρv²`). Sea-level density stays fixed at
1.225 kg/m³ ([`SEA_AIR`](api/wgpu_test/game/flight/constant.SEA_AIR.html))
regardless of the visual **Air Density** slider, while height and scale follow
**Atmosphere Height** (default 4 km top, 500 m scale; see
[Atmosphere](atmosphere.md)).

Because the planet is 1:100 while the shuttle is 1:1, the atmosphere is ~4×
deeper than scaled Earth air so wings fly. Level flight takes ~850 km/h over
the highest peaks (319 m) and ~1,700 km/h at 1 km; above ~2 km it handles like
a spacecraft.

| Aerodynamic force | Formula & behavior |
|---|---|
| **Lift** | `q × 310 m² × C_L` across airflow; [`lift_coefficient`](api/wgpu_test/game/flight/fn.lift_coefficient.html) (`C_L`) rises at 3.5 / rad to an 18° [`STALL`](api/wgpu_test/game/flight/constant.STALL.html), drops ~half over the next 9°, then behaves like a flat plate |
| **Drag** | `q × 310 m² × (0.08 + 0.03 gear + 0.17 C_L² + 1.2 sin² hull angle)`; lifting and flying sideways or tail-first cost heavy drag |
| **Side force** | Vertical fin and hull oppose sideslip |

Takeoff requires roughly a 650 m ground run, lifting off around 620 km/h once
the nose rises. Pulling past 18° AoA stalls the wings, turning AoA and **Stall**
red and popping the **STALLING** card with `↑` `↓` hints.

## Turning

| Rotational authority (rad/s²) | Pitch | Yaw | Roll |
|---|---|---|---|
| Control surfaces ([`SURFACES`](api/wgpu_test/game/flight/constant.SURFACES.html), 540 km/h, sea level) | 1.2 | 0.35 | 2.2 |
| RCS thrusters ([`THRUSTERS`](api/wgpu_test/game/flight/constant.THRUSTERS.html), off ground) | 0.25 | 0.1 | 0.35 |

Control surfaces scale with dynamic pressure (up to 3× baseline) and vanish in
space, leaving gentle RCS thrusters. The **RCS** row
([`Rcs`](api/wgpu_test/game/flight/struct.Rcs.html)) highlights active axes in
amber (**Pitch · Yaw · Roll**) when torque exceeds 10 % authority and thrusters
supply at least 50 %.

Off the ground, `Q`/`E` and `R`/`V` strafe along shuttle axes at ~0.6 m/s² full
(~1.3 m/s² dry), burning fuel and showing **Strafe**. Air also damps rotation
with speed and weathervanes the nose into the airflow in pitch and yaw.

| Ground handling ([`Grip`](api/wgpu_test/game/flight/struct.Grip.html)) | Value / behavior |
|---|---|
| Wheel friction | 1.5 % rolling along nose, 90 % sideways grip, 35 % wheel brakes |
| Gear-up belly slide | 50 % friction; only the aerodynamic rudder steers at speed |
| Nose-wheel steering | Active only while rolling (min 40 m radius, ~8°/s at 20 km/h, max 1.5 rad/s²); reverses while backing up; RCS disabled on ground |

### Attitude hold

Attitude hold (`H` or panel; [`AttitudeMode`](api/wgpu_test/game/flight/enum.AttitudeMode.html))
holds orientation once keys are released; new flights start on **Hold** and
saves keep the mode in [`FlightState`](api/wgpu_test/game/flight/struct.FlightState.html).
It uses normal surfaces and thrusters on unsteered axes (thick air can overpower
it), while wheels hold ground attitude in every mode.

| Mode | Target orientation | Special behavior & limits |
|---|---|---|
| **Off** | None (manual flying) | Weathervanes in air; preserves spin in space |
| **Hold** | Attitude at key release, relative to local horizon | Tracks planet curvature ([`carried`](api/wgpu_test/game/flight/fn.carried.html)); [`level`](api/wgpu_test/game/flight/fn.level.html)s wings (< 10° bank) at up to 3°/s (6° to < 1° in ~2 s) when roll is released (pitch/yaw don't pause leveling); disabled on ground or within 15° of vertical; holds steeper banks |
| **Prograde** | Nose along planet-relative velocity, wings level | 0° AoA in air (no wing lift), [`aimed`](api/wgpu_test/game/flight/fn.aimed.html) along velocity; holds current roll within 5° of vertical and acts like **Hold** below 1 m/s |
| **Retrograde** | Nose opposite velocity, wings level | Turns tail-first in < 1 min in vacuum (thick air can win); same 5° vertical and 1 m/s rules as **Prograde** |
| **Inertial** | Attitude fixed among the stars | Ignores local horizon and never levels wings (points straight up after 90° of orbit) |

<div class="shots">
<figure><a href="screenshots/38-retrograde-hold.png"><img src="screenshots/38-retrograde-hold.png" alt="Shuttle flying tail-first with Retro selected" loading="lazy"></a><figcaption>Turning tail-first after selecting Retro; the RCS row shows Yaw working.</figcaption></figure>
</div>

## The predicted path

![Shuttle aerodynamic forces and predicted trajectory](diagrams/flight-forces.svg)

Roughly 10 times a second,
[`FlightWatch`](api/wgpu_test/game/flight_watch/struct.FlightWatch.html)
simulates a [`Path`](api/wgpu_test/game/flight/struct.Path.html) forward
without pilot input using short steps in air and long steps in space, uploading
[`TrajectoryLines`](api/wgpu_test/renderer/trajectory/struct.TrajectoryLines.html)
to [`Trajectory`](api/wgpu_test/renderer/trajectory/struct.Trajectory.html).
Prediction and panel updates together cost ~0.2 ms per frame.

| Prediction rule | Detail |
|---|---|
| **Activation & horizon** | Runs airborne or rolling > 40 m/s; stops after 1 full orbit, ground impact, or 1 hour. Fixed screen width, terrain-occluded |
| **Blue line (Coasting)** | Engines cut; assumes instant Attitude Hold orientation (follows airflow in **Off**). Exact in vacuum; within ~10 % low in thick air for **Hold** / **Pro** (unreliable for **Inertial** re-entry) |
| **Orange line (Powered)** | Shown when throttle or reverse > 2 % with fuel left; holds current burn for 30 s ([`POWERED_BURN`](api/wgpu_test/game/flight/constant.POWERED_BURN.html), or until dry), then coasts |
| **Path markers (blue line)** | **Highest** (blue), **Lowest** (white, hidden on impact), **Impact** (red), **Escape** (violet at 1 h end, replacing Highest). Highest and Lowest within 1 s ahead are skipped |
| **Legend** | Shown at bottom center when **Path** (`L`) is on (shifts up when `Shift + scroll` FOV readout appears) |

<div class="shots">
<figure><a href="screenshots/36-orbit-other-side.png"><img src="screenshots/36-orbit-other-side.png" alt="Predicted path curving behind the shuttle with a white marker" loading="lazy"></a><figcaption>The coasting path in orbit, with the white Lowest marker behind the shuttle.</figcaption></figure>
</div>

## The panel

Two equal-height bottom-corner cards in
[`FlightPanel`](api/wgpu_test/ui/flight_panel/struct.FlightPanel.html) display
[`Telemetry`](api/wgpu_test/game/flight/struct.Telemetry.html), keep the center
clear for the shuttle, and stay visible with their last readings while paused.
The left card holds flight controls, throttle, attitude indicator, and Speed /
Altitude / Orbit; the right holds Path / Attitude / Status, heading, and fuel.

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

<div class="shots">
<figure><a href="screenshots/28-aboard-hud.png"><img src="screenshots/28-aboard-hud.png" alt="Flight panel with the shuttle parked" loading="lazy"></a><figcaption>Both cards just after boarding: gear down, brakes holding, full tank.</figcaption></figure>
</div>

Both dials follow Cessna 172 conventions:

- **Attitude indicator**
  ([`attitude_indicator`](api/wgpu_test/ui/attitude_indicator/fn.attitude_indicator.html)):
  Blue-over-brown ball drops as the nose rises and tilts against bank, with 5°
  short / 10° labelled pitch lines clamped at ±25°. Top ticks mark 10°, 20°,
  30°, 45°, and 60° around a 0° triangle, read via the rotating amber sky
  pointer above the fixed airplane.
- **Heading indicator**
  ([`heading_indicator`](api/wgpu_test/ui/heading_indicator/fn.heading_indicator.html)):
  Rotating compass card puts current north-referenced heading under the top
  amber index, with 5°/10° ticks and 30° labels (`N`, `3`, `6`, `E`, `12` …
  `33`). Near a pole heading swings rapidly and flips 180° upon crossing.

| Bottom / top control | Key | Type & state |
|---|---|---|
| **Off \| Hold \| Pro \| Retro \| Inert** | `H` | Clickable segmented bar (top of left card); active lit blue (**Off** dim); hover tooltips |
| **Auto Thr** / **Hold Thr** | `T` | Clickable button; blue on **Hold**, gray on **Auto** (remembered in browser under [`MODE_KEY`](api/wgpu_test/ui/flight_panel/constant.MODE_KEY.html)) |
| **Path** | `L` | Clickable button; toggles path lines and legend (remembered between flights under [`PATH_KEY`](api/wgpu_test/ui/flight_panel/constant.PATH_KEY.html)) |
| **Gear** | `G` | Read-only status indicator; lit while gear is down |
| **Brakes** | `C` | Read-only status indicator; lit while wheel brakes engage (ground only) |

Pointer lock captures the mouse during flight, and `P` covers the HUD with the
pause menu. Clicking panel controls works only with an unlocked pointer and no
pause overlay (e.g., pressing `Esc` from pause into "Click to play"); otherwise
use hotkeys.
