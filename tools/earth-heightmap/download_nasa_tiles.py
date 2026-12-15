#!/usr/bin/env python3
"""
download_nasa_tiles.py

Downloads all 16 high-resolution (1 km/pixel, 10800x10800 each) tiled GeoTIFFs
from NASA Blue Marble: Next Generation (GEBCO 08 Topography & Bathymetry):
  - 8 Topography tiles: A1, B1, C1, D1, A2, B2, C2, D2 (0 m .. +6400 m)
  - 8 Bathymetry tiles: A1, B1, C1, D1, A2, B2, C2, D2 (-8000 m .. 0 m)
"""

import argparse
import os
import subprocess
from concurrent.futures import ThreadPoolExecutor

SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
TILES = ["A1", "B1", "C1", "D1", "A2", "B2", "C2", "D2"]
BASE_URL = "https://assets.science.nasa.gov/content/dam/science/esd/eo/images/bmng"


def download_one(job):
    url, dst = job
    if os.path.exists(dst) and os.path.getsize(dst) > 0:
        print(f"Skipping existing {os.path.basename(dst)} ({os.path.getsize(dst)/1024/1024:.2f} MB)", flush=True)
        return
    subprocess.run(["curl", "-fsSL", "--retry", "3", "-o", dst, url], check=True)
    print(f"Downloaded {os.path.basename(dst)} ({os.path.getsize(dst)/1024/1024:.2f} MB)", flush=True)


def main():
    ap = argparse.ArgumentParser(description="Download all 16 NASA Blue Marble 1 km/pixel topo & bathy GeoTIFFs.")
    ap.add_argument("--out-dir", default=os.path.join(SCRIPT_DIR, "raw"), help="Output directory (creates topo/ and bathy/ subdirs)")
    ap.add_argument("--workers", type=int, default=4, help="Concurrent downloads (default: 4)")
    args = ap.parse_args()

    topo_dir = os.path.join(args.out_dir, "topo")
    bathy_dir = os.path.join(args.out_dir, "bathy")
    os.makedirs(topo_dir, exist_ok=True)
    os.makedirs(bathy_dir, exist_ok=True)

    jobs = []
    for t in TILES:
        jobs.append((f"{BASE_URL}/topography/gebco_08_rev_elev_{t}_grey_geo.tif", os.path.join(topo_dir, f"gebco_08_rev_elev_{t}_grey_geo.tif")))
        jobs.append((f"{BASE_URL}/bathymetry/gebco_08_rev_bath_{t}_grey_geo.tif", os.path.join(bathy_dir, f"gebco_08_rev_bath_{t}_grey_geo.tif")))

    with ThreadPoolExecutor(max_workers=args.workers) as ex:
        list(ex.map(download_one, jobs))
    print(f"All 16 NASA Blue Marble GeoTIFFs ready in {args.out_dir}")


if __name__ == "__main__":
    main()
