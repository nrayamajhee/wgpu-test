# Climate

The [`Climate`](api/wgpu_test/world/climate/struct.Climate.html) model computes local warmth and precipitation. Biomes, polar sea
ice, plants, and clouds all query it directly while climate stays independent of
them.

It follows Devote's video
[*How I Built a Truly Accurate Planet Generator*](https://www.youtube.com/watch?v=CeJz8tsgCPw).

## What climate provides

Given a direction from the planet's center and an altitude above sea level, the
model returns four time-of-day-independent yearly means via [`Conditions`](api/wgpu_test/world/climate/struct.Conditions.html) and [`UsualClouds`](api/wgpu_test/world/climate/struct.UsualClouds.html):

| Output | Meaning |
|---|---|
| **Temperature (°C)** | Air temperature by latitude and elevation; seabed altitudes clamp to sea level so ocean floors stay no warmer than the surface. |
| **Yearly rainfall & snowfall (mm/yr)** | Precipitation from latitude, regional noise, and air temperature. |
| **Sea-ice freezing** | Degrees below the sea-level freezing threshold, controlling polar sea ice. |
| **Usual clouds** | Baseline cover, tower height, and water content that live weather varies around. |

All settings live in [`ClimateParams`](api/wgpu_test/world/climate/struct.ClimateParams.html) (World Builder → **Biomes → Climate**). The bottom
bar's **Temperature**, **Rain**, and **Clouds** [`GroundView`](api/wgpu_test/world/planet/enum.GroundView.html) modes paint these fields
directly onto the globe.

![Global climate bands and sea-level curves](diagrams/climate-bands.svg)

![Global climate maps: Temperature, Rain, and Usual Clouds](diagrams/climate-maps-globe.svg)

## Temperature

![Temperature curves by axial tilt, sun strength, and altitude](diagrams/climate-temperature.svg)

Five terms in [`Climate`](api/wgpu_test/world/climate/struct.Climate.html) (tuned via [`ClimateParams`](api/wgpu_test/world/climate/struct.ClimateParams.html)) combine to produce local air temperature:

| Factor | Default / Rule | Effect |
|---|---|---|
| **Latitude** | `sin³(latitude)` around the sun's spin axis | Drops from ~27 °C at the equator to −22 °C at the poles (where the sun never passes overhead), keeping the tropics broad as wind mixing does. |
| **Sun strength** | Scales kelvins by `sunlight^(1/4)` | Matches thermal radiation (`T⁴`); 30 % less sun drops the 15 °C global mean to −10 °C. |
| **Axial tilt** | 23.4° (Earth) | Equator-to-pole contrast scales with `3 cos²(tilt) − 1`: zero at 55°, warmer poles above 55°. Global mean stays fixed; there are no seasons so the sun path does not shift. |
| **Variation** | ±5 °C noise | Breaks straight latitude bands into regional warm and cool zones. |
| **Altitude** | **45 °C** cooler at maximum peak | Replaces Earth's 6.5 °C/km lapse (which would be <1 °C over ~100 m relief) regardless of Strength. Less than Everest's 57 °C because more of the planet's land sits high. |

<div class="shots">
<figure><a href="screenshots/04-ground-view-temperature.png"><img src="screenshots/04-ground-view-temperature.png" alt="Globe colored by temperature" loading="lazy"></a><figcaption>The Temperature view: warm lowlands, with the high mountain range standing out in blue.</figcaption></figure>
</div>

## Rain and snow

![Annual rainfall curve and cold-air moisture cap](diagrams/climate-rain-snow.svg)

Precipitation follows a latitude curve in [`Climate`](api/wgpu_test/world/climate/struct.Climate.html) adjusted by regional noise and cold-air
capacity (configured in [`ClimateParams`](api/wgpu_test/world/climate/struct.ClimateParams.html)):

| Parameter | Default | Effect |
|---|---|---|
| **Equator** | 2,500 mm/yr | Peak tropical rainfall at 0° latitude. |
| **Desert belt** | 80 mm/yr at 25° N/S | Driest subtropical bands on both sides of the equator. |
| **Recovery** | 1,000 mm/yr at +20° (45° N/S) | Temperate rainfall rebound poleward of the desert belts. |
| **Variation** | ±600 mm/yr noise | Carves wetter edges and gaps across the desert bands. |
| **Cold-air cap** | Below 10 °C → 1/5 at −15 °C | Scales rain down smoothly as cold air holds less moisture. |

<div class="shots">
<figure><a href="screenshots/05-ground-view-rain.png"><img src="screenshots/05-ground-view-rain.png" alt="Globe colored by yearly rain and snow" loading="lazy"></a><figcaption>The Rain view: a dry desert belt between wetter bands.</figcaption></figure>
</div>

## Sea ice

![Sea ice freezing threshold and high-latitude curve](diagrams/climate-sea-ice.svg)

The ocean freezes where yearly mean sea-level air temperature falls below
**−8 °C** (reported in [`Conditions`](api/wgpu_test/world/climate/struct.Conditions.html) and read by [`WaterSampler`](api/wgpu_test/world/planet/struct.WaterSampler.html)). That threshold sits well below 0 °C because summer melts marginal
ice. By default, sea ice covers 9 % of the ocean around both poles.

## Usual clouds

![Usual clouds humidity, polar highs, towers, and water content](diagrams/climate-usual-clouds.svg)

Moving [clouds](clouds.md) ([`Clouds`](api/wgpu_test/renderer/clouds/struct.Clouds.html)) vary around a static [`UsualClouds`](api/wgpu_test/world/climate/struct.UsualClouds.html) climate baseline so weather
never alters climate. Workers evaluate four quantities across the globe via [`paint_clouds`](api/wgpu_test/world/planet/color_map/fn.paint_clouds.html):

| Output | Rule | Default / Result |
|---|---|---|
| **Humidity** | `rain / (rain + potential evaporation)` (Turc) | Cool wet zones score high; hot deserts score low. |
| **Cover** | 0 % below 8 % humidity → 80 % at 70 % humidity; above 65° latitude, **polar highs** (sinking dry air) cut cover by up to 60 % | Equator ~2/3 cloudy, desert belts ~3 %, temperate belts ~79 %, poles relatively clear despite high cold-air humidity. |
| **Towers** | Ramps across 12–26 °C and 30–60 % humidity | Tall convective towers where warm and humid; flat tops elsewhere. |
| **Water** | +7 % per °C | Matches the Density setting at 15 °C, drops to 1/10 at the poles, rises +25 % in the tropics. |

Workers bake these into a 64²-per-face cube map ([`USUAL_CLOUDS_SIZE`](api/wgpu_test/renderer/clouds/constant.USUAL_CLOUDS_SIZE.html), ~1.6 km/texel) via [`ColorMap`](api/wgpu_test/world/planet/color_map/struct.ColorMap.html) as an urgent job
ahead of terrain patches and ground-color strips so the sky updates immediately.

<div class="shots">
<figure><a href="screenshots/06-ground-view-usual-clouds.png"><img src="screenshots/06-ground-view-usual-clouds.png" alt="Globe shaded by usual cloud cover" loading="lazy"></a><figcaption>The Clouds view: usual cover thins out over the desert belt.</figcaption></figure>
</div>

## Cost

Each [`Climate`](api/wgpu_test/world/climate/struct.Climate.html) query runs two 4-octave [`SimplexFbm`](api/wgpu_test/world/planet/struct.SimplexFbm.html) lookups (~5 % of a worker land-patch build).
Sea-ice checks skip noise far outside the freezing band, covering most of the
globe.
