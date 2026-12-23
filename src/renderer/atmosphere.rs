//! The planet's air: sky, sunlight color, haze and skylight, after Sébastien
//! Hillaire's "A Scalable and Production Ready Sky and Atmosphere Rendering
//! Technique" (EGSR 2020). See [`Atmosphere`] and the book's *Atmosphere* chapter.
//!
//! Scattering along every pixel's view would be far too slow, so compute passes
//! (`atmosphere_luts.wgsl`) fill small tables that the shaders look up:
//!
//! | Table | Holds | Filled |
//! |---|---|---|
//! | Transmittance | light left after crossing the air to space | when the air changes |
//! | Multiscatter | light scattered twice or more | when the air changes |
//! | Irradiance | light of the whole sky on an upward surface (by height and sun) | when the air changes |
//! | Sky view | the sky around the camera | when the view or sun changes (inside the air) |
//! | Aerial | air between the camera and everything in view | when the view or sun changes (inside the air) |
//! | Environment | what shiny surfaces reflect | when the view, sun, or ground color map changes |

use std::cell::Cell;

use nalgebra::{Point3, UnitQuaternion, Vector3};
use wasm_bindgen::JsValue;
use web_sys::{
  gpu_buffer_usage, gpu_texture_usage, GpuAddressMode, GpuBindGroup, GpuBindGroupDescriptor,
  GpuBindGroupEntry, GpuBuffer, GpuBufferBinding, GpuBufferDescriptor, GpuCommandEncoder,
  GpuComputePassEncoder, GpuComputePipeline, GpuComputePipelineDescriptor, GpuDevice,
  GpuFilterMode, GpuMipmapFilterMode, GpuProgrammableStage, GpuQueue, GpuRenderPipeline,
  GpuSampler, GpuSamplerDescriptor, GpuShaderModuleDescriptor, GpuTexture, GpuTextureDescriptor,
  GpuTextureDimension, GpuTextureFormat, GpuTextureView, GpuTextureViewDescriptor,
  GpuTextureViewDimension,
};

use super::as_bytes;
use super::shadows::{CameraFrustum, SUN_SOFTNESS};
use crate::utils::iter_to_array;

/// WGSL shared by every shader that needs the air, to go before its own: the
/// air, and noise.
macro_rules! with_atmosphere {
  ($file:literal) => {
    concat!(include_str!("atmosphere.wgsl"), include_str!("noise.wgsl"), include_str!($file))
  };
}
pub(super) use with_atmosphere;

/// Floats in the `Atmosphere` uniform block of `atmosphere.wgsl`.
const UNIFORM_FLOATS: usize = 4 * 14;
/// Leading floats of the uniform block compared to decide whether the air tables
/// (`transmittance`, `multiscatter`, `irradiance`) need refilling (first 6 `vec4`s).
const AIR_FLOATS: usize = 4 * 6;

/// Dimensions `[width, height, 1]` of the transmittance LUT.
const TRANSMITTANCE_SIZE: [u32; 3] = [256, 64, 1];
/// Dimensions `[width, height, 1]` of the multiscatter LUT.
const MULTISCATTER_SIZE: [u32; 3] = [32, 32, 1];
/// Dimensions `[width, height, 1]` of the sky-irradiance LUT.
const IRRADIANCE_SIZE: [u32; 3] = [128, 16, 1];
/// Dimensions `[width, height, 1]` of the sky-view LUT.
const SKY_VIEW_SIZE: [u32; 3] = [192, 144, 1];
/// Dimensions `[width, height, depth]` of the 3D aerial-perspective LUTs (across, down, slices into view).
const AERIAL_SIZE: [u32; 3] = [48, 32, 64];
/// Width (texels) of each face of the reflected environment cube (a power of two).
const ENVIRONMENT_SIZE: u32 = 128;
/// Mip levels of the environment cube map, down to 1×1.
const ENVIRONMENT_MIPS: u32 = ENVIRONMENT_SIZE.ilog2() + 1;
/// Invocations per workgroup side in `atmosphere_luts.wgsl`.
const WORKGROUP: u32 = 8;

/// Base night-sky fill irradiance added to indirect diffuse light (tinted in
/// `pbr.wgsl` and `grass.wgsl`, and added to cloud ambient in `clouds.wgsl`).
/// All there is on a moonless night in the game: just enough to tell the ground
/// from the sky and make out shapes nearby.
const STARLIGHT: f32 = 0.025;

/// A layer of air around a planet, made of the same things as Earth's.
///
/// What colors a sky is how much air the light crosses, so each constituent
/// keeps Earth's *total* overhead (its scattering at sea level times its scale
/// height) however thin the layer is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Atmosphere {
  /// Planet centre (world, or eye-relative inside `AtmosphereTables`).
  pub center: Point3<f32>,
  /// Radius of the ground at sea level (m).
  pub radius: f32,
  /// Height of the top of the air above sea level (m); space begins there.
  pub height: f32,
  /// Amount of air and ozone overhead, relative to Earth's.
  pub density: f32,
  /// Amount of dust and droplets, relative to a clear day on Earth.
  pub haze: f32,
  /// How red a setting sun gets: optical-depth multiplier at the horizon (`1.0`
  /// = physically accurate for this planet's radius). A planet this small curves
  /// away too soon for a red sunset; [`Atmosphere::earthlike_sunset`] makes up
  /// for that.
  pub sunset: f32,
  /// Centre (world, or eye-relative inside `AtmosphereTables`) and radius (m)
  /// of the moon, for solar eclipses (`radius = 0` disables eclipses).
  pub moon: (Point3<f32>, f32),
  /// Planet rotation (planet frame → world), inverted in uniforms for ground
  /// colors and stars.
  pub turn: UnitQuaternion<f32>,
  /// Heights (m above sea level) of the bottom and top of the cloud layer, if
  /// active: shades surfaces beneath them and extends the aerial LUT's reach.
  pub clouds: Option<(f32, f32)>,
}

impl Default for Atmosphere {
  fn default() -> Self {
    Self { center: Point3::origin(), radius: 10_000., height: 1_200., density: 1., haze: 1., sunset: 1., moon: (Point3::new(0., 1e6, 0.), 0.), turn: UnitQuaternion::identity(), clouds: None }
  }
}

impl Atmosphere {
  /// Apparent angular radius of the sun's disc (rad); must match `SUN_RADIUS` in `atmosphere.wgsl`.
  pub const SUN_RADIUS: f32 = 0.01;
  /// Rayleigh optical depth of Earth's whole atmosphere straight up for RGB
  /// (5.802, 13.558 and 33.1 × 10⁻⁶ /m over 8 km).
  const RAYLEIGH: [f32; 3] = [0.0464, 0.1085, 0.2648];
  /// Mie scattering optical depth straight up (3.996 × 10⁻⁶ /m over 1.2 km).
  const MIE_SCATTERING: f32 = 0.0048;
  /// Mie extinction optical depth straight up (scattering + absorption: 4.436 × 10⁻⁶ /m over 1.2 km).
  const MIE_EXTINCTION: f32 = 0.0053;
  /// Ozone absorption optical depth straight up for RGB (0.650, 1.881 and 0.085 × 10⁻⁶ /m over 15 km).
  const OZONE: [f32; 3] = [0.00975, 0.0282, 0.0013];
  /// How far haze scatters light forward rather than around (−1 to 1).
  const MIE_LEAN: f32 = 0.8;
  /// Share of light the ground reflects back into the air.
  const GROUND_ALBEDO: f32 = 0.15;

  /// Height (m) over which the air thins by a factor of *e*.
  pub fn scale_height(&self) -> f32 {
    self.height / 8.
  }

  /// Air that light from the horizon crosses, as a multiple of the air
  /// overhead, on a planet `radius / scale_height` times as wide as its air.
  fn horizon_air(ratio: f32) -> f32 {
    (std::f32::consts::FRAC_PI_2 * ratio).sqrt()
  }

  /// The [`Self::sunset`] that reddens the sun as much as Earth does.
  pub fn earthlike_sunset(radius: f32, height: f32) -> f32 {
    const EARTH: f32 = 6_360. / 8.;
    let air = Self { radius, height, ..Self::default() };
    (Self::horizon_air(EARTH) / Self::horizon_air(radius / air.scale_height())).max(1.)
  }

  /// Like [`Self::scale_height`] for haze, which stays lower.
  fn haze_height(&self) -> f32 {
    self.height / 20.
  }

  /// How far (m) anything can be and still show above the horizon from
  /// `altitude`: to the horizon, then on to a peak or a cloud beyond it.
  fn sight(&self, altitude: f32) -> f32 {
    let to_horizon = |h: f32| ((2. * self.radius + h) * h).max(0.).sqrt();
    let highest = self.clouds.map_or(0., |(_, top)| top).max(self.height / 4.);
    to_horizon(altitude) + to_horizon(highest)
  }

  /// How much to brighten the view, as eyes do when it gets dark: from
  /// [`Self::DAY_EXPOSURE`] to [`Self::NIGHT_EXPOSURE`] at night on the ground.
  /// `eye` is relative to the planet's centre. In space it's always day, since
  /// something there is always in full sun.
  fn exposure(&self, eye: Vector3<f32>, to_sun: Vector3<f32>) -> f32 {
    let altitude = eye.norm() - self.radius;
    let sun = eye.normalize().dot(&to_sun);
    let smooth = |x: f32| {
      let x = x.clamp(0., 1.);
      x * x * (3. - 2. * x)
    };
    // Only once the sun is down: brightening a sunset washes its colors out.
    let dark = smooth((0.05 - sun) / 0.35);
    let in_air = 1. - smooth(altitude / self.height);
    Self::DAY_EXPOSURE + (Self::NIGHT_EXPOSURE - Self::DAY_EXPOSURE) * dark * in_air
  }
  /// Exposure in daylight (and in space): tuned for `tone_map` so bright colors
  /// keep their saturation.
  const DAY_EXPOSURE: f32 = 0.6;
  /// Exposure at night inside the air once the sun is well below the horizon.
  const NIGHT_EXPOSURE: f32 = 3.5;

  /// Whether the sun, toward `to_sun`, is up for someone at `eye` (world).
  /// Always, above the air: there's a day side in view.
  pub(super) fn sun_is_up(&self, eye: Point3<f32>, to_sun: Vector3<f32>) -> bool {
    let offset = eye - self.center;
    let r = offset.norm().max(self.radius);
    let horizon = -(1. - (self.radius / r).powi(2)).max(0.).sqrt();
    r > self.radius + self.height || offset.dot(&to_sun) / r > horizon - SUN_SOFTNESS
  }

  /// The `Atmosphere` block of `atmosphere.wgsl`, for a canvas `size` pixels.
  fn uniforms(&self, sun: &Sunlight, camera: &CameraFrustum, size: (u32, u32)) -> [f32; UNIFORM_FLOATS] {
    let (rayleigh_height, haze_height) = (self.scale_height(), self.haze_height());
    let ozone_half = self.height * 0.15;
    let per_metre = |total: f32, height: f32| total / height;
    let [r, g, b] = Self::RAYLEIGH.map(|t| per_metre(t * self.density, rayleigh_height));
    let mie = |total: f32| per_metre(total * self.haze, haze_height);
    let [or, og, ob] = Self::OZONE.map(|t| per_metre(t * self.density, ozone_half));

    // Never below the ground: the model has no air there.
    let offset = camera.eye - self.center;
    let altitude = (offset.norm() - self.radius).max(1.);
    let eye = offset.normalize() * (self.radius + altitude);
    let above_air = if altitude >= self.height { 1. } else { 0. };
    let right = camera.right * camera.tan_half_fov * camera.aspect;
    let up = camera.right.cross(&camera.forward) * camera.tan_half_fov;
    let (f, s, c) = (camera.forward, sun.toward, self.center);
    let [sr, sg, sb] = sun.color;
    let moon = self.moon.0 - self.center;
    let turn = self.turn.inverse();
    let clouds = self.clouds.unwrap_or((0., 0.));
    [
      c.x, c.y, c.z, self.radius,
      r, g, b, 1. / rayleigh_height,
      mie(Self::MIE_SCATTERING), mie(Self::MIE_EXTINCTION), 1. / haze_height, Self::MIE_LEAN,
      or, og, ob, self.height * 0.25,
      self.height, ozone_half, Self::GROUND_ALBEDO, STARLIGHT,
      self.sunset, Self::horizon_air(self.radius / rayleigh_height), clouds.0, clouds.1,
      s.x, s.y, s.z, SUN_SOFTNESS,
      sr, sg, sb, self.exposure(eye, sun.toward),
      eye.x, eye.y, eye.z, above_air,
      f.x, f.y, f.z, self.sight(altitude),
      right.x, right.y, right.z, size.0 as f32,
      up.x, up.y, up.z, size.1 as f32,
      moon.x, moon.y, moon.z, self.moon.1,
      turn.i, turn.j, turn.k, turn.w,
    ]
  }
}

/// The sun as the air sees it.
#[derive(Clone, Copy, Debug)]
pub struct Sunlight {
  /// Unit direction toward the sun.
  pub toward: Vector3<f32>,
  /// Linear RGB light above the air.
  pub color: [f32; 3],
}

/// A compute pass: one entry point with everything it reads and writes.
struct Pass {
  pipeline: GpuComputePipeline,
  bind_group: GpuBindGroup,
  workgroups: [u32; 3],
}

impl Pass {
  fn run(&self, pass: &GpuComputePassEncoder) {
    let [x, y, z] = self.workgroups;
    pass.set_pipeline(&self.pipeline);
    pass.set_bind_group(0, Some(&self.bind_group));
    pass.dispatch_workgroups_with_workgroup_count_y_and_workgroup_count_z(x, y, z);
  }
}

/// The lookup tables and the passes that fill them.
pub(super) struct AtmosphereTables {
  /// The air being drawn.
  pub air: Atmosphere,
  buffer: GpuBuffer,
  sampler: GpuSampler,
  transmittance: GpuTextureView,
  multiscatter: GpuTextureView,
  irradiance: GpuTextureView,
  sky_view: GpuTextureView,
  aerial_light: GpuTextureView,
  aerial_clear: GpuTextureView,
  /// What shiny surfaces reflect, as a mipmapped cube.
  environment: GpuTexture,
  environment_cube: GpuTextureView,
  /// Transmittance, multiscatter and irradiance, in the order they build on
  /// each other.
  air_passes: Vec<Pass>,
  /// The sky and aerial tables, only used from within the air.
  inside_passes: Vec<Pass>,
  environment_pass: Pass,
  mip_passes: Vec<Pass>,
  /// The ground's colors, as a cube.
  ground: GpuTextureView,
  /// Uniforms the tables were last filled with.
  last: Option<[f32; UNIFORM_FLOATS]>,
  /// The ground's colors changed, so what's reflected did too.
  pub stale: Cell<bool>,
}

impl AtmosphereTables {
  /// Creates the tables, reflecting the cube texture `stars` as the night sky
  /// and the colors of `ground`.
  pub fn new(device: &GpuDevice, stars: &GpuTexture, ground: &GpuTexture) -> Self {
    let buffer = device.create_buffer(&GpuBufferDescriptor::new(
      (UNIFORM_FLOATS * 4) as f64,
      gpu_buffer_usage::UNIFORM | gpu_buffer_usage::COPY_DST,
    ));
    let mut sampler = GpuSamplerDescriptor::new();
    sampler
      .address_mode_u(GpuAddressMode::ClampToEdge)
      .address_mode_v(GpuAddressMode::ClampToEdge)
      .address_mode_w(GpuAddressMode::ClampToEdge)
      .mag_filter(GpuFilterMode::Linear)
      .min_filter(GpuFilterMode::Linear)
      .mipmap_filter(GpuMipmapFilterMode::Linear);
    let sampler = device.create_sampler_with_descriptor(&sampler);

    let table = |size: [u32; 3]| {
      let mut descriptor = Self::table_descriptor(size);
      if size[2] > 1 {
        descriptor.dimension(GpuTextureDimension::N3d);
      }
      device.create_texture(&descriptor).create_view()
    };
    let transmittance = table(TRANSMITTANCE_SIZE);
    let multiscatter = table(MULTISCATTER_SIZE);
    let irradiance = table(IRRADIANCE_SIZE);
    let sky_view = table(SKY_VIEW_SIZE);
    let aerial_light = table(AERIAL_SIZE);
    let aerial_clear = table(AERIAL_SIZE);
    let mut descriptor = Self::table_descriptor([ENVIRONMENT_SIZE, ENVIRONMENT_SIZE, 6]);
    descriptor.mip_level_count(ENVIRONMENT_MIPS);
    let environment = device.create_texture(&descriptor);
    let environment_cube =
      environment.create_view_with_descriptor(GpuTextureViewDescriptor::new().dimension(GpuTextureViewDimension::Cube));

    // Bindings as numbered in `atmosphere_luts.wgsl`.
    let binding = GpuBufferBinding::new(&buffer);
    let uniforms = || GpuBindGroupEntry::new(0, &binding);
    let lookup = || GpuBindGroupEntry::new(1, &sampler);
    let view = GpuBindGroupEntry::new;
    let pipeline = Self::pipelines(device);
    let pass = |entry: &str, entries: &[GpuBindGroupEntry], [w, h, d]: [u32; 3]| {
      let pipeline = pipeline(entry);
      Pass {
        bind_group: Self::bind_group(device, &pipeline.get_bind_group_layout(0), entries),
        pipeline,
        workgroups: [w.div_ceil(WORKGROUP), h.div_ceil(WORKGROUP), d],
      }
    };
    let air_passes = vec![
      pass("transmittance", &[uniforms(), view(6, &transmittance)], TRANSMITTANCE_SIZE),
      pass(
        "multiscatter",
        &[uniforms(), lookup(), view(2, &transmittance), view(7, &multiscatter)],
        MULTISCATTER_SIZE,
      ),
      pass(
        "irradiance",
        &[uniforms(), lookup(), view(2, &transmittance), view(3, &multiscatter), view(8, &irradiance)],
        IRRADIANCE_SIZE,
      ),
    ];
    let inside_passes = vec![
      pass(
        "sky_view",
        &[uniforms(), lookup(), view(2, &transmittance), view(3, &multiscatter), view(9, &sky_view)],
        SKY_VIEW_SIZE,
      ),
      pass(
        "aerial",
        &[
          uniforms(),
          lookup(),
          view(2, &transmittance),
          view(3, &multiscatter),
          view(10, &aerial_light),
          view(11, &aerial_clear),
        ],
        // Each invocation fills a whole column of slices.
        [AERIAL_SIZE[0], AERIAL_SIZE[1], 1],
      ),
    ];
    let level = |level: u32| {
      environment.create_view_with_descriptor(
        GpuTextureViewDescriptor::new()
          .dimension(GpuTextureViewDimension::N2dArray)
          .base_mip_level(level)
          .mip_level_count(1),
      )
    };
    let mip_passes = (1..ENVIRONMENT_MIPS)
      .map(|i| {
        let size = ENVIRONMENT_SIZE >> i;
        pass("halve", &[view(13, &level(i - 1)), view(14, &level(i))], [size, size, 6])
      })
      .collect();
    let ground = Self::cube_view(ground);
    let environment_pass = pass(
      "environment",
      &[
        uniforms(),
        lookup(),
        view(2, &transmittance),
        view(3, &multiscatter),
        view(4, &irradiance),
        view(5, &Self::cube_view(stars)),
        view(12, &level(0)),
        view(15, &ground),
      ],
      [ENVIRONMENT_SIZE, ENVIRONMENT_SIZE, 6],
    );

    Self {
      air: Atmosphere::default(),
      buffer,
      sampler,
      transmittance,
      multiscatter,
      irradiance,
      sky_view,
      aerial_light,
      aerial_clear,
      environment,
      environment_cube,
      air_passes,
      inside_passes,
      environment_pass,
      mip_passes,
      ground,
      last: None,
      stale: Cell::new(false),
    }
  }

  fn table_descriptor(size: [u32; 3]) -> GpuTextureDescriptor {
    GpuTextureDescriptor::new(
      GpuTextureFormat::Rgba16float,
      &iter_to_array(size),
      gpu_texture_usage::TEXTURE_BINDING | gpu_texture_usage::STORAGE_BINDING,
    )
  }

  /// Makes a pipeline for each entry point of `atmosphere_luts.wgsl`.
  fn pipelines(device: &GpuDevice) -> impl Fn(&str) -> GpuComputePipeline {
    let device = device.clone();
    let module = device.create_shader_module(&GpuShaderModuleDescriptor::new(with_atmosphere!("atmosphere_luts.wgsl")));
    move |entry| {
      let mut stage = GpuProgrammableStage::new(&module);
      stage.entry_point(entry);
      let mut descriptor = GpuComputePipelineDescriptor::new(&"auto".into(), &stage);
      descriptor.label(&format!("Atmosphere {entry} pipeline"));
      device.create_compute_pipeline(&descriptor)
    }
  }

  fn bind_group(device: &GpuDevice, layout: &web_sys::GpuBindGroupLayout, entries: &[GpuBindGroupEntry]) -> GpuBindGroup {
    device.create_bind_group(&GpuBindGroupDescriptor::new(&iter_to_array(entries.iter().map(JsValue::from)), layout))
  }

  fn cube_view(texture: &GpuTexture) -> GpuTextureView {
    texture.create_view_with_descriptor(GpuTextureViewDescriptor::new().dimension(GpuTextureViewDimension::Cube))
  }

  /// Highest mip level of the reflected environment.
  pub fn max_mip(&self) -> f32 {
    self.environment.mip_level_count().saturating_sub(1) as f32
  }

  /// The reflected environment as a cube.
  pub fn environment_cube(&self) -> &GpuTextureView {
    &self.environment_cube
  }

  /// Group 0 bindings 5 to 13 of `pbr.wgsl`.
  pub fn surface_entries(&self) -> Vec<GpuBindGroupEntry> {
    vec![
      GpuBindGroupEntry::new(5, &GpuBufferBinding::new(&self.buffer)),
      GpuBindGroupEntry::new(6, &self.sampler),
      GpuBindGroupEntry::new(7, &self.transmittance),
      GpuBindGroupEntry::new(8, &self.multiscatter),
      GpuBindGroupEntry::new(9, &self.irradiance),
      GpuBindGroupEntry::new(10, &self.aerial_light),
      GpuBindGroupEntry::new(11, &self.aerial_clear),
      GpuBindGroupEntry::new(12, &self.sky_view),
      GpuBindGroupEntry::new(13, &self.ground),
    ]
  }

  /// The air's binding `binding` of `clouds.wgsl`.
  pub fn cloud_entry(&self, binding: u32) -> GpuBindGroupEntry {
    match binding {
      0 => GpuBindGroupEntry::new(0, &GpuBufferBinding::new(&self.buffer)),
      1 => GpuBindGroupEntry::new(1, &self.sampler),
      2 => GpuBindGroupEntry::new(2, &self.transmittance),
      3 => GpuBindGroupEntry::new(3, &self.multiscatter),
      4 => GpuBindGroupEntry::new(4, &self.irradiance),
      5 => GpuBindGroupEntry::new(5, &self.ground),
      15 => GpuBindGroupEntry::new(15, &self.aerial_light),
      16 => GpuBindGroupEntry::new(16, &self.aerial_clear),
      _ => panic!("clouds.wgsl has no air at binding {binding}"),
    }
  }

  /// Group 2 of `shader_cube.wgsl` (bindings 0–3 and 5; 4 and 6 are unused), for
  /// its `pipeline`.
  pub fn sky_bind_group(&self, device: &GpuDevice, pipeline: &GpuRenderPipeline) -> GpuBindGroup {
    Self::bind_group(
      device,
      &pipeline.get_bind_group_layout(2),
      &[
        GpuBindGroupEntry::new(0, &GpuBufferBinding::new(&self.buffer)),
        GpuBindGroupEntry::new(1, &self.sampler),
        GpuBindGroupEntry::new(2, &self.transmittance),
        GpuBindGroupEntry::new(3, &self.multiscatter),
        GpuBindGroupEntry::new(5, &self.sky_view),
      ],
    )
  }

  /// Refills the tables that this frame's air, sun and view change, before
  /// anything reads them.
  pub fn update(
    &mut self,
    queue: &GpuQueue,
    encoder: &GpuCommandEncoder,
    sun: &Sunlight,
    camera: &CameraFrustum,
    size: (u32, u32),
  ) {
    let uniforms = self.air.uniforms(sun, camera, size);
    if !self.stale.take() && self.last == Some(uniforms) {
      return;
    }
    let new_air = self.last.is_none_or(|last| last[..AIR_FLOATS] != uniforms[..AIR_FLOATS]);
    self.last = Some(uniforms);
    queue.write_buffer_with_u32_and_u8_array(&self.buffer, 0, as_bytes(&uniforms));

    let pass = encoder.begin_compute_pass();
    if new_air {
      self.air_passes.iter().for_each(|p| p.run(&pass));
    }
    if camera_in_air(&uniforms) {
      self.inside_passes.iter().for_each(|p| p.run(&pass));
    }
    self.environment_pass.run(&pass);
    self.mip_passes.iter().for_each(|p| p.run(&pass));
    pass.end();
  }
}

/// Whether the camera is in the air, so that shaders read the sky view and
/// aerial tables (`camera.w` in `atmosphere.wgsl`).
fn camera_in_air(uniforms: &[f32; UNIFORM_FLOATS]) -> bool {
  uniforms[4 * 8 + 3] < 0.5
}

#[cfg(test)]
mod tests {
  use super::*;

  const NOON: Sunlight = Sunlight { toward: Vector3::new(0., 1., 0.), color: [8.; 3] };

  fn camera(altitude: f32) -> CameraFrustum {
    CameraFrustum {
      eye: Point3::new(0., 10_000. + altitude, 0.),
      forward: -Vector3::z(),
      right: Vector3::x(),
      tan_half_fov: 0.7,
      aspect: 2.,
    }
  }

  #[test]
  fn the_uniform_block_matches_the_shader() {
    let shader = include_str!("atmosphere.wgsl");
    let block = shader.split("struct Atmosphere {").nth(1).and_then(|s| s.split("};").next()).unwrap();
    assert_eq!(block.matches("vec4<f32>").count() * 4, UNIFORM_FLOATS);
    let before_sun = block.split("\n  sun:").next().unwrap();
    assert_eq!(before_sun.matches("vec4<f32>").count() * 4, AIR_FLOATS);
    assert!(shader.contains(&format!("const SUN_RADIUS: f32 = {};", Atmosphere::SUN_RADIUS)));
  }

  #[test]
  fn the_air_overhead_is_earths_whatever_its_height() {
    for height in [300., 1_200., 3_000.] {
      let air = Atmosphere { height, ..Atmosphere::default() };
      let u = air.uniforms(&NOON, &camera(2.), (100, 50));
      for (i, total) in Atmosphere::RAYLEIGH.iter().enumerate() {
        // Scattering at sea level times the scale height.
        assert!((u[4 + i] / u[7] - total).abs() < 1e-4);
      }
      assert!((u[9] / u[10] - Atmosphere::MIE_EXTINCTION).abs() < 1e-5);
    }
  }

  #[test]
  fn the_camera_is_never_under_the_ground() {
    let u = Atmosphere::default().uniforms(&NOON, &camera(-40.), (100, 50));
    assert!(u[4 * 8 + 1] >= 10_000.5);
    assert!(camera_in_air(&u));
    assert!(!camera_in_air(&Atmosphere::default().uniforms(&NOON, &camera(1_300.), (100, 50))));
  }

  #[test]
  fn view_axes_point_to_the_edges_of_the_view() {
    let u = Atmosphere::default().uniforms(&NOON, &camera(2.), (100, 50));
    assert!((u[40] - 1.4).abs() < 1e-5, "right: {:?}", &u[40..43]);
    assert!((u[45] - 0.7).abs() < 1e-5, "up: {:?}", &u[44..47]);
  }

  #[test]
  fn a_small_planet_needs_help_with_its_sunsets() {
    // Light at the horizon crosses about 10 times the air overhead here, 35 on Earth.
    let boost = Atmosphere::earthlike_sunset(10_000., 1_200.);
    assert!((3.0..4.0).contains(&boost), "{boost}");
    assert!((Atmosphere::earthlike_sunset(6_360_000., 64_000.) - 1.).abs() < 1e-3);
  }

  #[test]
  fn the_sun_is_down_once_its_whole_disc_is() {
    let air = Atmosphere::default();
    let up = |altitude: f32, sun: f32| {
      air.sun_is_up(Point3::new(0., 10_000. + altitude, 0.), Vector3::new((1. - sun * sun).sqrt(), sun, 0.))
    };
    assert!(up(0., 0.1) && up(0., -0.005) && !up(0., -0.02));
    // The horizon dips from higher up.
    assert!(up(100., -0.1) && up(5_000., -1.));
  }

  #[test]
  fn eyes_adjust_to_the_dark_on_the_ground_only() {
    let air = Atmosphere::default();
    let at = |altitude: f32, sun: f32| {
      let toward = Vector3::new((1. - sun * sun).sqrt(), sun, 0.);
      air.exposure(Vector3::new(0., 10_000. + altitude, 0.), toward)
    };
    assert_eq!(at(2., 0.8), Atmosphere::DAY_EXPOSURE);
    assert!(at(2., 0.) < 0.85, "sunsets keep their colors");
    assert!(at(2., -0.1) > 1.2 && at(2., -0.1) < at(2., -0.2));
    assert!((at(2., -0.5) - Atmosphere::NIGHT_EXPOSURE).abs() < 0.01);
    assert_eq!(at(5_000., -0.5), Atmosphere::DAY_EXPOSURE);
  }
}
