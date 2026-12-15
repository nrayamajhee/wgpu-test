//! Progressive multi-LOD JPEG XL cubemap heightmap loader.
//!
//! Reads a `cubemap_manifest.json` produced by `tools/earth-heightmap/geotiff_to_cubemap.py`,
//! fetches LOD 0 (`512×512` × 6 faces) via HTTP `Range` requests for immediate rendering,
//! decodes each Squeeze-progressive JPEG XL tile in pure Rust using [`jxl_oxide`], uploads
//! signed elevations (`elev_m / 8000.0`) into a filterable 6-layer `R16float` WebGPU
//! cubemap texture, and then progressively streams higher-resolution quadtree tiles
//! (`LOD 1`, `LOD 2`, …) in the background via [`wasm_bindgen_futures::spawn_local`].

use std::collections::HashMap;
use std::io::Cursor;

use gloo_console::log;
use gloo_utils::window;
use js_sys::{ArrayBuffer, Uint8Array};
use jxl_oxide::{CropInfo, JxlImage};
use serde::Deserialize;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
  gpu_texture_usage, GpuDevice, GpuImageCopyTexture, GpuImageDataLayout, GpuTexture,
  GpuTextureDescriptor, GpuTextureFormat, Headers, Request, RequestInit, Response,
};

use crate::core::Renderer;
use crate::utils::iter_to_array;

/// WebGPU cubemap layer order (+X, −X, +Y, −Y, +Z, −Z).
pub const FACE_ORDER: [&str; 6] = ["posx", "negx", "posy", "negy", "posz", "negz"];

/// Maximum cubemap face dimension uploaded to WebGPU by default (caps VRAM on
/// lower-end devices; 2048×2048×6×2 B = 48 MB).
const MAX_UPLOAD_FACE_SIZE: u32 = 2048;

/// Unified manifest written alongside `posx.jxl..negz.jxl`.
#[derive(Deserialize, Debug, Clone)]
pub struct CubemapManifest {
  /// Encoding parameters shared by all six faces.
  pub encoding: EncodingInfo,
  /// Per-face metadata keyed by face name (`"posx"` .. `"negz"`).
  pub faces: HashMap<String, FaceManifest>,
}

/// Shared heightmap encoding metadata.
#[derive(Deserialize, Debug, Clone)]
pub struct EncodingInfo {
  /// Full face width/height in pixels at the finest LOD.
  pub face_size: u32,
  /// Uniform quadtree tile width/height across all LODs.
  pub tile_size: u32,
  /// Number of LOD levels (`0..num_lods`).
  pub num_lods: u32,
  /// Bit depth per grayscale sample (`9`, `10`, `12`, or `16`).
  pub bits_per_sample: u32,
  /// Minimum physical elevation in metres (`-8000.0`).
  pub min_elevation_m: f32,
  /// Maximum physical elevation in metres (`+6400.0`).
  pub max_elevation_m: f32,
}

/// Byte offset and length inside a `.jxl` file.
#[derive(Deserialize, Debug, Clone, Copy)]
pub struct ByteRange {
  /// Byte offset from the start of the `.jxl` file.
  pub offset: u64,
  /// Byte length.
  pub length: u64,
}

/// One cubemap face's multi-LOD layout.
#[derive(Deserialize, Debug, Clone)]
pub struct FaceManifest {
  /// Face file name (e.g. `"posx.jxl"`).
  pub file: String,
  /// Bare codestream header range for non-standalone `jxlp` frames.
  pub codestream_header: ByteRange,
  /// Coarse-to-fine LOD levels (`0` = coarsest single tile).
  pub lods: Vec<LodManifest>,
}

/// One resolution level within a face.
#[derive(Deserialize, Debug, Clone)]
pub struct LodManifest {
  /// Zero-based LOD index.
  pub lod: u32,
  /// Face resolution at this LOD (e.g. `512`, `1024`, `2048`, …).
  pub resolution: u32,
  /// Whether each tile is a standalone JXL codestream (`lod0..lod{N-2}`) or a
  /// cropped `jxlp` frame requiring `codestream_header` prepended.
  pub standalone_jxl: bool,
  /// Tiles in row-major order.
  pub tiles: Vec<TileEntry>,
}

/// One quadtree tile inside a face `.jxl`.
#[derive(Deserialize, Debug, Clone)]
pub struct TileEntry {
  /// Tile pixel X origin within its LOD resolution.
  pub x0: u32,
  /// Tile pixel Y origin within its LOD resolution.
  pub y0: u32,
  /// Byte offset of this tile's JXL payload inside `<face>.jxl`.
  pub payload_offset: u64,
  /// Byte length of this tile's JXL payload.
  pub payload_length: u64,
}

/// Decodes a standalone JPEG XL codestream (or `[cs_header + cropped jxlp frame]`)
/// into normalized `[0.0, 1.0]` linear grayscale samples.
///
/// For cropped `jxlp` frames (`crop = Some((x0, y0, w, h))`), uses [`JxlImage::render_frame_cropped`]
/// so only the `w × h` tile region is materialized instead of the full canvas.
///
/// # Errors
/// Returns a message if the bytes are not a valid JPEG XL stream or fail to render.
pub fn decode_jxl_tile(
  bytes: &[u8],
  crop: Option<(u32, u32, u32, u32)>,
) -> Result<(u32, u32, Vec<f32>), String> {
  let mut image = JxlImage::builder()
    .read(Cursor::new(bytes))
    .map_err(|e| format!("JXL header decode failed: {e}"))?;

  if let Some((left, top, width, height)) = crop {
    image.set_image_region(CropInfo {
      width,
      height,
      left,
      top,
    });
  }
  let render = if image.num_loaded_keyframes() > 0 {
    image
      .render_frame(0)
      .map_err(|e| format!("JXL frame decode failed: {e}"))?
  } else {
    image
      .render_loading_frame()
      .map_err(|e| format!("JXL partial/tile frame decode failed: {e}"))?
  };

  let fb = render.image_all_channels();
  let width = fb.width() as u32;
  let height = fb.height() as u32;
  let channels = fb.channels();
  let raw = fb.buf();

  let samples = if channels == 1 {
    raw.to_vec()
  } else {
    raw.iter().step_by(channels).copied().collect()
  };
  Ok((width, height, samples))
}

/// Converts a normalized `[0.0, 1.0]` JXL sample to signed elevation normalized by
/// `8000 m` (`-1.0` = `-8000 m`, `0.0` = sea level, `+0.8` = `+6400 m`).
pub fn sample_to_signed_height(norm: f32, encoding: &EncodingInfo) -> f32 {
  let elev_m = if encoding.bits_per_sample == 9 {
    let d = norm * 511.0 - 255.0;
    if d >= 0.0 {
      d * (6400.0 / 255.0)
    } else {
      d * (8000.0 / 255.0)
    }
  } else {
    encoding.min_elevation_m + norm * (encoding.max_elevation_m - encoding.min_elevation_m)
  };
  elev_m / 8000.0
}

/// Converts IEEE-754 `f32` to IEEE-754 binary16 (`f16`) bits for `R16float` textures.
pub fn f32_to_f16(value: f32) -> u16 {
  let bits = value.to_bits();
  let sign = ((bits >> 16) & 0x8000) as u16;
  let exp = ((bits >> 23) & 0xff) as i32;
  let mant = bits & 0x007f_ffff;

  if exp == 0xff {
    // Inf or NaN
    return sign | 0x7c00 | if mant != 0 { 0x0200 } else { 0 };
  }
  let unbiased = exp - 127;
  if unbiased > 15 {
    return sign | 0x7c00; // overflow -> Inf
  }
  if unbiased < -14 {
    if unbiased < -24 {
      return sign; // underflow -> signed zero
    }
    let shift = (-14 - unbiased) as u32;
    let sub = (mant | 0x0080_0000) >> (shift + 13);
    return sign | (sub as u16);
  }
  let half_exp = ((unbiased + 15) as u16) << 10;
  let half_mant = ((mant + 0x0000_1000) >> 13) as u16;
  sign | (half_exp + half_mant)
}

/// Packs normalized `[0.0, 1.0]` height samples into little-endian `R16float` bytes.
pub fn pack_r16float(samples: &[f32], encoding: &EncodingInfo) -> Vec<u8> {
  let mut out = Vec::with_capacity(samples.len() * 2);
  for &s in samples {
    let h = sample_to_signed_height(s, encoding);
    out.extend_from_slice(&f32_to_f16(h).to_le_bytes());
  }
  out
}

/// Bilinearly upsamples a `src_w × src_h` scalar tile to `dst_w × dst_h` so a
/// coarse LOD 0 tile can immediately fill a higher-resolution cubemap texture
/// before finer tiles arrive.
pub fn resample_bilinear(src: &[f32], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<f32> {
  if src_w == dst_w && src_h == dst_h {
    return src.to_vec();
  }
  let mut dst = vec![0.0f32; (dst_w * dst_h) as usize];
  let sx_scale = src_w as f32 / dst_w as f32;
  let sy_scale = src_h as f32 / dst_h as f32;
  for y in 0..dst_h {
    let fy = (y as f32 + 0.5) * sy_scale - 0.5;
    let y0 = fy.floor().clamp(0.0, (src_h - 1) as f32) as u32;
    let y1 = (y0 + 1).min(src_h - 1);
    let ty = (fy - y0 as f32).clamp(0.0, 1.0);
    for x in 0..dst_w {
      let fx = (x as f32 + 0.5) * sx_scale - 0.5;
      let x0 = fx.floor().clamp(0.0, (src_w - 1) as f32) as u32;
      let x1 = (x0 + 1).min(src_w - 1);
      let tx = (fx - x0 as f32).clamp(0.0, 1.0);
      let s00 = src[(y0 * src_w + x0) as usize];
      let s10 = src[(y0 * src_w + x1) as usize];
      let s01 = src[(y1 * src_w + x0) as usize];
      let s11 = src[(y1 * src_w + x1) as usize];
      let top = s00 + (s10 - s00) * tx;
      let bot = s01 + (s11 - s01) * tx;
      dst[(y * dst_w + x) as usize] = top + (bot - top) * ty;
    }
  }
  dst
}

/// Fetches a byte range `[offset, offset + length)` from `url` using HTTP `Range`.
///
/// Falls back cleanly to slicing if the server responds with `200 OK` (full body)
/// instead of `206 Partial Content`.
async fn fetch_range(url: &str, offset: u64, length: u64) -> Result<Vec<u8>, JsValue> {
  let headers = Headers::new()?;
  let end = offset + length.saturating_sub(1);
  headers.set("Range", &format!("bytes={offset}-{end}"))?;

  let mut init = RequestInit::new();
  init.method("GET");
  init.headers(&headers);

  let req = Request::new_with_str_and_init(url, &init)?;
  let res = JsFuture::from(window().fetch_with_request(&req))
    .await?
    .dyn_into::<Response>()?;
  if !res.ok() {
    return Err(JsValue::from_str(&format!(
      "HTTP {} fetching range {offset}-{end} of {url}",
      res.status()
    )));
  }
  let buf = JsFuture::from(res.array_buffer()?)
    .await?
    .dyn_into::<ArrayBuffer>()?;
  let bytes = Uint8Array::new(&buf).to_vec();

  // If the server returned 200 OK (full file), slice the requested range.
  if res.status() == 200 && bytes.len() as u64 >= offset + length {
    Ok(bytes[offset as usize..(offset + length) as usize].to_vec())
  } else {
    Ok(bytes)
  }
}

/// Joins `manifest_url`'s directory with a relative face file name.
fn face_url(manifest_url: &str, file: &str) -> String {
  match manifest_url.rsplit_once('/') {
    Some((dir, _)) => format!("{dir}/{file}"),
    None => file.to_string(),
  }
}

/// Uploads an `extent` (`[width, height]`) `R16float` tile into `origin` (`[x0, y0, layer]`) of `texture`.
fn write_r16float_tile(
  device: &GpuDevice,
  texture: &GpuTexture,
  origin: [u32; 3],
  extent: [u32; 2],
  bytes: &[u8],
) {
  let mut layout = GpuImageDataLayout::new();
  layout.bytes_per_row(extent[0] * 2);
  layout.rows_per_image(extent[1]);
  let mut dst = GpuImageCopyTexture::new(texture);
  dst.origin(&iter_to_array(origin));
  device.queue().write_texture_with_u8_array_and_u32_sequence(
    &dst,
    bytes,
    &layout,
    &iter_to_array([extent[0], extent[1], 1]),
  );
}

/// Fetches a single tile (standalone or `jxlp`) and decodes it to normalized `f32` samples.
async fn fetch_and_decode_tile(
  url: &str,
  lod: &LodManifest,
  tile: &TileEntry,
  tile_size: u32,
  cs_header: &[u8],
) -> Result<(u32, u32, Vec<f32>), JsValue> {
  let payload = fetch_range(url, tile.payload_offset, tile.payload_length).await?;
  let (bytes, crop) = if lod.standalone_jxl {
    (payload, None)
  } else {
    let mut combined = Vec::with_capacity(cs_header.len() + payload.len());
    combined.extend_from_slice(cs_header);
    combined.extend_from_slice(&payload);
    (combined, Some((tile.x0, tile.y0, tile_size, tile_size)))
  };
  decode_jxl_tile(&bytes, crop).map_err(|e| JsValue::from_str(&e))
}

impl Renderer {
  /// Loads a progressive multi-LOD JPEG XL cubemap heightmap described by
  /// `manifest_url` (`cubemap_manifest.json`).
  ///
  /// 1. Synchronously awaits **LOD 0** (`512×512` × 6 faces) via HTTP `Range`
  ///    so the planet renders immediately with real Earth topography & bathymetry.
  /// 2. Spawns a background task to progressively stream finer quadtree LOD tiles
  ///    (`LOD 1`, `LOD 2`, …) up to the target cubemap face resolution, updating
  ///    the live GPU cubemap texture in place.
  ///
  /// Returns `(texture, target_face_size)`.
  ///
  /// # Errors
  /// If fetching or decoding the manifest or LOD 0 tiles fails.
  pub async fn heightmap_cubemap(&self, manifest_url: &str) -> Result<(GpuTexture, u32), JsValue> {
    let manifest_bytes = Self::fetch_bytes(manifest_url).await?;
    let manifest: CubemapManifest = serde_json::from_slice(&manifest_bytes)
      .map_err(|e| JsValue::from_str(&format!("Invalid cubemap manifest: {e}")))?;

    let target_size = manifest
      .encoding
      .face_size
      .min(MAX_UPLOAD_FACE_SIZE)
      .max(manifest.encoding.tile_size);
    let levels = 32 - target_size.max(1).leading_zeros();

    let mut desc = GpuTextureDescriptor::new(
      GpuTextureFormat::R16float,
      &iter_to_array([target_size, target_size, 6]),
      gpu_texture_usage::TEXTURE_BINDING
        | gpu_texture_usage::COPY_DST
        | gpu_texture_usage::RENDER_ATTACHMENT,
    );
    desc.mip_level_count(levels);
    let texture = self.device().create_texture(&desc);

    // Stage 1: Fetch & upload LOD 0 (6 x 512x512 standalone Squeeze-progressive JXL tiles).
    for (layer, &face_name) in FACE_ORDER.iter().enumerate() {
      let face = manifest
        .faces
        .get(face_name)
        .ok_or_else(|| JsValue::from_str(&format!("Manifest missing face {face_name}")))?;
      let lod0 = face
        .lods
        .first()
        .ok_or_else(|| JsValue::from_str(&format!("Face {face_name} has no LOD 0")))?;
      let tile0 = lod0
        .tiles
        .first()
        .ok_or_else(|| JsValue::from_str(&format!("Face {face_name} LOD 0 has no tile")))?;
      let url = face_url(manifest_url, &face.file);
      let (w, h, samples) =
        fetch_and_decode_tile(&url, lod0, tile0, manifest.encoding.tile_size, &[]).await?;
      let resampled = resample_bilinear(&samples, w, h, target_size, target_size);
      let packed = pack_r16float(&resampled, &manifest.encoding);
      write_r16float_tile(
        self.device(),
        &texture,
        [0, 0, layer as u32],
        [target_size, target_size],
        &packed,
      );
    }
    self.mipmapper().generate(self.device(), &texture);
    log!(
      "Earth heightmap LOD 0 loaded (512x512/face -> streaming up to",
      target_size,
      "x",
      target_size,
      ")"
    );

    // Stage 2: Progressively stream higher-resolution LOD tiles in the background.
    if manifest.encoding.num_lods > 1 {
      let device = self.device().clone();
      let tex_clone = texture.clone();
      let url_base = manifest_url.to_string();
      let manifest_clone = manifest.clone();
      wasm_bindgen_futures::spawn_local(async move {
        for lod_idx in 1..manifest_clone.encoding.num_lods as usize {
          for (layer, &face_name) in FACE_ORDER.iter().enumerate() {
            let Some(face) = manifest_clone.faces.get(face_name) else {
              continue;
            };
            let Some(lod) = face.lods.get(lod_idx) else {
              continue;
            };
            if lod.resolution > target_size {
              continue;
            }
            let url = face_url(&url_base, &face.file);
            let cs_header = if lod.standalone_jxl {
              vec![]
            } else {
              match fetch_range(
                &url,
                face.codestream_header.offset,
                face.codestream_header.length,
              )
              .await
              {
                Ok(h) => h,
                Err(e) => {
                  log!("Heightmap header fetch failed:", e);
                  continue;
                }
              }
            };

            let scale = target_size / lod.resolution;
            let dst_tile = manifest_clone.encoding.tile_size * scale;
            for tile in &lod.tiles {
              match fetch_and_decode_tile(
                &url,
                lod,
                tile,
                manifest_clone.encoding.tile_size,
                &cs_header,
              )
              .await
              {
                Ok((w, h, samples)) => {
                  let up = resample_bilinear(&samples, w, h, dst_tile, dst_tile);
                  let packed = pack_r16float(&up, &manifest_clone.encoding);
                  write_r16float_tile(
                    &device,
                    &tex_clone,
                    [tile.x0 * scale, tile.y0 * scale, layer as u32],
                    [dst_tile, dst_tile],
                    &packed,
                  );
                }
                Err(e) => {
                  log!("Heightmap tile stream failed:", face_name, lod.lod, e);
                }
              }
            }
          }
          log!("Earth heightmap streamed LOD", lod_idx as u32);
        }
      });
    }

    Ok((texture, target_size))
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn f32_to_f16_preserves_key_elevations() {
    assert_eq!(f32_to_f16(0.0), 0x0000);
    assert_eq!(f32_to_f16(1.0), 0x3c00);
    assert_eq!(f32_to_f16(-1.0), 0xbc00);
    // +0.8 (6400m / 8000m) -> ~0x3a66
    let h = f32_to_f16(0.8);
    assert!((h as i32 - 0x3a66).abs() <= 1);
  }

  #[test]
  fn decode_bundled_earth_lod0_and_lod1_jxl_tiles() {
    let manifest_path = concat!(env!("CARGO_MANIFEST_DIR"), "/img/earth/cubemap_manifest.json");
    let manifest_bytes = std::fs::read(manifest_path).expect("read cubemap_manifest.json");
    let manifest: CubemapManifest = serde_json::from_slice(&manifest_bytes).expect("parse manifest");
    let posx = &manifest.faces["posx"];
    let jxl_bytes =
      std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/img/earth/posx.jxl")).expect("read posx.jxl");

    // 1. Decode standalone LOD 0 (512x512)
    let t0 = &posx.lods[0].tiles[0];
    let slice0 = &jxl_bytes[t0.payload_offset as usize..(t0.payload_offset + t0.payload_length) as usize];
    let (w0, h0, s0) = decode_jxl_tile(slice0, None).expect("decode LOD 0 JXL");
    assert_eq!((w0, h0), (512, 512));
    assert_eq!(s0.len(), 512 * 512);

    // 2. Decode cropped jxlp LOD 1 tile (512x512 at (512, 0))
    let lod1 = &posx.lods[1];
    let t1 = &lod1.tiles[1];
    let hdr = &jxl_bytes[posx.codestream_header.offset as usize
      ..(posx.codestream_header.offset + posx.codestream_header.length) as usize];
    let pl = &jxl_bytes[t1.payload_offset as usize..(t1.payload_offset + t1.payload_length) as usize];
    let mut combined = Vec::with_capacity(hdr.len() + pl.len());
    combined.extend_from_slice(hdr);
    combined.extend_from_slice(pl);
    let (w1, h1, s1) = decode_jxl_tile(&combined, Some((t1.x0, t1.y0, 512, 512))).expect("decode LOD 1 jxlp tile");
    assert_eq!((w1, h1), (512, 512));
    assert_eq!(s1.len(), 512 * 512);

    // Himalayas are on +X face: max elevation should be well above +4000m (+0.5 signed).
    let max_signed = s0
      .iter()
      .map(|&v| sample_to_signed_height(v, &manifest.encoding))
      .fold(f32::NEG_INFINITY, f32::max);
    assert!(max_signed > 0.5, "expected Himalayas > 4000m, got {}", max_signed * 8000.0);
  }
}
