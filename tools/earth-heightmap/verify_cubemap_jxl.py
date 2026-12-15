#!/usr/bin/env python3
"""
verify_cubemap_jxl.py

Verifies the 6 multi-resolution progressive tiled cubemap JPEG XL files:
  - Container boxes (lod0..lod{N-2}, jxlp, hidx) and jxlinfo
  - Standalone HTTP Range decoding across all LOD levels
  - Intra-tile Squeeze progressive partial decoding
  - Parent-child quadtree consistency (LOD 0 vs 2x2 avg of LOD 1)
  - All 12 cube-edge seams (aligned vs flipped MAE)
  - Renders a 4x3 cubemap cross preview PNG
"""

import argparse
import json
import os
import shutil
import struct
import subprocess
import tempfile
import time
import numpy as np
from PIL import Image, ImageDraw

SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
RANGE_DEC = os.path.join(SCRIPT_DIR, "jxl_range_decode")
FACES = ["posx", "negx", "posy", "negy", "posz", "negz"]


def find_tool(name: str) -> str:
    found = shutil.which(name)
    if not found:
        raise FileNotFoundError(f"Required tool `{name}` not found on PATH (install libjxl-tools)")
    return found


def read_pgm_u16(path: str) -> np.ndarray:
    with open(path, "rb") as f:
        header = []
        while len(header) < 4:
            line = f.readline().decode().strip()
            if not line.startswith("#"):
                header.extend(line.split())
        w, h, _ = int(header[1]), int(header[2]), int(header[3])
        return np.frombuffer(f.read(), dtype=">u2").reshape(h, w)


def decode_quantized_to_meters(q: np.ndarray, bits: int) -> np.ndarray:
    if bits == 9:
        v = q.astype(np.float32) - 255.0
        return np.where(v >= 0.0, v * (6400.0 / 255.0), v * (8000.0 / 255.0))
    maxv = float((1 << bits) - 1)
    return -8000.0 + (q.astype(np.float32) / maxv) * 14400.0


def decode_standalone_range(djxl: str, jxl_path: str, offset: int, length: int, partial_frac: float = 1.0) -> np.ndarray:
    n = max(64, int(length * partial_frac))
    with tempfile.TemporaryDirectory() as td:
        tmp_jxl = os.path.join(td, "tile.jxl")
        tmp_pgm = os.path.join(td, "tile.pgm")
        with open(jxl_path, "rb") as f:
            f.seek(offset)
            open(tmp_jxl, "wb").write(f.read(n))
        cmd = [djxl, tmp_jxl, tmp_pgm, "--quiet"]
        if partial_frac < 1.0:
            cmd.append("--allow_partial_files")
        subprocess.run(cmd, check=True)
        return read_pgm_u16(tmp_pgm)


def decode_jxlp_range(jxl_path: str, hdr: dict, tile: dict, T: int) -> np.ndarray:
    with tempfile.TemporaryDirectory() as td:
        tmp_raw = os.path.join(td, "tile.u16")
        subprocess.run(
            [RANGE_DEC, jxl_path, str(hdr["offset"]), str(hdr["length"]),
             str(tile["payload_offset"]), str(tile["payload_length"]), tmp_raw, "1"],
            capture_output=True, text=True, check=True,
        )
        return np.fromfile(tmp_raw, dtype="<u2").reshape(T, T)


def colorize_meters(elev_m: np.ndarray) -> np.ndarray:
    h, w = elev_m.shape
    rgb = np.zeros((h, w, 3), dtype=np.uint8)
    ocean = elev_m < -0.5
    t_oc = np.clip((elev_m[ocean] + 8000.0) / 8000.0, 0.0, 1.0)
    rgb[ocean, 0] = np.clip(5 + 35 * (t_oc ** 2.2), 0, 255).astype(np.uint8)
    rgb[ocean, 1] = np.clip(18 + 135 * (t_oc ** 1.6), 0, 255).astype(np.uint8)
    rgb[ocean, 2] = np.clip(65 + 160 * (t_oc ** 1.0), 0, 255).astype(np.uint8)
    rgb[(elev_m >= -0.5) & (elev_m <= 0.5)] = [48, 130, 145]
    land = elev_m > 0.5
    t_la = np.clip(elev_m[land] / 6400.0, 0.0, 1.0)
    stops = np.array([0.0, 0.18, 0.45, 0.72, 1.0], dtype=np.float32)
    rgb[land, 0] = np.interp(t_la, stops, [38, 155, 152, 188, 252]).astype(np.uint8)
    rgb[land, 1] = np.interp(t_la, stops, [115, 165, 112, 180, 252]).astype(np.uint8)
    rgb[land, 2] = np.interp(t_la, stops, [50, 82, 74, 172, 255]).astype(np.uint8)
    return rgb


def verify_face_boxes(jxl_path: str, num_lods: int, finest_tiles: int):
    fsz = os.path.getsize(jxl_path)
    box_counts = {}
    hidx_bytes = None
    with open(jxl_path, "rb") as f:
        pos = 0
        while pos + 8 <= fsz:
            f.seek(pos)
            bsz, btype_b = struct.unpack(">I4s", f.read(8))
            hl = 8
            if bsz == 1:
                bsz = struct.unpack(">Q", f.read(8))[0]
                hl = 16
            elif bsz == 0:
                bsz = fsz - pos
            btype = btype_b.decode("latin1")
            box_counts[btype] = box_counts.get(btype, 0) + 1
            if btype == "hidx":
                hidx_bytes = f.read(bsz - hl)
            pos += bsz
    for l in range(num_lods - 1):
        assert box_counts.get(f"lod{l}", 0) == 1, f"{jxl_path}: missing box lod{l}"
    assert box_counts.get("jxlp", 0) in (finest_tiles, finest_tiles + 1)
    assert hidx_bytes is not None and len(json.loads(hidx_bytes.decode("utf-8"))["lods"]) == num_lods


def main():
    ap = argparse.ArgumentParser(description="Verify multi-LOD progressive cubemap JXL files and seams.")
    ap.add_argument("--cubemap-dir", default=os.path.join(SCRIPT_DIR, "output", "cubemap"))
    ap.add_argument("--jxlinfo", default=None, help="Path to jxlinfo binary (default: PATH)")
    ap.add_argument("--djxl", default=None, help="Path to djxl binary (default: PATH)")
    args = ap.parse_args()

    jxlinfo = args.jxlinfo or find_tool("jxlinfo")
    djxl = args.djxl or find_tool("djxl")
    manifest_path = os.path.join(args.cubemap_dir, "cubemap_manifest.json")
    cross_png = os.path.join(args.cubemap_dir, "cubemap_cross_preview.png")

    with open(manifest_path, "r") as f:
        m = json.load(f)

    enc = m["encoding"]
    bits, S, T, num_lods = enc["bits_per_sample"], enc["face_size"], enc["tile_size"], enc["num_lods"]
    lod1_faces_m = {}

    for face in FACES:
        fm = m["faces"][face]
        jxl_path = os.path.join(args.cubemap_dir, f"{face}.jxl")
        fsz = os.path.getsize(jxl_path)
        hdr = fm["codestream_header"]

        subprocess.run([jxlinfo, jxl_path], capture_output=True, text=True, check=True)
        verify_face_boxes(jxl_path, num_lods, fm["lods"][-1]["tile_count"])

        t0_lod0 = fm["lods"][0]["tiles"][0]
        q_l0 = decode_standalone_range(djxl, jxl_path, t0_lod0["payload_offset"], t0_lod0["payload_length"])
        m_l0 = decode_quantized_to_meters(q_l0, bits)
        q_part = decode_standalone_range(djxl, jxl_path, t0_lod0["payload_offset"], t0_lod0["payload_length"], partial_frac=0.75)
        mae_part = float(np.mean(np.abs(m_l0 - decode_quantized_to_meters(q_part, bits))))

        l1_full = np.empty((T * 2, T * 2), dtype=np.float32)
        for ti in fm["lods"][1]["tiles"]:
            tm = decode_quantized_to_meters(decode_standalone_range(djxl, jxl_path, ti["payload_offset"], ti["payload_length"]), bits)
            l1_full[ti["y0"]:ti["y0"]+T, ti["x0"]:ti["x0"]+T] = tm
        quadtree_err = float(np.mean(np.abs(l1_full.reshape(T, 2, T, 2).mean(axis=(1, 3)) - m_l0)))
        assert quadtree_err < 3.0
        lod1_faces_m[face] = l1_full

        lod_times = []
        for l in range(2, num_lods):
            li = fm["lods"][l]
            best = max(li["tiles"], key=lambda t: t["max_elev_m"] - t["min_elev_m"])
            ts = time.time()
            q = decode_standalone_range(djxl, jxl_path, best["payload_offset"], best["payload_length"]) if li["standalone_jxl"] else decode_jxlp_range(jxl_path, hdr, best, T)
            dt_ms = (time.time() - ts) * 1000.0
            tm = decode_quantized_to_meters(q, bits)
            assert abs(float(tm.min()) - best["min_elev_m"]) <= 5.0
            assert abs(float(tm.max()) - best["max_elev_m"]) <= 5.0
            lod_times.append(f"L{l}={best['payload_length']/1024:.0f}KB/{dt_ms:.0f}ms")

        print(f"[PASS] {face}.jxl ({fsz/1024/1024:5.2f} MB) | L0={t0_lod0['payload_length']/1024:5.1f}KB (75% partial MAE={mae_part:4.1f}m) | L0<->L1 MAE={quadtree_err:.2f}m | {' '.join(lod_times)}")

    edge_pairs = [
        ("posz right  <-> posx left  ", lod1_faces_m["posz"][:, -1], lod1_faces_m["posx"][:, 0]),
        ("posx right  <-> negz left  ", lod1_faces_m["posx"][:, -1], lod1_faces_m["negz"][:, 0]),
        ("negz right  <-> negx left  ", lod1_faces_m["negz"][:, -1], lod1_faces_m["negx"][:, 0]),
        ("negx right  <-> posz left  ", lod1_faces_m["negx"][:, -1], lod1_faces_m["posz"][:, 0]),
        ("posy bottom <-> posz top   ", lod1_faces_m["posy"][-1, :], lod1_faces_m["posz"][0, :]),
        ("posy top    <-> negz top*  ", lod1_faces_m["posy"][0, :],  lod1_faces_m["negz"][0, ::-1]),
        ("posy right  <-> posx top*  ", lod1_faces_m["posy"][:, -1], lod1_faces_m["posx"][0, ::-1]),
        ("posy left   <-> negx top   ", lod1_faces_m["posy"][:, 0],  lod1_faces_m["negx"][0, :]),
        ("negy top    <-> posz bottom", lod1_faces_m["negy"][0, :],  lod1_faces_m["posz"][-1, :]),
        ("negy bottom <-> negz bot*  ", lod1_faces_m["negy"][-1, :], lod1_faces_m["negz"][-1, ::-1]),
        ("negy right  <-> posx bottom", lod1_faces_m["negy"][:, -1], lod1_faces_m["posx"][-1, :]),
        ("negy left   <-> negx bot*  ", lod1_faces_m["negy"][:, 0],  lod1_faces_m["negx"][-1, ::-1]),
    ]
    for label, a, b in edge_pairs:
        mae = float(np.mean(np.abs(a - b)))
        rev_mae = float(np.mean(np.abs(a - b[::-1])))
        assert mae < 150.0 and mae < rev_mae * 0.25, f"SEAM MISMATCH on {label}"
        print(f"  [PASS] {label}: MAE={mae:6.2f}m (vs flipped {rev_mae:7.1f}m)")

    tile_px = 512
    canvas = Image.new("RGB", (tile_px * 4, tile_px * 3), (12, 16, 24))
    draw = ImageDraw.Draw(canvas)
    for face, (gx, gy, caption) in {
        "posy": (1, 0, "+Y North Pole"),
        "negx": (0, 1, "-X Americas (-90W)"),
        "posz": (1, 1, "+Z Prime Meridian (0E)"),
        "posx": (2, 1, "+X Asia / Indian (+90E)"),
        "negz": (3, 1, "-Z Pacific (+/-180)"),
        "negy": (1, 2, "-Y South Pole"),
    }.items():
        im = Image.fromarray(colorize_meters(lod1_faces_m[face]), mode="RGB").resize((tile_px, tile_px), Image.Resampling.LANCZOS)
        x0, y0 = gx * tile_px, gy * tile_px
        canvas.paste(im, (x0, y0))
        draw.rectangle([x0, y0, x0 + tile_px - 1, y0 + tile_px - 1], outline=(220, 235, 255), width=1)
        draw.rectangle([x0 + 6, y0 + 6, x0 + 195, y0 + 26], fill=(10, 14, 22))
        draw.text((x0 + 12, y0 + 10), caption, fill=(240, 248, 255))
    canvas.save(cross_png)
    print(f"ALL CUBEMAP VERIFICATIONS PASSED! Preview: {cross_png}")


if __name__ == "__main__":
    main()
