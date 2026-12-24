//! Scene graph, node hierarchy, detached [`Group`] builders and Rapier physics.
//!
//! Nodes are keyed by unique string ids. Each node may have a local
//! transform, a [`Mesh`], a [`Light`], a rigid body and a collider. Content is added via
//! [`Group`]s; see [`Scene::add_group`].
//!
//! # Precision
//! Positions here, and in the physics, are 64-bit: the planet is ~127 km
//! across (63.7 km radius), where 32-bit floats degrade to ~4–8 mm. The
//! renderer turns them into 32-bit positions relative to the camera, which
//! stay small and exact.

mod group;

pub use group::Group;

use std::collections::HashMap;

use crate::lights::Light;
use crate::renderer::{blend_rotations, Mesh};
use crate::world::Planet;
use nalgebra::{vector, Isometry3, Point3, Similarity3, Vector3};
use rapier3d::{
  dynamics::RigidBodyHandle,
  geometry::{Group as CollisionGroup, InteractionGroups, Ball, BroadPhaseMultiSap, Collider, Shape, SharedShape},
  parry::query::ShapeCastOptions,
  prelude::{
    CCDSolver, ColliderHandle, ColliderSet, ImpulseJointSet, IntegrationParameters, IslandManager,
    MultibodyJointSet, NarrowPhase, PhysicsPipeline, QueryFilter, QueryPipeline, Ray, RigidBody,
    RigidBodySet,
  },
};
use wasm_bindgen::JsValue;

/// A transform the scene takes: 32-bit ones (most local transforms, which are
/// small) are widened to the scene's 64 bits.
pub trait Pose {
  /// The same transform in 64 bits.
  fn to_f64(self) -> Similarity3<f64>;
}

impl Pose for Similarity3<f32> {
  fn to_f64(self) -> Similarity3<f64> {
    self.cast()
  }
}

impl Pose for Similarity3<f64> {
  fn to_f64(self) -> Similarity3<f64> {
    self
  }
}

/// Parent/child links of a scene node. Data lives in [`Scene`]'s side tables.
pub struct SceneNode {
  /// Unique node id.
  pub id: String,
  /// Parent id; `None` for roots.
  pub parent: Option<String>,
  /// Child ids, in insertion order.
  pub children: Vec<String>,
}

/// The scene graph plus the Rapier physics world driving its bodies.
///
/// Per-node data is stored in id-keyed tables; every node has an entry in
/// `nodes` and `transforms`.
pub struct Scene {
  /// Hierarchy of all nodes.
  nodes: HashMap<String, SceneNode>,
  /// Local transforms, relative to the parent node.
  transforms: HashMap<String, Similarity3<f64>>,
  /// Renderable meshes, drawn at the node's world transform.
  meshes: HashMap<String, Mesh>,
  /// Light sources, placed by the node's world transform.
  lights: HashMap<String, Light>,
  /// Rigid body of each physics-driven node.
  r_handles: HashMap<String, RigidBodyHandle>,
  /// Collider of each node that has one.
  c_handles: HashMap<String, ColliderHandle>,
  /// Pose relative to its node of each collider without a rigid body (static
  /// colliders live in world space; see [`Scene::sync_static_colliders`]).
  collider_local: HashMap<String, Isometry3<f64>>,
  /// Rapier: all rigid bodies.
  rigid_body_set: RigidBodySet,
  /// Rapier: all colliders.
  collider_set: ColliderSet,
  /// Rapier: timestep and solver settings.
  integration_parameters: IntegrationParameters,
  /// Rapier: runs a simulation step.
  physics_pipeline: PhysicsPipeline,
  /// Rapier: tracks active/sleeping body islands.
  island_manager: IslandManager,
  /// Rapier: coarse collision detection.
  broad_phase: BroadPhaseMultiSap,
  /// Rapier: exact contact generation.
  narrow_phase: NarrowPhase,
  /// Rapier: impulse-based joints.
  impulse_joint_set: ImpulseJointSet,
  /// Rapier: reduced-coordinate joints.
  multibody_joint_set: MultibodyJointSet,
  /// Rapier: continuous collision detection.
  ccd_solver: CCDSolver,
  /// Rapier: spatial queries (raycasts).
  query_pipeline: QueryPipeline,
  /// Colliders were added or removed since [`Self::query_pipeline`] was built.
  queries_stale: bool,
  /// Each body's pose at the end of the last two physics steps, older first,
  /// for drawing between them; see [`Scene::sync_transforms_between`].
  step_poses: HashMap<RigidBodyHandle, (Isometry3<f64>, Isometry3<f64>)>,
}

impl Default for Scene {
  fn default() -> Self {
    Self::new()
  }
}

impl Scene {
  /// Creates an empty scene and physics world.
  pub fn new() -> Self {
    Self {
      nodes: HashMap::new(),
      transforms: HashMap::new(),
      meshes: HashMap::new(),
      lights: HashMap::new(),
      r_handles: HashMap::new(),
      c_handles: HashMap::new(),
      collider_local: HashMap::new(),
      rigid_body_set: RigidBodySet::new(),
      collider_set: ColliderSet::new(),
      integration_parameters: IntegrationParameters::default(),
      physics_pipeline: PhysicsPipeline::new(),
      island_manager: IslandManager::new(),
      broad_phase: BroadPhaseMultiSap::new(),
      narrow_phase: NarrowPhase::new(),
      impulse_joint_set: ImpulseJointSet::new(),
      multibody_joint_set: MultibodyJointSet::new(),
      ccd_solver: CCDSolver::new(),
      query_pipeline: QueryPipeline::new(),
      queries_stale: false,
      step_poses: HashMap::new(),
    }
  }

  /// Adds a group (and all its children) as a root of the scene.
  ///
  /// # Errors
  /// If any node id in the group already exists.
  pub fn add_group(&mut self, group: Group) -> Result<(), JsValue> {
    self.insert_group(group, None, Similarity3::identity())
  }

  /// Adds a group (and all its children) under an existing node.
  ///
  /// # Errors
  /// If `parent` doesn't exist or any node id in the group already exists.
  pub fn add_group_to(&mut self, parent: &str, group: Group) -> Result<(), JsValue> {
    if !self.nodes.contains_key(parent) {
      return Err(JsValue::from_str(&format!(
        "Scene::add_group_to: parent node '{parent}' does not exist"
      )));
    }
    let parent_world = self.world_transform(parent).unwrap_or_else(Similarity3::identity);
    self.insert_group(group, Some(parent), parent_world)
  }

  /// Recursively inserts `group` under `parent`, registering its mesh,
  /// light, body and collider. `parent_world` is the parent's world transform, used to
  /// convert world-space bodies/colliders to and from local space.
  fn insert_group(
    &mut self,
    group: Group,
    parent: Option<&str>,
    parent_world: Similarity3<f64>,
  ) -> Result<(), JsValue> {
    let Group {
      name,
      transform,
      mesh,
      body,
      collider,
      light,
      children,
    } = group;

    if self.nodes.contains_key(&name) {
      return Err(JsValue::from_str(&format!(
        "Scene: node '{name}' already exists"
      )));
    }

    let mut local = transform;
    let mut world = parent_world * local;

    let r_handle = body.map(|body| {
      let handle = self.rigid_body_set.insert(body);
      // Bodies live in world space: derive the local transform from them.
      world = Similarity3::from_isometry(*self.rigid_body_set[handle].position(), world.scaling());
      local = parent_world.inverse() * world;
      handle
    });

    let c_handle = collider.map(|mut collider| match r_handle {
      Some(r_handle) => {
        self
          .collider_set
          .insert_with_parent(collider, r_handle, &mut self.rigid_body_set)
      }
      None => {
        self.collider_local.insert(name.clone(), *collider.position());
        collider.set_position(world.isometry * collider.position());
        self.collider_set.insert(collider)
      }
    });

    self.nodes.insert(
      name.clone(),
      SceneNode {
        id: name.clone(),
        parent: parent.map(str::to_owned),
        children: Vec::new(),
      },
    );
    if let Some(parent) = parent.and_then(|p| self.nodes.get_mut(p)) {
      parent.children.push(name.clone());
    }
    self.transforms.insert(name.clone(), local);
    if let Some(mesh) = mesh {
      self.meshes.insert(name.clone(), mesh);
    }
    if let Some(light) = light {
      self.lights.insert(name.clone(), light);
    }
    if let Some(handle) = r_handle {
      self.r_handles.insert(name.clone(), handle);
    }
    if let Some(handle) = c_handle {
      self.queries_stale = true;
      self.c_handles.insert(name.clone(), handle);
    }

    for child in children {
      self.insert_group(child, Some(&name), world)?;
    }
    Ok(())
  }

  /// Removes node `id` and its entire subtree from the scene (including meshes,
  /// lights, rigid bodies and colliders) and returns it as a detached [`Group`]
  /// that can be re-inserted later with [`Scene::add_group`].
  pub fn take_group(&mut self, id: &str) -> Option<Group> {
    let parent = self.nodes.get(id)?.parent.clone();
    if let Some(parent_id) = parent {
      if let Some(parent_node) = self.nodes.get_mut(&parent_id) {
        parent_node.children.retain(|c| c != id);
      }
    }
    let group = self.take_node_recursive(id)?;
    Some(group)
  }

  /// Rebuilds the raycast tree if colliders came or went since the last
  /// physics step. It covers every collider, so call this once after a batch
  /// of changes. Until then raycasts miss new colliders and skip removed ones.
  pub fn refresh_queries(&mut self) {
    if self.queries_stale {
      self.rebuild_queries();
    }
  }

  /// Brings the raycast tree up to date after a physics step: rebuilt whole.
  /// Moving just the few colliders on bodies within it (rapier's incremental
  /// update) leaves it a little worse balanced each step, until a ray costs
  /// a hundred times what it should and the shuttle's feelers take tens of
  /// milliseconds a frame. Rebuilding it costs well under a millisecond.
  fn update_queries(&mut self) {
    self.rebuild_queries();
  }

  /// Rebuilds the Rapier query pipeline from all current colliders and clears
  /// [`Self::queries_stale`].
  fn rebuild_queries(&mut self) {
    self.query_pipeline.update(&self.collider_set);
    self.queries_stale = false;
  }

  /// Recursively extracts node `id` and its children into a [`Group`].
  fn take_node_recursive(&mut self, id: &str) -> Option<Group> {
    let node = self.nodes.remove(id)?;
    let transform = self.transforms.remove(id).unwrap_or_else(Similarity3::identity);
    let mesh = self.meshes.remove(id);
    let light = self.lights.remove(id);
    let mut collider = self.c_handles.remove(id).and_then(|h| {
      self.queries_stale = true;
      self
        .collider_set
        .remove(h, &mut self.island_manager, &mut self.rigid_body_set, false)
    });
    // A static collider goes back to its node-relative pose, so re-inserting
    // the group places it under the parent's transform at that time.
    if let (Some(local), Some(collider)) = (self.collider_local.remove(id), collider.as_mut()) {
      collider.set_position(local);
    }
    let body = self.r_handles.remove(id).and_then(|h| {
      self.rigid_body_set.remove(
        h,
        &mut self.island_manager,
        &mut self.collider_set,
        &mut self.impulse_joint_set,
        &mut self.multibody_joint_set,
        false,
      )
    });
    let children = node
      .children
      .into_iter()
      .filter_map(|child_id| self.take_node_recursive(&child_id))
      .collect();
    Some(Group {
      name: node.id,
      transform,
      mesh,
      body,
      collider,
      light,
      children,
    })
  }

  /// All meshes paired with their world transforms, for rendering.
  pub fn meshes(&self) -> Vec<(&Mesh, Similarity3<f64>)> {
    Self::collect(&self.meshes, self.world_transforms())
  }

  /// All lights paired with their world transforms, for rendering.
  pub fn lights(&self) -> Vec<(&Light, Similarity3<f64>)> {
    Self::collect(&self.lights, self.world_transforms())
  }

  /// Pairs each entry of `table` with its node's world transform.
  fn collect<'a, T>(
    table: &'a HashMap<String, T>,
    world: HashMap<&str, Similarity3<f64>>,
  ) -> Vec<(&'a T, Similarity3<f64>)> {
    table
      .iter()
      .filter_map(|(id, item)| Some((item, *world.get(id.as_str())?)))
      .collect()
  }

  /// World transform of every node, computed in one top-down pass.
  fn world_transforms(&self) -> HashMap<&str, Similarity3<f64>> {
    let mut out = HashMap::with_capacity(self.nodes.len());
    let mut stack: Vec<(&str, Similarity3<f64>)> = self
      .nodes
      .values()
      .filter(|n| n.parent.is_none())
      .map(|n| (n.id.as_str(), Similarity3::identity()))
      .collect();
    while let Some((id, parent_world)) = stack.pop() {
      let local = self
        .transforms
        .get(id)
        .copied()
        .unwrap_or_else(Similarity3::identity);
      let world = parent_world * local;
      out.insert(id, world);
      if let Some(node) = self.nodes.get(id) {
        stack.extend(node.children.iter().map(|c| (c.as_str(), world)));
      }
    }
    out
  }

  /// Number of ancestors of `id` (roots are 0).
  fn depth(&self, id: &str) -> usize {
    let mut depth = 0;
    let mut current = self.nodes.get(id).and_then(|n| n.parent.as_deref());
    while let Some(parent) = current {
      depth += 1;
      current = self.nodes.get(parent).and_then(|n| n.parent.as_deref());
    }
    depth
  }

  /// Every collider's shape, where it's drawn (following its node between
  /// physics steps, as the meshes do), and whether it's on a rigid body.
  pub fn colliders(&self) -> Vec<(SharedShape, Isometry3<f64>, bool)> {
    self
      .c_handles
      .iter()
      .filter_map(|(id, handle)| {
        let collider = self.collider_set.get(*handle)?;
        let on_body = collider.position_wrt_parent();
        let local = on_body.or_else(|| self.collider_local.get(id))?;
        Some((collider.shared_shape().clone(), self.world_transform(id)?.isometry * local, on_body.is_some()))
      })
      .collect()
  }

  /// Copies rigid body positions back into node transforms and clears step
  /// interpolation history, e.g. after placing a body by hand.
  pub fn sync_transforms(&mut self) {
    self.step_poses.clear();
    self.sync_transforms_between(1.);
  }

  /// Copies rigid body poses into node transforms, `alpha` of the way from
  /// the previous physics step (0) to the latest (1). Physics runs at a fixed
  /// rate and frames don't: drawing the latest step as it is would show some
  /// steps for two frames and skip others, which looks like stuttering.
  /// Parents are processed before children so nested bodies stay correct.
  pub fn sync_transforms_between(&mut self, alpha: f32) {
    let alpha = alpha as f64;
    let mut ids: Vec<String> = self.r_handles.keys().cloned().collect();
    ids.sort_by_key(|id| self.depth(id));

    for id in ids {
      let Some(&handle) = self.r_handles.get(&id) else {
        continue;
      };
      let Some(body) = self.rigid_body_set.get(handle) else {
        continue;
      };
      let pose = match self.step_poses.get(&handle) {
        Some((previous, _)) if alpha < 1. => Isometry3::from_parts(
          previous.translation.vector.lerp(body.translation(), alpha).into(),
          blend_rotations(&previous.rotation, body.rotation(), alpha),
        ),
        _ => *body.position(),
      };
      let parent_world = self
        .nodes
        .get(&id)
        .and_then(|n| n.parent.as_deref())
        .and_then(|p| self.world_transform(p))
        .unwrap_or_else(Similarity3::identity);
      let local_scale = self.transforms.get(&id).map(|t| t.scaling()).unwrap_or(1.);
      let world =
        Similarity3::from_isometry(pose, parent_world.scaling() * local_scale);
      self.transforms.insert(id, parent_world.inverse() * world);
    }
  }

  /// Advances the physics simulation by one step (zero gravity).
  /// Call [`Scene::sync_transforms`] or [`Scene::sync_transforms_between`]
  /// afterwards to update the scene graph.
  pub fn physics(&mut self) {
    self.physics_pipeline.step(
      &vector![0., 0., 0.],
      &self.integration_parameters,
      &mut self.island_manager,
      &mut self.broad_phase,
      &mut self.narrow_phase,
      &mut self.rigid_body_set,
      &mut self.collider_set,
      &mut self.impulse_joint_set,
      &mut self.multibody_joint_set,
      &mut self.ccd_solver,
      None,
      &(),
      &(),
    );
    let last = std::mem::take(&mut self.step_poses);
    for (handle, body) in self.rigid_body_set.iter() {
      let now = *body.position();
      let previous = last.get(&handle).map_or(now, |(_, pose)| *pose);
      self.step_poses.insert(handle, (previous, now));
    }
    self.update_queries();
  }

  /// Sets node `key`'s transform relative to its parent (meshes follow at the
  /// next render; static colliders below it follow at
  /// [`Scene::sync_static_colliders`]). Returns `false` if there is no such node.
  pub fn set_local_transform(&mut self, key: &str, transform: impl Pose) -> bool {
    match self.transforms.get_mut(key) {
      Some(t) => {
        *t = transform.to_f64();
        true
      }
      None => false,
    }
  }

  /// Moves every static collider (one without a rigid body) to its node's
  /// current world transform, e.g. after [`Scene::set_local_transform`] moved
  /// an ancestor.
  pub fn sync_static_colliders(&mut self) {
    let poses: Vec<(ColliderHandle, Isometry3<f64>)> = self
      .collider_local
      .iter()
      .filter_map(|(id, local)| {
        let handle = *self.c_handles.get(id)?;
        Some((handle, self.world_transform(id)?.isometry * local))
      })
      .collect();
    for (handle, pose) in poses {
      if let Some(collider) = self.collider_set.get_mut(handle) {
        collider.set_position(pose);
      }
    }
    self.rebuild_queries();
  }

  /// Moves the static collider of node `key` alone, as
  /// [`Self::sync_static_colliders`] does all of them. Raycasts find it there
  /// after the next physics step.
  pub fn sync_static_collider(&mut self, key: &str) {
    let pose = self.collider_local.get(key).zip(self.world_transform(key)).map(|(local, world)| world.isometry * local);
    let collider = self.c_handles.get(key).and_then(|handle| self.collider_set.get_mut(*handle));
    if let (Some(pose), Some(collider)) = (pose, collider) {
      collider.set_position(pose);
      self.queries_stale = true;
    }
  }

  /// Whether node `key` exists.
  pub fn contains(&self, key: &str) -> bool {
    self.nodes.contains_key(key)
  }

  /// Transform of a node relative to its parent.
  pub fn local_transform(&self, key: &str) -> Option<Similarity3<f64>> {
    self.transforms.get(key).copied()
  }

  /// Transform of a node in world space.
  pub fn world_transform(&self, key: &str) -> Option<Similarity3<f64>> {
    let mut world = self.local_transform(key)?;
    let mut current = self.nodes.get(key)?.parent.as_deref();
    while let Some(parent) = current {
      world = self.local_transform(parent)? * world;
      current = self.nodes.get(parent)?.parent.as_deref();
    }
    Some(world)
  }

  /// Switches the lamp of node `key` on or off, if it has one.
  pub fn switch_lamp(&mut self, key: &str, on: bool) {
    if let Some(Light::Lamp(lamp)) = self.lights.get_mut(key) {
      lamp.lit = on;
    }
  }

  /// Mutable light of node `key`, e.g. to change its strength.
  pub fn light_mut(&mut self, key: &str) -> Option<&mut Light> {
    self.lights.get_mut(key)
  }

  /// Mutable mesh of node `key`, e.g. to change its color.
  pub fn get_mesh_mut(&mut self, key: &str) -> Option<&mut Mesh> {
    self.meshes.get_mut(key)
  }

  /// Rigid body attached to node `key`, if any.
  pub fn get_body(&self, key: &str) -> Option<&RigidBody> {
    let handle = self.r_handles.get(key)?;
    self.rigid_body_set.get(*handle)
  }

  /// Mutable rigid body attached to node `key`, e.g. to apply impulses.
  pub fn get_body_mut(&mut self, key: &str) -> Option<&mut RigidBody> {
    let handle = self.r_handles.get(key)?;
    self.rigid_body_set.get_mut(*handle)
  }

  /// Node `key`'s collider: its shape, and where it is.
  pub fn shape_of(&self, key: &str) -> Option<(&dyn Shape, &Isometry3<f64>)> {
    let collider = self.collider_set.get(*self.c_handles.get(key)?)?;
    Some((collider.shape(), collider.position()))
  }

  /// Whether node `key`'s collider currently has an active contact with any
  /// other collider (used for ground detection).
  pub fn has_contact(&self, key: &str) -> bool {
    let Some(&handle) = self.c_handles.get(key) else {
      return false;
    };
    self
      .narrow_phase
      .contact_pairs_with(handle)
      .any(|pair| pair.has_any_active_contact)
  }

  /// Unit normals of the surfaces touching node `key`'s collider, pointing at it.
  pub fn contact_normals(&self, key: &str) -> Vec<Vector3<f64>> {
    let Some(&handle) = self.c_handles.get(key) else {
      return Vec::new();
    };
    self
      .narrow_phase
      .contact_pairs_with(handle)
      .flat_map(|pair| {
        let sign = if pair.collider1 == handle { -1. } else { 1. };
        pair
          .manifolds
          .iter()
          .filter(|m| !m.data.solver_contacts.is_empty())
          .map(move |m| m.data.normal * sign)
      })
      .collect()
  }

  /// Casts a ray from `origin` along unit `direction` up to `max_distance` (m),
  /// ignoring `exclude_node`'s collider. Returns the hit distance (m) along
  /// `direction`, if any.
  pub fn cast_ray(
    &self,
    origin: Point3<f64>,
    direction: Vector3<f64>,
    max_distance: f64,
    exclude_node: Option<&str>,
  ) -> Option<f64> {
    let filter = match exclude_node.and_then(|id| self.c_handles.get(id).copied()) {
      Some(handle) => QueryFilter::default().exclude_collider(handle),
      None => QueryFilter::default(),
    };
    let ray = Ray::new(origin, direction);
    self
      .query_pipeline
      .cast_ray(
        &self.rigid_body_set,
        &self.collider_set,
        &ray,
        max_distance,
        true,
        filter,
      )
      .map(|(_, toi)| toi)
  }

  /// The surface hit by a ray from `origin` along unit `direction` within
  /// `max_distance` (m), ignoring `exclude_node`'s collider: its distance (m)
  /// and its unit normal, turned to face the ray.
  pub fn cast_ray_to_surface(
    &self,
    origin: Point3<f64>,
    direction: Vector3<f64>,
    max_distance: f64,
    exclude_node: Option<&str>,
  ) -> Option<(f64, Vector3<f64>)> {
    let filter = match exclude_node.and_then(|id| self.c_handles.get(id).copied()) {
      Some(handle) => QueryFilter::default().exclude_collider(handle),
      None => QueryFilter::default(),
    };
    self.cast_ray_filtered(origin, direction, max_distance, filter)
  }

  /// As [`Self::cast_ray_to_surface`], but only the terrain or anything else that
  /// can't move and counts as ground: not a roof overhead.
  pub fn cast_ray_to_fixed(
    &self,
    origin: Point3<f64>,
    direction: Vector3<f64>,
    max_distance: f64,
  ) -> Option<(f64, Vector3<f64>)> {
    let ground = InteractionGroups::new(CollisionGroup::ALL, Planet::COLLISION_GROUP);
    self.cast_ray_filtered(origin, direction, max_distance, QueryFilter::only_fixed().groups(ground))
  }

  /// The surface hit by a ray, of the colliders that pass `filter`.
  fn cast_ray_filtered(
    &self,
    origin: Point3<f64>,
    direction: Vector3<f64>,
    max_distance: f64,
    filter: QueryFilter,
  ) -> Option<(f64, Vector3<f64>)> {
    let (_, hit) = self.query_pipeline.cast_ray_and_get_normal(
      &self.rigid_body_set,
      &self.collider_set,
      &Ray::new(origin, direction),
      max_distance,
      true,
      filter,
    )?;
    let normal = hit.normal.try_normalize(1e-6)?;
    let facing = if normal.dot(&direction) > 0. { -normal } else { normal };
    Some((hit.time_of_impact, facing))
  }

  /// Sweeps a sphere of `radius` (m) from `origin` along unit `direction` up
  /// to `max_distance` (m), ignoring the colliders of `exclude_nodes`. Returns the hit
  /// distance (m) along `direction`, if any.
  pub fn cast_sphere(
    &self,
    origin: Point3<f64>,
    direction: Vector3<f64>,
    radius: f64,
    max_distance: f64,
    exclude_nodes: &[&str],
  ) -> Option<f64> {
    let excluded: Vec<ColliderHandle> = exclude_nodes.iter().filter_map(|&id| self.c_handles.get(id).copied()).collect();
    let counts = |handle: ColliderHandle, _: &Collider| !excluded.contains(&handle);
    self.cast_sphere_filtered(origin, direction, radius, max_distance, QueryFilter::default().predicate(&counts))
  }

  /// As [`Self::cast_sphere`], but only buildings are in its way: what's fixed, but
  /// isn't ground.
  pub fn cast_sphere_to_walls(&self, origin: Point3<f64>, direction: Vector3<f64>, radius: f64, max_distance: f64) -> Option<f64> {
    let walls = InteractionGroups::new(CollisionGroup::ALL, !Planet::COLLISION_GROUP);
    self.cast_sphere_filtered(origin, direction, radius, max_distance, QueryFilter::only_fixed().groups(walls))
  }

  fn cast_sphere_filtered(&self, origin: Point3<f64>, direction: Vector3<f64>, radius: f64, max_distance: f64, filter: QueryFilter) -> Option<f64> {
    let shape = Ball::new(radius);
    let pos = Isometry3::translation(origin.x, origin.y, origin.z);
    self
      .query_pipeline
      .cast_shape(
        &self.rigid_body_set,
        &self.collider_set,
        &pos,
        &direction,
        &shape,
        ShapeCastOptions::with_max_time_of_impact(max_distance),
        filter,
      )
      .map(|(_, hit)| hit.time_of_impact)
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use rapier3d::prelude::{ColliderBuilder, RigidBodyBuilder};

  #[test]
  fn raycasts_follow_moving_bodies_among_static_colliders() {
    let mut scene = Scene::new();
    let tile = |i: i32| Group::new(format!("tile{i}")).with_collider(ColliderBuilder::cuboid(0.5, 0.5, 0.5).translation(vector![i as f64, -0.5, 0.]).build());
    for i in -60..60 {
      scene.add_group(tile(i)).unwrap();
    }
    let body = RigidBodyBuilder::dynamic().translation(vector![-50., 1.5, 0.]).linvel(vector![20., 0., 0.]).build();
    scene.add_group(Group::new("a").with_body(body).with_collider(ColliderBuilder::ball(0.4).build())).unwrap();
    for step in 0..240 {
      if step == 100 {
        scene.take_group("tile7");
      }
      if step == 160 {
        scene.add_group(tile(7)).unwrap();
      }
      scene.physics();
      let x = scene.get_body("a").unwrap().translation().x;
      let down = |scene: &Scene, x: f64, skip| scene.cast_ray(Point3::new(x, 5., 0.), -Vector3::y(), 20., skip);
      let hit = down(&scene, x, None).expect("the ball");
      assert!((hit - 3.1).abs() < 1e-2, "step {step}: ball at {x}, hit {hit}");
      assert!((down(&scene, x, Some("a")).expect("the tile below") - 5.).abs() < 1e-3);
      let there = down(&scene, 7., Some("a")).is_some();
      assert_eq!(there, !(100..160).contains(&step), "step {step}");
    }
  }

  #[test]
  fn drawing_between_steps_moves_evenly() {
    let mut scene = Scene::new();
    let body = RigidBodyBuilder::dynamic().linvel(vector![6., 0., 0.]).additional_mass(1.).build();
    scene.add_group(Group::new("a").with_body(body)).unwrap();
    let x = |scene: &Scene| scene.world_transform("a").unwrap().isometry.translation.x;
    scene.physics();
    scene.physics();
    let drawn: Vec<f64> = [0., 0.25, 0.5, 1.]
      .into_iter()
      .map(|alpha| {
        scene.sync_transforms_between(alpha);
        x(&scene)
      })
      .collect();
    for (got, want) in drawn.iter().zip([0.1, 0.125, 0.15, 0.2]) {
      assert!((got - want).abs() < 1e-4, "{drawn:?}");
    }
    // A body placed by hand is drawn there, not slid to it.
    scene.get_body_mut("a").unwrap().set_translation(vector![50., 0., 0.], true);
    scene.sync_transforms();
    scene.sync_transforms_between(0.3);
    assert_eq!(x(&scene), 50.);
  }
}
