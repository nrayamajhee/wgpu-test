//! How detail is spread over the planet: one rule, scaled by height, for every
//! view from standing on the ground to looking at the whole globe.
//!
//! A patch splits while its edge is longer than what's allowed at its distance:
//!
//! ```text
//! allowed(d) = view / detail × max(1, d / (sharp_area × height)) ^ falloff
//! ```
//!
//! `view` is the height while close to the ground, levelling off toward the
//! planet's radius from far away, where the whole globe is in view and going
//! higher shows no more of it. However steep the falloff, patches never grow
//! faster than the distance, so neighbours stay a few levels apart at most.
//!
//! Nothing switches with height, so climbing or descending changes detail
//! gradually. Each focus point (camera, player, shuttle) applies the rule from
//! its own height, and a patch gets the finest detail any of them asks for.

use super::Planet;
use nalgebra::Vector3;
use serde::{Deserialize, Serialize};

/// The level of detail settings, shared by land and water, every world and
/// every view.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LodParams {
  /// Patches are at most `2 / detail` of the height across, straight below
  /// (smaller from far away, see the [module docs](self)).
  pub detail: f32,
  /// How far that detail reaches, in multiples of the height.
  pub sharp_area: f32,
  /// How fast triangles grow beyond: `distance ^ falloff`.
  pub falloff: f32,
  /// Deepest level, whatever the height, as if patches were
  /// [`Self::SAVED_SUBDIVISIONS`] deep (see [`Self::finest_triangle`]).
  pub finest: u8,
}

impl Default for LodParams {
  fn default() -> Self {
    Self { detail: 3.0, sharp_area: 2.0, falloff: 1.3, finest: 14 }
  }
}

impl LodParams {
  /// Valid range for [`Self::detail`].
  pub const DETAIL: (f32, f32) = (1.0, 5.0);
  /// Valid range for [`Self::sharp_area`] (multiples of height).
  pub const SHARP_AREA: (f32, f32) = (0.5, 3.0);
  /// Valid range for [`Self::falloff`]; lower values keep high detail too far
  /// out and explode the patch count.
  pub const FALLOFF: (f32, f32) = (1.0, 4.0);
  /// Valid range for [`Self::finest`] (quadtree depth).
  pub const FINEST: (u8, u8) = (9, 16);

  /// How finely patches were divided when these settings were first saved. What they
  /// come to in triangles is as it was, with patches divided further and so fewer.
  pub const SAVED_SUBDIVISIONS: usize = 4;

  /// These, for patches as they're divided now.
  fn for_patches(self) -> Self {
    let bigger = (Planet::LEAF_SUBDIVISIONS - Self::SAVED_SUBDIVISIONS) as u8;
    Self { detail: self.detail / (1u32 << bigger) as f32, finest: self.finest - bigger, ..self }
  }

  /// How often the planet's faces are divided into the smallest triangles, and how long
  /// (m) those are.
  pub fn finest_triangle(self) -> (usize, f32) {
    (self.finest as usize + Self::SAVED_SUBDIVISIONS, Planet::triangle_at(self.for_patches().finest))
  }

  /// Detail of the synchronous preloads, which build every patch inline.
  const PRELOAD_DETAIL: f32 = 1.0;

  /// Settings saved for the planet at [`Planet::LEGACY_RADIUS`], ten times
  /// smaller: two levels deeper. Three would bring the triangles back to
  /// the size they were, but a running player then crosses patches so often
  /// that the ground jolts as they're swapped (see the walking tests).
  pub fn from_legacy(self) -> Self {
    Self { finest: self.finest.saturating_add(2), ..self }
  }

  /// Clamps each setting to its valid range, replacing non-finite values with
  /// defaults (a stored config may be out of bounds).
  pub fn clamped(self) -> Self {
    let default = Self::default();
    let clamp = |v: f32, (min, max): (f32, f32), default: f32| if v.is_finite() { v.clamp(min, max) } else { default };
    Self {
      detail: clamp(self.detail, Self::DETAIL, default.detail),
      sharp_area: clamp(self.sharp_area, Self::SHARP_AREA, default.sharp_area),
      falloff: clamp(self.falloff, Self::FALLOFF, default.falloff),
      finest: self.finest.clamp(Self::FINEST.0, Self::FINEST.1),
    }
  }

  /// A cheaper version for preloads; the workers refine from there.
  pub(super) fn for_preload(self) -> Self {
    Self { detail: self.detail.min(Self::PRELOAD_DETAIL), ..self }
  }

  /// What a layer looks like from `height` m up, for a surface reaching
  /// `max_relief` m.
  #[cfg(test)]
  pub fn outlook(self, height: f32, max_relief: f32) -> LodOutlook {
    let lod = self.for_patches();
    let eye = LodEye::new(lod, Vector3::zeros(), height);
    let r = Planet::RADIUS + height.max(LodEye::MIN_HEIGHT);
    // The level of a patch whose centre is `angle` around the planet from here.
    let depth_at = |angle: f32| {
      let chord = (r * r + Planet::RADIUS.powi(2) - 2.0 * r * Planet::RADIUS * angle.cos()).max(0.0).sqrt();
      (0..lod.finest)
        .find(|&depth| angle > horizon_angle(r, max_relief, depth) || (chord - patch_radius(depth)).max(0.0) >= eye.split[depth as usize])
        .unwrap_or(lod.finest)
    };
    // Rings around the point below, spaced closer together near it.
    const RINGS: usize = 400;
    let ring = |i: usize| std::f32::consts::PI * (i as f32 / RINGS as f32).powi(4);
    let patches = (0..RINGS).map(|i| {
      let (from, to) = (ring(i), ring(i + 1));
      let area = std::f32::consts::TAU * Planet::RADIUS.powi(2) * 2.0 * ((from + to) / 2.0).sin() * ((to - from) / 2.0).sin();
      // An equilateral patch of edge e covers √3/4·e².
      area / (0.433 * Planet::edge_at(depth_at((from + to) / 2.0)).powi(2))
    });
    LodOutlook {
      nearest: Planet::triangle_at(depth_at(0.0)),
      horizon: Planet::triangle_at(depth_at((Planet::RADIUS / r).acos())),
      // Patches come in fours, so fewer reach each level than the rings
      // suggest: about three quarters, against the real tree.
      patches: (patches.sum::<f32>() * 0.77) as u32,
    }
  }
}

/// Summary of triangle sizes and patch count from [`LodParams::outlook`].
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LodOutlook {
  /// Triangle edge length (m) straight below the focus point.
  pub nearest: f32,
  /// Triangle edge length (m) at the geometric sea-level horizon.
  pub horizon: f32,
  /// Estimated number of visible leaf patches over the globe.
  pub patches: u32,
}

/// Radius of the circle around a patch at `depth`: an equilateral triangle's
/// corners are edge/√3 from its centre.
fn patch_radius(depth: u8) -> f32 {
  Planet::edge_at(depth) * 0.577
}

/// How far around the planet (rad) from a point `r` m from its centre a patch
/// at `depth` can still show. Ground can occlude down to the lowest possible
/// surface, and peaks up to the highest can rise into view past the horizon.
fn horizon_angle(r: f32, max_relief: f32, depth: u8) -> f32 {
  let (lowest, highest) = (Planet::RADIUS - max_relief, Planet::RADIUS + max_relief);
  (lowest / r).min(1.0).acos() + (lowest / highest).acos() + Planet::edge_at(depth) / Planet::RADIUS
}

/// Levels a rule has distances for.
const LEVELS: usize = LodParams::FINEST.1 as usize + 1;

/// [`LodParams`] applied from one focus point.
struct LodEye {
  /// Focus point in the unrotated planet frame (centred at [`Planet::CENTER`]).
  point: Vector3<f32>,
  /// Distance (m) within which a patch at each depth splits (`0`: never).
  split: [f32; LEVELS],
  /// Distance (m) beyond which a node's children at each depth merge (negative: always).
  merge: [f32; LEVELS],
}

impl LodEye {
  /// Lowest height (m) that counts: about eye level.
  const MIN_HEIGHT: f32 = 2.0;
  /// Distance hysteresis multiplier so patches merge farther out than they split,
  /// preventing frame-to-frame thrashing at the boundary.
  const MERGE_DISTANCE: f32 = 1.25;
  /// Excess-detail hysteresis multiplier required before children stay unmerged.
  const MERGE_HEIGHT: f32 = 1.2;
  /// Least width of each level's ring, in edges of its patches: neighbours
  /// then differ by two levels at most.
  const RING: f32 = 0.5;

  /// Precomputes split and merge thresholds per depth for a focus point `height` m
  /// above the surface.
  fn new(lod: LodParams, point: Vector3<f32>, height: f32) -> Self {
    let height = height.max(Self::MIN_HEIGHT);
    let view = height * Planet::RADIUS / (height + Planet::RADIUS);
    // A patch's edge over what's allowed below; its split distance follows.
    let excess = |depth: usize| Planet::edge_at(depth as u8) * lod.detail / view;
    let reach = |excess: f32| lod.sharp_area * height * excess.max(1.0).powf(1.0 / lod.falloff);
    let mut split: [f32; LEVELS] = std::array::from_fn(|depth| if excess(depth) > 1.0 { reach(excess(depth)) } else { 0.0 });
    let mut merge: [f32; LEVELS] = std::array::from_fn(|depth| {
      if excess(depth) * Self::MERGE_HEIGHT > 1.0 {
        reach(excess(depth)) * Self::MERGE_DISTANCE
      } else {
        -1.0
      }
    });
    // Each level gets a ring around the next finer one, so a steep falloff
    // can't put far apart levels side by side.
    for depth in (0..lod.finest as usize - 1).rev() {
      let ring = Planet::edge_at(depth as u8 + 1) * Self::RING;
      if split[depth + 1] > 0.0 {
        split[depth] = split[depth].max(split[depth + 1] + ring);
      }
      if merge[depth + 1] > 0.0 {
        merge[depth] = merge[depth].max(merge[depth + 1] + ring * Self::MERGE_DISTANCE);
      }
    }
    Self { point, split, merge }
  }

  /// Distance to the patch around `center`: `0` inside its bounding circle, so
  /// whatever stands on a patch refines it wherever on it that is. Infinite
  /// when the patch is more than `slack` (rad) behind the planet's horizon.
  fn distance(&self, center: Vector3<f32>, depth: u8, max_relief: f32, slack: f32) -> f32 {
    let planet_center = Vector3::from(Planet::CENTER);
    let rel = self.point - planet_center;
    let r = rel.norm();
    let angle = (center - planet_center).normalize().dot(&(rel / r)).clamp(-1.0, 1.0).acos();
    if angle > horizon_angle(r, max_relief, depth) + slack {
      return f32::INFINITY;
    }
    ((center - self.point).norm() - patch_radius(depth)).max(0.0)
  }
}

/// One frame's rule for one layer: which patches split and which merge.
pub(super) struct LodRule {
  /// Precomputed rules for each active focus point (camera, player, shuttle).
  eyes: Vec<LodEye>,
  /// Deepest allowed quadtree depth.
  finest: u8,
  /// Maximum surface deviation (m) from [`Planet::RADIUS`], for horizon culling.
  max_relief: f32,
}

impl LodRule {
  /// How much farther (rad) behind the horizon patches merge than split.
  const HORIZON_SLACK: f32 = 0.01;

  /// `eyes` are the focus points with their heights (m) above the surface.
  pub(super) fn new(lod: LodParams, max_relief: f32, eyes: impl Iterator<Item = (Vector3<f32>, f32)>) -> Self {
    let lod = lod.for_patches();
    Self {
      eyes: eyes.map(|(point, height)| LodEye::new(lod, point, height)).collect(),
      finest: lod.finest,
      max_relief,
    }
  }

  /// Whether a leaf at `depth` around `center` should split into 4 children.
  pub(super) fn should_split(&self, center: Vector3<f32>, depth: u8) -> bool {
    depth < self.finest
      && self.eyes.iter().any(|eye| {
        let within = eye.split[depth as usize];
        within > 0.0 && eye.distance(center, depth, self.max_relief, 0.0) < within
      })
  }

  /// Whether the children of a node at `depth` around `center` should merge.
  pub(super) fn should_merge(&self, center: Vector3<f32>, depth: u8) -> bool {
    depth >= self.finest
      || self.eyes.iter().all(|eye| {
        let beyond = eye.merge[depth as usize];
        beyond < 0.0 || eye.distance(center, depth, self.max_relief, Self::HORIZON_SLACK) > beyond
      })
  }
}
