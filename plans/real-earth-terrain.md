# Real-Earth Heightmap Integration Plan for Moksha

> **Scope:** Architectural and implementation plan for adding an **additive terrain mode switch** (`Procedural` | `Real Earth`) in Moksha's World Builder (`/Users/nishan/Repositories/wgpu-test`). The existing procedural noise & spherical-tectonics system stays **100% intact, untouched in behavior, and immediately available whenever Procedural mode is selected**. Selecting **Real Earth** mode switches height evaluation to a 6-face, 5-level, 8,192×8,192 tangent-warped cubemap pyramid of 16-bit JPEG XL tiles packed in `img/earth/{posx,negx,posy,negy,posz,negz}.jxlp` (GEBCO 15 arc-second source). All other systems—icosphere quadtree LOD, Web Worker patch building, ocean waves/lakes/ice, climate & biomes, atmosphere & clouds, grass scatter, airfield grading, Rapier colliders, and GPU procedural bump/albedo—work seamlessly in both modes.

---

## 0. Corrections, as built

A review found places where this plan wouldn't work. Where a section below says otherwise, this one holds.

| Below | As built |
|---|---|
| Workers get Level 0 on demand (§1, §3.4) | Every worker gets all six Level-0 tiles and the lake map before its first `spec`, for good. |
| `gray_linear` (§3.4) | Not in jxl-oxide 0.12.6: the encoding is written out in `earth::decode`. |
| `tiles_for_triangle` (§3.4) | `Earth::needs`: walks a grid over the patch and its border, boxes what it touches on each face, and takes the parent tiles along. |
| Patches are "never" built from coarse tiles (§1) | They are when a tile can't be had. Each notes what it was built without (`QuadNode::short_of`), isn't cached, and is built again when that comes. |
| `launch_world` waits for tiles (§3.5) | A launch waits for Level 0; a saved game is put back, and an airfield planned, once the tiles within 1.5 km are here. An airfield is planned anew when one arrives, keeping the heading. |
| Zero changes to `airfield.rs`, `surroundings.rs`, `climate.rs`, `sky.rs`, `spawn.rs`, `grass.rs` (§3.1) | All needed some. |
| Inland seas under 1% are lakes (§3.3) | 0.2%, and seas with narrow straits are listed by hand. Lakes above sea level, and land under it, come from a lake map (`earth_waters.rs`). |
| Climate from latitude and noise | Rain comes from a map (`rainfall.rs`). |
| Heights agree at cube edges (§4) | They were up to 2.2 m (real) off: within half a texel of an edge both faces are blended. |
| `MICRO_CUTOFF`, three octaves from 24 m (§2.4) | Octaves of 24, 12 and 6 m, up to 1.5 m in all; each fades in as the mesh gets three vertices to it. |
| Everest 8,500–8,850 m (§4) | The data's peak is about 8,350 m: expect 8,250–8,400. |
| North `[-0.4518, 0.5873, -0.6776]`, 54° off +Y (§2.1) | Use `SkyParams::axis()`; the numbers here are only a guide. |
| `sky.rs` untouched (§4) | The sun went round the wrong way. It rises in the east now; games saved before keep their time of day. |
| A server that answers 200 gets sliced (§4) | It's an error: that would be 38 MB a tile. |
| 6 tiles a worker (§3.4) | 8 above Level 0. |

### Memory

A decoded tile is 0.51 MiB.

| Where | Tiles | MiB |
|---|---|---|
| Main thread | 6 + 48 | 27.4 |
| Each worker | 6 + 8, and the 1.5 MiB lake map | 8.6 |
| With 6 workers | 138 | 79 |

It's over the 64 MB meant at first: 18 MiB of it are the copies of Level 0 that every patch falls back on. Without `SharedArrayBuffer`, which needs headers GitHub Pages can't send, there's no sharing them.

### Without workers

All tiles come by one path. `Broker` (`earth_tiles.rs`) knows which tiles are wanted, on their way and here; whoever wants to build asks it every frame whether its tiles are here, which also fetches them. Where they come from is a `TileSource`: `room`, `request`, `poll`.

| Where | Source | How |
|---|---|---|
| Browser | Workers | Each fetches and decodes; the main thread keeps the tiles and hands out copies |
| Browser whose workers didn't start or have all died | The page itself | Up to four fetches at once, one decode (13–18 ms) a frame |
| Tests and tools | `img/earth` on disk | Read and decoded when polled; tests say so and pass if the files aren't there |
| Tests of the broker | A fake that answers when told to | Late, lost and failing tiles |

If a worker dies its fetches come back as dropped and are asked for again, by then from whichever source is left. Patches are held back by the same `LeafBuilds` in all of them.

---

## 1. Architecture Overview

### Core Design Principle: Brokered Single-Decode + Pinned Level-0 Fallback

`SurfaceSampler::elevation_for(dir, spacing)` is **strictly synchronous** across both the main thread (physics rescue, spawn placement, airfield grading/fitting, underfoot lighting, coarse preloads) and Web Workers (leaf mesh subdivision, grass scatter, ground color maps, surroundings horizon occlusion). Meanwhile, streaming high-resolution tiles via HTTP `Range` requests and decoding JPEG XL is **asynchronous**.

To bridge this boundary cleanly with **zero main-thread stalls**, **zero duplicate decodes across workers**, **zero `SharedArrayBuffer` / COOP+COEP requirements**, and **100% height agreement between main-thread physics and worker-built colliders**, the design uses three pillars:

1. **Pinned Level-0 Global Base (`6 × 516×516 u16 ≈ 3.19 MB`):**
   When Real Earth is selected (or loaded on startup), all 6 `.jxlp` headers/index tables (`4,156 B` each) and all 6 Level-0 tiles (`~195 m/texel` on Moksha's 1:100 sphere) are fetched and decoded on workers and pinned permanently for the session. Because `OpenSea` (`64²/face`) and `ColorMap` (`256²/face`) are coarser than Level 0 (`512²/face`), they never require higher mips, and every synchronous query always has seam-free global Earth elevation data.
2. **Main-Thread Tile Broker + Off-Thread Worker JXL Decode:**
   The main thread owns the canonical `EarthTileCache` (`6 pinned L0 + 48 LRU ≈ 28.8 MB`) and deduplicates all in-flight HTTP `Range` fetches. When a tile is needed, the broker assigns `FetchDecodeTile` to a single worker; that worker fetches the byte range, decodes the 16-bit JXL off the main thread, keeps a copy in its small local LRU (`8 tiles ≈ 4.3 MB`), and transfers the decoded `Uint16Array` back to the main thread.
3. **Parent-Holds-Until-Ready + Tile-Affinity Dispatch:**
   In `QuadtreeLayer::update_node`, a parent patch already stays visible until all 4 child leaves finish building. If a child `LeafJob` (or `GrassJob`) requires a tile not yet resident, `LeafBuilds` holds the job in a `waiting_tiles` map while the tile fetches/decodes (1–3 frames), then routes the job preferentially to a worker that already holds that tile in its local LRU (or pushes the missing tile to the chosen worker). Colliders and meshes are therefore always built at their exact target mip level, never from stale coarse data.

### Streaming, Caching & Sampling Pipeline

```mermaid
flowchart TB
  subgraph Storage["Static Assets (Trunk copy-dir: img/earth/*.jxlp)"]
    JXLP["6 × .jxlp Packfiles<br/>(64 B MKDM header + 4,092 B index + 341 JXL blobs)"]
  end

  subgraph Main["Main Thread (src/world/planet.rs + earth.rs)"]
    UI["WorldGeneratorUI<br/>Source: Procedural | Real Earth<br/>Exaggeration + Fine Detail"]
    Broker["EarthTileBroker<br/>• 6 × FaceIndex (parsed once)<br/>• in_flight dedup set<br/>• worker_tiles affinity map<br/>• focus L4 pre-fetcher"]
    MainCache["Main EarthTileCache<br/>6 pinned L0 + 48 LRU<br/>(~28.8 MB total)"]
    MainSampler["TerrainSampler (Main)<br/>• surface_radius / spawn<br/>• Airfield::around / Grading<br/>• Underfoot / rescue_underground"]
    LOD["QuadtreeLayer + LeafBuilds<br/>• waiting_tiles hold queue<br/>• parent stays visible until ready"]
  end

  subgraph Workers["Web Worker Pool (leaf-worker × N, jobs.rs)"]
    Fetch["Worker Fetch + jxl-oxide Decode<br/>HTTP Range: bytes=off-(off+len-1)<br/>16-bit linear grayscale → Vec&lt;u16&gt;"]
    WorkerCache["Per-Worker EarthTileCache<br/>Small LRU (8–10 tiles ≈ 4.5–5.3 MB)<br/>+ L0 tiles on demand"]
    WorkerSampler["TerrainSampler / WaterSampler<br/>• Catmull-Rom bicubic (516×516)<br/>• Optional micro-detail (&lt;12 m)<br/>• Grading + Climate + Biomes"]
    Jobs["Off-Thread Builders<br/>LeafJob · GrassJob · ColorMap"]
  end

  subgraph Engine["Renderer & Physics"]
    GPU["WebGPU Mesh + Procedural Bump + Albedo"]
    Rapier["Rapier3D Trimesh Colliders"]
  end

  UI -->|"TerrainParams::source"| LOD
  LOD -->|"1. tiles_for_triangle(corners, spacing)"| Broker
  Broker -->|"2. Miss: FetchDecodeTile (1 worker)"| Fetch
  JXLP -.->|"HTTP 206 Partial Content"| Fetch
  Fetch -->|"3a. Cache locally"| WorkerCache
  Fetch -->|"3b. Transfer Uint16Array"| MainCache
  MainCache --> MainSampler
  MainCache -->|"4. Tile-affinity push (if needed)"| WorkerCache
  LOD -->|"5. Ready: send_job / send_grass"| Jobs
  WorkerCache --> WorkerSampler
  WorkerSampler --> Jobs
  Jobs -->|"PackedLeaf / GrassTile"| LOD
  LOD --> GPU
  LOD --> Rapier
```

---

## 2. Coordinate Systems, Binary Format & Sampling Math

### 2.1 Geographic & Cubemap Face Convention (Zero Tilt, Zero Mirroring)

#### A. Asset-Space Earth Frame (`d_earth = (x, y, z)`, right-handed)

To match Moksha's existing WebGPU cubemap convention (verified in `src/world/planet/color_map.rs::direction_in` and `src/renderer/clouds.wgsl::cube_direction`) **without mirroring east/west**:

- **North Pole (`lat = +90°`):** `+Y = (0, +1, 0)`
- **South Pole (`lat = -90°`):** `-Y = (0, -1, 0)`
- **Prime Meridian (`lat = 0°, lon = 0°`, Gulf of Guinea / Greenwich):** `+Z = (0, 0, +1)`
- **90° E (`lat = 0°, lon = +90° E`, Indian Ocean / Himalayas):** `+X = (+1, 0, 0)`

Geographic spherical conversion (`lat ∈ [-π/2, +π/2]`, `lon ∈ [-π, +π]` positive East):

```rust
// Geographic (lat, lon) -> unit Earth vector (right-handed: East × North = Outward)
let d_earth = Vector3::new(
  lat.cos() * lon.sin(), // +X = 90° E
  lat.sin(),             // +Y = North Pole
  lat.cos() * lon.cos(), // +Z = Prime Meridian (0° lon)
);
// Inverse:
let lat = d_earth.y.clamp(-1.0, 1.0).asin();
let lon = d_earth.x.atan2(d_earth.z);
```

#### B. Face Mapping (`img/earth/{posx,negx,posy,negy,posz,negz}.jxlp`)

Matches Moksha's `color_map.rs` / `clouds.wgsl` / `img/milkyway/` layout (`s ∈ [-1, 1]` left→right, `t ∈ [-1, 1]` top→bottom):

| `face_id` | Filename | Center `(lat, lon)` | Forward `(s, t) -> d_earth` (unnormalized) | Inverse `d_earth -> (s, t)` | Visual Orientation |
|---|---|---|---|---|---|
| `0` | `posx.jxlp` | `(0°, +90° E)` | `(+1, -t, -s)` | `(-z / \|x\|, -y / \|x\|)` | North up, East right |
| `1` | `negx.jxlp` | `(0°, -90° W)` | `(-1, -t, +s)` | `(+z / \|x\|, -y / \|x\|)` | North up, East right |
| `2` | `posy.jxlp` | `(+90°, North Pole)` | `(+s, +1, +t)` | `(+x / \|y\|, +z / \|y\|)` | Bottom edge (`t=+1`) meets `+Z` top |
| `3` | `negy.jxlp` | `(-90°, South Pole)` | `(+s, -1, -t)` | `(+x / \|y\|, -z / \|y\|)` | Top edge (`t=-1`) meets `+Z` bottom |
| `4` | `posz.jxlp` | `(0°, 0° Prime)` | `(+s, -t, +1)` | `(+x / \|z\|, -y / \|z\|)` | North up, East right (Africa/Europe upright) |
| `5` | `negz.jxlp` | `(0°, ±180° Pacific)` | `(-s, -t, -1)` | `(-x / \|z\|, -y / \|z\|)` | North up, East right |

#### C. CRITICAL: Rotating Moksha's Planet Body Frame into Earth Frame

In Moksha (`src/world/sky.rs`, `src/world/climate.rs`, `src/main.rs::configure_builder_camera`, `src/renderer/clouds.rs`), the planet's rotational North Pole is **not** `+Y`—it is `SkyParams::axis()` (`normalize(Y - noon * noon.y) ≈ [-0.4518, 0.5873, -0.6776]`, ~54° from `+Y`)!

If the Earth cubemap were sampled directly with raw planet-frame `dir`, Earth would be tilted ~54° sideways relative to the World Builder camera, climate zones (Sahara/Arctic/Antarctica), polar sea ice, and cloud vortices.

Instead, we construct a fixed, proper right-handed rotation (`det = +1`) once at sampler creation:

```rust
/// Orthonormal basis rows mapping Moksha planet-frame `dir` into Earth-frame `d_earth`:
/// - `y_earth` aligns with `SkyParams::axis()` (North Pole straight up in World Builder & Climate).
/// - `z_earth` aligns with `SkyParams::NOON` (Prime Meridian / Africa & Europe centered in sunlit view).
/// - `x_earth = y_earth × z_earth` (East to the right; `det = +1`, zero reflection/mirroring).
pub fn planet_to_earth_matrix() -> Matrix3<f32> {
  let north = SkyParams::axis().into_inner();
  let prime = Vector3::from(SkyParams::NOON).normalize();
  let east = north.cross(&prime).normalize(); // guaranteed orthogonal since north · prime == 0
  Matrix3::from_rows(&[east.transpose(), north.transpose(), prime.transpose()])
}

#[inline]
fn to_earth_dir(basis: &Matrix3<f32>, planet_dir: Vector3<f32>) -> Vector3<f32> {
  basis * planet_dir
}
```

Verification:
- `Climate::at_sea_level(dir)` computes `latitude = dir.dot(&SkyParams::axis()).abs().asin() == d_earth.y.abs().asin()` → exact geographic latitude!
- Looking from `prime` with `north` up in `configure_builder_camera`, screen-right is `(-prime) × north = north × prime = east = +X_earth` → Asia on right, Americas on left, Europe/Africa centered and upright.

---

### 2.2 Binary Packfile (`MKDM`) Reader & Index Layout

```rust
pub const MKDM_MAGIC: &[u8; 4] = b"MKDM";
pub const HEADER_BYTES: usize = 64;
pub const EXPECTED_TILE_COUNT: u32 = 341; // 1 + 4 + 16 + 64 + 256
pub const INDEX_ENTRY_BYTES: usize = 12;  // offset: u64 + length: u32
pub const HEADER_AND_INDEX_BYTES: usize = HEADER_BYTES + (EXPECTED_TILE_COUNT as usize * INDEX_ENTRY_BYTES); // 4,156

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TileId {
  pub face: u8,  // 0..6 (+X, -X, +Y, -Y, +Z, -Z)
  pub level: u8, // 0..5 (0 = 512², 4 = 8192²)
  pub tx: u16,   // 0..(1 << level)
  pub ty: u16,   // 0..(1 << level)
}

impl TileId {
  /// Flat index in the MKDM index table: level_base(L) + ty * (1 << L) + tx.
  /// level_base: L0=0, L1=1, L2=5, L3=21, L4=85.
  #[inline]
  pub fn index(self) -> usize {
    let base = ((1usize << (2 * self.level)) - 1) / 3;
    base + (self.ty as usize) * (1usize << self.level) + (self.tx as usize)
  }

  /// Parent tile one pyramid level coarser (`None` at Level 0).
  #[inline]
  pub fn parent(self) -> Option<Self> {
    (self.level > 0).then_some(Self {
      face: self.face,
      level: self.level - 1,
      tx: self.tx >> 1,
      ty: self.ty >> 1,
    })
  }
}

#[derive(Clone, Debug)]
pub struct PackHeader {
  pub face_id: u8,
  pub levels: u8,
  pub tile_size: u16, // 512
  pub gutter: u16,    // 2 (stored tile is 516×516)
  pub elev_offset: f32, // -12000.0 m
  pub elev_scale: f32,  // read from header; baked GEBCO 2025 uses 4.0 m/unit (raw 3000 == 0.0 m exact sea level)
  pub tile_count: u32,  // 341
}

#[derive(Clone, Copy, Debug)]
pub struct TileSlice {
  pub offset: u64,
  pub length: u32,
}

#[derive(Clone, Debug)]
pub struct FaceIndex {
  pub header: PackHeader,
  pub slices: Vec<TileSlice>, // len == tile_count (341)
}

impl FaceIndex {
  /// Parses the first 4,156 bytes fetched via `Range: bytes=0-4155`.
  pub fn parse(bytes: &[u8], expected_face: u8) -> Result<Self, String> {
    if bytes.len() < HEADER_BYTES || &bytes[0..4] != MKDM_MAGIC {
      return Err("invalid MKDM header magic".into());
    }
    let u16_at = |o: usize| u16::from_le_bytes(bytes[o..o + 2].try_into().unwrap());
    let u32_at = |o: usize| u32::from_le_bytes(bytes[o..o + 4].try_into().unwrap());
    let f32_at = |o: usize| f32::from_le_bytes(bytes[o..o + 4].try_into().unwrap());

    let version = u16_at(4);
    let face_id = bytes[6];
    let levels = bytes[7];
    let tile_size = u16_at(8);
    let gutter = u16_at(10);
    let projection = u16_at(12);
    let codec = u16_at(14);
    let elev_offset = f32_at(16);
    let elev_scale = f32_at(20);
    let tile_count = u32_at(24);

    if version != 1 || face_id != expected_face || projection != 1 || codec != 1 {
      return Err(format!("unsupported MKDM metadata (v={version}, face={face_id}, proj={projection}, codec={codec})"));
    }
    let expected_count = ((1u32 << (2 * levels)) - 1) / 3;
    if tile_count != expected_count {
      return Err(format!("tile_count {tile_count} != {expected_count} for {levels} levels"));
    }
    let needed = HEADER_BYTES + (tile_count as usize) * INDEX_ENTRY_BYTES;
    if bytes.len() < needed {
      return Err(format!("truncated MKDM index: got {} bytes, need {needed}", bytes.len()));
    }
    let mut slices = Vec::with_capacity(tile_count as usize);
    for i in 0..tile_count as usize {
      let o = HEADER_BYTES + i * INDEX_ENTRY_BYTES;
      let offset = u64::from_le_bytes(bytes[o..o + 8].try_into().unwrap());
      let length = u32::from_le_bytes(bytes[o + 8..o + 12].try_into().unwrap());
      slices.push(TileSlice { offset, length });
    }
    Ok(Self {
      header: PackHeader { face_id, levels, tile_size, gutter, elev_offset, elev_scale, tile_count },
      slices,
    })
  }
}
```

### 2.3 Tangent-Warped Projection, Mip Selection & Catmull-Rom Bicubic Sampling

```rust
use std::f32::consts::{FRAC_2_PI, FRAC_PI_2};

/// Maps an Earth-frame unit direction `d` to `(face_id, u, v)` with `u, v ∈ [0, 1]`.
/// Uses tangent warp `(atan(s) * 2/π + 0.5)` to equalize texel area across the cube face.
#[inline]
pub fn dir_to_face_uv(d: Vector3<f32>) -> (u8, f32, f32) {
  let (ax, ay, az) = (d.x.abs(), d.y.abs(), d.z.abs());
  let (face, s, t) = if ax >= ay && ax >= az {
    if d.x >= 0.0 { (0u8, -d.z / ax, -d.y / ax) } else { (1u8,  d.z / ax, -d.y / ax) }
  } else if ay >= az {
    if d.y >= 0.0 { (2u8,  d.x / ay,  d.z / ay) } else { (3u8,  d.x / ay, -d.z / ay) }
  } else if d.z >= 0.0 {
    (4u8,  d.x / az, -d.y / az)
  } else {
    (5u8, -d.x / az, -d.y / az)
  };
  let u = (s.atan() * FRAC_2_PI + 0.5).clamp(0.0, 1.0);
  let v = (t.atan() * FRAC_2_PI + 0.5).clamp(0.0, 1.0);
  (face, u, v)
}

/// Chooses pyramid level `0..=4` matching mesh vertex angular `spacing` (radians).
/// `spacing <= 0.0` (exact point queries like physics/spawn) requests finest Level 4.
/// Level resolutions: L0=512 (~195 m), L1=1024 (~98 m), L2=2048 (~49 m), L3=4096 (~24 m), L4=8192 (~12.2 m).
#[inline]
pub fn level_for_spacing(spacing: f32) -> u8 {
  if spacing <= 0.0 {
    return 4;
  }
  let target_res = (FRAC_PI_2 / spacing).clamp(512.0, 8192.0);
  (target_res / 512.0).log2().ceil().clamp(0.0, 4.0) as u8
}

/// Evaluates Catmull-Rom cubic interpolation (tension τ = 0.5) over 4 equally spaced samples.
#[inline]
fn catmull_rom(p0: f32, p1: f32, p2: f32, p3: f32, t: f32) -> f32 {
  let t2 = t * t;
  let t3 = t2 * t;
  0.5 * ((2.0 * p1)
    + (-p0 + p2) * t
    + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
    + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3)
}

/// Samples a `516×516` (`tile_size = 512, gutter = 2`) 16-bit tile at face UV `(u, v)`
/// using 4×4 Catmull-Rom bicubic interpolation.
///
/// Pixel-center convention: logical pixel `i ∈ 0..W` sits at `(i + 0.5) / W`.
/// Local coordinate `lx = u * W - 0.5 - tx * 512 + 2.0` lies in `[1.5, 513.5]`,
/// so `ix = lx.floor() ∈ [1, 513]` and stencil `{ix-1, ix, ix+1, ix+2} ⊆ [0..516)`.
/// Because the 2-px gutter is sampled on the true sphere across tile and cube-face
/// boundaries, interpolation is C¹-continuous everywhere with zero cross-tile lookups.
pub fn sample_tile_bicubic(
  samples: &[u16], // len == 516 * 516
  level: u8,
  tx: u16,
  ty: u16,
  u: f32,
  v: f32,
  elev_offset: f32,
  elev_scale: f32,
) -> f32 {
  const TILE: f32 = 512.0;
  const GUTTER: f32 = 2.0;
  const STRIDE: usize = 516;

  let w = TILE * (1u32 << level) as f32;
  let lx = (u * w - 0.5 - (tx as f32) * TILE + GUTTER).clamp(1.0, 513.999);
  let ly = (v * w - 0.5 - (ty as f32) * TILE + GUTTER).clamp(1.0, 513.999);

  let ix = lx.floor() as usize; // 1..=513
  let iy = ly.floor() as usize; // 1..=513
  let fx = lx - ix as f32;
  let fy = ly - iy as f32;

  let mut rows = [0.0f32; 4];
  for dy in 0..4 {
    let row = (iy + dy - 1) * STRIDE;
    let p0 = samples[row + ix - 1] as f32;
    let p1 = samples[row + ix] as f32;
    let p2 = samples[row + ix + 1] as f32;
    let p3 = samples[row + ix + 2] as f32;
    rows[dy] = catmull_rom(p0, p1, p2, p3, fx);
  }
  let raw = catmull_rom(rows[0], rows[1], rows[2], rows[3], fy);
  raw * elev_scale + elev_offset
}
```

### 2.4 Scale Mapping, Sea-Level Exactness & Optional Micro-Detail

- **1:100 World Scale + Exaggeration:**
  - `Planet::RADIUS = 63,710 m` (1:100 of Earth's 6,371 km).
  - Real Earth elevation in world metres:
    `elev_world_m = (elev_earth_m / 100.0) * params.exaggeration`
  - Default `exaggeration = 3.5` (matching Moksha's procedural default comment *"3.4 times Everest's share of Earth's radius"*):
    - Mt. Everest (`+8,849 m` real) → `+309.7 m` world (just touching default cloud base `300 m`!)
    - Mariana Trench (`-10,984 m` real) → `-384.4 m` world
    - Mean ocean (`-3,688 m` real) → `-129.1 m` world (matches `WaterParams::default()` median `128 m`!)
    - Sea level (`0.0 m` real, `raw_u16 = 3,000` at `elev_scale = 4.0`) → `0.0 m` world at every exaggeration setting.
- **Optional Sub-12 m Micro-Detail Noise (`micro_detail: f32`, default `0.3`):**
  - Level-4 texel spacing on Moksha's 1:100 sphere is `~12.2 m`. GPU `ProceduralBump` already provides visual normal detail from `~10 m` down to `~8 cm`, while optional geometric micro-detail adds modest 3D silhouette/collider roughness between `~24 m` and `~1 m`:
    - Uses `ContinuousOpenSimplex` (already in `src/world/planet.rs`, 3 octaves, base cell `~24 m` → `freq = Planet::RADIUS / 24.0 ≈ 2654`, lacunarity `2.0`, persistence `0.5`).
    - Faded out smoothly via `Ridges::fade`-style anti-aliasing when `spacing > ~6 m` (zero cost and zero aliasing on coarse patches!).
    - Masked to **zero at sea level** (`smooth_step(elev_world_m.abs() / 3.0)`) so coastlines never shift and shallow shelves never sprout fake micro-islands.
    - Amplitude scales with `micro_detail * (0.4 + 0.6 * smooth_step(elev_world_m / 40.0))` (max `±1.5 m` at `micro_detail = 1.0`, gentle on plains, slightly rougher in mountains).

---

## 3. Exact Integration Points in Moksha

### 3.1 New & Modified Files Overview

| File | Role | Changes |
|---|---|---|
| `Cargo.toml` | Dependencies | Add `jxl-oxide = { version = "0.12", default-features = false }` (pure Rust, single-threaded for `wasm32`) and `web-sys` features `"Request"`, `"RequestInit"`, `"Headers"` for HTTP `Range` requests. |
| `src/world/planet/earth.rs` *(new)* | Real-Earth DEM module | `TerrainSource`, `EarthParams`, `MKDM` parser (`FaceIndex`), tangent-warped cubemap projection, `decode_jxl_tile`, `EarthTileCache` (pinned L0 + bounded LRU), `EarthDem` sampler, `EarthTileBroker` (HTTP Range dedup + worker affinity + focus L4 pre-fetch). |
| `src/world/planet.rs` | Core terrain & quadtree | Add `source: TerrainSource` and `earth: EarthParams` to `TerrainParams` (default `Procedural`, keeping all procedural tectonics code 100% intact); dispatch `TerrainSampler` height evaluation across `TerrainField::Procedural` (existing code, unchanged) and `TerrainField::RealEarth`; update `highest()`, `max_relief()`, `elevation_for()`, `coarse_elevation_m()`, `ground()` beach scale; update `LAST_SEA` cache key; wire `EarthTileBroker` into `LeafBuilds`, `QuadtreeLayer`, `Planet`, and `PlanetPreview`. |
| `src/world/planet/jobs.rs` | Worker pool & runtime | Add worker messages (`fetch_tile`, `tile`, `tile_put`, `tile_fail`), per-worker `EarthTileCache` LRU, async `fetch` + `jxl-oxide` decode task on `DedicatedWorkerGlobalScope`, and tile-affinity routing in `LeafWorkers::send_job` / `send_grass`. |
| `src/world/mod.rs` | Public re-exports | Re-export `EarthParams`, `TerrainSource` (following `AGENTS.md` flat-re-export convention). |
| `src/ui/world_generator.rs` | World Builder UI | Add `Source: [Procedural | Real Earth]` segmented toggle on the **Terrain** tab, **Earth Elevation** card (Vertical Exaggeration slider + Fine Detail slider + Shading toggle + loading/error status), hide tectonic cards & `Plates` ground view when in Real Earth mode, update `reset(BuilderTab::Terrain)`. |
| `src/main.rs` | Startup & Launch hooks | On cold boot (`async_main`) or `launch_world` / `GameSave` restore, await Level-0 (and saved spawn point's Level-4 tile) when `terrain.source == TerrainSource::RealEarth`. |

*(Untouched systems that work automatically with zero code changes: `src/world/planet/grading.rs`, `src/world/planet/grass.rs`, `src/world/planet/underfoot.rs`, `src/world/planet/surroundings.rs`, `src/world/planet/color_map.rs`, `src/world/climate.rs`, `src/world/sky.rs`, `src/renderer/*`, `src/game/save.rs`, `src/game/airfield.rs`, `src/spawn.rs`.)*

---

### 3.2 `TerrainParams`, `TerrainSource` & Save Compatibility (`src/world/planet.rs`)

Keep `tectonics: TectonicParams` **and** `earth: EarthParams` side-by-side on `TerrainParams` with a separate `source: TerrainSource` discriminator. Toggling between Procedural and Real Earth in the World Builder never erases the user's sliders for the other mode, and old saves without `source`/`earth` deserialize identically via `#[serde(default)]`.

```rust
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TerrainSource {
  #[default]
  Procedural,
  RealEarth,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EarthParams {
  /// Vertical exaggeration relative to Moksha's 1:100 planet scale (`1.0..=15.0`).
  /// At `1.0`, Everest is 88.5 m and Mariana Trench is -109.8 m.
  /// At `3.5` (default), Everest is ~310 m (matching Moksha's ~318 m procedural default).
  pub exaggeration: f32,
  /// Sub-12 m geometric micro-detail amplitude (`0.0` pure DEM .. `1.0` rough ground).
  pub micro_detail: f32,
}

impl EarthParams {
  /// Mt. Everest elevation at 1:100 scale (m).
  pub const EVEREST_M: f32 = 88.49;
  /// Challenger Deep depth at 1:100 scale (m).
  pub const MARIANA_M: f32 = 109.84;
  pub const EXAGGERATION: (f32, f32) = (1.0, 15.0);
}

impl Default for EarthParams {
  fn default() -> Self {
    Self { exaggeration: 3.5, micro_detail: 0.3 }
  }
}
```

On `TerrainParams`:
- Add:
  ```rust
  #[serde(default)]
  pub source: TerrainSource,
  #[serde(default)]
  pub earth: EarthParams,
  ```
- Update `highest(&self) -> f32` (used by `Climate` lapse rate and biome elevation percentage so Everest sits at `+100%`):
  ```rust
  pub fn highest(&self) -> f32 {
    match self.source {
      TerrainSource::Procedural => (self.displacement_amp * Planet::RADIUS as f64) as f32,
      TerrainSource::RealEarth => EarthParams::EVEREST_M * self.earth.exaggeration.clamp(1.0, 15.0),
    }
  }
  ```
- Add `max_relief(&self) -> f32` (used for `LayerConfig::max_relief`, `Planet::occluder()`, `LodRule` horizon angle, `spawn::hover_radius()`):
  ```rust
  pub fn max_relief(&self) -> f32 {
    match self.source {
      TerrainSource::Procedural => self.highest(),
      TerrainSource::RealEarth => EarthParams::MARIANA_M * self.earth.exaggeration.clamp(1.0, 15.0),
    }
  }
  ```
- In `TerrainParams::migrate()`: clamp `self.earth.exaggeration` to `EarthParams::EXAGGERATION` and `self.earth.micro_detail` to `0.0..=1.0` if non-finite. Existing `localStorage` worlds (`world.saves`) and `GameSave` JSON records load untouched as `TerrainSource::Procedural`.

---

### 3.3 `TerrainSampler` Mode Dispatch & Shared System Preservation (`src/world/planet.rs`)

Wrap `TerrainSampler`'s existing procedural tectonic height-generation state inside `TerrainField::Procedural` (zero algorithmic changes to procedural generation) alongside an additive `TerrainField::RealEarth` variant, so both modes share one unified coloring, climate, biome, grading, vegetation, and surroundings pipeline:

```rust
enum TerrainField {
  Procedural(Box<ProceduralField>), // existing plates, edge_offsets, boundary_warp, ridges, ...
  RealEarth(EarthField),            // Rc<EarthTileCache>, basis: Matrix3<f32>, exaggeration, micro_detail
}
```

#### Key Behavioral Details Across Every System

1. **`TerrainSampler::elevation_for(&self, dir, spacing) -> (f32, f32)`:**
   - `Procedural`: unchanged (`shape()` → `ground.height * max_disp` → `grading.apply(...)`).
   - `RealEarth`:
     1. `d_earth = self.earth_basis * dir`.
     2. `(face, u, v) = dir_to_face_uv(d_earth)`, `target_level = level_for_spacing(spacing)`.
     3. Sample `EarthTileCache::sample_bicubic_or_coarser(face, target_level, u, v)` → `elev_earth_m`.
     4. `mut height = (elev_earth_m / 100.0) * exaggeration`.
     5. If `micro_detail > 0.0` and `spacing < MICRO_CUTOFF`: add shoreline-masked 3-octave `ContinuousOpenSimplex` micro-relief.
     6. `height = height.max(1.0 - Planet::RADIUS)`.
     7. Apply `self.grading.as_ref().map_or(height, |g| g.apply(dir, height, spacing))`.
     8. Return `(height, 0.0)` (`ridge = 0.0` so flat Earth valleys aren't painted with synthetic tectonic canyon sand).

2. **Beach Width (`Biomes::inland`) Adjustment in `TerrainSampler::ground()`:**
   - In procedural mode, continental plates sit at `LAND_BASE = 12%`, well above `Biomes::default().inland = 4%`.
   - On real Earth (`100% = 8,849 m`), `4%` equals **354 m real elevation**—which would turn low-lying continents (Florida, Amazon basin, Netherlands, Bangladesh) into beach sand!
   - Meanwhile, `underwater = -3%` (`-265 m` real ≈ Earth's actual continental shelf break at `-200 m`), `ocean_deep = -25%` (`-2,212 m`), and `highland = +20%` (`+1,770 m` timberline) match Earth almost verbatim.
   - **Fix:** In `TerrainSampler::ground()`, scale the beach ceiling in `RealEarth` mode: `let inland = if self.is_earth() { self.inland * 0.1 } else { self.inland };` (`4% → 0.4% ≈ 35 m` real elevation, giving realistic coastlines while keeping the user's `Biomes::inland` slider responsive).

3. **`WaterSampler`, `OpenSea` & `LAST_SEA` Cache Fix:**
   - Replace `WaterSampler::coast_distance`'s hardcoded `TerrainSampler::soft_clamp(self.land.coarse_height(...)) * self.land.highest()` with `self.land.coarse_elevation_m(dir)`:
     - `Procedural`: `Self::soft_clamp(self.coarse_height(dir)) * self.highest()`.
     - `RealEarth`: samples pinned **Level 0** directly (always resident, ~195 m/texel, naturally smooth for shore-distance gradient!).
   - Key `LAST_SEA` by `enum SeaShapeKey { Procedural(TectonicParams), RealEarth }` instead of `TectonicParams`, so switching between Procedural and Real Earth invalidates `OpenSea` and recomputes real oceans vs inland seas/lakes (Caspian Sea, Great Lakes, Lake Victoria)!
   - Note: `OpenSea::SMALLEST_SEA = 0.01` (1% of Earth's surface ≈ 5.1M km²) classifies the global ocean (Pacific/Atlantic/Indian/Arctic/Southern) as open sea with waves, while inland seas/lakes like the Caspian Sea (~0.07%) and Great Lakes stay calm flat lakes automatically!

4. **`Surroundings`, `ColorMap`, `Underfoot`, `GrassField`, `Grading`:**
   - `ColorMap` (`256²/face`): coarser than Level 0 (`512²/face`) → runs completely from pinned Level-0 tiles on workers.
   - `Surroundings`: uses `Land::lie(dir, spacing)` across cube grid levels `4..=13`. Rays outside the active patch's Level-4 tile seamlessly fall back to resident Level 3/2/1/0 tiles (which match the coarser horizon-ray grid levels anyway).
   - `Underfoot` & `Planet::surface_radius`: run on the main thread against `Main EarthTileCache`, which is proactively kept warm at Level 4 around `focus_points` (camera, player, shuttle, vehicle).
   - `Grading` (airfield): runs on top of `elevation_for` identically; because Level-4 tiles under the spawn hover cursor are pre-fetched before `plan_airfield`, `Airfield::around` and the final graded collider patches evaluate the exact same Level-4 elevation.
   - `GroundView::Plates`: when in `RealEarth` mode, `paint_with_grass` falls back to `GroundView::Biomes` (and UI disables/switches away from `Plates`).

---

### 3.4 Async Boundary, Worker Protocol & Memory Budget (`jobs.rs` + `earth.rs`)

#### Determining Required Tiles for a Patch

```rust
/// Computes the minimal set of `TileId`s needed to build a spherical triangle `corners`
/// at vertex angular `spacing` (typically 1 tile, at most 2–4 near tile/face borders).
pub fn tiles_for_triangle(
  basis: &Matrix3<f32>,
  corners: [Vector3<f32>; 3],
  spacing: f32,
) -> Vec<TileId> {
  let level = level_for_spacing(spacing);
  if level == 0 {
    return Vec::new(); // Level 0 is permanently pinned for all 6 faces
  }
  let grid = 1u16 << level;
  let mut ids = Vec::with_capacity(4);
  // Sample 3 corners + 3 edge midpoints + centroid (+ 1-step border margin for grid_normals)
  let [a, b, c] = corners;
  let probes = [a, b, c, (a + b).normalize(), (b + c).normalize(), (c + a).normalize(), (a + b + c).normalize()];
  for dir in probes {
    let (face, u, v) = dir_to_face_uv(basis * dir);
    let tx = ((u * grid as f32).floor() as i32).clamp(0, grid as i32 - 1) as u16;
    let ty = ((v * grid as f32).floor() as i32).clamp(0, grid as i32 - 1) as u16;
    let id = TileId { face, level, tx, ty };
    if !ids.contains(&id) {
      ids.push(id);
    }
  }
  // If corners span >1 tile on the same face (e.g., coarse patch at edge), cover the 2D bbox on each touched face.
  expand_face_bboxes(ids, grid)
}
```

*(Note: Because each stored tile includes a 2-pixel spherical gutter, vertices inside a tile never touch adjacent tiles for Catmull-Rom interpolation. Only `Planet::grid_normals`'s 1-vertex border ring can step one vertex past the triangle edge, which is covered by expanding `probes` outward by `spacing` along each edge normal!)*

#### Worker Message Protocol Additions (`src/world/planet/jobs.rs`)

| Direction | `kind` | Payload | Purpose |
|---|---|---|---|
| Main → Worker | `"earth_init"` | `base_url: String` | Tells worker where `img/earth/` lives (resolved against `window.location` so relative paths work under subpaths like `/wgpu-test/`). |
| Main → Worker | `"fetch_index"` | `face: u8` | Worker fetches `Range: bytes=0-4155` of `img/earth/{face}.jxlp`, parses `FaceIndex`, and returns raw index bytes + Level-0 slice metadata. |
| Worker → Main | `"index_done"` / `"index_fail"` | `face, bytes` | Main thread parses `FaceIndex` and immediately dispatches the 6 Level-0 `fetch_tile` jobs across workers in parallel. |
| Main → Worker | `"fetch_tile"` | `tile_key: u32, face: u8, offset: f64, length: u32` | Worker runs async `fetch(url, Range)` + `jxl_oxide` 16-bit grayscale decode, stores in worker LRU, and transfers decoded `Uint16Array` (532,512 B) to main thread. |
| Worker → Main | `"tile_done"` / `"tile_fail"` | `tile_key: u32, samples: Uint16Array` | Main thread stores in canonical `EarthTileCache`, records worker affinity (`worker_tiles[slot].insert(tile_key)`), and wakes any jobs in `waiting_tiles`. |
| Main → Worker | `"tile_put"` | `tile_key: u32, samples: Uint16Array` | Sent only when a job is routed to a worker that does not yet have one of its required tiles (copies buffer into that single worker's small LRU). |

#### Worker Async Decode Loop (Non-Blocking)

Inside `WorkerState` (`jobs.rs`):
- `fetch_index` and `fetch_tile` spawn `wasm_bindgen_futures::spawn_local(...)` inside the worker so network I/O overlaps with synchronous `Task::Leaf` / `Task::Grass` builds on the worker's `MessageChannel` queue!
- JXL decode (`jxl-oxide`, `default-features = false`):
  ```rust
  pub fn decode_jxl_tile(bytes: &[u8]) -> Result<Vec<u16>, String> {
    let mut image = jxl_oxide::JxlImage::builder()
      .read(std::io::Cursor::new(bytes))
      .map_err(|e| e.to_string())?;
    // CRITICAL: Request raw linear grayscale so no sRGB/gamma curve corrupts elevations.
    image.request_color_encoding(jxl_oxide::EnumColourEncoding::gray_linear(
      jxl_oxide::WhitePoint::D65,
    ));
    let render = image.render_frame(0).map_err(|e| e.to_string())?;
    let fb = render.image_all_channels();
    if fb.width() != 516 || fb.height() != 516 {
      return Err(format!("unexpected tile size {}x{}", fb.width(), fb.height()));
    }
    Ok(fb.buf().iter().map(|&v| (v.clamp(0.0, 1.0) * 65535.0).round() as u16).collect())
  }
  ```
- **Alternative crate note:** `jxl-rs` (by the libjxl team, with `wasm32` `simd128` support) can be swapped in behind this single `decode_jxl_tile(&[u8]) -> Result<Vec<u16>, String>` function if profiling shows JXL decode latency needs SIMD acceleration.

#### Memory Budget Verification (≤ 64 MB Target)

Each decoded `516 × 516 × u16` tile is `532,512 bytes` (`~0.508 MiB`).

| Cache Tier | Capacity | Memory | Notes |
|---|---|---|---|
| Main-thread pinned Level 0 | 6 tiles | 3.05 MiB | Permanently resident once Earth is loaded |
| Main-thread LRU (Levels 1–4) | 48 tiles | 24.38 MiB | Covers active focus points + recent orbit history |
| Per-worker LRU (e.g. 6–8 workers) | 6 tiles / worker | 3.05 MiB / worker | Tile-affinity routing keeps hit rate high; L0 tiles evicted/re-pushed only if unused |
| **Total (Main + 6 workers)** | **90 tile slots** | **~45.7 MiB** | Well under the 64 MB budget (scales down LRU to 4/worker if `workers > 8` to stay ≤ 55 MiB on 10-core machines!) |

#### Main-Thread Focus Pre-Fetch (Physics & Spawn Sync)

In `Planet::update()` (and `PlanetPreview::update()`), whenever `terrain.source == TerrainSource::RealEarth`:
- For each point in `focus_points` (camera, player, shuttle, vehicle), compute the Level-4 tile directly beneath it (and adjacent tile if within 64 px of a tile edge).
- Call `broker.prefetch_focus(tile_id)` at highest priority so the main thread's `EarthTileCache` holds the exact Level-4 tile before the player/shuttle arrives—keeping `Planet::surface_radius`, `hold_until_ground_loaded`, `rescue_underground`, `Underfoot`, and `plan_airfield` bit-for-bit aligned with the physics collider mesh.

#### Network Error / Offline Fallback

If a `Range` request returns non-206/non-200 or fails:
- `EarthTileBroker` records `failed.insert(tile_id, now_ms())` with a 15-second retry cooldown.
- Waiting `LeafJob`s are released immediately instead of stalling; `EarthTileCache::sample_bicubic_or_coarser` walks `tile_id.parent()` up to pinned Level 0 so terrain still renders cleanly at reduced detail.
- If Level-0 headers themselves fail to load (e.g., `img/earth/*.jxlp` assets absent), `EarthLoadState::Error(msg)` is surfaced in the World Builder UI and sampling gracefully returns `0.0 m` without crashing.

---

### 3.5 World Builder UI, Live Preview & Startup/Save Flow

#### World Builder UI (`src/ui/world_generator.rs`)

1. **Terrain Tab — Left Panel ("Shape"):**
   - Top of `Displacement` (or dedicated top `Source` section):
     `toggle("Terrain source", &[("Procedural", TerrainSource::Procedural), ("Real Earth", TerrainSource::RealEarth)], ...)`
   - **Procedural branch** (`class:hidden` when `RealEarth`):
     Existing `Displacement` (`Strength`, `Mountain Height`, `Rift Depth`, `Shading`), `Plate Boundaries`, and `Mountains & Rifts` accordions untouched.
   - **Real Earth branch** (`class:hidden` when `Procedural`):
     An **Earth Elevation** accordion containing:
     - **Vertical Exaggeration** slider (`1.0×` .. `15.0×`, step `0.25`, default `3.5×`) with live peak readout using `Units::now().length(EarthParams::EVEREST_M * exag)` (e.g., `3.5× · Everest 310 m`).
     - **Fine Detail** slider (`0.0` .. `1.0`, step `0.05`, default `0.30`) controlling sub-12 m micro-relief noise.
     - **Shading** toggle (`Smooth` | `Flat`) bound to `p.terrain.flat_shading`.
     - Subtle loading / error status line while Level-0 tiles initialize on first toggle.
2. **Ground View Bar:**
   - Hide or disable the `Plates` option when `source == TerrainSource::RealEarth`, and automatically switch `ground_view` from `Plates` back to `Biomes` when toggling to Real Earth.
3. **Reset (`WorldGeneratorState::reset`):**
   - `BuilderTab::Terrain` resets `source` and `earth` along with `tectonics` (keeping `biomes`, `climate`, and `vegetation` untouched, matching existing behavior).

#### Live `PlanetPreview` Update (`src/world/planet.rs`)

- In `PlanetPreview::sync()`:
  - When `next.terrain.source == TerrainSource::RealEarth`, call `earth_broker.ensure_level0_started()`.
  - Because `next.terrain != self.params.terrain` triggers both `terrain_pending = true` and `water_pending = true`, switching to Real Earth automatically resamples land, water (`OpenSea` + coast mask), and `ColorMap`!
- In `PlanetPreview::update()`:
  - Gate `terrain_pending` and `water_pending` on `earth_ready`:
    ```rust
    let earth_ready = self.params.terrain.source != TerrainSource::RealEarth
      || self.planet.earth_level0_ready();
    ```
  - This mirrors the existing `self.albedo_job.is_none()` gate: the previous globe remains smoothly visible during the ~150–300 ms one-time Level-0 download, then resamples cleanly into Real Earth with zero blank frames.

#### Cold Boot & Save/Load (`src/main.rs` & `src/game/save.rs`)

- **`GameSave` (`src/game/save.rs`):** Zero struct changes—`GameSave.planet` already serializes `PlanetParams` (including `source` and `earth`).
- **Cold Boot (`async_main` in `src/main.rs`):** If the initial loaded world has `source == TerrainSource::RealEarth`, insert `loading.step("Loading Earth Elevation").await` and await Level-0 readiness before `preview.preload_water` / `preview.preload_land`.
- **Launching a Saved Game (`launch_world` in `src/main.rs`):** If restoring a Real Earth `GameSave`, await Level-0 readiness plus the Level-4 tile(s) at `save.planet_turn().inverse() * Vector3::y()` before calling `spawn::restore` so the shuttle, airfield, and player rest on exact Level-4 ground immediately.
- **Session Persistence:** `EarthTileBroker` lives in a `thread_local!` singleton (identical to `LeafWorkers::shared()`), so switching between Builder ↔ Game ↔ Menu never re-downloads Level-0 or recently cached tiles.

---

## 4. Risks, Edge Cases & Verification Checklist

### Key Risks & Mitigations

| Risk / Edge Case | Impact | Mitigation |
|---|---|---|
| **Moksha's tilted `SkyParams::axis()` (~54° off `+Y`)** | Earth tilted sideways; Sahara at South Pole; World Builder sideways. | Apply `planet_to_earth_matrix()` (`y_earth = SkyParams::axis()`, `z_earth = NOON`, `x_earth = north × prime`) before cubemap lookup. |
| **HTTP `Range` support / CORS / Compression** | Some static servers/proxies compress or ignore `Range` on unknown extensions, returning full 206-less `200 OK` files. | Verify `trunk serve` and GitHub Pages return `206 Partial Content` for `.jxlp` (GitHub Pages supports `Range` on static files; avoid gzip content-encoding on `.jxlp` since JXL is already compressed!). Anything but `206` is an error, `200` included (§0). |
| **JXL Color Management / Gamma Corruption** | Decoding with default sRGB transfer applies nonlinear gamma to linear elevation `u16` values, shifting sea level (`3000`) and distorting heights! | Encode tiles as linear 16-bit grayscale AND call `image.request_color_encoding(EnumColourEncoding::gray_linear(WhitePoint::D65))` in `jxl-oxide`. Assert `raw == 3000` decodes back to `3000 ± 0` in unit test. |
| **Beach (`inland = 4%`) swallowing low-lying continents** | At 100% = Everest (`8,849 m`), `4%` = `354 m`, painting Amazon/Florida/Netherlands as sand. | Scale beach ceiling by `0.1×` (`~35 m` real) in `RealEarth` mode inside `TerrainSampler::ground()`. |
| **Main-thread vs Worker Height Drift** | If main thread reads L0 while worker collider uses L4, `surface_radius()` and `rescue_underground()` disagree with collider by tens of metres. | Main thread holds canonical `EarthTileCache` updated from every worker decode + focus L4 pre-fetch. |
| **`LAST_SEA` stale cache on toggle** | Toggling Procedural ↔ Real Earth reuses wrong `OpenSea` mask if keyed only on `TectonicParams`. | Key `LAST_SEA` on `SeaShapeKey::Procedural(TectonicParams) \| RealEarth`. |
| **Cube corner / face seam continuity** | Visible ridges or cracks along the 12 cube edges or 8 cube corners (e.g. near ±45° lat / ±45° lon). | Offline generator samples the 2-px gutter on the true unit sphere; runtime `sample_tile_bicubic` uses pixel-center formula `u * W - 0.5` with `ix ∈ [1..=513]`. |
| **Sun east/west direction quirk** | Pre-existing `SkyParams::turn()` rotates the sun counterclockwise around `axis()` (subsolar point moves eastward). | Documented as existing Moksha sky behavior; keep `sky.rs` untouched in this feature (can be flipped separately if desired). |
| **Wasm linear memory growth across 10 workers** | Wasm linear memory never shrinks; large per-worker tile caches bloat RAM. | Cap worker LRU to 6 tiles (~3 MiB) when `workers <= 8` and 4 tiles (~2 MiB) when `workers > 8`; verify total via Moksha's existing `worker_memory()` metric in `PerfOverlay`. |

### Verification Checklist

- [ ] **Binary Parser & Round-Trip Unit Test (`src/world/planet/earth.rs`):**
  - Parse valid `MKDM` header/index (64 + 4,092 bytes), reject bad magic/version/face_id/truncated index.
  - Decode a real 516×516 16-bit grayscale `.jxl` test fixture with `jxl-oxide` and verify exact `u16` round-trip at `raw = 3,000` (`0.0 m` sea level at `elev_scale = 4.0`), `raw = 0` (`-12,000 m`), and Everest peak.
- [ ] **Orientation & Geography Sanity Check:**
  - Confirm North Pole (`SkyParams::axis()`) samples Arctic Ocean (~`-4,000 m` real) and South Pole (`-SkyParams::axis()`) samples Antarctic ice sheet (`~+2,800 m` real).
  - Confirm Mt. Everest (`27.988° N, 86.925° E`) returns `~8,250–8,400 m` real (`~289–294 m` at `3.5×`).
  - Confirm Mariana Trench (`11.37° N, 142.59° E`) returns `~-10,500 to -11,000 m` real (`~-370 to -385 m` at `3.5×`).
  - Visually confirm in World Builder: Africa/Europe upright in center, Americas on the left (West), Asia/Australia on the right (East), no horizontal mirroring.
- [ ] **Pole, Cube-Edge & Tile-Seam Continuity Test:**
  - Walk densely (`step = 1e-4 rad`) across all 12 cube-face boundaries, all 8 cube corners, and internal Level-4 tile borders; assert no discontinuous height jump or normal crease.
- [ ] **Coastline, Ocean Waves & Inland Lakes Check:**
  - Verify `0.0 m` coastlines match continents cleanly without sandy inland lowlands (Amazon/Europe/Florida green, Sahara desert, Greenland/Antarctica snow).
  - Verify open oceans have waves that fade smoothly at beaches (`shore_mask`) while Caspian Sea & Great Lakes remain calm flat lakes (`OpenSea`).
- [ ] **Physics, Spawn & Airfield Grading Check:**
  - Spawn on sloped terrain (e.g., Alps or Rockies), place airfield via `plan_airfield`, land shuttle, walk on foot and drive car—verify zero underground pops (`rescue_underground`), flat graded runway, and exact match between visual mesh and Rapier collider (`show_collision` overlay).
- [ ] **Procedural Mode Non-Regression & Round-Trip Toggle Check:**
  - Confirm default `Procedural` mode produces bit-identical elevations, biomes, `OpenSea` masks, and `GroundView::Plates` as before.
  - Toggle `Procedural` → `Real Earth` → `Procedural` in the World Builder and verify all procedural tectonics sliders (`seed`, `plate_count`, `ridge`, etc.) and `EarthParams` (`exaggeration`, `micro_detail`) are preserved intact across switches.
- [ ] **Save/Load & Backwards Compatibility Check:**
  - Load pre-existing `localStorage` worlds and `GameSave` JSON without `source`/`earth` fields → loads cleanly as `Procedural`.
  - Save a Real Earth world & gameplay save → reload page → boots directly into Real Earth with exact exaggeration and spawn position.
- [ ] **Memory & Streaming Performance Check:**
  - Orbit globally and zoom down to ground level across multiple continents; inspect `PerfOverlay` (`worker_memory()`) and browser DevTools Memory/Network tabs:
    - Confirm HTTP `206 Partial Content` per tile (never downloading entire `.jxlp` files).
    - Confirm each `TileId` is fetched once (no duplicate requests across workers).
    - Confirm total tile cache RAM stays within ≤ 64 MB and frame times stay smooth during streaming.
