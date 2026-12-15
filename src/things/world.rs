//! The environment: Earth lithosphere (cubemapped JPEG XL topography + bathymetry),
//! reflective noise-displaced ocean hydrosphere, skybox and global lighting.
//! See [`World`].

use genmesh::generators::IcoSphere;
use nalgebra::vector;
use noise::{Fbm, NoiseFn, Perlin};
use rapier3d::{dynamics::RigidBodyBuilder, geometry::ColliderBuilder};
use wasm_bindgen::JsValue;

use super::Backdrop;
use crate::core::{Color, Geometry, Group, Material, Mesh, Renderer};
use crate::lights::{Ambient, Sun};

/// Builder for the environment: a cubemapped Earth terrain sphere (`lithosphere`)
/// paired with a noise-displaced reflective blue ocean shell (`hydrosphere`),
/// inside a Milky Way skybox lit by a sun and ambient fill.
pub struct World;

impl World {
  /// Planet radius in world units (metres). Also caps camera zoom-out.
  pub const RADIUS: f32 = 1000.;

  /// Returns a `"world"` group containing:
  /// - `"skybox"`: see [`Backdrop`]. Also the environment PBR/Planet/Water
  ///   surfaces reflect.
  /// - `"sun"`: a warm [`Sun`] from above-front.
  /// - `"ambient"`: a faint bluish [`Ambient`] fill.
  /// - `"lithosphere"`: Earth topography + bathymetry cubemap heightmap
  ///   streamed progressively from `img/earth/cubemap_manifest.json`, with a
  ///   fixed planetary collider.
  /// - `"hydrosphere"`: the noise-displaced wave sphere rendered with the
  ///   reflective blue water shader (`water.wgsl`) at sea level.
  ///
  /// # Errors
  /// If mesh creation or any cubemap / heightmap load fails.
  pub async fn new(renderer: &Renderer) -> Result<Group, JsValue> {
    let planet_center = vector![0., -Self::RADIUS - 10., 0.];

    // Real Earth lithosphere: cubemapped JPEG XL topography (-8000 m .. +6400 m).
    let lithosphere = {
      const SUBDIVISIONS: usize = 6;
      // Radial exaggeration for ±8000 m so continents rise cleanly above sea
      // level and ocean trenches plunge beneath the reflective water shell.
      const ELEVATION_SCALE: f32 = 0.04;

      let geo = Geometry::from_genmesh(&IcoSphere::subdivide(SUBDIVISIONS));
      let mesh = Mesh::new(
        renderer,
        &geo,
        &Material::planet("img/earth/cubemap_manifest.json", ELEVATION_SCALE),
      )
      .await?;

      let collider = ColliderBuilder::ball(Self::RADIUS).build();
      let body = RigidBodyBuilder::fixed().translation(planet_center).build();
      Group::new("lithosphere")
        .with_mesh(mesh)
        .with_body(body)
        .with_collider(collider)
        .with_scale(Self::RADIUS)
    };

    // Reflective blue water hydrosphere: preserves the Fbm/Perlin noise
    // heightmap wave displacement as a shimmering, sky-reflecting ocean shell.
    let hydrosphere = {
      const SUBDIVISIONS: usize = 6;
      const FREQUENCY: f64 = 8.;
      // Gentle wave amplitude around sea level (r = 1.0) so land stays above
      // water while ocean waves catch crisp Fresnel reflections and sun glints.
      const AMPLITUDE: f64 = 0.0025;
      const DEEP: [f32; 3] = [0.005, 0.035, 0.14];
      const SHALLOW: [f32; 3] = [0.02, 0.24, 0.58];

      let mut geo = Geometry::from_genmesh(&IcoSphere::subdivide(SUBDIVISIONS));
      let noise = Fbm::<Perlin>::new(0);

      for v in geo.vertices.iter_mut() {
        let n = noise.get([
          v[0] as f64 * FREQUENCY,
          v[1] as f64 * FREQUENCY,
          v[2] as f64 * FREQUENCY,
        ]);
        let d = 1. + AMPLITUDE * n;
        v[0] *= d as f32;
        v[1] *= d as f32;
        v[2] *= d as f32;
      }
      // Displacement bends the wave surface, so re-derive normals for specular reflections.
      geo.compute_normals();

      let wave_colors = geo
        .vertices
        .iter()
        .map(|v| {
          let r = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
          let d = (r - 1.0) / AMPLITUDE as f32;
          let t = (0.5 + 0.5 * d).clamp(0., 1.);
          [
            DEEP[0] + (SHALLOW[0] - DEEP[0]) * t,
            DEEP[1] + (SHALLOW[1] - DEEP[1]) * t,
            DEEP[2] + (SHALLOW[2] - DEEP[2]) * t,
          ]
        })
        .collect();

      let mesh = Mesh::new(renderer, &geo, &Material::water(wave_colors)).await?;
      let body = RigidBodyBuilder::fixed().translation(planet_center).build();
      Group::new("hydrosphere")
        .with_mesh(mesh)
        .with_body(body)
        .with_scale(Self::RADIUS)
    };

    let sun = Group::new("sun").with_light(Sun::new(
      vector![-0.4, -1., -0.6],
      Color::rgb(1., 0.95, 0.85),
      3.,
    ));
    let ambient = Group::new("ambient").with_light(Ambient::new(Color::rgb(0.6, 0.7, 1.), 0.05));
    Ok(
      Group::new("world")
        .with_child(Backdrop::new(renderer).await?)
        .with_child(sun)
        .with_child(ambient)
        .with_child(lithosphere)
        .with_child(hydrosphere),
    )
  }
}
