# Clouds

The clouds are ray-marched through a layer of air 60 to 180 m up, lit by the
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
   [Usual clouds](climate.md#usual-clouds)).
2. **The weather.** A noise pattern, carried by the wind, says how cloudy each
   place is right now. Where its value is below the usual cover, there's a
   cloud. Over time each place is cloudy as often as the climate says. A test
   checks this at five covers, to within 2 %.

The weather has no state. It's worked out from how far the wind has blown, in
metres, so it's the same every time for the same moment, and it costs nothing
to keep.

## The wind

The trade winds blow west near the equator, and the westerlies blow east
further out, as on Earth. Each band turns the pattern about the pole: a place
looks upwind by an angle of (4s² − 1) · run / R, where s is the sine of its
latitude. Swirls of noise bend the flow.

Bands moving at different speeds stretch the pattern into stripes in time. So
there are two copies of it, each started fresh in turn and faded in while the
other fades out, every 2.4 km of wind. Neither lives long enough to shear far.

## Drawing them

Each frame:

1. **Weather map.** A compute pass writes the cover and cloud tops of one face
   of a 256² cube map.
2. **Shade map.** A second pass marches 8 steps from sea level toward the sun
   (or, at night, the moon) and stores how much light gets through, in a 512²
   cube map. The ground and sea look it up for their shadows.
3. **March.** At half resolution, a ray from the camera through the layer
   samples two baked noises: a 128³ Perlin-Worley shape and a 32³ Worley
   detail that erodes the edges. Each sample marches 5 short steps toward the
   light. The light uses Wrenninge's three copies of the scattering, for the
   bright edges of thick clouds, and a phase function with a forward and a
   back lobe, for the silver lining. The air between the camera and the
   clouds hazes them, as it does the ground.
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
  is 20 m or more.
- **March.** Beyond 3 km the clouds are a few pixels across. There they skip
  the detail noise, march 3 longer steps toward the light instead of 5, and
  the fewest steps along the ray goes from 12 down to 6 by 9 km. The change is
  sharp but doesn't show.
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

The heights are set for how the sky looks from the ground, where the player
spends their time. From 1.8 m up the horizon is only about 150 m away; on
Earth it's 4.8 km, and the cloud base is about 0.3 of that. Here that's about
45 m. So the clouds start at 60 m, below the tallest peaks (100 to 130 m),
which rise into them as real high mountains do. From orbit the layer looks
thin. The air goes on to 800 m.

Cold air holds little water: about 7 % less for each degree colder. So a cloud's
water, and how much light it stops, goes with the temperature where it is
(see [Usual clouds](climate.md#usual-clouds)). Polar clouds are thin enough to
see the ice through; tropical towers are the darkest underneath.

## The settings

These are on the World Builder's **Clouds** tab. Like the rest of the sky, they
cover every world and are remembered in the browser. **Reset** on that tab
restores them alone.

| Setting | Default | What it does |
|---|---:|---|
| Clouds | On | Whether there are any. |
| Cover | 1 × usual | How cloudy, relative to what the climate makes usual. At 2, most places are overcast. |
| Density | 1 × real clouds | How much light a metre of cloud stops. |
| Height | 60 m | Bottom of the layer. |
| Thickness | 120 m | From the bottom to the tops of the tallest clouds. The top stays below the top of the air. |
| Wind Speed | 8 m/s | How fast the weather moves. It stops when the game is paused. |

**Hide Clouds**, in the World Builder's bottom bar, hides them while you build,
to see the ground under them. Unlike the Clouds switch, it isn't remembered,
and the game always has them.

## Not yet implemented

- Rain, and clouds that darken before it.
- Clouds seen through the water from below: the surface hides them.
