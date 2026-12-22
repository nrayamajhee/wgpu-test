# Clouds

The clouds are ray-marched through a layer of air 300 m to 1 km up, lit by the
[atmosphere's](atmosphere.md) tables, and blown along by the wind. They cast
shadows that move over the ground and the sea.

## Climate stays, weather moves

The [climate](climate.md) is fixed when a world is built, and the biomes come
from it. If the clouds changed it, the deserts would turn green as they moved.
So the clouds are weather on top of the climate, and they never feed back into
it:

1. **The usual clouds.** The climate says how cloudy each place usually is, and
   how tall its clouds grow. The workers bake this into a small map, 64² texels
   a cube face, along with the ground colors (see
   [Usual clouds](climate.md#usual-clouds)). The map is read through the
   same swirls as the weather (below, standing still), so the edges of the
   cloudy belts wander like the biomes' borders instead of following the
   latitudes.
2. **The weather.** A noise pattern, carried by the wind, says how cloudy each
   place is right now. Where its value is below the usual cover, there's a
   cloud. Over time each place is cloudy as often as the climate says. A test
   checks this at five covers, to within 4 %.

The weather has no state. It's worked out from how far the wind has blown, in
metres, so it's the same every time for the same moment, and it costs nothing
to keep.

## The wind

The trade winds blow west near the equator, and the westerlies blow east
further out, as on Earth. Each band turns the pattern about the pole: a place
looks upwind by an angle of (4s² − 1) · run / R, where s is the sine of its
latitude.

The pattern's largest features are 14 km across by default (the **Weather
Size** setting), the size of weather systems at the planet's 1:100 scale.
Before it's read, it's carried in three short steps along the contours of a
second noise (0.65 of the weather's size, plus one at 0.4 of that), each step
moving it 0.08 of the weather's size times the **Swirl** setting.
Flowing along contours moves it without bunching it up, and the steps curl it
into eddies. The wind's run makes the eddies wind tighter as a copy ages.

Near each pole a **polar vortex** winds it into spiral arms. From 33° of
latitude to the pole, each ring of latitude is turned a little further than the
one before, up to 2.6 radians (times **Swirl**) at the pole itself.

Bands moving at different speeds stretch the pattern into stripes in time. So
there are two copies of it, each started fresh in turn and faded in while the
other fades out, every 24 km of wind. Neither lives long enough to shear far.

## Drawing them

Cloud passes split around the main render pass so terrain and water can read
cloud shadows while clouds composite cleanly against the finished depth buffer:

```mermaid
flowchart LR
  U["Usual clouds cube"] --> WS["Pre-pass: Weather & Shade"]
  WS --> M["Main render pass (reads cloud shade)"]
  M --> MR["Post-pass: March"]
  MR --> TR["Temporal resolve"]
  TR --> C["Composite"]
```

Once the workers finish baking the usual-clouds cube map, the clouds fade in
smoothly over 3 seconds. Each frame:

1. **Weather map.** Before the main pass, a compute pass writes the cover,
   cloud tops, and climate water content (third channel) for one face of a
   256² cube map (or all 6 faces when settings refresh).
2. **Shade map.** A second pre-pass marches 8 steps from sea level toward the
   sun (or, at night, the moon) and stores how much light gets through in a
   512² cube map. The ground and sea look it up for their shadows during the
   main pass.
3. **March.** After the main pass, at half resolution, a ray from the camera
   through the layer samples two baked noises: a 128³ Perlin-Worley shape and
   a 32³ Worley detail that erodes the edges. Bases are flat. From a quarter of
   the way up a cloud, less and less of the sky counts as cloud, so only the
   shape noise's strongest billows reach the top, and the cloud also thins
   toward it (to 30 % at the very top). Tops are then rounded and uneven even
   when the clouds are dense, rather than a flat lid. The number of steps along
   the ray isn't rounded to a whole number: rounded, it jumped along circles
   around the point under the camera, and thin flat clouds turned see-through
   and speckled on one side. Each sample marches 5 short steps toward the
   light — switching from sunlight to moonlight at night whenever moonlight is
   brighter. The light uses Wrenninge's three copies of the scattering, for the
   bright edges of thick clouds, and a phase function with a forward and a back
   lobe, for the silver lining. The air between the camera and the clouds hazes
   them, as it does the ground.
4. **Resolve.** At full resolution, each pixel blends the half-resolution
   samples around it, weighted by depth so clouds don't bleed over the ground in
   front of them. It mixes in 10 % of the new frame with last frame's,
   moved to where it is now. Last frame's color is clamped to the range of
   the pixels around it, so moving things leave no trails. The start of
   each ray shifts a little every frame, and averaging the frames hides the
   steps.
5. **Composite** onto the frame.

## Level of detail

Clouds cost the most close up, where the layer fills the screen. Only what
can be seen is worked on, and the far side of the world is never drawn:

- **Maps.** Only cube faces with clouds that can be seen from the camera are
  updated: those within the horizon, plus clouds tall enough to rise above it.
  Each of those faces is redone about every 6 frames, in turn. Every 8th
  update is of a face out of view, so it's fresh when it turns into view. At the
  default wind the clouds move less than a metre between updates, and a texel
  is 200 m or more.
- **March.** Beyond 30 km the clouds are a few pixels across. The detail noise
  fades out from 15 km to 30 km, light is marched in 3 longer steps instead
  of 5 from somewhere between 18 and 42 km (it differs from pixel to pixel,
  and the frames' history smooths it), and the fewest steps along the ray goes
  from 12 down to 6 by 90 km. Switched all at once at one distance, these drew
  a sharp circle around the point under the camera, with eroded, see-through
  clouds inside it.
- **Resolve.** Where there are no clouds anywhere near a pixel, it writes clear
  air and stops.

With clouds on, a frame of the zoomed-in World Builder takes 4 to 5 ms more
of the GPU than with them off, down from about 14 ms before these steps. From
orbit it's 0.5 ms more.

## Near the camera

Looking down from among the clouds, as in the World Builder zoomed in or when
choosing where to land, the clouds between the camera and the ground fade out.
The clear space eases in and out over half a second. While playing, you see
them all.

## How high

The heights are set by how much air is left, as on Earth, but kept off the
ground. The air thins by *e* every 500 m, so the base, at 300 m, has 55% of
sea-level air, as Earth's air has at about 5 km, where its mid-level clouds
sit. The tops, at 1 km, have 13.5%, as Earth's at about 17 km, the tops of
its biggest storms. The base is at the height of the tallest peaks (about
300 m), which rise into the clouds as real high mountains do. Below them is
room to fly under the clouds; above them the air is nearly gone. The air
goes on to 4 km.

True to the planet's 1:100 the clouds would start 10 m up and end 30 m up
(storms 150 m): fog around the player, not clouds. From the ground the base
is about 0.6 of the way to the horizon (480 m away from 1.8 m up), against
about 0.2 on Earth.

How dense a cloud is doesn't depend on air pressure: as on Earth, it depends
on the water in it, and cold air holds about 7 % less water for each degree
colder. So a cloud's water content — and how much light it stops — follows the
local temperature (see [Usual clouds](climate.md#usual-clouds)) while also
thinning toward its top. Polar clouds are thin enough to see the ice through;
tropical towers are the darkest underneath.

Everything about them is ten times the size it was when the planet was 1:1000,
and they stop a tenth as much light per metre, so they look as they did, only
bigger. Their shapes' noise tiles are 6.4 km and 900 m across.

## The settings

These are on the World Builder's **Atmosphere** tab, in the **Clouds** and
**Cloud Look** cards. Like the rest of the sky, they cover every world and are
remembered in the browser. **Reset** on that tab restores the whole sky. There
is no dedicated on/off switch button, though setting **Cover** to `0` clears
and disables the cloud layer.

| Setting | Default | Range | What it does |
|---|---:|---:|---|
| Cover | 1 × usual | 0–2 | How cloudy, relative to what the climate makes usual (`0` disables clouds). Below 1 it scales the usual cover. Above 1 it moves the cover toward 85 % of the sky, wet places most, so there are always gaps and deserts stay clearer. It acts unevenly: a noise that stands still (2.5 × the weather's size) makes it count for more in some places and less in others, so changing it grows or clears patches rather than whole belts. At 1 it follows the climate everywhere. |
| Density | 1 × real clouds | 0.1–4 | How much light a metre of cloud stops. At 1, a tenth of what a real one does: they're ten times as big, so a whole cloud stops as much. |
| Weather Size | 14 km | 3–60 km | Width of the weather's largest features, so of the biggest clouds. The climate says how often a place is cloudy; this says how big each cloud is. Larger, they follow the climate's map more closely. |
| Height | 300 m | 200 m–4 km | Bottom of the layer. |
| Thickness | 700 m | 300 m–4 km | From the bottom to the tops of the tallest clouds. The top stays below the top of the air. |
| Wind Speed | 8 m/s | 0–40 m/s | How fast the weather moves. It stops when the game is paused. |
| Swirl | 1 × Earth | 0–2 | How much the weather curls into eddies and polar vortices. At 0 there are none, and the cloudy belts' edges follow the climate's map. |

**Hide Clouds**, a toggle in the World Builder's bottom bar (flipping to
**Show Clouds** when active), hides them while you build so you can inspect the
ground underneath. Clouds also hide automatically on the **LOD** tab and in the
climate Ground Views (**Temperature**, **Rain**, and **Clouds**). The toggle
isn't remembered, and gameplay always shows clouds unless **Cover** is `0`.

## Not yet implemented

- Rain, and clouds that darken before it.
- Clouds seen through the water from below: the surface hides them.
