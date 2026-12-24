//! How high the water stands on the real Earth. See [`Waters`].

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use nalgebra::Vector3;

use super::earth::{face_direction, face_of, face_uv, Earth, Tiles};

/// The seas and lakes of the real Earth: which water has waves, and how high it stands.
///
/// The heights alone don't tell lakes from land: a lake above the sea is ground like any
/// other, and land under sea level is as good as sea. So the lakes and the dry lands
/// under the sea are listed ([`Self::LISTED`]), and each fills the ground around its place
/// up to its rim, on a grid of the globe. A measured map of lakes would fill the same grid
/// instead: see [`Self::from_cells`].
pub(super) struct Waters {
  /// Which of [`Self::bodies`] each cell is in: [`Self::SIDE`]² for each face of the cube,
  /// like the texels of the coarsest level.
  cells: Vec<u8>,
  /// Seas first: without waves, then with.
  bodies: Vec<Body>,
}

/// A lake, or land that lies under the sea and stays dry.
struct Body {
  /// Height of the water (m on the real Earth). In a dry place it's under the ground.
  level: f32,
  /// Whether the heights are those of its surface, not of its bed.
  flat: bool,
  /// Its middle, and how far (radians) it goes from there.
  middle: Vector3<f32>,
  reach: f32,
}

/// The water at a place, if the ground is lower than [`Self::level`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Water {
  /// See [`Body::level`].
  pub level: f32,
  /// 1 where only the height of a lake's surface is known, 0 elsewhere.
  pub flat: f32,
  /// How open the sea is (`0..=1`).
  pub open: f32,
}

thread_local! {
  static SHARED: RefCell<Option<Rc<Waters>>> = const { RefCell::new(None) };
}

impl Waters {
  const SIDE: usize = 512;
  const CALM: u8 = 0;
  const OPEN: u8 = 1;
  /// Share of the globe above which any water is open sea: the ocean and the seas joined
  /// to it, not the Caspian (0.07 %).
  const SMALLEST_SEA: f32 = 0.002;
  /// Cells of land around a lake that its level holds for too, so that the water goes on
  /// under its shores: about 400 m. Farther off, valleys lower than the lake would fill.
  const UNDER_SHORES: usize = 2;
  /// Cells of land that the open sea goes under.
  const UNDER_COASTS: usize = 2;

  /// Seas whose straits are too narrow for the grid (or nearly): latitude, longitude.
  const SEAS: [(f32, f32); 8] = [
    (43.3, 34.2),  // Black Sea
    (46.1, 36.7),  // Sea of Azov
    (40.7, 28.2),  // Sea of Marmara
    (35., 18.),    // Mediterranean
    (20., 38.5),   // Red Sea
    (27., 51.),    // Persian Gulf
    (57.5, 19.5),  // Baltic
    (49., -123.6), // Salish Sea
  ];

  /// Lakes above the sea and lands below it: name, latitude, longitude, height of the
  /// water, height of the rim, how far it goes at most (km), and whether the data has just
  /// its surface. Lower water in dry places is under the ground. The first ones take the
  /// ground they share with later ones. Heights are a little above the data's, which are
  /// in steps of 4 m; those of the shores all around are then above the water.
  #[rustfmt::skip]
  const LISTED: &'static [(&'static str, f32, f32, f32, f32, f32, bool)] = &[
    ("Superior", 47.7, -87.5, 183., 183., 360., false),
    ("Michigan and Huron", 44.8, -82.4, 176., 176., 560., false),
    // Before Erie, whose level the land around it is under too.
    ("Ontario", 43.6, -77.8, 75., 165., 190., false),
    ("Erie", 42.1, -81.2, 174., 176., 210., false),
    ("Victoria", -1., 33., 1138., 1145., 260., true),
    ("Tanganyika", -6., 29.6, 770., 900., 400., true),
    ("Malawi", -12., 34.5, 478., 560., 330., true),
    ("Baikal", 53.5, 108.2, 456., 500., 380., false),
    ("Great Bear", 66., -121., 158., 175., 220., true),
    ("Great Slave", 61.8, -114., 160., 170., 290., true),
    ("Winnipeg", 53., -98., 217., 217., 230., true),
    ("Manitoba", 51., -98.7, 249., 249., 90., true),
    ("Winnipegosis", 52.5, -100., 254., 254., 110., true),
    ("Athabasca", 59.2, -109.3, 212., 216., 170., true),
    ("Reindeer", 57.3, -102.3, 338., 350., 130., true),
    ("Nipigon", 49.8, -88.5, 262., 280., 60., true),
    ("Ladoga", 60.8, 31.5, 3., 8., 130., true),
    ("Onega", 61.7, 35.5, 34., 50., 140., true),
    ("Vanern", 58.9, 13.3, 46., 56., 90., true),
    ("Vattern", 58.3, 14.6, 90., 100., 70., true),
    ("Peipus", 58.6, 27.5, 30., 33., 80., true),
    ("Balkhash", 46., 74., 341., 344., 330., true),
    ("Issyk-Kul", 42.45, 77.3, 1604., 1700., 100., true),
    ("Titicaca", -15.8, -69.4, 3818., 3850., 110., true),
    ("Nicaragua", 11.6, -85.4, 34., 50., 90., true),
    ("Turkana", 3.6, 36.1, 363., 400., 150., true),
    ("Albert", 1.7, 31., 618., 700., 95., true),
    ("Edward", -0.35, 29.6, 914., 940., 55., true),
    ("Kivu", -2., 29.1, 1462., 1600., 70., true),
    ("Mweru", -9., 28.7, 922., 940., 75., true),
    ("Tana", 12., 37.3, 1786., 1800., 50., true),
    ("Van", 38.6, 42.9, 1646., 1700., 70., true),
    ("Urmia", 37.7, 45.4, 1273., 1290., 80., true),
    ("Qinghai", 36.9, 100.2, 3196., 3200., 65., true),
    ("Great Salt", 41.1, -112.5, 1282., 1290., 75., true),
    ("Khanka", 44.9, 132.4, 66., 66., 60., true),
    ("Chad", 13., 14.4, 281., 282., 35., true),
    ("Kariba", -17., 28., 490., 540., 160., true),
    ("North Aral Sea", 46.7, 60.7, 42., 60., 60., true),
    ("Geneva", 46.45, 6.6, 374., 520., 45., true),
    ("Constance", 47.6, 9.4, 398., 470., 40., true),
    ("Okeechobee", 26.95, -80.8, 2., 3., 40., true),
    ("Tonle Sap", 12.8, 104.1, 3., 4., 80., true),
    ("Dead Sea", 31.5, 35.48, -414., 0., 100., true),
    ("Sea of Galilee", 32.8, 35.6, -210., 0., 25., true),
    ("Salton Sea", 33.3, -115.85, -70., 0., 130., true),
    ("Death Valley", 36.23, -116.85, -120., 170., 40., false),
    ("Qattara", 29.6, 27.2, -150., 0., 250., false),
    ("Turpan", 42.7, 89.3, -170., 0., 130., false),
    ("Assal", 11.66, 42.4, -150., 140., 25., false),
    ("Danakil", 14., 40.4, -140., 0., 170., false),
    ("Chott Melrhir", 34.3, 6.3, -50., 0., 170., false),
    ("Kati Thanda", -28.4, 137.3, -30., 0., 200., false),
    ("Karagiye", 43.4, 51.8, -150., -30., 60., false),
    ("Laguna del Carbon", -49.6, -68.3, -120., 0., 40., false),
    ("Enriquillo", 18.5, -71.6, -42., 90., 30., true),
    ("Faiyum", 29.45, 30.6, -44., 0., 60., true),
    ("Sebkha Tah", 27.7, -12.7, -70., 30., 40., false),
    ("Siwa", 29.2, 25.5, -30., 0., 90., false),
    ("Ghuzayyil", 29.8, 19.9, -60., 0., 60., false),
    ("Lake Afrera", 12.98, 41.2, -140., 40., 30., false),
    ("Kazakh basin", 42.94, 54.42, -100., 20., 50., false),
    ("Akdzhakaya", 41.3, 56.04, -100., 30., 40., false),
    ("Akdzhakaya south", 41.04, 56.58, -100., 30., 40., false),
    ("Gualicho", -40.41, -65.15, -100., 40., 35., false),
    ("Cyrenaica", 30.13, 20.85, -60., 5., 60., false),
    ("Marada", 29.22, 20.1, -60., 5., 40., false),
    ("Caspian Sea", 41.9, 50.7, -29., 0., 900., false),
  ];

  /// The map for this thread, made when first asked for once `tiles` has the coarsest
  /// level (`None` until then): that takes about a tenth of a second.
  pub fn shared(tiles: &Tiles) -> Option<Rc<Self>> {
    SHARED.with_borrow_mut(|shared| {
      if shared.is_none() {
        *shared = Some(Rc::new(Self::listed(&tiles.coarsest()?)));
      }
      shared.clone()
    })
  }

  /// Which water each cell is, to [`Self::keep`] in a worker: working it out again there
  /// would take a while and memory it never gives back.
  #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
  pub fn cells(&self) -> &[u8] {
    &self.cells
  }

  /// Makes the map of `cells` this thread's.
  #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
  pub fn keep(cells: Vec<u8>) {
    let levels: Vec<_> = Self::LISTED.iter().map(|lake| (lake.3, lake.6)).collect();
    SHARED.set(Some(Rc::new(Self::from_cells(cells, &levels))));
  }

  /// Fills the listed lakes over `heights` (m on the real Earth), those of the grid's
  /// cells.
  fn listed(heights: &[i16]) -> Self {
    /// Marks a cell nothing has been found out about.
    const UNKNOWN: u8 = u8::MAX;
    let mut cells = vec![UNKNOWN; heights.len()];
    let mut levels = Vec::new();
    for &(_, latitude, longitude, level, rim, reach, flat) in Self::LISTED {
      let middle = Earth::toward(latitude, longitude);
      let nearest = (reach / 6_371.).cos();
      let fits = |cells: &[u8], cell: usize| {
        cells[cell] == UNKNOWN && heights[cell] as f32 <= rim && Self::direction(cell).dot(&middle) >= nearest
      };
      let id = levels.len() as u8 + 2;
      levels.push((level, flat));
      let start = Self::around(Self::cell(middle)).find(|&cell| fits(&cells, cell));
      let mut next: Vec<_> = start.into_iter().collect();
      while let Some(cell) = next.pop() {
        if fits(&cells, cell) {
          cells[cell] = id;
          next.extend(Self::neighbours(cell));
        }
      }
    }
    // The rest under 0 is sea.
    let listed: Vec<_> = Self::SEAS.iter().map(|&(lat, lon)| Self::cell(Earth::toward(lat, lon))).collect();
    let mut sea = Vec::new();
    for start in 0..cells.len() {
      if cells[start] != UNKNOWN || heights[start] >= 0 {
        continue;
      }
      sea.clear();
      sea.push(start);
      cells[start] = Self::CALM;
      let mut done = 0;
      while done < sea.len() {
        for cell in Self::neighbours(sea[done]) {
          if cells[cell] == UNKNOWN && heights[cell] < 0 {
            cells[cell] = Self::CALM;
            sea.push(cell);
          }
        }
        done += 1;
      }
      if sea.len() as f32 > Self::SMALLEST_SEA * cells.len() as f32 || sea.iter().any(|cell| listed.contains(cell)) {
        sea.iter().for_each(|&cell| cells[cell] = Self::OPEN);
      }
    }
    // Each goes on under the land around it, as far as that hides it.
    let mut shores: VecDeque<_> = (0..cells.len()).filter(|&cell| (Self::OPEN..UNKNOWN).contains(&cells[cell])).map(|c| (c, 0)).collect();
    while let Some((cell, steps)) = shores.pop_front() {
      let id = cells[cell];
      let (most, level) = if id == Self::OPEN { (Self::UNDER_COASTS, 0.) } else { (Self::UNDER_SHORES, levels[id as usize - 2].0) };
      if steps == most {
        continue;
      }
      for near in Self::neighbours(cell) {
        if cells[near] == UNKNOWN && heights[near] as f32 >= level.max(0.) {
          cells[near] = id;
          shores.push_back((near, steps + 1));
        }
      }
    }
    cells.iter_mut().filter(|id| **id == UNKNOWN).for_each(|id| *id = Self::CALM);
    Self::from_cells(cells, &levels)
  }

  /// The waters of `cells`: 0 for sea or land without waves, 1 for open sea, and 2 on for
  /// lakes, whose height (m on the real Earth) and whether it's all the data has of them
  /// are in `levels`.
  pub fn from_cells(cells: Vec<u8>, levels: &[(f32, bool)]) -> Self {
    assert_eq!(cells.len(), 6 * Self::SIDE * Self::SIDE);
    let mut sums = vec![Vector3::zeros(); levels.len()];
    let lakes = || cells.iter().enumerate().filter(|(_, id)| **id > Self::OPEN).map(|(cell, id)| (*id as usize - 2, Self::direction(cell)));
    lakes().for_each(|(lake, dir)| sums[lake] += dir);
    let middles: Vec<_> = sums.iter().map(|sum| sum.try_normalize(1e-6).unwrap_or_else(Vector3::y)).collect();
    let mut reaches = vec![0f32; levels.len()];
    lakes().for_each(|(lake, dir)| reaches[lake] = reaches[lake].max((dir - middles[lake]).norm()));
    let sea = || Body { level: 0., flat: false, middle: Vector3::y(), reach: 4. };
    let lakes = levels.iter().zip(middles.iter().zip(reaches)).map(|(&(level, flat), (&middle, reach))| Body {
      level,
      flat,
      middle,
      // Past the last cell's middle, and the arc is longer than the chord.
      reach: 1.1 * reach + 2. / Self::SIDE as f32,
    });
    let bodies = [sea(), sea()].into_iter().chain(lakes).collect();
    Self { cells, bodies }
  }

  /// The water at `on_earth`, between the middles of the cells around it.
  pub fn at(&self, on_earth: Vector3<f32>) -> Water {
    let face = face_of(on_earth);
    let [x, y] = face_uv(face, on_earth).map(|w| (w * Self::SIDE as f32 - 0.5).clamp(0., Self::SIDE as f32 - 1.001));
    let first = (face as usize * Self::SIDE + y as usize) * Self::SIDE + x as usize;
    let near = [first, first + 1, first + Self::SIDE, first + Self::SIDE + 1].map(|cell| self.cells[cell]);
    let of = |id: u8| {
      let body = &self.bodies[id as usize];
      Water { level: body.level, flat: f32::from(body.flat), open: f32::from(id == Self::OPEN) }
    };
    if near.iter().all(|id| *id == near[0]) {
      return of(near[0]);
    }
    let (fx, fy) = (x.fract(), y.fract());
    let shares = [(1. - fx) * (1. - fy), fx * (1. - fy), (1. - fx) * fy, fx * fy];
    let mut water = Water::default();
    for (id, share) in near.into_iter().zip(shares) {
      let here = of(id);
      water.level += share * here.level;
      water.flat += share * here.flat;
      water.open += share * here.open;
    }
    water
  }

  /// Height (m on the real Earth) of the highest water within `reach` radians of
  /// `on_earth`, or a little higher.
  pub fn highest_near(&self, on_earth: Vector3<f32>, reach: f32) -> f32 {
    let near = self.bodies.iter().filter(|body| (body.middle - on_earth).norm() <= body.reach + reach);
    near.map(|body| body.level).fold(0., f32::max)
  }

  fn cell(on_earth: Vector3<f32>) -> usize {
    let face = face_of(on_earth);
    let [x, y] = face_uv(face, on_earth).map(|w| ((w * Self::SIDE as f32) as usize).min(Self::SIDE - 1));
    (face as usize * Self::SIDE + y) * Self::SIDE + x
  }

  /// Direction of the middle of the cell (`x`, `y`) of `face`, which may be past its edge.
  fn direction_of(face: usize, x: isize, y: isize) -> Vector3<f32> {
    face_direction(face as u8, [x, y].map(|i| (i as f32 + 0.5) / Self::SIDE as f32))
  }

  fn direction(cell: usize) -> Vector3<f32> {
    let (face, y, x) = Self::split(cell);
    Self::direction_of(face, x, y)
  }

  fn split(cell: usize) -> (usize, isize, isize) {
    (cell / (Self::SIDE * Self::SIDE), (cell / Self::SIDE % Self::SIDE) as isize, (cell % Self::SIDE) as isize)
  }

  /// The cell `dx`, `dy` from `cell`, across the edges of the faces too.
  fn beside(cell: usize, dx: isize, dy: isize) -> usize {
    let (face, y, x) = Self::split(cell);
    let (x, y) = (x + dx, y + dy);
    let inside = 0..Self::SIDE as isize;
    if inside.contains(&x) && inside.contains(&y) {
      (face * Self::SIDE + y as usize) * Self::SIDE + x as usize
    } else {
      Self::cell(Self::direction_of(face, x, y))
    }
  }

  fn neighbours(cell: usize) -> impl Iterator<Item = usize> {
    [(1, 0), (-1, 0), (0, 1), (0, -1)].into_iter().map(move |(dx, dy)| Self::beside(cell, dx, dy))
  }

  /// Cells up to 3 away from `cell`, itself first.
  fn around(cell: usize) -> impl Iterator<Item = usize> {
    (0..=3isize).flat_map(move |r| {
      (-r..=r).flat_map(move |dy| (-r..=r).map(move |dx| (dx, dy))).filter(move |(dx, dy)| dx.abs().max(dy.abs()) == r)
    })
    .map(move |(dx, dy)| Self::beside(cell, dx, dy))
  }
}

#[cfg(test)]
mod tests {
  use super::super::earth::{EarthParams, Tiles};
  use super::*;

  #[test]
  fn lakes_stand_at_their_heights_and_lands_under_the_sea_stay_dry() {
    let Some(tiles) = Tiles::on_disk().map(Rc::new) else {
      println!("skipped: no height files in img/earth");
      return;
    };
    let start = std::time::Instant::now();
    let waters = Waters::listed(&tiles.coarsest().unwrap());
    println!("made in {:?}, {} bytes", start.elapsed(), waters.cells.len());
    for (i, lake) in Waters::LISTED.iter().enumerate() {
      assert!(waters.cells.contains(&(i as u8 + 2)), "no water at {}", lake.0);
    }
    let earth = Earth::from_tiles(&EarthParams { exaggeration: 1., micro_detail: 0. }, tiles);
    // Depth (m on the real Earth) of the water at places, or how high the land is above it.
    let depth = |latitude: f32, longitude: f32| {
      let dir = Earth::place(latitude, longitude);
      (earth.water_level(dir) - earth.height(dir, 0.)) / earth.scale
    };
    for (name, latitude, longitude, level) in [
      ("Superior", 47.7, -87.5, 183.),
      ("Michigan", 43.5, -87., 176.),
      ("Erie", 42.2, -81., 174.),
      ("Ontario", 43.6, -77.8, 75.),
      ("Victoria", -1., 33., 1_138.),
      ("Baikal", 53.5, 108.2, 456.),
      ("Titicaca", -15.8, -69.4, 3_818.),
      ("Caspian", 41.9, 50.7, -29.),
      ("the Dead Sea", 31.5, 35.48, -414.),
      ("the Mediterranean", 35., 18., 0.),
    ] {
      let water = waters.at(Earth::toward(latitude, longitude));
      assert!((water.level - level).abs() < 0.5, "{name}: {water:?}");
      assert!(depth(latitude, longitude) > 5., "{name} is {} m deep", depth(latitude, longitude));
      assert_eq!(water.open, f32::from(level == 0.), "waves on {name}");
      let highest = waters.highest_near(Earth::toward(latitude, longitude), 0.);
      assert!(highest >= level.max(0.), "{name}: {highest}");
    }
    for (name, latitude, longitude) in [
      ("Qattara", 29.6, 27.2),
      ("Death Valley", 36.23, -116.85),
      ("the Jordan valley", 32.1, 35.55),
      ("Turpan", 42.7, 89.3),
      ("Chicago", 41.85, -87.75),
      ("Toronto", 43.75, -79.4),
      ("Niagara", 43.12, -79.3),
      ("Rochester", 43.1, -77.6),
      ("Kampala", 0.35, 32.6),
      ("Miami", 25.8, -80.3),
    ] {
      assert!(depth(latitude, longitude) < 0., "{name} is {} m under water", depth(latitude, longitude));
    }
    for &(latitude, longitude) in &Waters::SEAS {
      assert_eq!(waters.at(Earth::toward(latitude, longitude)).open, 1., "{latitude}, {longitude}");
    }
  }
}
