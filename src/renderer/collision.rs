//! The collision view, a debug overlay of the physics shapes: see
//! [`CollisionView`] and `collision.wgsl`.

use std::collections::{HashMap, HashSet};

use nalgebra::Point3;
use rapier3d::geometry::{Shape, SharedShape, TypedShape};
use wasm_bindgen::JsValue;
use web_sys::{
  gpu_buffer_usage, GpuBindGroup, GpuBindGroupDescriptor, GpuBindGroupEntry, GpuBlendComponent, GpuBlendFactor,
  GpuBlendOperation, GpuBlendState, GpuBuffer, GpuBufferBinding, GpuBufferDescriptor, GpuColorTargetState,
  GpuCompareFunction, GpuDepthStencilState, GpuDevice, GpuFragmentState, GpuPrimitiveState, GpuPrimitiveTopology,
  GpuRenderPassEncoder, GpuRenderPipeline, GpuRenderPipelineDescriptor, GpuShaderModuleDescriptor, GpuTextureFormat,
  GpuVertexAttribute, GpuVertexBufferLayout, GpuVertexFormat, GpuVertexState,
};

use super::{as_bytes, EyeView, DEPTH_FORMAT};
use crate::scene::Scene;
use crate::utils::iter_to_array;

/// Most shapes drawn at once; bodies go first. Terrain has shapes only within
/// 300 m of the player and the shuttle, a few hundred at most.
const MAX_SHAPES: usize = 2048;
/// Floats per shape (`Shape` in `collision.wgsl`: `mat4` and RGBA color).
const SHAPE_FLOATS: usize = 20;
/// Lines round a full circle of a capsule, ball or the like.
const ROUND: u32 = 24;
/// Color (linear RGB) of what moves: the player and the shuttle.
const BODY: [f32; 3] = [1., 0.35, 0.02];
/// Color (linear RGB) of what doesn't: the terrain.
const FIXED: [f32; 3] = [0.05, 1., 0.2];
/// Color (linear RGB) of what holds a body up without being a collider.
const SUPPORT: [f32; 3] = [0.05, 0.6, 1.];

/// One shape's edges on the GPU.
struct Edges {
  /// Keeps the shape alive, so its address (the key it's cached by) stays its
  /// own.
  _shape: SharedShape,
  buffer: GpuBuffer,
  /// Line ends in `buffer`.
  count: u32,
}

/// A shape to draw this frame: its key in [`CollisionView::edges`], and
/// whether it moves.
type Shown = (*const (), bool);

/// Something drawn along with the colliders: its shape, and where it is.
pub type Support = (SharedShape, nalgebra::Isometry3<f64>);

/// Draws the edges of every collider in the scene: the very shapes the physics
/// uses, where it has them. Those of moving bodies also show faintly through
/// whatever hides them, since they mostly lie inside the model.
pub struct CollisionView {
  /// Lines in plain view.
  seen: GpuRenderPipeline,
  /// Lines behind something.
  behind: GpuRenderPipeline,
  /// Storage buffer of up to [`MAX_SHAPES`] placed shapes.
  shapes: GpuBuffer,
  /// Bind groups of `seen` and `behind`.
  groups: [GpuBindGroup; 2],
  /// Edges uploaded so far, by the address of their shape. Only those shown
  /// last are kept.
  edges: HashMap<*const (), Edges>,
  shown: Vec<Shown>,
}

impl CollisionView {
  /// `frame` is the frame uniform buffer (the leading view-projection).
  pub fn new(device: &GpuDevice, format: GpuTextureFormat, frame: &GpuBuffer, samples: u32) -> Self {
    let shapes = device.create_buffer(&GpuBufferDescriptor::new(
      (MAX_SHAPES * SHAPE_FLOATS * 4) as f64,
      gpu_buffer_usage::STORAGE | gpu_buffer_usage::COPY_DST,
    ));
    let seen = Self::pipeline(device, "fs_seen", GpuCompareFunction::GreaterEqual, format, samples);
    let behind = Self::pipeline(device, "fs_behind", GpuCompareFunction::Less, format, samples);
    let groups = [&seen, &behind].map(|pipeline| {
      device.create_bind_group(&GpuBindGroupDescriptor::new(
        &iter_to_array([
          JsValue::from(&GpuBindGroupEntry::new(0, &GpuBufferBinding::new(frame))),
          JsValue::from(&GpuBindGroupEntry::new(1, &GpuBufferBinding::new(&shapes))),
        ]),
        &pipeline.get_bind_group_layout(0),
      ))
    });
    Self { seen, behind, shapes, groups, edges: HashMap::new(), shown: Vec::new() }
  }

  /// A line pipeline for what passes `depth`: blended, depth not written.
  fn pipeline(device: &GpuDevice, entry: &str, depth: GpuCompareFunction, format: GpuTextureFormat, samples: u32) -> GpuRenderPipeline {
    let module = device.create_shader_module(&GpuShaderModuleDescriptor::new(concat!(include_str!("tone.wgsl"), include_str!("collision.wgsl"))));
    let mut vertex = GpuVertexState::new(&module);
    vertex.entry_point("vs_main").buffers(&iter_to_array([GpuVertexBufferLayout::new(
      12.,
      &iter_to_array([GpuVertexAttribute::new(GpuVertexFormat::Float32x3, 0., 0)]),
    )]));
    let mut color = GpuBlendComponent::new();
    color
      .src_factor(GpuBlendFactor::SrcAlpha)
      .dst_factor(GpuBlendFactor::OneMinusSrcAlpha)
      .operation(GpuBlendOperation::Add);
    let mut alpha = GpuBlendComponent::new();
    alpha.src_factor(GpuBlendFactor::One).dst_factor(GpuBlendFactor::OneMinusSrcAlpha).operation(GpuBlendOperation::Add);
    let mut target = GpuColorTargetState::new(format);
    target.blend(&GpuBlendState::new(&alpha, &color));
    let mut fragment = GpuFragmentState::new(&module, &iter_to_array([target]));
    fragment.entry_point(entry);
    let mut descriptor = GpuRenderPipelineDescriptor::new(&"auto".into(), &vertex);
    descriptor
      .label(&format!("Collision view pipeline ({entry})"))
      .fragment(&fragment)
      .multisample(web_sys::GpuMultisampleState::new().count(samples))
      .primitive(GpuPrimitiveState::new().topology(GpuPrimitiveTopology::LineList))
      .depth_stencil(GpuDepthStencilState::new(DEPTH_FORMAT).depth_compare(depth).depth_write_enabled(false));
    device.create_render_pipeline(&descriptor)
  }

  /// Places `scene`'s colliders and `support` (the player's legs, which aren't
  /// one) for `view`, uploading the edges of new ones.
  /// With no scene it draws nothing, and lets go of every buffer.
  pub fn prepare(&mut self, device: &GpuDevice, view: &EyeView, scene: Option<&Scene>, support: Option<Support>) {
    self.shown.clear();
    let mut colliders = scene.map(Scene::colliders).unwrap_or_default();
    colliders.sort_by_key(|(_, _, moves)| !moves);
    let colliders = colliders.into_iter().map(|(shape, pose, moves)| (shape, pose, moves, if moves { BODY } else { FIXED }));
    let support = scene.and(support).map(|(shape, pose)| (shape, pose, true, SUPPORT));
    let shapes: Vec<_> = support.into_iter().chain(colliders).collect();
    let queue = device.queue();
    let mut data = Vec::with_capacity(shapes.len() * SHAPE_FLOATS);
    for (shape, pose, moves, color) in shapes.into_iter().take(MAX_SHAPES) {
      let key = std::sync::Arc::as_ptr(&shape.0).cast::<()>();
      self.edges.entry(key).or_insert_with(|| {
        let ends = edges(&*shape.0);
        let buffer = device.create_buffer(&GpuBufferDescriptor::new(
          (ends.len() * 12).max(12) as f64,
          gpu_buffer_usage::VERTEX | gpu_buffer_usage::COPY_DST,
        ));
        if !ends.is_empty() {
          queue.write_buffer_with_u32_and_u8_array(&buffer, 0, as_bytes(ends.as_flattened()));
        }
        Edges { _shape: shape.clone(), buffer, count: ends.len() as u32 }
      });
      let model = view.pose(&nalgebra::Similarity3::from_isometry(pose, 1.));
      data.extend_from_slice(model.to_homogeneous().as_slice());
      data.extend(color);
      data.push(1.);
      self.shown.push((key, moves));
    }
    if !data.is_empty() {
      queue.write_buffer_with_u32_and_u8_array(&self.shapes, 0, as_bytes(&data));
    }
    let shown: HashSet<_> = self.shown.iter().map(|(key, _)| *key).collect();
    self.edges.retain(|key, edges| {
      let keep = shown.contains(key);
      if !keep {
        edges.buffer.destroy();
      }
      keep
    });
  }

  /// Draws what [`Self::prepare`] placed into `pass`.
  pub fn draw(&self, pass: &GpuRenderPassEncoder) {
    if self.shown.is_empty() {
      return;
    }
    for (pipeline, group, all) in [(&self.behind, &self.groups[1], false), (&self.seen, &self.groups[0], true)] {
      pass.set_pipeline(pipeline);
      pass.set_bind_group(0, Some(group));
      for (i, (key, moves)) in self.shown.iter().enumerate() {
        if let Some(edges) = self.edges.get(key).filter(|_| all || *moves) {
          pass.set_vertex_buffer(0, Some(&edges.buffer));
          pass.draw_with_instance_count_and_first_vertex_and_first_instance(edges.count, 1, 0, i as u32);
        }
      }
    }
  }
}

/// Both ends of each edge of `shape`, in its own space, each edge once. Empty
/// for kinds of shape the game doesn't use.
fn edges(shape: &dyn Shape) -> Vec<[f32; 3]> {
  let near = |p: &Point3<f64>| p.cast::<f32>().into();
  let lines = |(points, pairs): (Vec<Point3<f64>>, Vec<[u32; 2]>)| -> Vec<[f32; 3]> {
    pairs.iter().flatten().map(|&i| near(&points[i as usize])).collect()
  };
  match shape.as_typed_shape() {
    TypedShape::Ball(ball) => lines(ball.to_outline(ROUND)),
    TypedShape::Cuboid(cuboid) => lines(cuboid.to_outline()),
    TypedShape::Capsule(capsule) => lines(capsule.to_outline(ROUND)),
    TypedShape::TriMesh(mesh) => {
      let sides = mesh.indices().iter().flat_map(|&[a, b, c]| [[a, b], [b, c], [c, a]]);
      let once: HashSet<[u32; 2]> = sides.map(|[a, b]| [a.min(b), a.max(b)]).collect();
      lines((mesh.vertices().to_vec(), once.into_iter().collect()))
    }
    TypedShape::ConvexPolyhedron(hull) => {
      // By way of the faces: the list of edges still has those between
      // triangles that were merged into one face.
      let sides = hull.faces().iter().flat_map(|face| {
        let first = face.first_vertex_or_edge as usize;
        &hull.edges_adj_to_face()[first..first + face.num_vertices_or_edges as usize]
      });
      let once: HashSet<u32> = sides.copied().collect();
      let pairs = once.into_iter().map(|i| hull.edges()[i as usize].vertices).map(|v| [v.x, v.y]).collect();
      lines((hull.points().to_vec(), pairs))
    }
    TypedShape::Compound(parts) => {
      let place = |pose: &nalgebra::Isometry3<f64>, p: [f32; 3]| near(&(pose * Point3::from(p).cast()));
      parts.shapes().iter().flat_map(|(pose, part)| edges(&*part.0).into_iter().map(move |p| place(pose, p))).collect()
    }
    _ => Vec::new(),
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use nalgebra::{vector, Isometry3};

  #[test]
  fn each_edge_is_drawn_once() {
    let corners = [[0., 0., 0.], [1., 0., 0.], [1., 0., 1.], [0., 0., 1.]].map(Point3::from).to_vec();
    let square = SharedShape::trimesh(corners, vec![[0, 1, 2], [0, 2, 3]]);
    assert_eq!(edges(&*square.0).len(), 5 * 2, "four sides and the diagonal both triangles share");
    let cube: Vec<_> = (0..8).map(|i| Point3::new((i & 1) as f64, (i >> 1 & 1) as f64, (i >> 2) as f64)).collect();
    let hull = SharedShape::convex_hull(&cube).unwrap();
    assert_eq!(edges(&*hull.0).len(), 12 * 2, "a cube's sides have no diagonals");
  }

  #[test]
  fn the_outline_is_as_big_as_the_shape() {
    let capsule = SharedShape::capsule_y(0.5, 0.3);
    let high = |shape: &SharedShape| edges(&*shape.0).iter().fold(f32::MIN, |y, p| y.max(p[1]));
    assert!((high(&capsule) - 0.8).abs() < 1e-3, "{}", high(&capsule));
    let raised = SharedShape::compound(vec![(Isometry3::from(vector![0., 2., 0.]), SharedShape::cuboid(1., 1., 1.))]);
    assert!((high(&raised) - 3.).abs() < 1e-6, "parts are where the compound has them");
  }
}
