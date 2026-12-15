# Earth Heightmap Pipeline (NASA Blue Marble → Tiled Progressive JPEG XL)

Offline pipeline for downloading NASA Blue Marble: Next Generation 1 km/pixel
Topography (`0..6400 m`) and GEBCO Bathymetry (`-8000..0 m`) tiled GeoTIFFs
(`A1..D2`, 16 files total) and converting them into:

1. **Equirectangular Tiled Progressive JXL** (`output/earth_topo_bathy_43200x21600.jxl`):
   Single lossless `43200×21600` 9-bit Linear Grayscale ISO/IEC 18181-2 container
   with an embedded `5400×2700` Squeeze-progressive `ovrw` overview, `32×16`
   (`512`) `1350×1350` HTTP-Range `jxlp` tiles, and a trailing `hidx` JSON index.
2. **6-Face Multi-Resolution Progressive Cubemap JXLs** (`output/cubemap/{posx,negx,posy,negy,posz,negz}.jxl`):
   Spherical projection onto WebGPU `texture_cube` faces (`8192×8192`, 12-bit Linear
   Grayscale, exact sea level `2275/4095 = 5/9`), each containing a **5-level
   progressive quadtree tile pyramid** (`512 → 1024 → 2048 → 4096 → 8192`) of
   uniform `512×512` Squeeze-progressive (`responsive=1`) JPEG XL tiles + trailing
   `hidx` quadtree index & unified `cubemap_manifest.json`.

## Prerequisites (Debian / Ubuntu)

```bash
sudo apt-get install gcc libjxl-dev libjxl-tools python3-gdal python3-numpy python3-pil curl
```

## Quick Start

```bash
cd tools/earth-heightmap
make build            # Compile C encoders & HTTP Range decoder
make download         # Download all 16 NASA Blue Marble GeoTIFFs into raw/
make equirectangular  # Build 43200x21600 equirectangular tiled progressive JXL
make cubemap          # Project sphere -> 6 multi-LOD progressive cubemap JXLs
make verify           # Verify all 6 files, 5 LODs, progressive decode & 12 seams
```

## WGSL Elevation Decode (12-bit Cubemap Faces)

Because `4095 / 9 = 455`, sea level (`0.0 m`) lands on exact integer `2275` (`5/9`)
with `3.52 m/step` linear resolution across `-8000 m .. +6400 m`:

```wgsl
fn decode_elevation_m(h: f32) -> f32 {
  return mix(-8000.0, 6400.0, h);
}
```
