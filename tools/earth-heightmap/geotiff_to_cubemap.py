#!/usr/bin/env python3
"""
geotiff_to_cubemap.py

Converts 16 NASA Blue Marble Next Generation GeoTIFFs (8 topo + 8 bathy) via
exact unit-sphere projection into 6 multi-resolution, tiled, Squeeze-progressive
ISO/IEC 18181-2 JPEG XL cubemap face files + a unified `cubemap_manifest.json`.
"""

import argparse
import json
import os
import subprocess
import sys
import tempfile
import time
import numpy as np
from osgeo import gdal

gdal.UseExceptions()

SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
C_BIN = os.path.join(SCRIPT_DIR, "sphere_to_cubemap_jxl")
FACES = ["posx", "negx", "posy", "negy", "posz", "negz"]
COLS = ["A", "B", "C", "D"]
ROWS = ["1", "2"]


def assemble_spherical_grid(topo_dir: str, bathy_dir: str, eq_bin_path: str):
    t0 = time.time()
    W, H = 43200, 21600
    mm = np.memmap(eq_bin_path, dtype="<u2", mode="w+", shape=(H, W))
    for ri, r in enumerate(ROWS):
        y_off = ri * 10800
        for ci, c in enumerate(COLS):
            x_off = ci * 10800
            key = f"{c}{r}"
            topo = gdal.Open(os.path.join(topo_dir, f"gebco_08_rev_elev_{key}_grey_geo.tif")).ReadAsArray()
            bathy = gdal.Open(os.path.join(bathy_dir, f"gebco_08_rev_bath_{key}_grey_geo.tif")).ReadAsArray()
            mm[y_off : y_off + 10800, x_off : x_off + 10800] = np.where(
                topo > 0, 255 + topo.astype(np.uint16), bathy.astype(np.uint16)
            )
            del topo, bathy
            print(f"[stage 1/3] Loaded & merged NASA quadrant {key} into spherical grid", flush=True)
    mm.flush()
    del mm
    print(f"[stage 1/3] Assembled 43200x21600 spherical lookup grid in {time.time() - t0:.1f}s", flush=True)


def build_unified_manifest(out_dir: str, args) -> dict:
    faces_meta = {}
    total_bytes = 0
    lod_totals = {}
    num_lods = 0
    for f in FACES:
        with open(os.path.join(out_dir, f"{f}.jxl.json"), "r") as fp:
            fm = json.load(fp)
        fsz = os.path.getsize(os.path.join(out_dir, f"{f}.jxl"))
        fm["file_size_bytes"] = fsz
        total_bytes += fsz
        num_lods = fm["num_lods"]
        for li in fm["lods"]:
            k = li["lod"]
            if k not in lod_totals:
                lod_totals[k] = {
                    "lod": k,
                    "resolution_per_face": li["resolution"],
                    "tile_size": li["tile_size"],
                    "tiles_per_face_axis": li["tiles_per_axis"],
                    "tiles_per_face": li["tile_count"],
                    "total_tiles_6_faces": li["tile_count"] * 6,
                    "standalone_jxl": li["standalone_jxl"],
                    "box_type": li["box_type"],
                    "total_payload_bytes_6_faces": 0,
                }
            lod_totals[k]["total_payload_bytes_6_faces"] += li["total_payload_bytes"]
        faces_meta[f] = fm

    maxv = (1 << args.bits) - 1
    if args.bits == 9:
        sea_int, sea_norm = 255, 255.0 / 511.0
        wgsl = "fn decode_elevation_m(h: f32) -> f32 { let d = h * 511.0 - 255.0; return select(d * (8000.0 / 255.0), d * (6400.0 / 255.0), d >= 0.0); }"
        mapping_desc = "Piecewise exact 9-bit (0..254 ocean -8000..0m, 255 exact 0m, 256..510 land 0..+6400m)"
    else:
        sea_int, sea_norm = round((8000.0 / 14400.0) * maxv), 8000.0 / 14400.0
        wgsl = "fn decode_elevation_m(h: f32) -> f32 { return mix(-8000.0, 6400.0, h); }"
        mapping_desc = f"Strictly linear {args.bits}-bit [-8000.0 m .. +6400.0 m], step = {14400.0 / maxv:.4f} m (sea level 0.0m = {sea_int}/{maxv})"

    manifest = {
        "format": "ISO/IEC 18181-2 Multi-Resolution Tiled Progressive Cubemap Heightmap (6 JPEG XL files)",
        "total_size_bytes": total_bytes,
        "lod_pyramid_summary": [lod_totals[k] for k in sorted(lod_totals.keys())],
        "projection": {
            "type": "Gnomonic Spherical Cubemap (WebGPU texture_cube convention, Y-up right-handed)",
            "sphere_orientation": {
                "+Y": "+90 deg N (North Pole)", "-Y": "-90 deg S (South Pole)",
                "+Z": "0 deg E (Prime Meridian)", "+X": "+90 deg E (Asia/Indian)",
                "-X": "-90 deg W (Americas)", "-Z": "+/-180 deg (Pacific)",
            },
            "face_order": FACES,
            "face_uv_to_dir": {
                "posx": "[+1, -v, -u]", "negx": "[-1, -v, +u]",
                "posy": "[+u, +1, +v]", "negy": "[+u, -1, -v]",
                "posz": "[+u, -v, +1]", "negz": "[-u, -v, -1]",
            },
            "texel_center_uv": "u = ((px + 0.5) / res) * 2.0 - 1.0, v = ((py + 0.5) / res) * 2.0 - 1.0",
        },
        "encoding": {
            "face_size": args.face_size, "tile_size": args.tile_size, "num_lods": num_lods,
            "progressive_tiles": True, "bits_per_sample": args.bits, "max_sample_value": maxv,
            "color_space": "Linear Grayscale (D65)", "lossless": True,
            "min_elevation_m": -8000.0, "max_elevation_m": 6400.0,
            "sea_level_integer": sea_int, "sea_level_normalized": sea_norm,
            "mapping": mapping_desc, "wgsl_decode": wgsl,
        },
        "faces": faces_meta,
    }
    with open(os.path.join(out_dir, "cubemap_manifest.json"), "w") as fp:
        json.dump(manifest, fp, indent=2)
    return manifest


def main():
    ap = argparse.ArgumentParser(description="Convert 16 NASA GeoTIFFs via spherical projection into 6 multi-LOD progressive cubemap JXL files.")
    ap.add_argument("--topo-dir", default=os.path.join(SCRIPT_DIR, "raw", "topo"))
    ap.add_argument("--bathy-dir", default=os.path.join(SCRIPT_DIR, "raw", "bathy"))
    ap.add_argument("--out-dir", default=os.path.join(SCRIPT_DIR, "output", "cubemap"))
    ap.add_argument("--face-size", type=int, default=8192)
    ap.add_argument("--tile-size", type=int, default=512)
    ap.add_argument("--bits", type=int, default=12, choices=[9, 10, 12, 16])
    ap.add_argument("--effort", type=int, default=3)
    ap.add_argument("--keep-eq", action="store_true")
    args = ap.parse_args()

    if not os.path.exists(C_BIN):
        sys.exit(f"Compiled binary missing: {C_BIN}. Run `make build` first.")

    os.makedirs(args.out_dir, exist_ok=True)
    t_total = time.time()
    eq_path = os.path.join(args.out_dir, "spherical_eq_43200x21600_v9.bin") if args.keep_eq else os.path.join(tempfile.gettempdir(), f"earth_eq_v9_{os.getpid()}.bin")
    try:
        assemble_spherical_grid(args.topo_dir, args.bathy_dir, eq_path)
        subprocess.run([
            C_BIN, "--input-eq", eq_path, "--out-dir", args.out_dir,
            "--face-size", str(args.face_size), "--tile-size", str(args.tile_size),
            "--bits", str(args.bits), "--effort", str(args.effort),
        ], check=True)
        m = build_unified_manifest(args.out_dir, args)
        print(f"DONE in {time.time() - t_total:.1f}s -> {args.out_dir} ({m['total_size_bytes']/1024/1024:.2f} MB across 6 faces)")
    finally:
        if not args.keep_eq and os.path.exists(eq_path):
            os.remove(eq_path)


if __name__ == "__main__":
    main()
