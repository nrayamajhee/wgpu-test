//! Tells the open sea from lakes. See [`OpenSea`].

use nalgebra::Vector3;
use std::f32::consts::FRAC_PI_4;

/// A coarse map of which water is open sea, so that lakes can lie still.
///
/// A lake is water with no way out: the map finds the bodies of water by joining
/// neighbouring wet points of a grid over the globe, and keeps the big ones. The
/// grid is the surface of a cube blown up into a sphere, whose faces share the
/// points along their edges, so the map has no seams.
pub(super) struct OpenSea {
  /// 1 at points in the open sea and 0 elsewhere, over the whole cube of
  /// `(CELLS + 1)³` points. Only those on its surface are used.
  open: Vec<f32>,
}

impl OpenSea {
  /// Cells along each edge of the cube: about 160 m each.
  pub const CELLS: usize = 64;
  /// Share of the globe a body of water has to cover to be a sea.
  pub const SMALLEST_SEA: f32 = 0.01;

  const SIDE: usize = Self::CELLS + 1;

  fn index([x, y, z]: [usize; 3]) -> usize {
    (z * Self::SIDE + y) * Self::SIDE + x
  }

  /// Direction of a grid point. The tangent evens out the sizes of the cells.
  fn direction(point: [usize; 3]) -> Vector3<f32> {
    Vector3::from(point.map(|i| ((2. * i as f32 / Self::CELLS as f32 - 1.) * FRAC_PI_4).tan())).normalize()
  }

  /// The points on the cube's surface.
  fn points() -> impl Iterator<Item = [usize; 3]> {
    let on_edge = |i: usize| i == 0 || i == Self::CELLS;
    (0..Self::SIDE.pow(3))
      .map(|i| [i % Self::SIDE, i / Self::SIDE % Self::SIDE, i / Self::SIDE.pow(2)])
      .filter(move |p| p.iter().any(|&i| on_edge(i)))
  }

  /// Maps the globe whose water is where `wet` says.
  pub fn new(wet: impl Fn(Vector3<f32>) -> bool) -> Self {
    const LAND: u8 = 0;
    const LAKE: u8 = 1;
    const SEA: u8 = 2;
    let mut kind = vec![LAND; Self::SIDE.pow(3)];
    Self::bodies(wet, |points, share| {
      let water = if share >= Self::SMALLEST_SEA { SEA } else { LAKE };
      points.iter().for_each(|&p| kind[p] = water);
    });
    // Land by the sea counts as sea, so the waves reach the beach (the shore
    // mask takes over there), unless there's a lake right behind it.
    let mut open = vec![0.; kind.len()];
    for p in Self::points() {
      let beside = |water: u8| Self::neighbours(p).any(|q| kind[Self::index(q)] == water);
      let is_open = match kind[Self::index(p)] {
        LAND => beside(SEA) && !beside(LAKE),
        water => water == SEA,
      };
      open[Self::index(p)] = f32::from(is_open);
    }
    Self { open }
  }

  /// The points one step away. Some are inside the cube, where nothing is.
  fn neighbours(p: [usize; 3]) -> impl Iterator<Item = [usize; 3]> {
    (0..6).filter_map(move |i| {
      let (mut q, axis) = (p, i / 2);
      q[axis] = if i % 2 == 0 { p[axis].checked_sub(1)? } else { p[axis] + 1 };
      (q[axis] < Self::SIDE).then_some(q)
    })
  }

  /// Calls `found` with the points of each body of water and its share of them all.
  fn bodies(wet: impl Fn(Vector3<f32>) -> bool, mut found: impl FnMut(&[usize], f32)) {
    let mut unseen = vec![false; Self::SIDE.pow(3)];
    let mut total = 0;
    for p in Self::points() {
      total += 1;
      unseen[Self::index(p)] = wet(Self::direction(p));
    }
    for start in Self::points() {
      if !std::mem::take(&mut unseen[Self::index(start)]) {
        continue;
      }
      let (mut body, mut next) = (vec![], vec![start]);
      while let Some(p) = next.pop() {
        body.push(Self::index(p));
        // Points inside the cube are never wet, so this stays on its surface.
        next.extend(Self::neighbours(p).filter(|&q| std::mem::take(&mut unseen[Self::index(q)])));
      }
      found(&body, body.len() as f32 / total as f32);
    }
  }

  /// How open the sea is at `dir`: 1 at sea, 0 on lakes and inland, and in
  /// between across a cell.
  pub fn at(&self, dir: Vector3<f32>) -> f32 {
    let side = dir.iamax();
    let on_cube = dir / dir[side].abs();
    let grid = on_cube.map(|c| ((c.atan() / FRAC_PI_4 + 1.) / 2. * Self::CELLS as f32).clamp(0., Self::CELLS as f32));
    let (u, v) = ((side + 1) % 3, (side + 2) % 3);
    let cell = |axis: usize| (grid[axis] as usize).min(Self::CELLS - 1);
    let (cu, cv) = (cell(u), cell(v));
    let (fu, fv) = (grid[u] - cu as f32, grid[v] - cv as f32);
    let corner = |du: usize, dv: usize| {
      let mut p = [0; 3];
      p[side] = if dir[side] > 0. { Self::CELLS } else { 0 };
      p[u] = cu + du;
      p[v] = cv + dv;
      self.open[Self::index(p)]
    };
    let near = corner(0, 0) * (1. - fu) + corner(1, 0) * fu;
    let far = corner(0, 1) * (1. - fu) + corner(1, 1) * fu;
    near * (1. - fv) + far * fv
  }
}

#[cfg(test)]
mod tests {
  use super::super::{PlanetParams, TerrainSampler};
  use super::*;

  /// A globe with a sea over its lower half and one lake, `lake` radians wide,
  /// at the top.
  fn globe(lake: f32) -> OpenSea {
    OpenSea::new(move |d| d.y < 0. || d.angle(&Vector3::y()) < lake)
  }

  #[test]
  fn only_big_water_is_open_sea() {
    let sea = globe(0.15);
    assert_eq!(sea.at(Vector3::y()), 0., "a lake is calm");
    assert_eq!(sea.at(Vector3::new(1., 1., 0.).normalize()), 0., "as is the land");
    assert_eq!(sea.at(-Vector3::y()), 1.);
    // All the way to the beach, where depth takes over.
    assert_eq!(sea.at(Vector3::new(1., -0.002, 0.3).normalize()), 1.);
    assert_eq!(globe(0.8).at(Vector3::y()), 1., "big enough to be a sea");
  }

  #[test]
  fn the_map_has_no_seams() {
    let sea = globe(0.3);
    let half = OpenSea::new(|d| d.x + 0.7 * d.y + 0.4 * d.z > 0.1);
    let step = 1e-4;
    for i in 0..20_000 {
      // Points on both sides of the cube's edges and corners.
      let t = i as f32 / 10_000. - 1.;
      for edge in [Vector3::new(1., 1., t), Vector3::new(-1., t, 1.), Vector3::new(t, 1., -1.)] {
        let across = Vector3::new(edge.x, -edge.y, 0.) * step;
        for map in [&sea, &half] {
          let jump = (map.at((edge + across).normalize()) - map.at((edge - across).normalize())).abs();
          assert!(jump < 0.03, "{jump} at {edge:?}");
        }
      }
    }
  }

  #[test]
  fn the_default_world_has_seas_and_lakes() {
    let land = TerrainSampler::from_params(&PlanetParams::default().terrain);
    let (mut seas, mut lakes) = (0, 0);
    OpenSea::bodies(
      |d| land.uneroded_height(d) < 0.,
      |_, share| {
        // Nothing is close to the limit either way.
        assert!(!(0.5..2.).contains(&(share / OpenSea::SMALLEST_SEA)), "{share}");
        if share > OpenSea::SMALLEST_SEA { seas += 1 } else { lakes += 1 }
      },
    );
    assert!(seas >= 1 && lakes > 20, "{seas} seas, {lakes} lakes");
  }
}
