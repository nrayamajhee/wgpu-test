//! Texture upload, caching and mipmap generation.
//!
//! All sampled textures get a full mip chain (generated on the GPU by
//! [`Mipmapper`]) so minified and rough-reflection lookups don't alias.
//! Color textures use `rgba8unorm-srgb` so sampling returns linear values.

use std::collections::HashMap;
use std::rc::Rc;

use js_sys::{Object, Uint8Array};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
  gpu_texture_usage, Blob, GpuAddressMode, GpuBindGroupDescriptor, GpuBindGroupEntry, GpuCullMode,
  GpuDevice, GpuFilterMode, GpuImageCopyExternalImage, GpuImageCopyTexture,
  GpuImageCopyTextureTagged, GpuImageDataLayout, GpuLoadOp, GpuRenderPassColorAttachment,
  GpuRenderPassDescriptor, GpuRenderPipeline, GpuSampler, GpuSamplerDescriptor, GpuStoreOp,
  GpuTexture, GpuTextureDescriptor, GpuTextureFormat, GpuTextureViewDescriptor,
  GpuTextureViewDimension, ImageBitmap, Response,
};

use crate::renderer::{Rect, Renderer, TextureSource};
use crate::utils::iter_to_array;

/// Uploaded textures keyed by source and color space.
///
/// Values keep their [`TextureSource`] alive so `Rc` pointer keys are never
/// reused by a different image.
#[derive(Default)]
pub struct TextureCache {
  /// Key → (source kept alive, texture).
  entries: HashMap<String, (Option<TextureSource>, GpuTexture)>,
}

impl TextureCache {
  /// Cache key for `source` in the given color space.
  fn key(source: &TextureSource, srgb: bool) -> String {
    match source {
      TextureSource::Url(url) => format!("{srgb}:url:{url}"),
      TextureSource::Bytes(bytes) => format!("{srgb}:bytes:{:p}", bytes.as_ptr()),
      TextureSource::Rgba { pixels, .. } => format!("{srgb}:rgba:{:p}", pixels.as_ptr()),
    }
  }

  /// Creates a 1×1 texture filled with `rgba`, with `layers` array layers
  /// (6 for a cube).
  pub fn solid(device: &GpuDevice, rgba: [u8; 4], srgb: bool, layers: u32) -> GpuTexture {
    let texture = create_texture(device, Rect { width: 1, height: 1 }, layers, format(srgb), 1);
    let mut layout = GpuImageDataLayout::new();
    layout.bytes_per_row(4);
    for layer in 0..layers {
      let mut destination = GpuImageCopyTexture::new(&texture);
      destination.origin(&iter_to_array([0, 0, layer]));
      device.queue().write_texture_with_u8_array_and_u32_sequence(
        &destination,
        &rgba,
        &layout,
        &iter_to_array([1u32, 1]),
      );
    }
    texture
  }
}

/// Texture format for color (`srgb`) or data (linear) textures.
fn format(srgb: bool) -> GpuTextureFormat {
  if srgb {
    GpuTextureFormat::Rgba8unormSrgb
  } else {
    GpuTextureFormat::Rgba8unorm
  }
}

/// Width of a face of the map of the ground's colors (texels).
pub const GROUND_MAP_SIZE: u32 = 256;

/// The map of the ground's colors, a cube: all the average color until it's
/// painted ([`Renderer::set_ground_colors`]).
pub(super) fn ground_colors(device: &GpuDevice, mipmapper: &Mipmapper) -> GpuTexture {
  let rect = Rect { width: GROUND_MAP_SIZE, height: GROUND_MAP_SIZE };
  let texture = create_texture(device, rect, 6, format(true), mip_levels(rect));
  // 15 % in linear light (see `Atmosphere::GROUND_ALBEDO`).
  write_cube(device, mipmapper, &texture, &[[108, 108, 108, 255]; 6 * (GROUND_MAP_SIZE * GROUND_MAP_SIZE) as usize].concat());
  texture
}

/// Uploads 6 faces of RGBA `pixels` into the cube `texture` and generates its
/// mip chain.
fn write_cube(device: &GpuDevice, mipmapper: &Mipmapper, texture: &GpuTexture, pixels: &[u8]) {
  let (width, height) = (texture.width(), texture.height());
  let mut layout = GpuImageDataLayout::new();
  layout.bytes_per_row(width * 4).rows_per_image(height);
  device.queue().write_texture_with_u8_array_and_u32_sequence(
    &GpuImageCopyTexture::new(texture),
    pixels,
    &layout,
    &iter_to_array([width, height, 6]),
  );
  mipmapper.generate(device, texture);
}

/// A texture of RGBA `pixels` with a full mip chain.
pub(super) fn plain(device: &GpuDevice, mipmapper: &Mipmapper, width: u32, height: u32, pixels: &[u8], srgb: bool) -> GpuTexture {
  let rect = Rect { width, height };
  let texture = create_texture(device, rect, 1, format(srgb), mip_levels(rect));
  let mut layout = GpuImageDataLayout::new();
  layout.bytes_per_row(width * 4).rows_per_image(height);
  device.queue().write_texture_with_u8_array_and_u32_sequence(
    &GpuImageCopyTexture::new(&texture),
    pixels,
    &layout,
    &iter_to_array([width, height, 1]),
  );
  mipmapper.generate(device, &texture);
  texture
}

/// Full mip chain length for `rect`.
fn mip_levels(rect: Rect) -> u32 {
  32 - rect.width.max(rect.height).max(1).leading_zeros()
}

/// Creates a sampleable, writable, renderable 2D texture with `layers` array
/// layers and `levels` mip levels.
fn create_texture(
  device: &GpuDevice,
  rect: Rect,
  layers: u32,
  format: GpuTextureFormat,
  levels: u32,
) -> GpuTexture {
  let mut desc = GpuTextureDescriptor::new(
    format,
    &iter_to_array([rect.width, rect.height, layers]),
    gpu_texture_usage::TEXTURE_BINDING
      | gpu_texture_usage::COPY_DST
      | gpu_texture_usage::RENDER_ATTACHMENT,
  );
  desc.mip_level_count(levels);
  device.create_texture(&desc)
}

/// Downsamples mip level `n - 1` into level `n` with a linear-filtered
/// fullscreen triangle (`mipmap.wgsl`), one pass per level and layer.
pub struct Mipmapper {
  /// Pipelines for linear and sRGB targets.
  pipelines: [(GpuTextureFormat, GpuRenderPipeline); 2],
  /// Linear clamp-to-edge sampler.
  sampler: GpuSampler,
}

impl Mipmapper {
  /// Builds the downsampling pipelines.
  pub fn new(device: &GpuDevice) -> Self {
    let pipeline = |format| {
      let pipeline = Renderer::create_pipeline(
        device,
        "Mipmap pipeline",
        include_str!("mipmap.wgsl"),
        "fs_main",
        &[],
        format,
        GpuCullMode::None,
        None,
        false,
        None,
        1,
      );
      (format, pipeline)
    };
    let mut desc = GpuSamplerDescriptor::new();
    desc
      .address_mode_u(GpuAddressMode::ClampToEdge)
      .address_mode_v(GpuAddressMode::ClampToEdge)
      .mag_filter(GpuFilterMode::Linear)
      .min_filter(GpuFilterMode::Linear);
    Self {
      pipelines: [format(false), format(true)].map(pipeline),
      sampler: device.create_sampler_with_descriptor(&desc),
    }
  }

  /// Fills mip levels `1..` of every layer of `texture` from level 0.
  /// Handles `Rgba8unorm` and `Rgba8unormSrgb`; other formats are ignored.
  fn generate(&self, device: &GpuDevice, texture: &GpuTexture) {
    let texture_format = texture.format();
    let Some((_, pipeline)) = self.pipelines.iter().find(|(f, _)| *f == texture_format) else {
      return;
    };
    let view = |level, layer| {
      texture.create_view_with_descriptor(
        GpuTextureViewDescriptor::new()
          .dimension(GpuTextureViewDimension::N2d)
          .base_mip_level(level)
          .mip_level_count(1)
          .base_array_layer(layer)
          .array_layer_count(1),
      )
    };
    let encoder = device.create_command_encoder();
    for layer in 0..texture.depth_or_array_layers() {
      for level in 1..texture.mip_level_count() {
        let bind_group = device.create_bind_group(&GpuBindGroupDescriptor::new(
          &iter_to_array([
            JsValue::from(&GpuBindGroupEntry::new(0, &view(level - 1, layer))),
            JsValue::from(&GpuBindGroupEntry::new(1, &self.sampler)),
          ]),
          &pipeline.get_bind_group_layout(0),
        ));
        let target =
          GpuRenderPassColorAttachment::new(GpuLoadOp::Clear, GpuStoreOp::Store, &view(level, layer));
        let pass = encoder.begin_render_pass(&GpuRenderPassDescriptor::new(&iter_to_array([
          JsValue::from(&target),
        ])));
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, Some(&bind_group));
        pass.draw(3);
        pass.end();
      }
    }
    device.queue().submit(&iter_to_array([encoder.finish()]));
  }
}

impl Renderer {
  /// Uploads the planet's ground-color cube map (6 faces of [`GROUND_MAP_SIZE`]²
  /// RGBA8 sRGB texels in the planet's own frame) for bounced ground light and
  /// marks environment reflections stale.
  pub fn set_ground_colors(&self, pixels: &[u8]) {
    write_cube(self.device(), self.mipmapper(), self.ground_colors(), pixels);
    self.refresh_reflections();
  }

  /// Uploads (or reuses from cache) the texture for `source`, with mipmaps.
  /// Use `srgb = true` for color data (base color, emissive) and `false` for
  /// linear data maps (normal, metallic-roughness, occlusion).
  ///
  /// # Errors
  /// If the image fails to fetch or decode.
  pub async fn texture(&self, source: &TextureSource, srgb: bool) -> Result<GpuTexture, JsValue> {
    let key = TextureCache::key(source, srgb);
    if let Some((_, texture)) = self.texture_cache().borrow().entries.get(&key) {
      return Ok(texture.clone());
    }
    if let TextureSource::Rgba {
      width,
      height,
      pixels,
    } = source
    {
      return Ok(self.rgba_texture(*width, *height, pixels, srgb));
    }
    let (bitmap, rect) = match source {
      TextureSource::Url(url) => Self::create_bitmap(url).await?,
      TextureSource::Bytes(bytes) => Self::create_bitmap_from_bytes(bytes).await?,
      TextureSource::Rgba { .. } => unreachable!(),
    };
    let texture = self.texture_from_bitmaps(&[bitmap], rect, srgb);
    self
      .texture_cache()
      .borrow_mut()
      .entries
      .insert(key, (Some(source.clone()), texture.clone()));
    Ok(texture)
  }

  /// Synchronously uploads (or returns cached) a raw RGBA8 texture with a full
  /// GPU mip chain. Cached by `pixels` pointer so shared procedural maps upload once.
  pub fn rgba_texture(
    &self,
    width: u32,
    height: u32,
    pixels: &Rc<[u8]>,
    srgb: bool,
  ) -> GpuTexture {
    let source = TextureSource::Rgba {
      width,
      height,
      pixels: pixels.clone(),
    };
    let key = TextureCache::key(&source, srgb);
    if let Some((_, texture)) = self.texture_cache().borrow().entries.get(&key) {
      return texture.clone();
    }
    let texture = plain(self.device(), self.mipmapper(), width, height, pixels, srgb);
    self
      .texture_cache()
      .borrow_mut()
      .entries
      .insert(key, (Some(source), texture.clone()));
    texture
  }

  /// Cached 1×1 texture of `rgba`, used as a default for missing maps.
  pub fn solid_texture(&self, rgba: [u8; 4], srgb: bool) -> GpuTexture {
    let key = format!("{srgb}:solid:{rgba:?}");
    let mut cache = self.texture_cache().borrow_mut();
    cache
      .entries
      .entry(key)
      .or_insert_with(|| (None, TextureCache::solid(self.device(), rgba, srgb, 1)))
      .1
      .clone()
  }

  /// Fetches six face images (+x −x +y −y +z −z) of matching dimensions into
  /// one mipmapped, sRGB, 6-layer texture, to be viewed as a cube.
  ///
  /// # Errors
  /// If any face fails to fetch or decode.
  pub async fn cubemap_texture(&self, faces: &[String]) -> Result<GpuTexture, JsValue> {
    let mut bitmaps = Vec::with_capacity(faces.len());
    let mut rect = Rect { width: 1, height: 1 };
    for (i, face) in faces.iter().enumerate() {
      let (bitmap, r) = Self::create_bitmap(face).await?;
      if i == 0 {
        rect = r;
      }
      bitmaps.push(bitmap);
    }
    Ok(self.texture_from_bitmaps(&bitmaps, rect, true))
  }

  /// Copies each bitmap into its own array layer at mip 0, then generates mips.
  fn texture_from_bitmaps(&self, bitmaps: &[ImageBitmap], rect: Rect, srgb: bool) -> GpuTexture {
    let texture = create_texture(
      self.device(),
      rect,
      bitmaps.len() as u32,
      format(srgb),
      mip_levels(rect),
    );
    for (layer, bitmap) in bitmaps.iter().enumerate() {
      let mut source = GpuImageCopyExternalImage::new(&Object::new());
      source.flip_y(false);
      source.source(&Object::from(bitmap.clone()));
      let mut destination = GpuImageCopyTextureTagged::new(&texture);
      destination.origin(&iter_to_array([0, 0, layer as u32]));
      self
        .device()
        .queue()
        .copy_external_image_to_texture_with_u32_sequence(
          &source,
          &destination,
          &iter_to_array([rect.width, rect.height]),
        );
    }
    self.mipmapper().generate(self.device(), &texture);
    texture
  }

  /// Fetches and decodes the image at URL `src`.
  ///
  /// # Errors
  /// If the fetch or decode fails.
  pub async fn create_bitmap(src: &str) -> Result<(ImageBitmap, Rect), JsValue> {
    let res = JsFuture::from(gloo_utils::window().fetch_with_str(src))
      .await?
      .dyn_into::<Response>()?;
    let blob = JsFuture::from(res.blob()?).await?.dyn_into::<Blob>()?;
    Self::bitmap_from_blob(blob).await
  }

  /// Decodes encoded image `bytes` (PNG, JPEG, WebP, …).
  ///
  /// # Errors
  /// If the bytes aren't a decodable image.
  pub async fn create_bitmap_from_bytes(bytes: &[u8]) -> Result<(ImageBitmap, Rect), JsValue> {
    let parts = js_sys::Array::new();
    parts.push(&Uint8Array::from(bytes));
    let blob = Blob::new_with_u8_array_sequence(&parts)?;
    Self::bitmap_from_blob(blob).await
  }

  /// Decodes `blob` into an [`ImageBitmap`] and its size.
  async fn bitmap_from_blob(blob: Blob) -> Result<(ImageBitmap, Rect), JsValue> {
    let bitmap =
      JsFuture::from(gloo_utils::window().create_image_bitmap_with_blob(&blob)?).await?;
    let image = bitmap.dyn_into::<ImageBitmap>()?;
    let (width, height) = (image.width(), image.height());
    Ok((image, Rect { width, height }))
  }
}
