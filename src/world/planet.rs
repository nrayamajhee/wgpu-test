//! The environment: planet, skybox and global lighting. See [`Planet`].

use genmesh::generators::IcoSphere;
use nalgebra::{vector, Point3, Similarity3, Translation3, UnitQuaternion};
use noise::{Fbm, NoiseFn, Perlin};
use rapier3d::{dynamics::RigidBodyBuilder, geometry::ColliderBuilder};
use wasm_bindgen::JsValue;

use super::Backdrop;
use crate::lights::{Ambient, Sun};
use crate::renderer::{Color, Geometry, Material, Mesh, Renderer};
use crate::scene::Group;

/// Builder for the environment: a flat-shaded terrain planet with a separate
/// water sphere inside a skybox, lit by a sun and ambient light.
pub struct Planet;

impl Planet {
  /// Planet radius in world units (metres). Also caps camera zoom-out.
  pub const RADIUS: f32 = 1000.;
  /// Planet centre in world space.
  pub const CENTER: [f32; 3] = [0., -Self::RADIUS - 10., 0.];

  /// Returns a `"planet"` group containing:
  /// - `"skybox"`: see [`Backdrop`]. Also the environment PBR surfaces reflect.
  /// - `"sun"`: a warm [`Sun`] from above-front.
  /// - `"ambient"`: a faint bluish [`Ambient`] fill.
  /// - `"lithosphere"`: a fixed terrain body centred at [`Planet::CENTER`],
  ///   with a displaced sphere mesh and a trimesh collider.
  /// - `"hydrosphere"`: a water icosphere at [`Planet::CENTER`] with no collider.
  ///
  /// # Errors
  /// If mesh creation or a skybox image load fails.
  pub async fn new(renderer: &Renderer) -> Result<Group, JsValue> {
    let hydrosphere = {
      let geo = Geometry::from_genmesh(&IcoSphere::subdivide(5));
      let mesh = Mesh::new(
        renderer,
        &geo,
        &Material::new(Color::rgb(0.01, 0.17, 0.45))
          .with_roughness(0.2)
          .with_double_sided(true),
      )
      .await?;
      Group::new("hydrosphere")
        .with_mesh(mesh)
        .with_transform(Similarity3::from_parts(
          Translation3::from(Self::CENTER),
          UnitQuaternion::identity(),
          Self::RADIUS,
        ))
    };
    let lithosphere = {
      // Higher subdivision than water (subdivide 5) for detailed terrain facets.
      const SUBDIVISIONS: usize = 7;
      // Macro continent frequency & amplitude (relative to planet radius).
      const FREQUENCY: f64 = 6.;
      const AMPLITUDE: f64 = 0.022;
      // Fine local terrain detail frequency & amplitude.
      const DETAIL_FREQUENCY: f64 = 32.;
      const DETAIL_AMPLITUDE: f64 = 0.004;
      // Terrain albedo (linear), from lowlands to highlands.
      const LOWLAND: [f32; 3] = [0.12, 0.28, 0.09];
      const HIGHLAND: [f32; 3] = [0.45, 0.38, 0.28];

      let mut geo = Geometry::from_genmesh(&IcoSphere::subdivide(SUBDIVISIONS));
      let macro_noise = Fbm::<Perlin>::new(0);
      let detail_noise = Fbm::<Perlin>::new(1);

      for v in geo.vertices.iter_mut() {
        let n_macro = macro_noise.get([
          v[0] as f64 * FREQUENCY,
          v[1] as f64 * FREQUENCY,
          v[2] as f64 * FREQUENCY,
        ]);
        let n_detail = detail_noise.get([
          v[0] as f64 * DETAIL_FREQUENCY,
          v[1] as f64 * DETAIL_FREQUENCY,
          v[2] as f64 * DETAIL_FREQUENCY,
        ]);
        let d = 1. + AMPLITUDE * n_macro + DETAIL_AMPLITUDE * n_detail;
        v[0] *= d as f32;
        v[1] *= d as f32;
        v[2] *= d as f32;
      }

      let vertices = geo
        .vertices
        .iter()
        .map(|[x, y, z]| Point3::new(x * Self::RADIUS, y * Self::RADIUS, z * Self::RADIUS))
        .collect();
      let indices: Vec<[u32; 3]> = geo.indices.chunks(3).map(|v| [v[0], v[1], v[2]]).collect();
      let lithocollider = ColliderBuilder::trimesh(vertices, indices).build();

      let max_amp = (AMPLITUDE + DETAIL_AMPLITUDE) as f32;
      let mesh = Mesh::new(
        renderer,
        &geo,
        &Material::vertex_color(
          geo
            .vertices
            .iter()
            .map(|v| {
              let pos = vector![v[0], v[1], v[2]];
              // Map displacement from [-1, 1] to [0, 1].
              let d = (pos.magnitude() - 1.0) / max_amp;
              let t = (0.5 + 0.5 * d).clamp(0., 1.);
              [
                LOWLAND[0] + (HIGHLAND[0] - LOWLAND[0]) * t,
                LOWLAND[1] + (HIGHLAND[1] - LOWLAND[1]) * t,
                LOWLAND[2] + (HIGHLAND[2] - LOWLAND[2]) * t,
              ]
            })
            .collect(),
        )
        .with_roughness(0.85),
      )
      .await?;

      let body = RigidBodyBuilder::fixed()
        .translation(Self::CENTER.into())
        .build();
      Group::new("lithosphere")
        .with_mesh(mesh)
        .with_body(body)
        .with_collider(lithocollider)
        .with_scale(Self::RADIUS)
    };
    let sun = Group::new("sun").with_light(Sun::new(
      vector![-0.4, -1., -0.6],
      Color::rgb(1., 0.95, 0.85),
      3.,
    ));
    let ambient = Group::new("ambient").with_light(Ambient::new(Color::rgb(0.6, 0.7, 1.), 0.05));
    Ok(
      Group::new("planet")
        .with_child(Backdrop::new(renderer).await?)
        .with_child(sun)
        .with_child(ambient)
        .with_child(lithosphere)
        .with_child(hydrosphere),
    )
  }
}
