CC      := gcc
PYTHON  := python3
CFLAGS  := -O3 -Wall

.PHONY: all build download equirectangular cubemap verify clean

all: build download equirectangular cubemap verify

build: jxl_tiled_encoder sphere_to_cubemap_jxl jxl_range_decode

jxl_tiled_encoder: jxl_tiled_encoder.c
	$(CC) $(CFLAGS) $< -o $@ -ljxl -ljxl_threads -lm

sphere_to_cubemap_jxl: sphere_to_cubemap_jxl.c
	$(CC) $(CFLAGS) -march=native -fopenmp $< -o $@ -ljxl -ljxl_threads -lm

jxl_range_decode: jxl_range_decode.c
	$(CC) $(CFLAGS) $< -o $@ -ljxl

download:
	$(PYTHON) download_nasa_tiles.py

equirectangular: build
	$(PYTHON) build_earth_heightmap.py

cubemap: build
	$(PYTHON) geotiff_to_cubemap.py --face-size 8192 --tile-size 512 --bits 12 --effort 3

verify: build
	$(PYTHON) verify_cubemap_jxl.py

clean:
	rm -f jxl_tiled_encoder sphere_to_cubemap_jxl jxl_range_decode
