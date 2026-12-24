//! What each mesh's shader reads of its own, all in a few big buffers. See
//! [`Objects`].

use std::cell::RefCell;
use std::rc::Rc;

use web_sys::{gpu_buffer_usage, GpuBuffer, GpuBufferBinding, GpuBufferDescriptor, GpuDevice, GpuQueue};

use super::as_bytes;

/// Floats a slot has: 256 bytes, the least WebGPU lets bindings be apart.
const SLOT: usize = 64;
/// Slots a buffer has.
const SLOTS: usize = 1024;

/// Uniforms for every mesh. Each has its own slot, but they're written together: a
/// write for each of thousands of meshes, all moving against the eye, takes longer
/// than working out what to write.
pub struct Objects {
  device: GpuDevice,
  blocks: Rc<RefCell<Blocks>>,
}

#[derive(Default)]
struct Blocks {
  blocks: Vec<Block>,
  /// Slots nothing has, as block and place in it.
  free: Vec<(usize, usize)>,
}

struct Block {
  buffer: GpuBuffer,
  /// What's in the buffer, or will be once it's written.
  data: Vec<f32>,
  /// First and last slot changed since it was.
  changed: Option<(usize, usize)>,
}

impl Objects {
  pub fn new(device: &GpuDevice) -> Self {
    Self { device: device.clone(), blocks: Rc::default() }
  }

  /// A slot nothing else has, until it's dropped.
  pub fn slot(&self) -> ObjectSlot {
    let mut blocks = self.blocks.borrow_mut();
    if blocks.free.is_empty() {
      let size = (SLOTS * SLOT * 4) as f64;
      let buffer = self.device.create_buffer(&GpuBufferDescriptor::new(size, gpu_buffer_usage::UNIFORM | gpu_buffer_usage::COPY_DST));
      let block = blocks.blocks.len();
      blocks.blocks.push(Block { buffer, data: vec![0.; SLOTS * SLOT], changed: None });
      blocks.free.extend((0..SLOTS).rev().map(|place| (block, place)));
    }
    let at = blocks.free.pop().unwrap_or_default();
    ObjectSlot { buffer: blocks.blocks[at.0].buffer.clone(), at, blocks: self.blocks.clone() }
  }

  /// Writes what's changed, before anything that reads it is submitted. Returns the
  /// writes made.
  pub fn write(&self, queue: &GpuQueue) -> u32 {
    let mut writes = 0;
    for block in &mut self.blocks.borrow_mut().blocks {
      if let Some((first, last)) = block.changed.take() {
        let data = &block.data[first * SLOT..(last + 1) * SLOT];
        queue.write_buffer_with_u32_and_u8_array(&block.buffer, (first * SLOT * 4) as u32, as_bytes(data));
        writes += 1;
      }
    }
    writes
  }
}

/// One mesh's place in [`Objects`].
pub struct ObjectSlot {
  buffer: GpuBuffer,
  at: (usize, usize),
  blocks: Rc<RefCell<Blocks>>,
}

impl ObjectSlot {
  /// Its first `size` bytes, to bind.
  pub fn binding(&self, size: f64) -> GpuBufferBinding {
    let mut binding = GpuBufferBinding::new(&self.buffer);
    binding.offset((self.at.1 * SLOT * 4) as f64).size(size);
    binding
  }

  /// Puts `data` in it at the next [`Objects::write`], if it's not there already.
  pub fn set(&self, data: &[f32]) {
    let block = &mut self.blocks.borrow_mut().blocks[self.at.0];
    let place = self.at.1;
    let held = &mut block.data[place * SLOT..][..data.len()];
    if held != data {
      held.copy_from_slice(data);
      let (first, last) = block.changed.unwrap_or((place, place));
      block.changed = Some((first.min(place), last.max(place)));
    }
  }
}

impl Drop for ObjectSlot {
  fn drop(&mut self) {
    self.blocks.borrow_mut().free.push(self.at);
  }
}
