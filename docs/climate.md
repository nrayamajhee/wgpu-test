# Climate

The climate says how warm a place is and how much rain falls there. The land's
biomes follow it and the polar sea freezes by it. It knows nothing about either:
it only answers questions, so clouds and plants can ask the same ones.

The method is from Devote's video
[*How I Built a Truly Accurate Planet Generator*](https://www.youtube.com/watch?v=CeJz8tsgCPw).

## Asking about a place

`src/world/climate.rs` has all of it:

```rust
let climate = Climate::new(&params.climate, params.terrain.highest());
let here = climate.at(direction, altitude);
```

| Call | Gives |
|---|---|
| `at(direction, altitude)` | Temperature (°C) and precipitation (mm per year) there, `altitude` metres above the sea |
| `at_sea_level(direction)` | The same, if the place lay by the sea |
| `sea_level_temperature(direction)` | Only the temperature, in about half the time |
| `sea_frost(direction)` | °C below what keeps the sea frozen all year; negative where it's open |

`direction` points from the planet's center. Everything is a **yearly mean**, so
it doesn't change with the time of day.

## Temperature

Five things add up:

1. **Latitude.** By the sea, Earth has about 27 °C at the equator and −22 °C at
   the poles. It stays warm through the tropics and falls off further out, because
   winds even out the tropics. The cube of the sine of the latitude comes close
   to that curve. The poles are where the sun never passes overhead: both use the
   axis that the sun turns about.
2. **Sun strength.** A body gives off heat with the fourth power of its
   temperature, so temperatures (in kelvins) go with the fourth root of the
   sunlight. With 30 % less sun the mean of 15 °C drops to −10 °C.
3. **Axial tilt.** The more the axis leans, the more sun the poles get over a
   year. The difference between equator and pole goes with 3 cos²(tilt) − 1. It's
   Earth's at 23.4°, none at 55°, and beyond that the poles are the warm end. Tilt
   only moves warmth around: the mean over the globe stays. There are no seasons
   in the game, so the tilt doesn't move the sun in the sky.
4. **Variation.** Noise makes places up to about 5 °C warmer or colder than usual
   for their latitude, or the zones would be straight bands.
5. **Altitude.** Earth's air gets 6.5 °C colder per kilometre. The relief here is a
   hundred or so metres, which would make less than 1 °C. But it stands for mountain
   ranges, so the loss is set by its result: the highest possible peak is **45 °C**
   colder than the sea, whatever Strength makes its height. For the top of Everest
   it would be 57 °C. The default is less, because more of the land here is
   high up.

## Rain and snow

The rain by latitude is a curve with five settings:

- The **equator** gets 2,500 mm a year.
- From there it falls to 80 mm in the **desert belts**, driest at 25° north and south.
- **Recovery:** 20° further out, it's back to 1,000 mm.

Noise adds or takes up to about 600 mm, so that deserts have wetter ends and gaps.
Cold air carries little water: below 10 °C the rain gets less, down to a fifth of
it at −15 °C.

## Sea ice

The sea is frozen where the yearly mean of the air is below **−8 °C**. That's well below
freezing, because summer melts the ice where it's only just cold enough. With the
defaults that is 9 % of the sea, around both poles.

## Usual clouds

The [clouds](clouds.md) move, but where they usually are comes from the
climate, so that they never change it. The workers ask each place:

- **Humidity:** the rain, as a share of the rain plus what the warmth could
  evaporate (after Turc). Wet, cool places are humid; hot deserts aren't.
- **Cover:** none below 8 % humidity, rising to 80 % of the time at 70 %. With
  the defaults the equator is cloudy two thirds of the time, the desert belts
  3 %, and the temperate west 79 %.
- **Towers:** clouds grow tall where it's both warm (from 12 °C, fully at 26 °C)
  and humid. Elsewhere their tops are flat.
- **Water:** warm air holds more water, about 7 % more per degree. A cloud at
  15 °C holds as much as the Density setting says; at the poles a tenth of that,
  and in the tropics a quarter more.

The answers fill a cube map, 64² texels a face, sent along with the ground
colors.

## Cost

A question takes two noise lookups of four octaves each. For the land that adds about
5 % to building a patch, on the workers. `sea_frost` skips the noise wherever it
couldn't decide anything, which is most of the globe.
