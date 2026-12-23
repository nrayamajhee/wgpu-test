# Atmosphere

The planet's air ([`Atmosphere`](api/wgpu_test/renderer/atmosphere/struct.Atmosphere.html)) produces blue daytime skies, red sunsets, distant hill haze,
and a thin blue rim from orbit. Rather than separate hacks, all of these emerge
from one scattering model based on Sébastien Hillaire's
[*A Scalable and Production Ready Sky and Atmosphere Rendering Technique*](https://diglib.eg.org/handle/10.1111/cgf14050)
(2020), so climbing to space has no swap or seam.

## What's in the air

| Constituent | Effect | Thins out by *e* every |
|---|---|---|
| Molecules (Rayleigh) | Scatters blue ~6× more than red: blue skies, red sunsets | 1/8 of air height (500 m) |
| Haze (Mie) | Scatters all wavelengths mostly forward: solar glow | 1/20 of air height (200 m) |
| Ozone | Absorbs some green and red, keeping twilight blue | Peak layer ~1/4 of the way up |

Default air height is 4 km (scale height 500 m) — four times taller than strict
1:100 Earth scale (1 km / 85 m). That gives the 1:1 shuttle room to fly on
wings without pushing orbits too high, and [flight physics](flight.md#wings)
([`Air`](api/wgpu_test/game/flight/struct.Air.html)) shares this air profile.

Because sky color depends on total air traversed, each constituent keeps
Earth's total column density regardless of shell height.

## Tables instead of rays

Ray-marching scattering per pixel would be too slow. Instead,
[`AtmosphereTables`](api/wgpu_test/renderer/atmosphere/struct.AtmosphereTables.html) compute passes
cache small lookup tables that only refresh when their inputs change:

```mermaid
flowchart TD
  Air["Air settings (Height, Air, Haze, Sunset)"] --> Static["Static LUTs: Transmittance, Multiscatter, Irradiance"]
  SunView["Sun, View & Ground Color"] --> Dynamic["Per-frame LUTs: Sky-view, Aerial, Environment cube"]
  Static --> Dynamic
  Static --> Shaders["Sky, Clouds & PBR Shaders"]
  Dynamic --> Shaders
```

| Table | Size | Holds | Rebuilt when |
|---|---|---|---|
| Transmittance | 256 × 64 ([`TRANSMITTANCE_SIZE`](api/wgpu_test/renderer/atmosphere/constant.TRANSMITTANCE_SIZE.html)) | Light surviving to space, by height and angle | Air settings change |
| Multiscatter | 32 × 32 ([`MULTISCATTER_SIZE`](api/wgpu_test/renderer/atmosphere/constant.MULTISCATTER_SIZE.html)) | Light scattered twice or more, by height and sun angle | Air settings change |
| Irradiance | 128 × 16 ([`IRRADIANCE_SIZE`](api/wgpu_test/renderer/atmosphere/constant.IRRADIANCE_SIZE.html)) | Whole-sky light on ground, by height and sun angle | Air settings change |
| Sky view | 192 × 144 ([`SKY_VIEW_SIZE`](api/wgpu_test/renderer/atmosphere/constant.SKY_VIEW_SIZE.html)) | Sky around camera, densest at horizon | View or sun changes (inside air) |
| Aerial | 48 × 32 × 64 (two, [`AERIAL_SIZE`](api/wgpu_test/renderer/atmosphere/constant.AERIAL_SIZE.html)) | In-scattered light and transmittance vs. distance | View or sun changes (inside air) |
| Environment | 128² cube ([`ENVIRONMENT_SIZE`](api/wgpu_test/renderer/atmosphere/constant.ENVIRONMENT_SIZE.html)) | Surrounding sky, ground, and stars for reflections | View, sun, or ground color map changes |

Multiple scattering keeps the sky bright away from the sun. Following Hillaire,
each bounce is treated isotropically with return factor *f*, summing all higher
orders analytically as `1 / (1 − f)` times the second bounce.

### From space

Sky-view and aerial tables apply only inside the air shell
([`camera_in_air`](api/wgpu_test/renderer/atmosphere/fn.camera_in_air.html)). Above it, sky
pixels intersecting air march directly in 32 steps, while terrain evaluates
aerial haze per vertex in 16 steps and interpolates across triangles (per-pixel
cost a third of the frame rate). Both paths sum the same physics, making the
handover invisible.

<div class="shots">
<figure><a href="screenshots/35-orbit-planet-view.png"><img src="screenshots/35-orbit-planet-view.png" alt="Shuttle above the blue rim of the atmosphere" loading="lazy"></a><figcaption>Above the air, the atmosphere is a thin blue rim along the horizon.</figcaption></figure>
</div>

## What it lights

- **Sun:** white above air ([`Sunlight`](api/wgpu_test/renderer/atmosphere/struct.Sunlight.html)), reddened per surface by air along the sun ray and
  blocked by the planet's shadow for natural dawn and dusk.
- **Sky & ground bounce:** upward normals take sky irradiance; downward normals
  take local ground color ([Indirect light](rendering.md#indirect-light)),
  replacing skybox lighting.
- **Reflections:** sampled from the environment cube, blending to the local
  average sky over 0.8–4 km from the camera.
- **Stars:** Milky Way skybox ([`Backdrop`](api/wgpu_test/world/backdrop/struct.Backdrop.html)) dimmed by air and faded out as foreground sky
  brightens.
- **Moon & starlight:** moonlight passes through the same air ([The moon](#the-moon));
  faint starlight ([`STARLIGHT`](api/wgpu_test/renderer/atmosphere/constant.STARLIGHT.html)) is all there is on moonless nights: enough to make out shapes nearby, but little more. The
  World Builder adds a fill light 20 times as strong, so you can see what you edit on
  the night side.
- **Night vision:** on the ground only, exposure boosts up to 6× after sunset so
  sunsets never wash out.

## Sunsets on a small planet

![Atmosphere scale heights and small-planet sunset path](diagrams/atmosphere-sunset-curve.svg)

Earth's horizon crosses ~35× more air than straight up, whereas this smaller
planet curves away so quickly that a 4 km shell crosses only ~14× — producing
pale yellow sunsets.

As the one non-physical tweak, [`Atmosphere`](api/wgpu_test/renderer/atmosphere/struct.Atmosphere.html) stretches low-sun paths toward Earth-like
optical depth: ~2.5× at the horizon for **Sunset Color** `1.0`, and ~3.25× at
the default `1.5`, with zero boost overhead (`0` gives the planet's true pale
sunset).

<div class="shots grid">
<figure><a href="screenshots/24-golden-hour.png"><img src="screenshots/24-golden-hour.png" alt="Yellow sunset glow behind clouds" loading="lazy"></a><figcaption>The sun drops to the horizon.</figcaption></figure>
<figure><a href="screenshots/25-sunset.png"><img src="screenshots/25-sunset.png" alt="Orange and red clouds after sunset" loading="lazy"></a><figcaption>Moments later, the clouds turn orange and red.</figcaption></figure>
</div>

## Time of day

The sun orbits the planet once per day (driven by [`SkyParams`](api/wgpu_test/world/sky/struct.SkyParams.html) and pushed to the scene by [`apply_sky`](api/wgpu_test/fn.apply_sky.html)). Local time follows longitude under the
camera: 12:00 at solar noon, 18:00 at sunset, and night on the far side.

<div class="shots">
<figure><a href="screenshots/26-night.png"><img src="screenshots/26-night.png" alt="Starry night sky above moonlit grass" loading="lazy"></a><figcaption>Night in the same spot, a few hours later.</figcaption></figure>
</div>

## The moon

The moon ([`Moon`](api/wgpu_test/world/moon/struct.Moon.html)) is NASA's 3D lunar model placed directly in the scene and lit by the
sun, so lunar phases emerge naturally.

| Property | Real moon | 1:100 planet scale | In game |
|---|---:|---:|---:|
| Radius | 1,737 km | 17.4 km | 17.4 km |
| Distance | 384,400 km | 3,844 km | 1,769 km |
| Angular width | 0.52° | 0.52° | 1.15° |

The sky renders the sun disc at 0.01 rad radius (~2× real size so it reads as a
disc, not a dot). Placing the 17.4 km moon at `17.4 / 0.01 = 1,740 km` plus
half the planet's radius matches the sun's apparent width — 2 % larger overhead
and 2 % smaller at moonrise.

- **Orbit:** trails the sun on a 29.5-day synodic cycle, tidally locked so the
  same face points planetward (full moon rises at sunset; new moon crosses with
  the sun).
- **Moonlight:** peaks at full moon and drops faster than lit area. Set ~50×
  dimmer than sunlight (vs. 400,000× in reality) to match dark-adapted eyes, it
  fades as you approach the moon so it never lights its own dark side, and
  takes over directional shadows after sunset.
- **Eclipses:** a new moon crosses the sun, casting a dark spot across the
  globe and dimming the sky inside it; a full moon rides 5° off the sun's plane,
  clearing the planet's shadow.

<div class="shots">
<figure><a href="screenshots/10-moon.png"><img src="screenshots/10-moon.png" alt="The moon filling the view" loading="lazy"></a><figcaption>The moon, seen from the World Builder’s Moon tab.</figcaption></figure>
</div>

## The settings

Found on the World Builder's **Atmosphere** tab, these [`SkyParams`](api/wgpu_test/world/sky/struct.SkyParams.html) apply globally across
worlds and persist in the browser ([`SKY_STORAGE_KEY`](api/wgpu_test/ui/world_generator/constant.SKY_STORAGE_KEY.html)):

| Setting | Default | Range | Effect |
|---|---:|---:|---|
| Time of Day | Noon at default sun | 0–24 h | Local time under camera (also your landing time if unchanged) |
| Moon | ~2.8 days before full | 0–29.53 days | Lunar phase from new moon to new moon |
| Day Length | 24 min | 0–60 min | Real minutes per full day (`0` freezes sun; at 24, 1 game min = 1 real s) |
| Height | 4 km | 3–30 km | Top of air; sets space boundary for [flight](flight.md#wings) on next launch |
| Air | 1 × Earth | 0–5 | Overhead optical depth (paler days, redder dusks; visual only, no drag change) |
| Haze | 1.5 × clear day | 0–20 | Solar glow size and aerial visibility |
| Sunset Color | 1.5 × Earth | 0–3 | Low-sun reddening factor |

During gameplay, hold `[` or `]` to scrub time backward or forward at 1.5 hours
per second (the moon moves in sync). [Clouds](clouds.md) ([`CloudParams`](api/wgpu_test/world/sky/struct.CloudParams.html)) share the
**Atmosphere** tab (**Clouds** and **Cloud Look** cards) and reuse these same
lighting and haze tables.

<div class="shots">
<figure><a href="screenshots/08-builder-atmosphere.png"><img src="screenshots/08-builder-atmosphere.png" alt="World Builder Atmosphere tab" loading="lazy"></a><figcaption>The Atmosphere tab: sun, moon and clouds on the left, air and cloud look on the right.</figcaption></figure>
</div>

## Not yet implemented

- Volumetric light shafts (mountains shadow ground, not air).
- Moonlight scattering in air (night sky stays black around a full moon).
