# Clouds

Clouds ([`Clouds`](api/wgpu_test/renderer/clouds/struct.Clouds.html), configured via [`CloudLayer`](api/wgpu_test/renderer/clouds/struct.CloudLayer.html)) ray-march through an air layer 300 m to 1 km up, lit by the
[atmosphere's](atmosphere.md) tables and carried by global winds. They cast
moving shadows across land and sea.

## Climate stays, weather moves

World [climate](climate.md) ([`Climate`](api/wgpu_test/world/climate/struct.Climate.html)) is fixed at generation so moving clouds never turn
deserts green. Clouds layer stateless weather on top of that climate baseline
([`UsualClouds`](api/wgpu_test/world/climate/struct.UsualClouds.html)):

| Factor | How climate shapes clouds |
|---|---|
| Cover | Climate humidity (8–70 %) sets usual cover (0–80 %); polar highs above 65° cut it by up to 60 %. A wind-driven noise field triggers clouds wherever its value drops below usual cover, matching climate averages within 4 %. |
| Towers | Clouds grow tall where air is both warm (12–26 °C) and humid (30–60 %); elsewhere tops stay flat. Above a quarter of cloud height, coverage narrows and density thins to 30 % so billows round off naturally. |
| Water content | Warm air holds ~7 % more water per °C (15 °C matches the **Density** setting). Polar clouds stay thin enough to show ice through; tropical towers darken underneath. |
| Swirling winds | Trade winds blow west near the equator and westerlies blow east further out; multi-step contour curl and polar vortices above 33° shape eddies and spiral arms. |
| Startup fade | Once workers finish baking the usual-clouds cube map ([`paint_clouds`](api/wgpu_test/world/planet/color_map/fn.paint_clouds.html)), clouds fade in smoothly over 3 seconds ([`GROW_IN`](api/wgpu_test/renderer/clouds/constant.GROW_IN.html)). |
| Moonlight | Both ground shading and cloud marching switch from sun to moon whenever moonlight is brighter at night. |

Because weather evaluates directly from total wind travel (in metres), it keeps
no simulation state and reproduces identically for any moment.

## The wind

Each latitude band rotates the weather pattern about the pole by
`(4s² − 1) · run / R` ([`upwind_angle`](api/wgpu_test/renderer/clouds/fn.upwind_angle.html)), where `s` is the sine of latitude. Default **Weather
Size** is 14 km — matching real weather systems at 1:100 planet scale.

Before sampling, the pattern steps three times along contours of a curl noise
(0.65× weather size plus a 0.4× octave), shifting `0.08 × Weather Size × Swirl`
per step.

Contour flow curls eddies without bunching them up, tightening as a copy ages.
Above 33° latitude, a **polar vortex** twists rings progressively up to
`2.6 rad × Swirl` at the pole.

To prevent differing band speeds from shearing clouds into endless stripes, two
pattern copies cross-fade ([`phases`](api/wgpu_test/renderer/clouds/fn.phases.html)) every 24 km of wind travel ([`PHASE_RUN`](api/wgpu_test/renderer/clouds/constant.PHASE_RUN.html)) so neither shears far.

## Drawing them

[`Clouds`](api/wgpu_test/renderer/clouds/struct.Clouds.html) passes split around the main render pass so terrain and water can read
cloud shadows while clouds composite cleanly over the finished depth buffer:

```mermaid
flowchart TD
  U["Usual clouds cube (64² worker)"] --> WS["Pre-pass: Weather (256²) & Shade (512²)"]
  WS --> M["Main render pass (reads cloud shade)"]
  M --> MR["Post-pass: Quarter-res Ray-March"]
  MR --> TR["Full-res Temporal Resolve"]
  TR --> C["Composite onto frame"]
```

![Cloud deck profile, ray-marching, and ground shadows](diagrams/cloud-layers-profile.svg)

| Pass | Resolution / stage | Work done | Update cadence |
|---|---|---|---|
| Usual clouds | 64² cube ([`USUAL_CLOUDS_SIZE`](api/wgpu_test/renderer/clouds/constant.USUAL_CLOUDS_SIZE.html), worker CPU) | Bakes climate cover, tower height, and water content through stationary swirls ([Usual clouds](climate.md#usual-clouds)) | Once per world or climate change (3 s fade-in) |
| Weather | 256² cube ([`WEATHER_SIZE`](api/wgpu_test/renderer/clouds/constant.WEATHER_SIZE.html), pre-pass compute) | Writes advected cover, cloud tops, and climate water content | 1 visible face/frame (~every 6 frames; every 8th off-screen; all 6 on refresh) |
| Shade | 512² cube ([`SHADE_SIZE`](api/wgpu_test/renderer/clouds/constant.SHADE_SIZE.html), pre-pass compute) | Marches 8 steps from sea level toward sun or moon for ground and water shadows | Same cadence as Weather |
| March | Half-res / ¼ pixels (post-pass compute) | Samples 128³ Perlin-Worley shape ([`SHAPE_SIZE`](api/wgpu_test/renderer/clouds/constant.SHAPE_SIZE.html)) and 32³ Worley detail ([`DETAIL_SIZE`](api/wgpu_test/renderer/clouds/constant.DETAIL_SIZE.html)) with fractional step counts, 5 light steps (Wrenninge 3-octave scattering + dual-lobe silver lining), and aerial haze | Every frame |
| Temporal resolve | Full-res (post-pass compute) | Depth-weighted upsample blending 10 % new frame with neighborhood-clamped reprojected history; skips clear-air pixels | Every frame |
| Composite | Full-res (post-pass render) | Blends resolved clouds onto the frame | Every frame |

Ray step counts remain fractional rather than rounded; integer rounding caused
concentric rings of see-through speckling in thin clouds. Shifting ray start
offsets slightly each frame lets temporal accumulation smooth steps without
trailing behind moving objects.

## Level of detail

Clouds cost the most close up, so invisible regions and distant detail are
aggressively culled:

- **Maps:** only cube faces visible within the horizon (plus tall clouds rising
  above it, picked by [`visible_faces`](api/wgpu_test/renderer/clouds/fn.visible_faces.html)) update, rotating one face per frame (~6-frame
  cycle, [`FACE_FRAMES`](api/wgpu_test/renderer/clouds/constant.FACE_FRAMES.html), with every 8th update refreshing an off-screen face,
  [`UNSEEN_EVERY`](api/wgpu_test/renderer/clouds/constant.UNSEEN_EVERY.html)). At default wind, clouds drift under
  1 m between updates against ≥ 200 m texels.
- **March:** detail noise fades out over 15–30 km; light steps drop from 5 to 3
  across a per-pixel dithered 18–42 km transition; minimum ray steps drop from
  12 to 6 by 90 km. Gradual dithering avoids a sharp circular seam around the
  nadir.
- **Resolve:** pixels with no nearby clouds output clear air immediately.

Together, these optimizations drop zoomed-in World Builder cloud cost from
~14 ms to 4–5 ms GPU, and 0.5 ms from orbit.

## Quality

**Settings → Clouds** picks a level ([`CloudQuality`](api/wgpu_test/renderer/struct.CloudQuality.html)),
kept in [saved games](world-builder.md#saving-games). It changes at once, and so do its values if you set your own (**Custom**):

| | Low | Medium | High (default) |
|---|---:|---:|---:|
| Step length along a ray | 2.5× | 1.5× | 1× (80 m or more) |
| Most steps along a ray | 24 | 40 | 72 |
| Steps towards the light | 2 | 3 | 5 (3 far off) |

**Off** clears the sky, and the clouds' shade with it. At 1600×900 on an Apple
GPU, marching took about 1 ms a frame at **High** and 0.7 ms at **Low** from above
the clouds, and **Off** saved about 2 ms in all. It grows with the pixels drawn, so
the levels matter most at a high **Render Scale**.

## Near the camera

When looking down through the deck in the zoomed World Builder or spawn picker,
[`Clouds`](api/wgpu_test/renderer/clouds/struct.Clouds.html) fades out clouds between the camera and ground (passed per frame via [`CloudView`](api/wgpu_test/renderer/clouds/struct.CloudView.html)) over 0.5 s. During gameplay, all
clouds remain visible.

## How high

Cloud altitude ([`CloudLayer`](api/wgpu_test/renderer/clouds/struct.CloudLayer.html)) tracks remaining air pressure while clearing the ground. At the
500 m scale height, the 300 m base has 55 % of sea-level air (matching Earth's
~5 km deck and the planet's ~300 m peaks), and the 1 km top has 13.5 % (Earth's
~17 km storms) inside the 4 km air shell.

Strict 1:100 scaling would place clouds at 10–30 m (150 m storms) — ground fog
instead of sky. From eye height (1.8 m), the base spans ~0.6 of the horizon
(480 m, vs. ~0.2 on Earth).

Compared to the earlier 1:1000 planet, clouds are 10× larger at one-tenth
extinction per metre, using 6.4 km shape tiles and 900 m detail tiles.

<div class="shots">
<figure><a href="screenshots/31-climb.png"><img src="screenshots/31-climb.png" alt="Shuttle climbing above a band of clouds on the horizon" loading="lazy"></a><figcaption>Climbing past 1.2 km, just above the top of the default cloud layer.</figcaption></figure>
</div>

## The settings

Located on the World Builder's **Atmosphere** tab (**Clouds** and **Cloud
Look** cards), [`CloudParams`](api/wgpu_test/world/sky/struct.CloudParams.html) settings apply to every world, persist in the browser, and reset
with the tab's **Reset** button. Setting **Cover** to `0` disables clouds.

| Setting | Default | Range | Effect |
|---|---:|---:|---|
| Cover | 1 × usual | 0–2 | Scales climate cover (`0` disables). Above `1`, nudges toward 85 % (wet areas fastest, deserts clearer) modulated by stationary 2.5× noise so patches grow organically. |
| Density | 1 × real | 0.1–4 | Extinction per metre (at `1`, one-tenth real cloud density to match 10× scale). |
| Weather Size | 14 km | 3–60 km | Width of largest weather systems; larger tracks the climate map more closely. |
| Height | 300 m | 200 m–4 km | Bottom of the cloud layer. |
| Thickness | 700 m | 300 m–4 km | Maximum vertical span (clamped below air top). |
| Wind Speed | 8 m/s | 0–40 m/s | Advection speed (halts when paused). |
| Swirl | 1 × Earth | 0–2 | Eddy curl and polar-vortex twist (`0` follows latitude belts directly). |

The World Builder bottom bar's **Hide Clouds** / **Show Clouds** toggle hides
clouds temporarily (not saved) to inspect terrain. Clouds also auto-hide on the
**LOD** tab and in climate Ground Views ([`GroundView`](api/wgpu_test/world/planet/enum.GroundView.html): **Temperature**, **Rain**,
**Clouds**), while gameplay always displays them unless **Cover** is `0`.

## Not yet implemented

- Rain and pre-rain storm darkening.
- Viewing clouds through the ocean surface from underwater.
