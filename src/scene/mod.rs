//! Scene graph, node hierarchy, detached [`Group`] builders and Rapier physics.
//!
//! Nodes are keyed by unique string ids. Each node may have a local
//! transform, a [`Mesh`], a [`Light`], a rigid body and a collider. Content is added via
//! [`Group`]s; see [`Scene::add_group`].

mod group;

pub use group::Group;

use std::collections::HashMap;

use crate::lights::Light;
use crate::renderer::Mesh;
use nalgebra::{vector, Isometry3, Point3, Similarity3, Vector3};
use rapier3d::{
  dynamics::RigidBodyHandle,
  geometry::{Ball, BroadPhaseMultiSap},
  parry::query::ShapeCastOptions,
  prelude::{
    CCDSolver, ColliderHandle, ColliderSet, ImpulseJointSet, IntegrationParameters, IslandManager,
    MultibodyJointSet, NarrowPhase, PhysicsPipeline, QueryFilter, QueryPipeline, Ray, RigidBody,
    RigidBodySet,
  },
};
use wasm_bindgen::JsValue;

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
/// Per-node data is stored in id-keyed tables; only `transforms` is required.
pub struct Scene {
  /// Hierarchy of all nodes.
  nodes: HashMap<String, SceneNode>,
  /// Local transforms, relative to the parent node.
  transforms: HashMap<String, Similarity3<f32>>,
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
  collider_local: HashMap<String, Isometry3<f32>>,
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
    parent_world: Similarity3<f32>,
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
    self.query_pipeline.update(&self.collider_set);
    Some(group)
  }

  /// Recursively extracts node `id` and its children into a [`Group`].
  fn take_node_recursive(&mut self, id: &str) -> Option<Group> {
    let node = self.nodes.remove(id)?;
    let transform = self.transforms.remove(id).unwrap_or_else(Similarity3::identity);
    let mesh = self.meshes.remove(id);
    let light = self.lights.remove(id);
    let mut collider = self.c_handles.remove(id).and_then(|h| {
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
  pub fn meshes(&self) -> Vec<(&Mesh, Similarity3<f32>)> {
    Self::collect(&self.meshes, self.world_transforms())
  }

  /// All lights paired with their world transforms, for rendering.
  pub fn lights(&self) -> Vec<(&Light, Similarity3<f32>)> {
    Self::collect(&self.lights, self.world_transforms())
  }

  /// Pairs each entry of `table` with its node's world transform.
  fn collect<'a, T>(
    table: &'a HashMap<String, T>,
    world: HashMap<&str, Similarity3<f32>>,
  ) -> Vec<(&'a T, Similarity3<f32>)> {
    table
      .iter()
      .filter_map(|(id, item)| Some((item, *world.get(id.as_str())?)))
      .collect()
  }

  /// World transform of every node, computed in one top-down pass.
  fn world_transforms(&self) -> HashMap<&str, Similarity3<f32>> {
    let mut out = HashMap::with_capacity(self.nodes.len());
    let mut stack: Vec<(&str, Similarity3<f32>)> = self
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

  /// Copies rigid body positions back into node transforms.
  /// Parents are processed before children so nested bodies stay correct.
  pub fn sync_transforms(&mut self) {
    let mut ids: Vec<String> = self.r_handles.keys().cloned().collect();
    ids.sort_by_key(|id| self.depth(id));

    for id in ids {
      let Some(body) = self.r_handles.get(&id).and_then(|h| self.rigid_body_set.get(*h)) else {
        continue;
      };
      let parent_world = self
        .nodes
        .get(&id)
        .and_then(|n| n.parent.as_deref())
        .and_then(|p| self.world_transform(p))
        .unwrap_or_else(Similarity3::identity);
      let local_scale = self.transforms.get(&id).map(|t| t.scaling()).unwrap_or(1.);
      let world =
        Similarity3::from_isometry(*body.position(), parent_world.scaling() * local_scale);
      self.transforms.insert(id, parent_world.inverse() * world);
    }
  }

  /// Advances the physics simulation by one step (zero gravity).
  /// Call [`Scene::sync_transforms`] afterwards to update the scene graph.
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
    self.query_pipeline.update(&self.collider_set);
  }

  /// Sets node `key`'s transform relative to its parent (meshes follow at the
  /// next render; static colliders below it follow at
  /// [`Scene::sync_static_colliders`]). Returns `false` if there is no such node.
  pub fn set_local_transform(&mut self, key: &str, transform: Similarity3<f32>) -> bool {
    match self.transforms.get_mut(key) {
      Some(t) => {
        *t = transform;
        true
      }
      None => false,
    }
  }

  /// Moves every static collider (one without a rigid body) to its node's
  /// current world transform, e.g. after [`Scene::set_local_transform`] moved
  /// an ancestor.
  pub fn sync_static_colliders(&mut self) {
    let poses: Vec<(ColliderHandle, Isometry3<f32>)> = self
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
    self.query_pipeline.update(&self.collider_set);
  }

  /// Whether node `key` exists.
  pub fn contains(&self, key: &str) -> bool {
    self.nodes.contains_key(key)
  }

  /// Transform of a node relative to its parent.
  pub fn local_transform(&self, key: &str) -> Option<Similarity3<f32>> {
    self.transforms.get(key).copied()
  }

  /// Transform of a node in world space.
  pub fn world_transform(&self, key: &str) -> Option<Similarity3<f32>> {
    let mut world = self.local_transform(key)?;
    let mut current = self.nodes.get(key)?.parent.as_deref();
    while let Some(parent) = current {
      world = self.local_transform(parent)? * world;
      current = self.nodes.get(parent)?.parent.as_deref();
    }
    Some(world)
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

  /// Casts a ray from `origin` along `direction` up to `max_distance`,
  /// ignoring `exclude_node`'s collider. Returns the hit distance along
  /// `direction`, if any.
  pub fn cast_ray(
    &self,
    origin: Point3<f32>,
    direction: Vector3<f32>,
    max_distance: f32,
    exclude_node: Option<&str>,
  ) -> Option<f32> {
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

  /// Sweeps a sphere of `radius` from `origin` along unit `direction` up to
  /// `max_distance`, ignoring `exclude_node`'s collider. Returns the hit
  /// distance along `direction`, if any.
  pub fn cast_sphere(
    &self,
    origin: Point3<f32>,
    direction: Vector3<f32>,
    radius: f32,
    max_distance: f32,
    exclude_node: Option<&str>,
  ) -> Option<f32> {
    let filter = match exclude_node.and_then(|id| self.c_handles.get(id).copied()) {
      Some(handle) => QueryFilter::default().exclude_collider(handle),
      None => QueryFilter::default(),
    };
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
