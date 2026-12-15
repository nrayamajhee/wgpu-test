/*
 * sphere_to_cubemap_jxl.c
 *
 * Reprojects a global equirectangular elevation grid (derived from 16 NASA
 * Blue Marble topography + bathymetry GeoTIFFs) onto the unit sphere and
 * exports 6 multi-resolution, tiled, progressively-loading ISO/IEC 18181-2
 * JPEG XL cubemap face files:
 *   posx.jxl, negx.jxl, posy.jxl, negy.jxl, posz.jxl, negz.jxl
 *
 * Multi-Resolution Progressive Quadtree Pyramid inside EACH <face>.jxl
 * (for default face_size=8192, tile_size=512 -> 5 resolution levels):
 *   - JXL + ftyp                     : ISO/IEC 18181-2 container signature
 *   - jxlp[0]                        : Bare codestream header for full 8192x8192 face (~8 B)
 *   - lod0 box ( 512x512,   1x1 =   1 tile ) : Standalone Squeeze-progressive 512x512 JXL
 *   - lod1 box (1024x1024,  2x2 =   4 tiles) : 4 packed standalone Squeeze-progressive 512x512 JXLs
 *   - lod2 box (2048x2048,  4x4 =  16 tiles) : 16 packed standalone Squeeze-progressive 512x512 JXLs
 *   - lod3 box (4096x4096,  8x8 =  64 tiles) : 64 packed standalone Squeeze-progressive 512x512 JXLs
 *   - jxlp[1..256] (8192x8192, 16x16 = 256 tiles) : 256 Squeeze-progressive 512x512 JXL frames
 *       * Any standard JXL decoder (`djxl`, `jxlinfo`) composites jxlp[0..256] into 8192x8192.
 *       * HTTP Range clients fetch `[cs_header + tile_payload]` with `coalescing=false`.
 *   - hidx box                       : Embedded JSON quadtree index for ALL 5 LODs & 341 tiles,
 *                                      with exact byte ranges, 3D spherical culling cones, and
 *                                      min/max elevation bounds in meters.
 *
 * Every coarser LOD is computed via exact 2x2 box averaging in physical meters from
 * the level below it, guaranteeing seamless parent->child quadtree refinement.
 * Every tile at every LOD uses Squeeze responsive encoding (`RESPONSIVE=1`), so both
 * across-LOD streaming AND partial single-tile downloads decode progressively.
 */

#define _GNU_SOURCE
#include <stdio.h>
#include <stdlib.h>
#include <stdint.h>
#include <string.h>
#include <math.h>
#include <fcntl.h>
#include <unistd.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <omp.h>

#include <jxl/encode.h>
#include <jxl/decode.h>
#include <jxl/thread_parallel_runner.h>

#ifndef M_PI
#define M_PI 3.14159265358979323846
#endif

static const char* FACE_NAMES[6] = {"posx", "negx", "posy", "negy", "posz", "negz"};
static float LUT_V9_TO_METERS[512];

static void init_lut(void) {
    for (int v = 0; v < 512; v++) {
        if (v < 255) {
            LUT_V9_TO_METERS[v] = (float)(v - 255) * (8000.0f / 255.0f);
        } else if (v == 255) {
            LUT_V9_TO_METERS[v] = 0.0f;
        } else {
            LUT_V9_TO_METERS[v] = (float)(v - 255) * (6400.0f / 255.0f);
        }
    }
}

static inline void face_uv_to_dir(int face, double u, double v, double* ox, double* oy, double* oz) {
    double dx, dy, dz;
    switch (face) {
        case 0: dx =  1.0; dy = -v;   dz = -u;   break; /* posx */
        case 1: dx = -1.0; dy = -v;   dz =  u;   break; /* negx */
        case 2: dx =  u;   dy =  1.0; dz =  v;   break; /* posy */
        case 3: dx =  u;   dy = -1.0; dz = -v;   break; /* negy */
        case 4: dx =  u;   dy = -v;   dz =  1.0; break; /* posz */
        default: dx = -u;  dy = -v;   dz = -1.0; break; /* negz */
    }
    double inv_len = 1.0 / sqrt(dx * dx + dy * dy + dz * dz);
    *ox = dx * inv_len;
    *oy = dy * inv_len;
    *oz = dz * inv_len;
}

static inline float sample_sphere_meters(const uint16_t* eq_v9, uint32_t eq_w, uint32_t eq_h,
                                         double x, double y, double z) {
    if (y > 1.0) y = 1.0;
    if (y < -1.0) y = -1.0;
    double lat = asin(y);
    double lon = atan2(x, z);

    double fx = ((lon / M_PI) * 0.5 + 0.5) * (double)eq_w - 0.5;
    double fy = (0.5 - (lat / M_PI)) * (double)eq_h - 0.5;

    int64_t ix0 = (int64_t)floor(fx);
    int64_t iy0 = (int64_t)floor(fy);
    float tx = (float)(fx - (double)ix0);
    float ty = (float)(fy - (double)iy0);

    int64_t x0 = ix0 % (int64_t)eq_w;
    if (x0 < 0) x0 += (int64_t)eq_w;
    int64_t x1 = (x0 + 1 < (int64_t)eq_w) ? (x0 + 1) : 0;

    int64_t y0 = iy0;
    int64_t y1 = iy0 + 1;
    if (y0 < 0) y0 = 0;
    if (y0 >= (int64_t)eq_h) y0 = (int64_t)eq_h - 1;
    if (y1 < 0) y1 = 0;
    if (y1 >= (int64_t)eq_h) y1 = (int64_t)eq_h - 1;

    const uint16_t* row0 = eq_v9 + (size_t)y0 * eq_w;
    const uint16_t* row1 = eq_v9 + (size_t)y1 * eq_w;

    float m00 = LUT_V9_TO_METERS[row0[x0] & 511u];
    float m10 = LUT_V9_TO_METERS[row0[x1] & 511u];
    float m01 = LUT_V9_TO_METERS[row1[x0] & 511u];
    float m11 = LUT_V9_TO_METERS[row1[x1] & 511u];

    float m0 = m00 + (m10 - m00) * tx;
    float m1 = m01 + (m11 - m01) * tx;
    return m0 + (m1 - m0) * ty;
}

static inline uint32_t meters_to_quantized(float m, uint32_t bits) {
    if (bits == 9) {
        float v = (m >= 0.0f) ? (255.0f + m * (255.0f / 6400.0f))
                              : (255.0f + m * (255.0f / 8000.0f));
        int iv = (int)lrintf(v);
        if (iv < 0) iv = 0;
        if (iv > 510) iv = 510;
        return (uint32_t)iv;
    } else {
        uint32_t maxv = (1u << bits) - 1u;
        float norm = (m + 8000.0f) / 14400.0f;
        int iv = (int)lrintf(norm * (float)maxv);
        if (iv < 0) iv = 0;
        if (iv > (int)maxv) iv = (int)maxv;
        return (uint32_t)iv;
    }
}

static inline uint16_t quantized_to_u16_scaled(uint32_t q, uint32_t bits) {
    uint32_t maxv = (1u << bits) - 1u;
    if (bits == 16) return (uint16_t)q;
    return (uint16_t)((q * 65535u + (maxv / 2u)) / maxv);
}

static uint32_t be32(const uint8_t* p) {
    return ((uint32_t)p[0] << 24) | ((uint32_t)p[1] << 16) | ((uint32_t)p[2] << 8) | (uint32_t)p[3];
}

static size_t drain_to_buf(JxlEncoder* enc, uint8_t** buf_out) {
    uint8_t* buf = NULL;
    size_t len = 0, cap = 0;
    JxlEncoderStatus st = JXL_ENC_NEED_MORE_OUTPUT;
    while (st == JXL_ENC_NEED_MORE_OUTPUT) {
        if (len + 65536 > cap) {
            cap = (cap == 0) ? 262144 : (cap * 2);
            buf = (uint8_t*)realloc(buf, cap);
            if (!buf) { fprintf(stderr, "OOM in drain_to_buf\n"); exit(1); }
        }
        uint8_t* next_out = buf + len;
        size_t avail_out = cap - len;
        st = JxlEncoderProcessOutput(enc, &next_out, &avail_out);
        len = (size_t)(next_out - buf);
        if (st == JXL_ENC_ERROR) {
            fprintf(stderr, "JxlEncoderProcessOutput error: %d\n", (int)JxlEncoderGetError(enc));
            exit(1);
        }
    }
    *buf_out = buf;
    return len;
}

static size_t drain_to_file(JxlEncoder* enc, FILE* fp, uint8_t** chunk_out, size_t* chunk_len_out) {
    uint8_t* buf = NULL;
    size_t len = drain_to_buf(enc, &buf);
    if (len > 0 && fwrite(buf, 1, len, fp) != len) {
        perror("fwrite");
        exit(1);
    }
    if (chunk_out && chunk_len_out) {
        *chunk_out = buf;
        *chunk_len_out = len;
    } else {
        free(buf);
    }
    return len;
}

static size_t find_box_payload_in_chunk(const uint8_t* chunk, size_t len, const char type4[4], int is_jxlp,
                                        size_t* box_rel_out, size_t* box_sz_out, size_t* payload_len_out) {
    size_t pos = 0;
    while (pos + 8 <= len) {
        uint32_t bsz = be32(chunk + pos);
        size_t hdr = 8;
        size_t full_sz = bsz;
        if (bsz == 1 && pos + 16 <= len) {
            full_sz = ((uint64_t)be32(chunk + pos + 8) << 32) | be32(chunk + pos + 12);
            hdr = 16;
        } else if (bsz == 0) {
            full_sz = len - pos;
        }
        if (full_sz < hdr || pos + full_sz > len) break;
        if (memcmp(chunk + pos + 4, type4, 4) == 0) {
            size_t extra = is_jxlp ? 4 : 0;
            if (box_rel_out) *box_rel_out = pos;
            if (box_sz_out) *box_sz_out = full_sz;
            if (payload_len_out) *payload_len_out = full_sz - hdr - extra;
            return pos + hdr + extra;
        }
        pos += full_sz;
    }
    if (box_rel_out) *box_rel_out = 0;
    if (box_sz_out) *box_sz_out = 0;
    if (payload_len_out) *payload_len_out = 0;
    return 0;
}

/* Encodes a single T x T tile as a standalone Squeeze-progressive lossless JXL codestream. */
static uint8_t* encode_standalone_progressive_tile(void* runner, const uint16_t* pixels, uint32_t T,
                                                   uint32_t bits, uint32_t effort, size_t* out_len) {
    JxlEncoder* enc = JxlEncoderCreate(NULL);
    JxlEncoderSetParallelRunner(enc, JxlThreadParallelRunner, runner);
    JxlEncoderUseContainer(enc, JXL_FALSE);

    JxlBasicInfo info;
    JxlEncoderInitBasicInfo(&info);
    info.xsize = T;
    info.ysize = T;
    info.bits_per_sample = bits;
    info.num_color_channels = 1;
    info.num_extra_channels = 0;
    info.uses_original_profile = JXL_TRUE;
    info.have_animation = JXL_FALSE;
    if (JxlEncoderSetBasicInfo(enc, &info) != JXL_ENC_SUCCESS) { fprintf(stderr, "Tile BasicInfo fail\n"); exit(1); }

    JxlColorEncoding ce;
    memset(&ce, 0, sizeof(ce));
    JxlColorEncodingSetToLinearSRGB(&ce, JXL_TRUE);
    if (JxlEncoderSetColorEncoding(enc, &ce) != JXL_ENC_SUCCESS) { fprintf(stderr, "Tile ColorEncoding fail\n"); exit(1); }

    JxlEncoderFrameSettings* fs = JxlEncoderFrameSettingsCreate(enc, NULL);
    JxlEncoderSetFrameLossless(fs, JXL_TRUE);
    JxlEncoderFrameSettingsSetOption(fs, JXL_ENC_FRAME_SETTING_MODULAR, 1);
    JxlEncoderFrameSettingsSetOption(fs, JXL_ENC_FRAME_SETTING_RESPONSIVE, 1); /* Squeeze progressive! */
    JxlEncoderFrameSettingsSetOption(fs, JXL_ENC_FRAME_SETTING_MODULAR_GROUP_SIZE, 1); /* 256x256 groups */
    JxlEncoderFrameSettingsSetOption(fs, JXL_ENC_FRAME_SETTING_EFFORT, (int64_t)effort);

    JxlPixelFormat fmt = {1, JXL_TYPE_UINT16, JXL_NATIVE_ENDIAN, 0};
    if (JxlEncoderAddImageFrame(fs, &fmt, pixels, (size_t)T * T * sizeof(uint16_t)) != JXL_ENC_SUCCESS) {
        fprintf(stderr, "Tile AddImageFrame fail\n"); exit(1);
    }
    JxlEncoderCloseInput(enc);
    uint8_t* buf = NULL;
    *out_len = drain_to_buf(enc, &buf);
    JxlEncoderDestroy(enc);
    return buf;
}

typedef struct {
    uint32_t lod;
    uint32_t tx, ty, x0, y0;
    int standalone_jxl;
    size_t payload_offset, payload_length;
    float min_elev_m, max_elev_m;
    int has_land, has_ocean;
    double center_dir[3];
    double angular_radius_rad;
} TileInfo;

typedef struct {
    uint32_t lod;
    uint32_t resolution;
    uint32_t tiles_per_axis;
    uint32_t tile_count;
    int standalone_jxl;
    char box_type[5];
    size_t box_offset;
    size_t box_length;
    size_t total_payload_bytes;
    TileInfo* tiles;
} LodInfo;

static void compute_tile_sphere_cone(int face, uint32_t res, uint32_t x0, uint32_t y0, uint32_t T,
                                     double center_dir[3], double* radius_out) {
    double u0 = ((double)x0 / (double)res) * 2.0 - 1.0;
    double u1 = ((double)(x0 + T) / (double)res) * 2.0 - 1.0;
    double v0 = ((double)y0 / (double)res) * 2.0 - 1.0;
    double v1 = ((double)(y0 + T) / (double)res) * 2.0 - 1.0;
    double uc = 0.5 * (u0 + u1);
    double vc = 0.5 * (v0 + v1);

    face_uv_to_dir(face, uc, vc, &center_dir[0], &center_dir[1], &center_dir[2]);

    double pts[8][2] = {
        {u0, v0}, {u1, v0}, {u0, v1}, {u1, v1},
        {uc, v0}, {uc, v1}, {u0, vc}, {u1, vc}
    };
    double max_ang = 0.0;
    for (int i = 0; i < 8; i++) {
        double px, py, pz;
        face_uv_to_dir(face, pts[i][0], pts[i][1], &px, &py, &pz);
        double dot = px * center_dir[0] + py * center_dir[1] + pz * center_dir[2];
        if (dot > 1.0) dot = 1.0;
        if (dot < -1.0) dot = -1.0;
        double ang = acos(dot);
        if (ang > max_ang) max_ang = ang;
    }
    *radius_out = max_ang;
}

static void extract_tile_u16(const float* level_m, uint32_t res, uint32_t x0, uint32_t y0, uint32_t T,
                             uint32_t bits, uint16_t* out_u16,
                             float* min_m_out, float* max_m_out, int* has_land_out, int* has_ocean_out) {
    float min_m = 1e9f, max_m = -1e9f;
    int has_land = 0, has_ocean = 0;
    for (uint32_t ly = 0; ly < T; ly++) {
        const float* src = level_m + (size_t)(y0 + ly) * res + x0;
        uint16_t* dst = out_u16 + (size_t)ly * T;
        for (uint32_t lx = 0; lx < T; lx++) {
            float m = src[lx];
            if (m < min_m) min_m = m;
            if (m > max_m) max_m = m;
            if (m > 0.0f) has_land = 1;
            if (m < 0.0f) has_ocean = 1;
            uint32_t q = meters_to_quantized(m, bits);
            dst[lx] = quantized_to_u16_scaled(q, bits);
        }
    }
    *min_m_out = min_m;
    *max_m_out = max_m;
    *has_land_out = has_land;
    *has_ocean_out = has_ocean;
}

static void generate_face(int face, const uint16_t* eq_v9, uint32_t eq_w, uint32_t eq_h,
                          uint32_t S, uint32_t T, uint32_t bits, uint32_t effort,
                          const char* out_dir, void* runner) {
    const char* fname = FACE_NAMES[face];
    char jxl_path[512], json_path[512];
    snprintf(jxl_path, sizeof(jxl_path), "%s/%s.jxl", out_dir, fname);
    snprintf(json_path, sizeof(json_path), "%s/%s.jxl.json", out_dir, fname);

    /* Determine LOD count: T, 2T, 4T, ..., S */
    uint32_t num_lods = 1;
    for (uint32_t r = T; r < S; r *= 2) num_lods++;
    if (num_lods > 10) { fprintf(stderr, "Too many LOD levels\n"); exit(1); }

    /* 1. Project full resolution face S x S in physical meters (256 MB for S=8192) */
    float* mip_m[10] = {0};
    uint32_t mip_res[10] = {0};
    uint32_t max_lod = num_lods - 1;
    mip_res[max_lod] = S;
    mip_m[max_lod] = (float*)malloc((size_t)S * S * sizeof(float));
    if (!mip_m[max_lod]) { fprintf(stderr, "OOM face buffer %ux%u\n", S, S); exit(1); }

    #pragma omp parallel for schedule(static)
    for (uint32_t py = 0; py < S; py++) {
        double v = (((double)py + 0.5) / (double)S) * 2.0 - 1.0;
        float* row = mip_m[max_lod] + (size_t)py * S;
        for (uint32_t px = 0; px < S; px++) {
            double u = (((double)px + 0.5) / (double)S) * 2.0 - 1.0;
            double dx, dy, dz;
            face_uv_to_dir(face, u, v, &dx, &dy, &dz);
            row[px] = sample_sphere_meters(eq_v9, eq_w, eq_h, dx, dy, dz);
        }
    }

    /* 2. Build exact 2x2 box-filtered mipmap pyramid down to LOD 0 (T x T) */
    for (int l = (int)max_lod - 1; l >= 0; l--) {
        uint32_t cr = mip_res[l + 1] / 2;
        uint32_t fr = mip_res[l + 1];
        mip_res[l] = cr;
        mip_m[l] = (float*)malloc((size_t)cr * cr * sizeof(float));
        if (!mip_m[l]) { fprintf(stderr, "OOM mip %d\n", l); exit(1); }
        const float* fine = mip_m[l + 1];
        float* coarse = mip_m[l];
        #pragma omp parallel for schedule(static)
        for (uint32_t y = 0; y < cr; y++) {
            const float* r0 = fine + (size_t)(2 * y) * fr;
            const float* r1 = fine + (size_t)(2 * y + 1) * fr;
            float* dst = coarse + (size_t)y * cr;
            for (uint32_t x = 0; x < cr; x++) {
                dst[x] = 0.25f * (r0[2 * x] + r0[2 * x + 1] + r1[2 * x] + r1[2 * x + 1]);
            }
        }
    }

    /* 3. Open face .jxl ISO/IEC 18181-2 container */
    FILE* fp = fopen(jxl_path, "wb");
    if (!fp) { perror("fopen face jxl"); exit(1); }

    JxlEncoder* enc = JxlEncoderCreate(NULL);
    JxlEncoderSetParallelRunner(enc, JxlThreadParallelRunner, runner);
    JxlEncoderUseContainer(enc, JXL_TRUE);
    JxlEncoderUseBoxes(enc);
    if (JxlEncoderSetCodestreamLevel(enc, (S > 16384 || bits > 12) ? 10 : 5) != JXL_ENC_SUCCESS) {
        JxlEncoderSetCodestreamLevel(enc, 10);
    }

    JxlBasicInfo info;
    JxlEncoderInitBasicInfo(&info);
    info.xsize = S;
    info.ysize = S;
    info.bits_per_sample = bits;
    info.num_color_channels = 1;
    info.num_extra_channels = 0;
    info.uses_original_profile = JXL_TRUE;
    info.have_animation = JXL_FALSE;
    if (JxlEncoderSetBasicInfo(enc, &info) != JXL_ENC_SUCCESS) {
        JxlEncoderSetCodestreamLevel(enc, 10);
        if (JxlEncoderSetBasicInfo(enc, &info) != JXL_ENC_SUCCESS) {
            fprintf(stderr, "[%s] BasicInfo failed\n", fname); exit(1);
        }
    }

    JxlColorEncoding ce;
    memset(&ce, 0, sizeof(ce));
    JxlColorEncodingSetToLinearSRGB(&ce, JXL_TRUE);
    if (JxlEncoderSetColorEncoding(enc, &ce) != JXL_ENC_SUCCESS) {
        fprintf(stderr, "[%s] ColorEncoding failed\n", fname); exit(1);
    }

    size_t file_pos = 0;
    size_t cs_header_off = 0, cs_header_len = 0;
    LodInfo lods[10];
    memset(lods, 0, sizeof(lods));

    uint16_t* tbuf = (uint16_t*)malloc((size_t)T * T * sizeof(uint16_t));
    if (!tbuf) { fprintf(stderr, "OOM tbuf\n"); exit(1); }

    /* 4. Encode coarse LODs 0 .. max_lod-1 into coarse-to-fine `lod0`, `lod1`, ... boxes.
     *    Inside each `lodK` box, tiles are packed sequentially as standalone Squeeze-progressive
     *    T x T JXL codestreams so any HTTP Range request directly fetches a self-contained JXL! */
    for (uint32_t l = 0; l < max_lod; l++) {
        uint32_t res = mip_res[l];
        uint32_t nt = res / T;
        uint32_t ntiles = nt * nt;

        lods[l].lod = l;
        lods[l].resolution = res;
        lods[l].tiles_per_axis = nt;
        lods[l].tile_count = ntiles;
        lods[l].standalone_jxl = 1;
        snprintf(lods[l].box_type, sizeof(lods[l].box_type), "lod%u", l);
        lods[l].tiles = (TileInfo*)calloc(ntiles, sizeof(TileInfo));

        /* Concatenate encoded standalone tiles into a single contiguous box buffer */
        uint8_t* packed = NULL;
        size_t packed_len = 0, packed_cap = 0;
        size_t* rel_offs = (size_t*)malloc(ntiles * sizeof(size_t));

        for (uint32_t ty = 0; ty < nt; ty++) {
            for (uint32_t tx = 0; tx < nt; tx++) {
                uint32_t idx = ty * nt + tx;
                uint32_t x0 = tx * T, y0 = ty * T;
                TileInfo* ti = &lods[l].tiles[idx];
                ti->lod = l;
                ti->tx = tx; ti->ty = ty;
                ti->x0 = x0; ti->y0 = y0;
                ti->standalone_jxl = 1;

                extract_tile_u16(mip_m[l], res, x0, y0, T, bits, tbuf,
                                 &ti->min_elev_m, &ti->max_elev_m, &ti->has_land, &ti->has_ocean);
                compute_tile_sphere_cone(face, res, x0, y0, T, ti->center_dir, &ti->angular_radius_rad);

                size_t jlen = 0;
                uint8_t* jbytes = encode_standalone_progressive_tile(runner, tbuf, T, bits, effort, &jlen);
                rel_offs[idx] = packed_len;
                ti->payload_length = jlen;
                if (packed_len + jlen > packed_cap) {
                    packed_cap = (packed_cap == 0) ? (jlen * ntiles + 65536) : (packed_cap * 2 + jlen);
                    packed = (uint8_t*)realloc(packed, packed_cap);
                    if (!packed) { fprintf(stderr, "OOM packed lod%u\n", l); exit(1); }
                }
                memcpy(packed + packed_len, jbytes, jlen);
                packed_len += jlen;
                free(jbytes);
            }
        }

        /* Free mip buffer as soon as encoded */
        free(mip_m[l]);
        mip_m[l] = NULL;

        JxlBoxType btype = {'l', 'o', 'd', (char)('0' + l)};
        if (JxlEncoderAddBox(enc, btype, packed, packed_len, JXL_FALSE) != JXL_ENC_SUCCESS) {
            fprintf(stderr, "[%s] AddBox(%s) failed\n", fname, lods[l].box_type); exit(1);
        }
        free(packed);

        uint8_t* chunk = NULL;
        size_t clen = 0;
        drain_to_file(enc, fp, &chunk, &clen);

        if (l == 0) {
            size_t h_rel = 0, h_sz = 0, h_pl = 0;
            size_t h_pl_rel = find_box_payload_in_chunk(chunk, clen, "jxlp", 1, &h_rel, &h_sz, &h_pl);
            if (h_pl > 0) {
                cs_header_off = file_pos + h_pl_rel;
                cs_header_len = h_pl;
            }
        }
        size_t b_rel = 0, b_sz = 0, p_len = 0;
        size_t p_rel = find_box_payload_in_chunk(chunk, clen, lods[l].box_type, 0, &b_rel, &b_sz, &p_len);
        lods[l].box_offset = file_pos + b_rel;
        lods[l].box_length = b_sz;
        lods[l].total_payload_bytes = p_len;

        size_t base_payload_off = file_pos + p_rel;
        for (uint32_t i = 0; i < ntiles; i++) {
            lods[l].tiles[i].payload_offset = base_payload_off + rel_offs[i];
        }
        free(rel_offs);
        free(chunk);
        file_pos += clen;
    }

    /* 5. Encode finest LOD (max_lod, full S x S) as native Squeeze-progressive `jxlp` frames! */
    {
        uint32_t l = max_lod;
        uint32_t res = mip_res[l];
        uint32_t nt = res / T;
        uint32_t ntiles = nt * nt;

        lods[l].lod = l;
        lods[l].resolution = res;
        lods[l].tiles_per_axis = nt;
        lods[l].tile_count = ntiles;
        lods[l].standalone_jxl = 0;
        strcpy(lods[l].box_type, "jxlp");
        lods[l].tiles = (TileInfo*)calloc(ntiles, sizeof(TileInfo));
        lods[l].box_offset = file_pos;

        JxlPixelFormat fmt = {1, JXL_TYPE_UINT16, JXL_NATIVE_ENDIAN, 0};
        size_t lod_bytes = 0, lod_payload = 0;

        for (uint32_t ty = 0; ty < nt; ty++) {
            for (uint32_t tx = 0; tx < nt; tx++) {
                uint32_t idx = ty * nt + tx;
                uint32_t x0 = tx * T, y0 = ty * T;
                TileInfo* ti = &lods[l].tiles[idx];
                ti->lod = l;
                ti->tx = tx; ti->ty = ty;
                ti->x0 = x0; ti->y0 = y0;
                ti->standalone_jxl = 0;

                extract_tile_u16(mip_m[l], res, x0, y0, T, bits, tbuf,
                                 &ti->min_elev_m, &ti->max_elev_m, &ti->has_land, &ti->has_ocean);
                compute_tile_sphere_cone(face, res, x0, y0, T, ti->center_dir, &ti->angular_radius_rad);

                JxlEncoderFrameSettings* fs = JxlEncoderFrameSettingsCreate(enc, NULL);
                JxlEncoderSetFrameLossless(fs, JXL_TRUE);
                JxlEncoderFrameSettingsSetOption(fs, JXL_ENC_FRAME_SETTING_MODULAR, 1);
                JxlEncoderFrameSettingsSetOption(fs, JXL_ENC_FRAME_SETTING_RESPONSIVE, 1); /* Squeeze progressive! */
                JxlEncoderFrameSettingsSetOption(fs, JXL_ENC_FRAME_SETTING_MODULAR_GROUP_SIZE, 1);
                JxlEncoderFrameSettingsSetOption(fs, JXL_ENC_FRAME_SETTING_EFFORT, (int64_t)effort);

                JxlFrameHeader fh;
                JxlEncoderInitFrameHeader(&fh);
                fh.duration = 0;
                fh.layer_info.have_crop = JXL_TRUE;
                fh.layer_info.crop_x0 = (int32_t)x0;
                fh.layer_info.crop_y0 = (int32_t)y0;
                fh.layer_info.xsize = T;
                fh.layer_info.ysize = T;
                fh.layer_info.blend_info.blendmode = JXL_BLEND_REPLACE;
                fh.layer_info.save_as_reference = 0;
                JxlEncoderSetFrameHeader(fs, &fh);

                char tname[40];
                snprintf(tname, sizeof(tname), "%s_l%u_x%02u_y%02u", fname, l, tx, ty);
                JxlEncoderSetFrameName(fs, tname);

                if (JxlEncoderAddImageFrame(fs, &fmt, tbuf, (size_t)T * T * sizeof(uint16_t)) != JXL_ENC_SUCCESS) {
                    fprintf(stderr, "[%s] AddImageFrame L%u (%u,%u) failed: %d\n", fname, l, tx, ty, (int)JxlEncoderGetError(enc));
                    exit(1);
                }
                if (idx == ntiles - 1) {
                    JxlEncoderCloseFrames(enc);
                }

                uint8_t* chunk = NULL;
                size_t clen = 0;
                drain_to_file(enc, fp, &chunk, &clen);

                size_t b_rel = 0, b_sz = 0, p_len = 0;
                size_t p_rel = find_box_payload_in_chunk(chunk, clen, "jxlp", 1, &b_rel, &b_sz, &p_len);
                ti->payload_offset = file_pos + p_rel;
                ti->payload_length = p_len;
                lod_bytes += clen;
                lod_payload += p_len;
                file_pos += clen;
                free(chunk);
            }
        }
        lods[l].box_length = lod_bytes;
        lods[l].total_payload_bytes = lod_payload;
        free(mip_m[l]);
        mip_m[l] = NULL;
    }

    /* 6. Build complete multi-LOD JSON quadtree index & embed in trailing `hidx` box */
    uint32_t total_tiles_face = 0;
    for (uint32_t l = 0; l < num_lods; l++) total_tiles_face += lods[l].tile_count;
    size_t jcap = 65536 + (size_t)total_tiles_face * 340;
    char* jstr = (char*)malloc(jcap);
    size_t jlen = 0;

    jlen += (size_t)snprintf(jstr + jlen, jcap - jlen,
        "{\n"
        "  \"face\": \"%s\", \"layer\": %d,\n"
        "  \"file\": \"%s.jxl\",\n"
        "  \"face_size\": %u, \"tile_size\": %u, \"num_lods\": %u, \"total_tiles\": %u,\n"
        "  \"bits_per_sample\": %u, \"progressive_tiles\": true,\n"
        "  \"codestream_header\": {\"offset\": %zu, \"length\": %zu},\n"
        "  \"lods\": [\n",
        fname, face, fname, S, T, num_lods, total_tiles_face, bits,
        cs_header_off, cs_header_len);

    for (uint32_t l = 0; l < num_lods; l++) {
        LodInfo* li = &lods[l];
        jlen += (size_t)snprintf(jstr + jlen, jcap - jlen,
            "    {\n"
            "      \"lod\": %u, \"resolution\": %u, \"tile_size\": %u, \"tiles_per_axis\": %u, \"tile_count\": %u,\n"
            "      \"box_type\": \"%s\", \"standalone_jxl\": %s,\n"
            "      \"box_offset\": %zu, \"box_length\": %zu, \"total_payload_bytes\": %zu,\n"
            "      \"tiles\": [\n",
            li->lod, li->resolution, T, li->tiles_per_axis, li->tile_count,
            li->box_type, li->standalone_jxl ? "true" : "false",
            li->box_offset, li->box_length, li->total_payload_bytes);

        for (uint32_t i = 0; i < li->tile_count; i++) {
            TileInfo* ti = &li->tiles[i];
            jlen += (size_t)snprintf(jstr + jlen, jcap - jlen,
                "        {\"tx\": %u, \"ty\": %u, \"x0\": %u, \"y0\": %u, "
                "\"min_elev_m\": %.2f, \"max_elev_m\": %.2f, \"has_land\": %s, \"has_ocean\": %s, "
                "\"center_dir\": [%.6f, %.6f, %.6f], \"angular_radius_rad\": %.6f, "
                "\"payload_offset\": %zu, \"payload_length\": %zu}%s\n",
                ti->tx, ti->ty, ti->x0, ti->y0,
                ti->min_elev_m, ti->max_elev_m,
                ti->has_land ? "true" : "false", ti->has_ocean ? "true" : "false",
                ti->center_dir[0], ti->center_dir[1], ti->center_dir[2], ti->angular_radius_rad,
                ti->payload_offset, ti->payload_length,
                (i + 1 < li->tile_count) ? "," : "");
        }
        jlen += (size_t)snprintf(jstr + jlen, jcap - jlen, "      ]\n    }%s\n", (l + 1 < num_lods) ? "," : "");
    }
    jlen += (size_t)snprintf(jstr + jlen, jcap - jlen, "  ]\n}\n");

    JxlBoxType hidx_type = {'h', 'i', 'd', 'x'};
    if (JxlEncoderAddBox(enc, hidx_type, (const uint8_t*)jstr, jlen, JXL_FALSE) != JXL_ENC_SUCCESS) {
        fprintf(stderr, "[%s] AddBox(hidx) failed\n", fname); exit(1);
    }
    JxlEncoderCloseBoxes(enc);
    file_pos += drain_to_file(enc, fp, NULL, NULL);

    fclose(fp);
    JxlEncoderDestroy(enc);

    FILE* jf = fopen(json_path, "wb");
    if (!jf) { perror("fopen face json"); exit(1); }
    fwrite(jstr, 1, jlen, jf);
    fclose(jf);

    fprintf(stderr, "[%s.jxl] DONE: %.2f MB (%u LODs:", fname, (double)file_pos / (1024.0 * 1024.0), num_lods);
    for (uint32_t l = 0; l < num_lods; l++) {
        fprintf(stderr, " L%u(%u)=%.2fMB", l, lods[l].resolution, (double)lods[l].total_payload_bytes / (1024.0 * 1024.0));
        free(lods[l].tiles);
    }
    fprintf(stderr, ", hidx=%.1fKB)\n", (double)jlen / 1024.0);

    free(jstr);
    free(tbuf);
}

int main(int argc, char** argv) {
    const char* eq_path = NULL;
    const char* out_dir = NULL;
    uint32_t eq_w = 43200, eq_h = 21600;
    uint32_t face_size = 8192;
    uint32_t tile_size = 512;
    uint32_t bits = 12;
    uint32_t effort = 3;

    for (int i = 1; i < argc; i++) {
        if (strcmp(argv[i], "--input-eq") == 0 && i + 1 < argc) eq_path = argv[++i];
        else if (strcmp(argv[i], "--out-dir") == 0 && i + 1 < argc) out_dir = argv[++i];
        else if (strcmp(argv[i], "--eq-width") == 0 && i + 1 < argc) eq_w = (uint32_t)strtoul(argv[++i], NULL, 10);
        else if (strcmp(argv[i], "--eq-height") == 0 && i + 1 < argc) eq_h = (uint32_t)strtoul(argv[++i], NULL, 10);
        else if (strcmp(argv[i], "--face-size") == 0 && i + 1 < argc) face_size = (uint32_t)strtoul(argv[++i], NULL, 10);
        else if (strcmp(argv[i], "--tile-size") == 0 && i + 1 < argc) tile_size = (uint32_t)strtoul(argv[++i], NULL, 10);
        else if (strcmp(argv[i], "--bits") == 0 && i + 1 < argc) bits = (uint32_t)strtoul(argv[++i], NULL, 10);
        else if (strcmp(argv[i], "--effort") == 0 && i + 1 < argc) effort = (uint32_t)strtoul(argv[++i], NULL, 10);
        else {
            fprintf(stderr, "Unknown arg: %s\n", argv[i]);
            return 1;
        }
    }
    if (!eq_path || !out_dir) {
        fprintf(stderr, "Usage: %s --input-eq <eq_v9.bin> --out-dir <dir> [--face-size 8192] [--tile-size 512] [--bits 12] [--effort 3]\n", argv[0]);
        return 1;
    }
    /* Verify face_size / tile_size is a power of 2 */
    if (tile_size == 0 || face_size < tile_size || (face_size % tile_size) != 0) {
        fprintf(stderr, "face_size (%u) must be a power-of-2 multiple of tile_size (%u)\n", face_size, tile_size);
        return 1;
    }
    uint32_t ratio = face_size / tile_size;
    if ((ratio & (ratio - 1)) != 0) {
        fprintf(stderr, "face_size/tile_size (%u) must be a power of 2 for quadtree pyramid\n", ratio);
        return 1;
    }

    init_lut();

    int fd = open(eq_path, O_RDONLY);
    if (fd < 0) { perror("open eq_path"); return 1; }
    size_t expected_sz = (size_t)eq_w * (size_t)eq_h * sizeof(uint16_t);
    struct stat st;
    if (fstat(fd, &st) != 0 || (size_t)st.st_size < expected_sz) {
        fprintf(stderr, "Invalid eq_path size: got %zu expected %zu\n", (size_t)st.st_size, expected_sz);
        return 1;
    }
    const uint16_t* eq_v9 = (const uint16_t*)mmap(NULL, expected_sz, PROT_READ, MAP_PRIVATE, fd, 0);
    if (eq_v9 == MAP_FAILED) { perror("mmap"); return 1; }
    madvise((void*)eq_v9, expected_sz, MADV_RANDOM);

    fprintf(stderr, "[sphere_to_cubemap_jxl] Input=%ux%u -> 6 faces of %ux%u (tile=%ux%u quadtree pyramid, Squeeze progressive, bits=%u, effort=%u)\n",
            eq_w, eq_h, face_size, face_size, tile_size, tile_size, bits, effort);

    void* runner = JxlThreadParallelRunnerCreate(NULL, JxlThreadParallelRunnerDefaultNumWorkerThreads());
    for (int face = 0; face < 6; face++) {
        generate_face(face, eq_v9, eq_w, eq_h, face_size, tile_size, bits, effort, out_dir, runner);
    }

    JxlThreadParallelRunnerDestroy(runner);
    munmap((void*)eq_v9, expected_sz);
    close(fd);
    return 0;
}
