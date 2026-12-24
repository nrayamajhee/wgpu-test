# Clouds

Clouds ([`Clouds`](api/wgpu_test/renderer/clouds/struct.Clouds.html)) ray-march
through an air layer 300 m to 1 km up, lit by the [atmosphere's](atmosphere.md)
tables and carried by global winds. They cast moving shadows across land and
sea.

## Climate stays, weather moves

World [climate](climate.md) is fixed at generation so moving clouds never turn
deserts green. Clouds layer stateless weather on top of that climate baseline
([`UsualClouds`](api/wgpu_test/world/climate/struct.UsualClouds.html)):

| Factor | How climate shapes clouds |
|---|---|
| Cover | Climate humidity (8–70 %) sets usual cover (0–80 %); polar highs above 65° cut it by up to 60 %. A wind-driven noise field triggers clouds wherever its value drops below usual cover, matching climate averages within 4 %. |
| Towers | Clouds grow tall where air is both warm (12–26 °C) and humid (30–60 %); elsewhere tops stay flat. Density thins quadratically to 30 % from base to top, while coverage narrows above a quarter of cloud height so billows round off naturally. |
| Water content | Warm air holds ~7 % more water per °C (15 °C matches the **Density** setting). Polar clouds stay thin enough to show ice through; tropical towers darken underneath. |
| Swirling winds | Trade winds blow west near the equator and westerlies blow east further out; multi-step contour curl and polar vortices above 33° shape eddies and spiral arms. |
| Startup fade | Once workers finish baking the usual-clouds cube map, clouds fade in smoothly over 3 seconds. |
| Moonlight | Cloud marching switches from sun to moon whenever moonlight is brighter at night; ground shadows switch once the sun drops below the horizon (~8.6° down). |

Because weather evaluates directly from total wind travel (in metres), it keeps
no simulation state and reproduces identically for any moment.

## The wind

Each latitude band rotates the weather pattern about the pole by
`(4s² − 1) · run / R`, where `s` is the sine of latitude. Default **Weather
Size** is 6 km, under half of real weather systems at 1:100 planet scale, so the
sky is patchy. Even where it's cloudiest, clouds fill at most 65 % of it.

Before sampling, the pattern steps three times along contours of a curl noise
(0.65× weather size plus a 0.4× octave), shifting `0.08 × Weather Size × Swirl`
per step. Contour flow curls eddies without bunching them up, tightening as a
copy ages. Above 33° latitude, a **polar vortex** twists rings progressively up
to `2.6 rad × Swirl` at the pole.

To prevent differing band speeds from shearing clouds into endless stripes, two
pattern copies cross-fade every 24 km of wind travel so neither shears far.

## Drawing them

[`Clouds`](api/wgpu_test/renderer/clouds/struct.Clouds.html) passes split
around the main render pass so terrain and water can read cloud shadows while
clouds composite cleanly over the finished depth buffer:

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
| Usual clouds | 64² cube (worker CPU) | Bakes climate cover, tower height, and water content through stationary swirls ([Usual clouds](climate.md#usual-clouds)) | Once per world or climate change (3 s fade-in) |
| Weather | 256² cube (pre-pass compute) | Writes advected cover, cloud tops, and climate water content | ≤ 1 face/frame (~every 6 frames per visible face; every 8th off-screen; all 6 on refresh) |
| Shade | 512² cube (pre-pass compute) | Marches 8 steps from sea level toward sun or moon for ground and water shadows | Same cadence as Weather |
| March | Half-res / ¼ pixels (post-pass compute) | Samples 128³ Perlin-Worley shape (3.2 km tiles, lumps ~800 m wide) and 32³ Worley detail (600 m tiles) with fractional step counts, 5 light steps (Wrenninge 3-octave scattering + dual-lobe silver lining), and aerial haze | Every frame |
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
  above it) update, refreshing at most one face per frame so each visible face
  updates roughly every 6 frames (with every 8th update refreshing an
  off-screen face). At default wind, clouds drift under 1 m between updates
  against ≥ 200 m texels.
- **March:** detail noise fades out over 15–30 km; light steps drop from 5 to 3
  across a per-pixel dithered 18–42 km transition; minimum ray steps drop from
  12 to 6 by 90 km. Gradual dithering avoids a sharp circular seam around the
  nadir.
- **Resolve:** pixels with no nearby clouds output clear air immediately.

Together, these optimizations drop zoomed-in World Builder cloud cost from
~14 ms to 4–5 ms GPU, and 0.5 ms from orbit.

## Quality

**Settings → Clouds** picks a level ([`CloudQuality`](api/wgpu_test/renderer/quality/struct.CloudQuality.html)),
kept in [saved games](world-builder.md#saving-games), with live-editable
**Custom** values:

| | Low | Medium | High (default) | Custom |
|---|---:|---:|---:|---:|
| Step length along a ray | 2.5× | 1.5× | 1× (80 m or more) | 0.5–4× |
| Most steps along a ray | 24 | 40 | 72 | 24–128 |
| Steps towards the light | 2 | 3 | 5 (3 far off) | 2–5 |

**Off** clears the sky and cloud shadows with it. At 1600×900 on an Apple GPU,
marching takes ~1 ms/frame at **High** and ~0.7 ms at **Low** from above the
clouds, and **Off** saves ~2 ms overall. Because cost scales with pixel count,
levels matter most at higher **Render Scale**.

## Near the camera

When looking down through the deck in the zoomed World Builder or Spawn Select,
clouds between the camera and ground fade out over 0.5 s. During gameplay, all
clouds remain visible.

## How high

The clouds sit low in the 16 km air, but clear of the ground: the base at 300 m,
as high as the planet's ~300 m peaks, so mountains rise into them as Earth's high
ones do, and the top at 1 km, where 61 % of the sea-level air is left. Above them
there's room to fly on wings. Strict 1:100 scaling would place
clouds at 10–30 m—ground fog instead of sky. From eye height (1.8 m), the base
spans ~0.6 of the horizon (480 m, vs. ~0.2 on Earth).

<div class="shots">
<figure><a href="screenshots/31-climb.png"><img src="screenshots/31-climb.png" alt="Shuttle climbing above a band of clouds on the horizon" loading="lazy"></a><figcaption>Climbing past 1.2 km, just above the top of the default cloud layer.</figcaption></figure>
</div>

## The settings

Located on the World Builder's **Atmosphere** tab (**Clouds**, **Cloud
Shape** and **Wind**), [`CloudParams`](api/wgpu_test/world/sky/struct.CloudParams.html)
apply to every world, persist in the browser, and reset with the tab's **Reset**
button. Setting **Cover** to `0` disables clouds.

| Setting | Default | Range | Effect |
|---|---:|---:|---|
| Cover | 1 × usual | 0–2 | Scales climate cover (`0` disables). Above `1`, nudges toward 85 % (wet areas fastest, deserts clearer) modulated by stationary 2.5× noise so patches grow organically. |
| Density | 1 × real | 0.1–4 | Extinction per metre (at `1`, one-tenth real cloud density to match 10× scale). |
| Weather Size | 6 km | 3–60 km | Width of largest weather systems; larger tracks the climate map more closely. |
| Height | 300 m | 200 m–4 km | Bottom of the cloud layer. |
| Thickness | 700 m | 300 m–4 km | Maximum vertical span (clamped below air top). |
| Wind Speed | 8 m/s | 0–40 m/s | Advection speed (halts when paused). |
| Swirl | 1 × Earth | 0–2 | Eddy curl and polar-vortex twist (`0` follows latitude belts directly). |

The World Builder's small **Clouds** button hides clouds temporarily (not saved)
to inspect terrain. Clouds also auto-hide in climate Ground Views (**Temperature**, **Rain**, **Clouds**),
while gameplay always displays them unless **Cover** is `0` or **Settings →
Clouds** is **Off**.

## Not yet implemented

- Rain and pre-rain storm darkening.
- Viewing clouds through the ocean surface from underwater.
