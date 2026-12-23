//! Letters to write in the world with: see [`Font`].

use wasm_bindgen::{JsCast, JsValue};
use web_sys::{CanvasRenderingContext2d, GpuDevice, GpuTexture, HtmlCanvasElement};

use super::{textures, Mipmapper};

/// Every printable ASCII character in one texture, as distances to its outline
/// rather than as a picture: edges stay sharp close up, and it gives their
/// outlines and shadows too. The browser draws the letters, as it has the font.
///
/// The texture's red is ½ on the outline, more inside, and reaches 0 and 1
/// [`Self::REACH`] from it.
pub struct Font {
  pub texture: GpuTexture,
  /// How far each character moves the next one on (em).
  advances: Vec<f64>,
}

/// Where a character goes, in em.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
  /// Left edge of its cell, from the start of the text. Its middle is halfway up
  /// the text.
  pub left: f64,
  /// Its cell in the texture: left, top, width, height (`0..=1`).
  pub cell: [f32; 4],
}

impl Font {
  const FIRST: char = ' ';
  const COLUMNS: usize = 12;
  const ROWS: usize = 8;
  /// Size (px) of the letters in the texture: about twice what they take up on
  /// screen.
  const EM: usize = 48;
  /// How far (px) from an outline distances go.
  const REACH: usize = 10;
  /// Size (px) of a character's cell: the widest, and the reach round it.
  const CELL: usize = Self::EM + 2 * Self::REACH + 4;
  /// The same in em.
  pub const CELL_SIZE: f64 = Self::CELL as f64 / Self::EM as f64;

  pub fn new(device: &GpuDevice, mipmapper: &Mipmapper) -> Result<Self, JsValue> {
    let (width, height) = (Self::COLUMNS * Self::CELL, Self::ROWS * Self::CELL);
    let canvas: HtmlCanvasElement = gloo_utils::document().create_element("canvas")?.unchecked_into();
    canvas.set_width(width as u32);
    canvas.set_height(height as u32);
    let context: CanvasRenderingContext2d = canvas.get_context("2d")?.ok_or("no 2D canvas to draw letters on")?.unchecked_into();
    context.set_font(&format!("700 {}px ui-sans-serif, system-ui, sans-serif", Self::EM));
    context.set_text_baseline("middle");
    let mut advances = Vec::new();
    for i in 0..Self::COLUMNS * Self::ROWS - 1 {
      let letter = char::from(Self::FIRST as u8 + i as u8).to_string();
      let (x, y) = Self::corner(i);
      // The middle of a capital is a little above that of the line.
      let (x, y) = ((x + Self::REACH + 2) as f64, y as f64 + 0.54 * Self::CELL as f64);
      context.fill_text(&letter, x, y)?;
      advances.push(context.measure_text(&letter)?.width() / Self::EM as f64);
    }
    let picture = context.get_image_data(0., 0., width as f64, height as f64)?.data().0;
    let mut pixels = vec![0; picture.len()];
    for i in 0..advances.len() {
      let (x, y) = Self::corner(i);
      let at = |j: usize| 4 * ((y + j / Self::CELL) * width + x + j % Self::CELL);
      let covered: Vec<f64> = (0..Self::CELL * Self::CELL).map(|j| picture[at(j) + 3] as f64 / 255.).collect();
      for (j, distance) in distances(&covered, Self::CELL).into_iter().enumerate() {
        pixels[at(j)] = (255. * (0.5 - distance / (2. * Self::REACH as f64)).clamp(0., 1.)).round() as u8;
      }
    }
    Ok(Self { texture: textures::plain(device, mipmapper, width as u32, height as u32, &pixels, false), advances })
  }

  /// Top left (px) of the cell of character `i`.
  fn corner(i: usize) -> (usize, usize) {
    (i % Self::COLUMNS * Self::CELL, i / Self::COLUMNS * Self::CELL)
  }

  /// Which character `c` is, a question mark for those it hasn't got.
  fn index(c: char) -> usize {
    let c = if (' '..='~').contains(&c) { c } else { '?' };
    c as usize - Self::FIRST as usize
  }

  /// The cell of `c` in the texture; see [`Glyph::cell`].
  fn cell(c: char) -> [f32; 4] {
    let (x, y) = Self::corner(Self::index(c));
    let (width, height) = ((Self::COLUMNS * Self::CELL) as f32, (Self::ROWS * Self::CELL) as f32);
    [x as f32 / width, y as f32 / height, Self::CELL as f32 / width, Self::CELL as f32 / height]
  }

  /// A cell-sized piece of the texture with `c` in the middle, rather than at the
  /// left of it: it reaches into the next cell's margin.
  pub fn centered(&self, c: char) -> [f32; 4] {
    let mut cell = Self::cell(c);
    let middle = (Self::REACH + 2) as f64 / Self::EM as f64 + self.advance(c) / 2.;
    cell[0] += cell[2] * (middle / Self::CELL_SIZE - 0.5) as f32;
    cell
  }

  /// How far `c` moves the next character on (em).
  fn advance(&self, c: char) -> f64 {
    self.advances[Self::index(c)]
  }

  /// `text` on one line, and how wide it is (em).
  pub fn lay_out(&self, text: &str) -> (Vec<Glyph>, f64) {
    let margin = (Self::REACH + 2) as f64 / Self::EM as f64;
    let mut width = 0.;
    let glyphs = text
      .chars()
      .map(|c| {
        let glyph = Glyph { left: width - margin, cell: Self::cell(c) };
        width += self.advance(c);
        glyph
      })
      .collect();
    (glyphs, width)
  }
}

/// How far (px) each pixel of a square picture `size` wide is from the outline of
/// what's `covered` (`0..=1` each), negative inside.
fn distances(covered: &[f64], size: usize) -> Vec<f64> {
  // Squared distances to the nearest pixel in and out. One partly covered is
  // itself on the outline, that much to one side of its middle.
  let far = 1e9;
  let mut outside: Vec<f64> = covered.iter().map(|&a| if a <= 0. { far } else { (0.5 - a).max(0.).powi(2) }).collect();
  let mut inside: Vec<f64> = covered.iter().map(|&a| if a >= 1. { far } else { (a - 0.5).max(0.).powi(2) }).collect();
  for grid in [&mut outside, &mut inside] {
    for i in 0..size {
      nearest(grid, i, size, size);
    }
    for i in 0..size {
      nearest(grid, i * size, 1, size);
    }
  }
  outside.iter().zip(&inside).map(|(out, within)| out.sqrt() - within.sqrt()).collect()
}

/// Along the `size` values of `grid` from `start`, `stride` apart, replaces each
/// with the least of all of them, each plus its squared distance from it: the
/// lower envelope of parabolas (Felzenszwalb and Huttenlocher).
fn nearest(grid: &mut [f64], start: usize, stride: usize, size: usize) {
  let values: Vec<f64> = (0..size).map(|i| grid[start + i * stride]).collect();
  // The parabolas of the envelope, and from where each is the lowest.
  let mut lowest: Vec<(usize, f64)> = vec![(0, f64::NEG_INFINITY)];
  for (i, value) in values.iter().enumerate().skip(1) {
    loop {
      let (j, from) = lowest[lowest.len() - 1];
      let (p, q) = (j as f64, i as f64);
      let meet = (value + q * q - values[j] - p * p) / (2. * (q - p));
      if meet > from {
        lowest.push((i, meet));
        break;
      }
      lowest.pop();
    }
  }
  let mut k = 0;
  for i in 0..size {
    while lowest.get(k + 1).is_some_and(|&(_, from)| from < i as f64) {
      k += 1;
    }
    let j = lowest[k].0;
    grid[start + i * stride] = values[j] + (i as f64 - j as f64).powi(2);
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn distances_are_those_to_the_outline() {
    // A disc of 8 px, its edge pixels partly covered.
    let size = 40;
    let from_edge = |i: usize| {
      let (x, y) = ((i % size) as f64 - 19.5, (i / size) as f64 - 19.5);
      x.hypot(y) - 8.
    };
    let covered: Vec<f64> = (0..size * size).map(|i| (0.5 - from_edge(i)).clamp(0., 1.)).collect();
    for (i, distance) in distances(&covered, size).into_iter().enumerate() {
      assert!((distance - from_edge(i)).abs() < 0.6, "pixel {i}: {distance} for {}", from_edge(i));
    }
  }

  #[test]
  fn every_character_has_its_own_cell() {
    let cells: Vec<[f32; 4]> = (' '..='~').map(Font::cell).collect();
    for (i, cell) in cells.iter().enumerate() {
      assert!(cell[0] + cell[2] <= 1.0001 && cell[1] + cell[3] <= 1.0001, "{cell:?}");
      assert!(!cells[..i].contains(cell));
    }
    assert_eq!(Font::cell('é'), Font::cell('?'));
  }
}
