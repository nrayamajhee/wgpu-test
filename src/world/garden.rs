//! The World Builder's grass plots. See [`Garden`].

use gloo_console::log;
use nalgebra::{Isometry3, Point3, Similarity3, UnitQuaternion, Vector3};
use rapier3d::prelude::RigidBodyBuilder;
use wasm_bindgen::JsValue;

use super::{Biomes, Planet, TerrainParams, Vegetation};
use crate::renderer::{Color, Floats, Geometry, Material, Mesh, Renderer, Sign, Viewport, GRASS_LAYER};
use crate::scene::{Group, Scene};

/// Square tiles of ground with grass: a column for each biome, with a tile for each of
/// the distances ([`Self::DISTANCES`]) grass is drawn as from there, however near it is.
/// The nearest is at the front (`+Z`), the bottom seen from above.
///
/// While one biome is looked at, the bed is there in their place: a square wide enough
/// for the widest patches, and its three tiles again, in a row. They're the square's
/// middle.
#[derive(Default)]
pub struct Garden {
  /// What the columns were grown from, and whether any grass came of it, while they're
  /// the ones there.
  columns: Option<(Vegetation, [[f32; 3]; Self::BIOMES], bool)>,
  /// The same for the bed, and which biome's it is.
  bed: Option<(Vegetation, [f32; 3], bool, usize)>,
  /// The ground of whichever of the two isn't there, out of the scene.
  away: Option<Group>,
  /// The biome that's looked at (all of them if none), and the distance (m) the camera's
  /// still on its way to for that.
  looked_at: Option<usize>,
  zoom: Option<f64>,
}

/// Where the garden is: its place, and how the planet's turned.
#[derive(Clone, Copy)]
struct Plot {
  place: Isometry3<f64>,
  turn: UnitQuaternion<f64>,
}

impl Plot {
  /// Puts grass `clumps` in as tile `key` with its middle at `(x, z)` (m, from the
  /// garden's), drawn as from `distance` (m).
  fn plant(self, renderer: &Renderer, key: u64, (x, z): (f64, f64), distance: f32, clumps: &Floats) {
    let origin = self.turn.inverse() * (self.place * Point3::new(x, 0., z) - Point3::from(Planet::center()));
    renderer.put_grass(key, origin.into(), -distance, clumps);
  }

  /// The clumps of [`Vegetation::plot`], in the planet's frame, for the renderer.
  fn grow(self, v: &Vegetation, biome: usize, tile: [i32; 2], color: [f32; 3]) -> Floats {
    let to_planet = self.turn.inverse() * self.place.rotation;
    let clumps = v.plot(biome, tile, Garden::TILE, color).into_iter();
    Floats::Rust(clumps.map(|(at, look)| (to_planet * at, look)).flat_map(|(at, look)| [at.x as f32, at.y as f32, at.z as f32, look]).collect())
  }
}

impl Garden {
  pub const NODE: &'static str = "Garden";
  /// All the columns' ground, and all the bed's.
  const COLUMNS_NODE: &'static str = "Garden_columns";
  const BED_NODE: &'static str = "Garden_bed";
  const BIOMES: usize = Biomes::CLIMATE_NAMES.len();
  /// Distances (m) the plots are drawn as from: full clumps, then simple ones, first as
  /// thick as they're scattered, then fewer and wider. Much farther, and hardly a clump is
  /// left on a tile.
  const DISTANCES: [f32; 3] = [10., GRASS_LAYER + 10., 150.];
  /// Side (m) of a tile, as big as one of the grass's own holds the thickest of, and from
  /// one to the next.
  const TILE: f64 = 5.;
  const PITCH: f64 = 6.;
  /// How many tiles the bed's square is from its middle one to its edge: 25 m in all, for
  /// patches 20 m wide.
  const REACH: i32 = 2;
  const SQUARE: f64 = (2 * Self::REACH + 1) as f64 * Self::TILE;
  /// How far (m) in front of the square's middle its row of tiles is, and in front of the
  /// garden's the square's: behind it, for the two together to be in the middle.
  const ROW: f64 = Self::SQUARE / 2. + 1. + Self::TILE / 2.;
  const BED: f64 = (Self::SQUARE / 2. - Self::ROW - Self::TILE / 2.) / 2.;
  /// How thick (m) the ground is.
  const GROUND: f64 = 0.4;
  /// Keys of the plots' grass, clear of any the planet's tiles have, and of the bed's.
  const KEYS: u64 = 1 << 51;
  const BED_KEYS: u64 = Self::KEYS | 1 << 8;
  /// Distance (m) all of it's seen from, and the bed.
  pub const DISTANCE: f64 = 36.;
  const NEAR: f64 = 32.;
  /// Steepest it's seen from (rad), and at first: as good as straight above, where there'd
  /// be no telling which way is up.
  pub const ABOVE: f64 = std::f64::consts::PI * 89.5 / 180.;

  fn node(biome: usize, row: usize) -> String {
    format!("{}_{biome}_{row}", Self::NODE)
  }

  /// The bed's square, or its tile for a distance.
  fn bed_node(row: Option<usize>) -> String {
    row.map_or(format!("{}_square", Self::BED_NODE), |row| format!("{}_{row}", Self::BED_NODE))
  }

  /// Each tile's column and row.
  fn tiles() -> impl Iterator<Item = (usize, usize)> {
    (0..Self::BIOMES).flat_map(|biome| (0..Self::DISTANCES.len()).map(move |row| (biome, row)))
  }

  /// The columns' tiles' keys, and the bed's: its square's, then its row's.
  fn key(biome: usize, row: usize) -> u64 {
    Self::KEYS | (biome * Self::DISTANCES.len() + row) as u64
  }

  fn bed_keys() -> std::ops::Range<u64> {
    let square = (2 * Self::REACH as u64 + 1).pow(2);
    Self::BED_KEYS..Self::BED_KEYS + square + Self::DISTANCES.len() as u64
  }

  /// Where column `biome`'s middle and row `row`'s are (m), from the garden's.
  fn across(biome: usize) -> f64 {
    (biome as f64 - (Self::BIOMES - 1) as f64 / 2.) * Self::PITCH
  }

  fn along(row: usize) -> f64 {
    ((Self::DISTANCES.len() - 1) as f64 / 2. - row as f64) * Self::PITCH
  }

  /// Where the bed's tile for a distance is (m): the nearest on the left.
  fn in_row(row: usize) -> (f64, f64) {
    (-Self::along(row) * 1.5, Self::BED + Self::ROW)
  }

  /// The ground, for the scene: the columns' and the bed's, for [`Self::update`] to take
  /// one of out.
  ///
  /// # Errors
  /// If it can't be uploaded.
  pub async fn group(renderer: &Renderer) -> Result<Group, JsValue> {
    let mut group = Group::new(Self::NODE).with_body(RigidBodyBuilder::fixed().build());
    let columns = Self::tiles().map(|(biome, row)| (Self::node(biome, row), Self::TILE, (Self::across(biome), Self::along(row))));
    let row = (0..Self::DISTANCES.len()).map(|row| (Self::bed_node(Some(row)), Self::TILE, Self::in_row(row)));
    let square = (Self::bed_node(None), Self::SQUARE, (0., Self::BED));
    for (name, tiles) in [(Self::COLUMNS_NODE, columns.collect::<Vec<_>>()), (Self::BED_NODE, row.chain([square]).collect())] {
      let mut ground = Group::new(name);
      for (node, side, (x, z)) in tiles {
        let shape = Geometry::cuboid([side, Self::GROUND, side].map(|side| side as f32));
        let mesh = Mesh::new(renderer, &shape, &Material::new(Color::rgb(1., 1., 1.)).with_roughness(0.95)).await?;
        let at = Similarity3::new(Vector3::new(x, -Self::GROUND / 2., z), Vector3::zeros(), 1.);
        ground.add_child(Group::new(node).with_transform(at).with_mesh(mesh));
      }
      group.add_child(ground);
    }
    Ok(group)
  }

  /// Has the bed there and not the columns if `bed`, or else the other way round, both
  /// their ground and their grass.
  fn swap(&mut self, scene: &mut Scene, renderer: &Renderer, bed: bool) {
    let (there, gone) = if bed { (Self::BED_NODE, Self::COLUMNS_NODE) } else { (Self::COLUMNS_NODE, Self::BED_NODE) };
    if !scene.contains(there) {
      if let Some(Err(err)) = self.away.take().map(|ground| scene.add_group_to(Self::NODE, ground)) {
        log!("Couldn't show", there, err);
      }
    }
    // Both are there when the garden is first shown.
    if let Some(ground) = scene.take_group(gone) {
      self.away = Some(ground);
    }
    if bed && self.columns.take().is_some() {
      Self::tiles().for_each(|(biome, row)| renderer.drop_grass(Self::key(biome, row)));
    }
    if !bed && self.bed.take().is_some() {
      Self::bed_keys().for_each(|key| renderer.drop_grass(key));
    }
  }

  /// Has only what's looked at there (biome `look_at`'s bed, or the columns), grown as `t`
  /// says, at `place` on a planet turned by `turn`, or takes all its grass out without a
  /// `place`.
  pub fn update(&mut self, scene: &mut Scene, renderer: &Renderer, place: Option<Isometry3<f64>>, turn: UnitQuaternion<f64>, t: &TerrainParams, look_at: Option<usize>) {
    let Some(place) = place else {
      if self.columns.is_some() || self.bed.is_some() {
        Self::tiles().map(|(biome, row)| Self::key(biome, row)).chain(Self::bed_keys()).for_each(|key| renderer.drop_grass(key));
        *self = Self { away: self.away.take(), ..Self::default() };
      }
      return;
    };
    self.swap(scene, renderer, look_at.is_some());
    let colors = t.biomes.by_climate().map(|biome| biome.finish.linear());
    let mut paint = |node: String, [r, g, b]: [f32; 3]| {
      if let Some(mesh) = scene.get_mesh_mut(&node) {
        mesh.color = Color::rgb(r, g, b);
      }
    };
    let (v, plot) = (&t.vegetation, Plot { place, turn });
    // The planet clears all grass when its own is to be sown anew.
    if let Some(biome) = look_at {
      let there = || Self::bed_keys().any(|key| renderer.has_grass(key));
      let color = colors[biome];
      if self.bed.as_ref().is_some_and(|(v0, c, any, b)| (v0, *c, *b) == (v, color, biome) && (!any || there())) {
        return;
      }
      let mut keys = Self::bed_keys();
      let mut any = false;
      for (x, z) in (-Self::REACH..=Self::REACH).flat_map(|z| (-Self::REACH..=Self::REACH).map(move |x| (x, z))) {
        let clumps = plot.grow(v, biome, [x, z], color);
        any |= clumps.len() > 0;
        let at = (x as f64 * Self::TILE, Self::BED + z as f64 * Self::TILE);
        plot.plant(renderer, keys.next().unwrap_or(Self::BED_KEYS), at, Self::DISTANCES[0], &clumps);
      }
      let middle = plot.grow(v, biome, [0, 0], color);
      paint(Self::bed_node(None), color);
      for ((row, distance), key) in Self::DISTANCES.into_iter().enumerate().zip(keys) {
        paint(Self::bed_node(Some(row)), color);
        plot.plant(renderer, key, Self::in_row(row), distance, &middle);
      }
      self.bed = Some((v.clone(), color, any, biome));
      return;
    }
    let there = || Self::tiles().any(|(biome, row)| renderer.has_grass(Self::key(biome, row)));
    if self.columns.as_ref().is_some_and(|(v0, c, any)| (v0, c) == (v, &colors) && (!any || there())) {
      return;
    }
    let mut any = false;
    for (biome, color) in colors.into_iter().enumerate() {
      // The same clumps from each distance, to compare.
      let clumps = plot.grow(v, biome, [0, 0], color);
      any |= clumps.len() > 0;
      for (row, distance) in Self::DISTANCES.into_iter().enumerate() {
        paint(Self::node(biome, row), color);
        plot.plant(renderer, Self::key(biome, row), (Self::across(biome), Self::along(row)), distance, &clumps);
      }
    }
    self.columns = Some((v.clone(), colors, any));
  }

  /// Turns `viewport` to the garden at `place`, as near as the bed is seen from if biome
  /// `look_at` is looked at, or as the columns are, smoothly, `dt` (s) on.
  pub fn look(&mut self, viewport: &mut Viewport, place: Isometry3<f64>, look_at: Option<usize>, dt: f64) {
    /// How fast it goes there: by a factor of e each 1/6 s.
    const PACE: f64 = 6.;
    if self.looked_at.is_some() != look_at.is_some() {
      self.zoom = Some(if look_at.is_some() { Self::NEAR } else { Self::DISTANCE });
    }
    self.looked_at = look_at;
    let done = 1. - (-dt * PACE).exp();
    let to = Point3::from(place.translation.vector);
    let at = viewport.target_position();
    if (to - at).norm() > 1e-3 {
      viewport.follow((at + (to - at) * done).coords, place.rotation * Vector3::y());
    }
    if let Some(zoom) = self.zoom {
      let distance = viewport.distance() * (zoom / viewport.distance()).powf(done);
      viewport.set_distance(distance);
      self.zoom = Some(zoom).filter(|zoom| (distance / zoom).ln().abs() > 0.01);
    }
  }

  /// The biomes' names over the columns (or the bed) and the distances beside the rows, facing
  /// `viewport`; `metres` words a distance.
  pub fn signs(&self, viewport: &Viewport, place: Isometry3<f64>, metres: impl Fn(f64) -> String) -> Vec<Sign> {
    /// Font size, of its distance.
    const SIZE: f64 = 0.02;
    /// From farther (m) they'd be on top of each other.
    const FAR: f64 = 120.;
    let (eye, right, up) = (viewport.eye_position(), viewport.right(), viewport.up());
    if (place.translation.vector - eye.coords).norm() > FAR {
      return Vec::new();
    }
    let sign = |text: String, at: Point3<f64>| {
      let at = place * at;
      Sign { lines: vec![(None, text)], at: at.coords, right, up, size: SIZE / Sign::TEXT * (at - eye).norm(), opacity: 1. }
    };
    /// How far (m) a name is off the edge of its tile.
    const OFF: f64 = 0.8;
    let distances = Self::DISTANCES.iter().map(|distance| metres(*distance as f64)).enumerate();
    if let Some((.., biome)) = self.bed {
      let name = sign(Biomes::CLIMATE_NAMES[biome].to_owned(), Point3::new(0., 0., Self::BED - Self::SQUARE / 2. - OFF));
      // At the left of each.
      let distances = distances.map(|(row, text)| {
        let (x, z) = Self::in_row(row);
        sign(text, Point3::new(x - Self::TILE / 2. - 2. * OFF, 0., z))
      });
      return std::iter::once(name).chain(distances).collect();
    }
    let last = Self::along(Self::DISTANCES.len() - 1) - Self::TILE / 2. - OFF;
    let names = (0..Self::BIOMES).map(|biome| sign(Biomes::CLIMATE_NAMES[biome].to_owned(), Point3::new(Self::across(biome), 0., last)));
    // At the left of them all.
    let beside = Self::across(0) - Self::TILE / 2. - 2. * OFF;
    names.chain(distances.map(|(row, text)| sign(text, Point3::new(beside, 0., Self::along(row))))).collect()
  }
}
