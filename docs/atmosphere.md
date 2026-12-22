# Atmosphere

The planet has air: a blue sky that reddens at sunset and turns black as you
climb out of it, haze over distant hills, and a thin blue edge seen from space.
None of these is an effect of its own. They all come from one model of how
sunlight scatters, after Sébastien Hillaire's
[*A Scalable and Production Ready Sky and Atmosphere Rendering Technique*](https://diglib.eg.org/handle/10.1111/cgf14050)
(2020), so there's no point on the way up where one sky is swapped for another.

## What's in the air

| Constituent | Does | Thins out by *e* every |
|---|---|---|
| Molecules (Rayleigh) | Scatter blue light about six times as much as red: blue skies, red sunsets | 1/8 of the air's height (500 m) |
| Haze (Mie) | Scatters all colors, mostly forward: the glow around the sun | 1/20 of it (200 m) |
| Ozone | Absorbs some green and red, which keeps twilight blue | Not so: a layer around a quarter of the way up |

The air is 4 km high by default, thinning every 500 m. Earth's, at this
planet's 1:100, would end at about 1 km, thinning every 85 m. This is four
times higher so that the 1:1 shuttle has room to fly in it: in Earth-scale
air its wings would stop working a few hundred metres up. Any higher, and
orbits (which must clear the air) would go round far above the ground. The
[flight physics](flight.md#wings) uses the same air. What colors a sky is how much
air the light crosses, so each constituent keeps the total it has above a point
on Earth, whatever the height.

## Tables instead of rays

Adding up scattered light along the view for every pixel would be far too slow.
Compute passes fill small lookup tables that the shaders sample:

| Table | Size | Holds | Filled |
|---|---|---|---|
| Transmittance | 256 × 64 | Light left after crossing the air to space, by height and angle | When the air's settings change |
| Multiscatter | 32 × 32 | Light scattered twice or more, by height and sun angle | Same |
| Irradiance | 128 × 16 | Light of the whole sky on the ground, by height and sun angle | Same |
| Sky view | 192 × 144 | The sky around the camera, finest at the horizon | When the view or sun changes, in the air |
| Aerial | 48 × 32 × 64 (two) | Light added and removed by the air up to each distance in view | Same |
| Environment | 128² cube | Sky, ground and stars all around, for reflections | When the view, sun, or ground color map changes |

Light that scatters many times is what keeps a sky bright away from the sun. The
paper's shortcut is to treat it as equal from all sides: each round returns the
same share *f* of the one before, so all of them add up to 1 / (1 − *f*) times
the second.

### From space

The sky view and aerial tables only work from inside the air. Above it, sky
pixels cross the air directly in 32 steps, and only those that meet any. For
the ground this is done per vertex in 16 steps and blended across each
triangle: the haze changes smoothly, and per pixel it cost a third of the frame
rate. Both ways add up the same light, so the changeover doesn't show.

## What it lights

- **Sun.** Light is white above the air. Every surface reddens it by the air
  between itself and the sun, and loses it in the planet's shadow, so dawn and
  dusk lie across the globe where they should.
- **Sky.** Surfaces facing up are lit by the sky over them, and those facing
  down by the ground, in that ground's own color (see
  [Indirect light](rendering.md#indirect-light)). This replaces the skybox's light.
- **Reflections** come from the environment table. Far from the camera (0.8 to
  4 km) they change to the average sky over the surface itself.
- **Stars** are the Milky Way skybox. Air dims them, and they fade as the sky in
  front brightens, as they do for eyes used to daylight.
- **Moon.** It lights the night, through the same air as the sun. See
  [The moon](#the-moon).
- **Ambient light.** Everything gets a faint, even light, so with no sun or moon
  up you can still make out shapes. It's a fifth of what the World Builder uses
  to keep the globe's night side readable.
- **Night vision.** Once the sun has set, the view brightens by up to 6×, on
  the ground only. It waits until then because brightening a sunset washes out
  its colors.

## Sunsets on a small planet

![Atmosphere scale heights and small-planet sunset path](diagrams/atmosphere-sunset-curve.svg)

Light from Earth's horizon crosses about 35 times as much air as from straight
up. This planet curves away so soon that at the default 4 km air height it's
about 14 times, and an honest sunset is pale yellow.

So light from a low sun counts as having crossed more air than it did: up to
~2.5× at the horizon for an Earth-like sunset (1.0) — and ~3.25× at the default
setting of 1.5 — with nothing extra overhead. This is the one place where the
model isn't physical. **Sunset Color** sets how far it goes: 0 is this planet's
real sunset, 1 is Earth's.

## Time of day

The sun circles the planet once a day. Local time depends on where you are: it's
12:00 where the sun is at its highest, and night on the other side. At 18:00 the
sun sets.

## The moon

The moon is NASA's 3D lunar model, a real object in the scene that the sun
lights, so its phases come about by themselves.

| | Real moon | Shrunk like the planet (1:100) | In the game |
|---|---:|---:|---:|
| Radius | 1,737 km | 17.4 km | 17.4 km |
| Distance | 384,400 km | 3,844 km | 1,769 km |
| Width in the sky | 0.52° | 0.52° | 1.15° |

It looks exactly as wide as the sun, as the real one nearly does. The sky draws
the sun's disc with a radius of 0.01 radians, about twice as wide as in life, to
read as a disc rather than a dot. A 17.4 km moon looks that wide from
17.4 / 0.01 = 1,740 km, which is why it's closer than scale. The ground is nearer to
it at noon than at moonrise, by the planet's radius, so its orbit is half of
that wider: the moon is 2% bigger than the sun overhead and 2% smaller on the
horizon.

- **Orbit.** It goes around with the sun but falls behind a little each day, and
  is back after 29.5 days. A full moon rises at sunset and a new one crosses the
  sky with the sun. The same side always faces the planet.
- **Moonlight** is strongest at full moon and fades faster than the lit part of
  the disc. A real full moon is 400,000 times dimmer than the sun. This one is
  about 50 times dimmer, as it seems to eyes used to the dark. Moonlight also
  fades down as you approach the moon itself, so it doesn't light its own dark
  side. Once the sun has set, the shadows are the moon's.
- **Eclipses.** A new moon passes in front of the sun. Its shadow is a dark spot
  on the globe, and from inside it the sky darkens. A full moon rides 5° off the
  sun's path, clear of the planet's shadow.

## The settings

These are on the World Builder's **Atmosphere** tab. Like the level of
detail, they cover every world and are remembered in the browser.

| Setting | Default | Range | What it does |
|---|---:|---:|---|
| Time of Day | Noon at the default sun | 0–24 h | Local time under the camera, which is where you land if you don't move on before confirming the spawn point. |
| Moon | ~2.8 days before full | 0–29.53 days | The moon's phase, from one new moon to the next (nearly three days before full by default). |
| Day Length | 24 min | 0–60 min | Real minutes for a whole day, or 0 for a sun that stands still. At 24, a game minute passes each real second. Time passes while playing. |
| Height | 4 km | 3–30 km | Top of the air. Space begins there for [flight](flight.md#wings) too, from the next launch. |
| Air | 1 × Earth | 0–5 | Amount of air overhead: more is paler by day and redder at dusk. Looks only; it doesn't change drag. |
| Haze | 1.5 × a clear day | 0–20 | Size of the glow around the sun, and how far you can see. |
| Sunset Color | 1.5 × Earth | 0–3 | How red a low sun gets. |

While playing, hold `[` or `]` to turn the time back or forward by 1.5 hours a
second. The moon moves along with it.

The [clouds](clouds.md) share the **Atmosphere** tab, in the **Clouds** and
**Cloud Look** cards. They're lit by the same tables as the sky, and the air
hazes them as it does the ground.

## Not yet implemented

- Shafts of light: mountains shade the ground but not the air.
- Moonlight in the air: the night sky stays black around a full moon.
