#!/usr/bin/env python3
"""
build_earth_heightmap.py

Combines all 16 NASA Blue Marble Next Generation (GEBCO 08) 1 km/pixel GeoTIFFs
into a single lossless, tiled, progressive ISO/IEC 18181-2 JPEG XL equirectangular
heightmap (43200x21600, 9-bit Linear Grayscale, exact sea level 255).
"""

import argparse
import json
import os
import struct
import subprocess
import sys
import time
import numpy as np
from osgeo import gdal

gdal.UseExceptions()

SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
ENCODER_BIN = os.path.join(SCRIPT_DIR, "jxl_tiled_encoder")

W = 43200
H = 21600
TILE_W = 1350
TILE_H = 1350
NX = W // TILE_W  # 32
NY = H // TILE_H  # 16
OV_SCALE = 8
OW = W // OV_SCALE  # 5400
OH = H // OV_SCALE  # 2700
BITS = 9
COLS = ["A", "B", "C", "D"]
ROWS = ["1", "2"]


def open_nasa_datasets(topo_dir: str, bathy_dir: str):
    topo_ds, bathy_ds = {}, {}
    for c in COLS:
        for r in ROWS:
            key = f"{c}{r}"
            topo_ds[key] = gdal.Open(os.path.join(topo_dir, f"gebco_08_rev_elev_{key}_grey_geo.tif"))
            bathy_ds[key] = gdal.Open(os.path.join(bathy_dir, f"gebco_08_rev_bath_{key}_grey_geo.tif"))
    return topo_ds, bathy_ds


def combine_to_v9(topo: np.ndarray, bathy: np.ndarray) -> np.ndarray:
    return np.where(topo > 0, 255 + topo.astype(np.uint16), bathy.astype(np.uint16))


def v9_to_u16_scaled(v9: np.ndarray) -> np.ndarray:
    return ((v9.astype(np.uint32) * 65535 + 255) // 511).astype("<u2")


def v9_to_meters(v9: np.ndarray) -> np.ndarray:
    v = v9.astype(np.float32) - 255.0
    return np.where(v >= 0.0, v * (6400.0 / 255.0), v * (8000.0 / 255.0))


def meters_to_v9(m: np.ndarray) -> np.ndarray:
    v = np.where(m >= 0.0, 255.0 + m * (255.0 / 6400.0), 255.0 + m * (255.0 / 8000.0))
    return np.rint(v).clip(0, 510).astype(np.uint16)


def build_overview_1_8(topo_ds, bathy_ds) -> np.ndarray:
    t0 = time.time()
    overview_v9 = np.empty((OH, OW), dtype=np.uint16)
    block_w, block_h = 10800 // OV_SCALE, 10800 // OV_SCALE
    for ri, r in enumerate(ROWS):
        for ci, c in enumerate(COLS):
            key = f"{c}{r}"
            for chunk_idx in range(10):
                y_src = chunk_idx * 1080
                topo = topo_ds[key].ReadAsArray(0, y_src, 10800, 1080)
                bathy = bathy_ds[key].ReadAsArray(0, y_src, 10800, 1080)
                m = v9_to_meters(combine_to_v9(topo, bathy))
                m_avg = m.reshape(135, 8, 1350, 8).mean(axis=(1, 3))
                y_dst = ri * block_h + chunk_idx * 135
                x_dst = ci * block_w
                overview_v9[y_dst : y_dst + 135, x_dst : x_dst + 1350] = meters_to_v9(m_avg)
            print(f"[overview] Processed NASA tile {key}", flush=True)
    print(f"[overview] Built 5400x2700 1:8 overview in {time.time() - t0:.1f}s", flush=True)
    return overview_v9


def main():
    ap = argparse.ArgumentParser(description="Build single 43200x21600 tiled progressive equirectangular JPEG XL heightmap.")
    ap.add_argument("--topo-dir", default=os.path.join(SCRIPT_DIR, "raw", "topo"))
    ap.add_argument("--bathy-dir", default=os.path.join(SCRIPT_DIR, "raw", "bathy"))
    ap.add_argument("--out-dir", default=os.path.join(SCRIPT_DIR, "output"))
    ap.add_argument("--effort", type=int, default=3)
    ap.add_argument("--tile-responsive", type=int, default=0, choices=[0, 1])
    args = ap.parse_args()

    if not os.path.exists(ENCODER_BIN):
        sys.exit(f"Compiled encoder missing: {ENCODER_BIN}. Run `make build` first.")

    os.makedirs(args.out_dir, exist_ok=True)
    out_jxl = os.path.join(args.out_dir, "earth_topo_bathy_43200x21600.jxl")
    out_raw_json = os.path.join(args.out_dir, "earth_topo_bathy_43200x21600.ranges.tmp.json")
    out_manifest = os.path.join(args.out_dir, "earth_topo_bathy_43200x21600.jxl.json")

    t_start = time.time()
    topo_ds, bathy_ds = open_nasa_datasets(args.topo_dir, args.bathy_dir)
    overview_u16 = v9_to_u16_scaled(build_overview_1_8(topo_ds, bathy_ds))

    proc = subprocess.Popen([ENCODER_BIN, out_jxl, out_raw_json], stdin=subprocess.PIPE)
    assert proc.stdin is not None
    proc.stdin.write(struct.pack("<8I", W, H, TILE_W, TILE_H, OV_SCALE, args.effort, args.tile_responsive, BITS))
    proc.stdin.write(overview_u16.tobytes())
    proc.stdin.flush()
    del overview_u16

    tile_stats = []
    for ty in range(NY):
        lat_max = 90.0 - ty * (180.0 / NY)
        lat_min = 90.0 - (ty + 1) * (180.0 / NY)
        nasa_row = ROWS[ty // 8]
        local_y = (ty % 8) * TILE_H
        for ci, nasa_col in enumerate(COLS):
            key = f"{nasa_col}{nasa_row}"
            topo_strip = topo_ds[key].ReadAsArray(0, local_y, 10800, TILE_H)
            bathy_strip = bathy_ds[key].ReadAsArray(0, local_y, 10800, TILE_H)
            v9_strip = combine_to_v9(topo_strip, bathy_strip)
            del topo_strip, bathy_strip
            for sub_x in range(8):
                tx = ci * 8 + sub_x
                tile_v9 = np.ascontiguousarray(v9_strip[:, sub_x * TILE_W : (sub_x + 1) * TILE_W])
                vmin, vmax = int(tile_v9.min()), int(tile_v9.max())
                min_m = float((vmin - 255) * (6400.0 / 255.0) if vmin >= 255 else (vmin - 255) * (8000.0 / 255.0))
                max_m = float((vmax - 255) * (6400.0 / 255.0) if vmax >= 255 else (vmax - 255) * (8000.0 / 255.0))
                tile_stats.append({
                    "name": f"tile_x{tx:02d}_y{ty:02d}",
                    "tx": tx, "ty": ty, "nasa_source_tile": key,
                    "x0": tx * TILE_W, "y0": ty * TILE_H, "width": TILE_W, "height": TILE_H,
                    "lon_min": round(-180.0 + tx * (360.0 / NX), 6),
                    "lon_max": round(-180.0 + (tx + 1) * (360.0 / NX), 6),
                    "lat_min": round(lat_min, 6), "lat_max": round(lat_max, 6),
                    "min_v9": vmin, "max_v9": vmax,
                    "min_elev_m": round(min_m, 2), "max_elev_m": round(max_m, 2),
                    "has_land": vmax > 255, "has_ocean": vmin < 255,
                })
                proc.stdin.write(v9_to_u16_scaled(tile_v9).tobytes())
            del v9_strip
        proc.stdin.flush()

    proc.stdin.close()
    if proc.wait() != 0:
        sys.exit("jxl_tiled_encoder failed")

    with open(out_raw_json, "r") as f:
        ranges = json.load(f)
    os.remove(out_raw_json)

    merged_tiles = [{**s, **{k: r[k] for k in ("box_offset", "box_length", "payload_offset", "payload_length")}}
                    for s, r in zip(tile_stats, ranges["tiles"])]

    file_size = os.path.getsize(out_jxl)
    manifest = {
        "format": "ISO/IEC 18181-2 JPEG XL Tiled Progressive Heightmap",
        "file": os.path.basename(out_jxl),
        "file_size_bytes": file_size,
        "source": {
            "dataset": "NASA Blue Marble: Next Generation — GEBCO 08 Topography & Bathymetry (1 km/pixel, tiled GeoTIFFs A1..D2)",
            "url": "https://science.nasa.gov/earth/earth-observatory/blue-marble-next-generation/topography-bathymetry-maps/",
            "projection": "Equirectangular (Plate Carree, WGS84)",
            "bounds_deg": {"lon_min": -180.0, "lon_max": 180.0, "lat_min": -90.0, "lat_max": 90.0},
            "pixel_size_deg": 360.0 / W,
        },
        "encoding": {
            "width": W, "height": H, "bits_per_sample": BITS, "max_sample_value": 511,
            "used_value_range": [0, 510], "color_space": "Linear Grayscale (D65)", "lossless": True,
            "codestream_level": 10, "sea_level_v9": 255, "sea_level_normalized": 255.0 / 511.0,
            "min_elevation_m": -8000.0, "max_elevation_m": 6400.0,
            "decode_formula": {
                "wgsl": "fn decode_elevation_m(h: f32) -> f32 { let d = h * 511.0 - 255.0; return select(d * (8000.0 / 255.0), d * (6400.0 / 255.0), d >= 0.0); }",
            },
        },
        "tiling": {
            "tile_width": TILE_W, "tile_height": TILE_H, "tiles_x": NX, "tiles_y": NY,
            "tile_count": NX * NY, "internal_jxl_group_size": 256,
        },
        "codestream_header": ranges["codestream_header"],
        "overview": ranges["overview"],
        "tiles": merged_tiles,
    }
    with open(out_manifest, "w") as f:
        json.dump(manifest, f, indent=2)
    print(f"DONE in {time.time() - t_start:.1f}s -> {out_jxl} ({file_size/1024/1024:.2f} MB)")


if __name__ == "__main__":
    main()
