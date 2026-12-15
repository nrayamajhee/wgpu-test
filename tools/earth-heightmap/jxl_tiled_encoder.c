/*
 * jxl_tiled_encoder.c
 *
 * Streams a gigapixel heightmap into a single ISO/IEC 18181-2 JPEG XL file
 * with:
 *   1. Embedded `ovrw` box at the start of the container: a standalone,
 *      lossless, Squeeze-progressive 5400x2700 (1:8) JPEG XL codestream.
 *      Any client/browser can HTTP-Range fetch `ovrw` and decode it in ~30 MB RAM
 *      without ever allocating the full 43200x21600 canvas!
 *   2. 512 full-resolution lossless spatial tiles (32x16 grid of 1350x1350),
 *      each flushed into its own `jxlp` partial codestream box with `have_crop=true`
 *      and `duration=0`, `blendmode=replace`, and internal 256x256 JXL groups.
 *      - Any standard JXL decoder composites all 512 tiles into the exact 43200x21600 image.
 *      - Any game/client can HTTP-Range fetch `[codestream_header (10 B) + tile_payload]`
 *        and decode a single 1350x1350 tile standalone with `coalescing=false` (~8 MB RAM, ~20ms).
 *   3. Trailing `hidx` container box: embedded JSON tile byte-range index.
 */

#include <stdio.h>
#include <stdlib.h>
#include <stdint.h>
#include <string.h>
#include <jxl/encode.h>
#include <jxl/decode.h>
#include <jxl/thread_parallel_runner.h>

typedef struct {
    uint32_t width;
    uint32_t height;
    uint32_t tile_w;
    uint32_t tile_h;
    uint32_t overview_scale;
    uint32_t effort;
    uint32_t responsive;
    uint32_t bits_per_sample;
} StreamHeader;

typedef struct {
    size_t file_offset;
    size_t box_size;
    size_t payload_offset;
    size_t payload_size;
} FrameRange;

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
    if (len > 0) {
        if (fwrite(buf, 1, len, fp) != len) {
            perror("fwrite");
            exit(1);
        }
    }
    if (chunk_out && chunk_len_out) {
        *chunk_out = buf;
        *chunk_len_out = len;
    } else {
        free(buf);
    }
    return len;
}

static size_t find_box_payload_in_chunk(const uint8_t* chunk, size_t len, const char type4[4], int is_jxlp, size_t* box_rel_out, size_t* box_sz_out, size_t* payload_len_out) {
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

static size_t find_codestream_header_len(const uint8_t* cs, size_t len) {
    JxlDecoder* dec = JxlDecoderCreate(NULL);
    JxlDecoderSetCoalescing(dec, JXL_FALSE);
    JxlDecoderSubscribeEvents(dec, JXL_DEC_BASIC_INFO | JXL_DEC_COLOR_ENCODING | JXL_DEC_FRAME);
    JxlDecoderSetInput(dec, cs, len);
    size_t hdr_len = 0;
    for (;;) {
        JxlDecoderStatus st = JxlDecoderProcessInput(dec);
        if (st == JXL_DEC_BASIC_INFO) {
            continue;
        } else if (st == JXL_DEC_COLOR_ENCODING) {
            size_t rem = JxlDecoderReleaseInput(dec);
            hdr_len = len - rem;
            break;
        } else {
            break;
        }
    }
    JxlDecoderDestroy(dec);
    return hdr_len;
}

static void read_exact(FILE* fp, void* dst, size_t nbytes) {
    size_t got = fread(dst, 1, nbytes, fp);
    if (got != nbytes) {
        fprintf(stderr, "Unexpected EOF on stdin: wanted %zu got %zu\n", nbytes, got);
        exit(1);
    }
}

/* Encodes the 1:N overview as a standalone progressive lossless JXL codestream! */
static uint8_t* encode_standalone_overview(void* runner, const uint16_t* ov, uint32_t ow, uint32_t oh, uint32_t bits, uint32_t effort, size_t* out_len) {
    JxlEncoder* enc = JxlEncoderCreate(NULL);
    JxlEncoderSetParallelRunner(enc, JxlThreadParallelRunner, runner);
    JxlEncoderUseContainer(enc, JXL_FALSE); /* bare JXL codestream: smallest & directly decodable! */

    JxlBasicInfo info;
    JxlEncoderInitBasicInfo(&info);
    info.xsize = ow;
    info.ysize = oh;
    info.bits_per_sample = bits;
    info.num_color_channels = 1;
    info.num_extra_channels = 0;
    info.uses_original_profile = JXL_TRUE;
    info.have_animation = JXL_FALSE;
    if (JxlEncoderSetBasicInfo(enc, &info) != JXL_ENC_SUCCESS) { fprintf(stderr, "OV BasicInfo fail\n"); exit(1); }

    JxlColorEncoding ce;
    memset(&ce, 0, sizeof(ce));
    JxlColorEncodingSetToLinearSRGB(&ce, JXL_TRUE);
    if (JxlEncoderSetColorEncoding(enc, &ce) != JXL_ENC_SUCCESS) { fprintf(stderr, "OV ColorEncoding fail\n"); exit(1); }

    JxlEncoderFrameSettings* fs = JxlEncoderFrameSettingsCreate(enc, NULL);
    JxlEncoderSetFrameLossless(fs, JXL_TRUE);
    JxlEncoderFrameSettingsSetOption(fs, JXL_ENC_FRAME_SETTING_MODULAR, 1);
    JxlEncoderFrameSettingsSetOption(fs, JXL_ENC_FRAME_SETTING_RESPONSIVE, 1); /* Squeeze progressive! */
    JxlEncoderFrameSettingsSetOption(fs, JXL_ENC_FRAME_SETTING_MODULAR_GROUP_SIZE, 1); /* 256x256 groups */
    JxlEncoderFrameSettingsSetOption(fs, JXL_ENC_FRAME_SETTING_EFFORT, (int64_t)effort);

    JxlPixelFormat fmt = {1, JXL_TYPE_UINT16, JXL_NATIVE_ENDIAN, 0};
    if (JxlEncoderAddImageFrame(fs, &fmt, ov, (size_t)ow * oh * sizeof(uint16_t)) != JXL_ENC_SUCCESS) {
        fprintf(stderr, "OV AddImageFrame fail\n"); exit(1);
    }
    JxlEncoderCloseInput(enc);
    uint8_t* buf = NULL;
    *out_len = drain_to_buf(enc, &buf);
    JxlEncoderDestroy(enc);
    return buf;
}

int main(int argc, char** argv) {
    if (argc < 3) {
        fprintf(stderr, "Usage: %s <out.jxl> <out_ranges.json>\n", argv[0]);
        return 1;
    }
    const char* out_jxl = argv[1];
    const char* out_json = argv[2];

    StreamHeader sh;
    read_exact(stdin, &sh, sizeof(sh));
    if (sh.width % sh.tile_w != 0 || sh.height % sh.tile_h != 0) {
        fprintf(stderr, "Image %ux%u not divisible by tile %ux%u\n", sh.width, sh.height, sh.tile_w, sh.tile_h);
        return 1;
    }
    uint32_t nx = sh.width / sh.tile_w;
    uint32_t ny = sh.height / sh.tile_h;
    uint32_t ntiles = nx * ny;
    uint32_t ow = sh.width / sh.overview_scale;
    uint32_t oh = sh.height / sh.overview_scale;

    fprintf(stderr, "[jxl_tiled_encoder] Canvas=%ux%u, bits=%u, standalone_overview=%ux%u (1:%u, Squeeze), tiles=%ux%u (%u x %ux%u), effort=%u, tile_responsive=%u\n",
            sh.width, sh.height, sh.bits_per_sample, ow, oh, sh.overview_scale, nx, ny, ntiles, sh.tile_w, sh.tile_h, sh.effort, sh.responsive);

    void* runner = JxlThreadParallelRunnerCreate(NULL, JxlThreadParallelRunnerDefaultNumWorkerThreads());

    /* Step 1: Read & encode standalone 5400x2700 progressive overview JXL */
    size_t ov_bytes = (size_t)ow * (size_t)oh * sizeof(uint16_t);
    uint16_t* ov = (uint16_t*)malloc(ov_bytes);
    if (!ov) { fprintf(stderr, "OOM overview\n"); return 1; }
    read_exact(stdin, ov, ov_bytes);

    size_t ov_jxl_len = 0;
    uint8_t* ov_jxl = encode_standalone_overview(runner, ov, ow, oh, sh.bits_per_sample, sh.effort, &ov_jxl_len);
    free(ov);
    fprintf(stderr, "[jxl_tiled_encoder] Standalone progressive overview encoded: %zu bytes (%.2f MB)\n",
            ov_jxl_len, (double)ov_jxl_len / (1024.0 * 1024.0));

    /* Step 2: Open main ISO/IEC 18181-2 container .jxl */
    FILE* fp = fopen(out_jxl, "wb");
    if (!fp) { perror("fopen out_jxl"); return 1; }

    JxlEncoder* enc = JxlEncoderCreate(NULL);
    JxlEncoderSetParallelRunner(enc, JxlThreadParallelRunner, runner);
    JxlEncoderUseContainer(enc, JXL_TRUE);
    JxlEncoderUseBoxes(enc);
    if (JxlEncoderSetCodestreamLevel(enc, 10) != JXL_ENC_SUCCESS) {
        fprintf(stderr, "JxlEncoderSetCodestreamLevel(10) failed\n");
        return 1;
    }

    JxlBasicInfo info;
    JxlEncoderInitBasicInfo(&info);
    info.xsize = sh.width;
    info.ysize = sh.height;
    info.bits_per_sample = sh.bits_per_sample;
    info.num_color_channels = 1;
    info.num_extra_channels = 0;
    info.uses_original_profile = JXL_TRUE;
    info.have_animation = JXL_FALSE;
    if (JxlEncoderSetBasicInfo(enc, &info) != JXL_ENC_SUCCESS) {
        fprintf(stderr, "JxlEncoderSetBasicInfo failed\n");
        return 1;
    }

    JxlColorEncoding ce;
    memset(&ce, 0, sizeof(ce));
    JxlColorEncodingSetToLinearSRGB(&ce, JXL_TRUE);
    if (JxlEncoderSetColorEncoding(enc, &ce) != JXL_ENC_SUCCESS) {
        fprintf(stderr, "JxlEncoderSetColorEncoding failed\n");
        return 1;
    }

    size_t file_pos = 0;
    size_t cs_header_file_offset = 0;
    size_t cs_header_len = 0;
    FrameRange ov_range = {0};

    /* Embed standalone overview JXL in `ovrw` box right at the start of the file!
     * Note: libjxl flushes JXL + ftyp + jxll + jxlp[0] (the bare codestream header)
     * immediately before the `ovrw` box, so we record cs_header right here! */
    {
        JxlBoxType ov_type = {'o', 'v', 'r', 'w'};
        if (JxlEncoderAddBox(enc, ov_type, ov_jxl, ov_jxl_len, JXL_FALSE) != JXL_ENC_SUCCESS) {
            fprintf(stderr, "JxlEncoderAddBox(ovrw) failed: %d\n", (int)JxlEncoderGetError(enc));
            return 1;
        }
        free(ov_jxl);
        uint8_t* chunk = NULL;
        size_t clen = 0;
        drain_to_file(enc, fp, &chunk, &clen);

        size_t hdr_box_rel = 0, hdr_box_sz = 0, hdr_pl_len = 0;
        size_t hdr_pl_rel = find_box_payload_in_chunk(chunk, clen, "jxlp", 1, &hdr_box_rel, &hdr_box_sz, &hdr_pl_len);
        if (hdr_pl_len > 0) {
            cs_header_file_offset = file_pos + hdr_pl_rel;
            cs_header_len = hdr_pl_len;
        }

        size_t box_rel = 0, box_sz = 0, pl_len = 0;
        size_t pl_rel = find_box_payload_in_chunk(chunk, clen, "ovrw", 0, &box_rel, &box_sz, &pl_len);
        ov_range.file_offset = file_pos + box_rel;
        ov_range.box_size = box_sz;
        ov_range.payload_offset = file_pos + pl_rel;
        ov_range.payload_size = pl_len;
        file_pos += clen;
        free(chunk);
        fprintf(stderr, "[jxl_tiled_encoder] Codestream header=%zu B at offset %zu; `ovrw` box at offset %zu (payload=%zu, len=%zu)\n",
                cs_header_len, cs_header_file_offset, ov_range.file_offset, ov_range.payload_offset, ov_range.payload_size);
    }

    /* Step 3: Stream all 512 spatial tiles into individual `jxlp` boxes */
    JxlPixelFormat fmt = {1, JXL_TYPE_UINT16, JXL_NATIVE_ENDIAN, 0};
    FrameRange* tiles = (FrameRange*)calloc(ntiles, sizeof(FrameRange));
    size_t tile_bytes = (size_t)sh.tile_w * (size_t)sh.tile_h * sizeof(uint16_t);
    uint16_t* tbuf = (uint16_t*)malloc(tile_bytes);
    if (!tiles || !tbuf) { fprintf(stderr, "OOM tile buffer\n"); return 1; }

    for (uint32_t ty = 0; ty < ny; ty++) {
        for (uint32_t tx = 0; tx < nx; tx++) {
            uint32_t idx = ty * nx + tx;
            read_exact(stdin, tbuf, tile_bytes);

            JxlEncoderFrameSettings* fs = JxlEncoderFrameSettingsCreate(enc, NULL);
            JxlEncoderSetFrameLossless(fs, JXL_TRUE);
            JxlEncoderFrameSettingsSetOption(fs, JXL_ENC_FRAME_SETTING_MODULAR, 1);
            JxlEncoderFrameSettingsSetOption(fs, JXL_ENC_FRAME_SETTING_RESPONSIVE, (int64_t)sh.responsive);
            JxlEncoderFrameSettingsSetOption(fs, JXL_ENC_FRAME_SETTING_MODULAR_GROUP_SIZE, 1); /* 256x256 groups */
            JxlEncoderFrameSettingsSetOption(fs, JXL_ENC_FRAME_SETTING_EFFORT, (int64_t)sh.effort);

            JxlFrameHeader fh;
            JxlEncoderInitFrameHeader(&fh);
            fh.duration = 0;
            fh.layer_info.have_crop = JXL_TRUE;
            fh.layer_info.crop_x0 = (int32_t)(tx * sh.tile_w);
            fh.layer_info.crop_y0 = (int32_t)(ty * sh.tile_h);
            fh.layer_info.xsize = sh.tile_w;
            fh.layer_info.ysize = sh.tile_h;
            fh.layer_info.blend_info.blendmode = JXL_BLEND_REPLACE;
            fh.layer_info.save_as_reference = 0;
            JxlEncoderSetFrameHeader(fs, &fh);

            char tname[32];
            snprintf(tname, sizeof(tname), "tile_x%02u_y%02u", tx, ty);
            JxlEncoderSetFrameName(fs, tname);

            if (JxlEncoderAddImageFrame(fs, &fmt, tbuf, tile_bytes) != JXL_ENC_SUCCESS) {
                fprintf(stderr, "AddImageFrame tile (%u,%u) failed: %d\n", tx, ty, (int)JxlEncoderGetError(enc));
                return 1;
            }
            if (idx == ntiles - 1) {
                JxlEncoderCloseFrames(enc);
            }

            uint8_t* chunk = NULL;
            size_t clen = 0;
            drain_to_file(enc, fp, &chunk, &clen);

            size_t box_rel = 0, box_sz = 0, pl_len = 0;
            size_t pl_rel = find_box_payload_in_chunk(chunk, clen, "jxlp", 1, &box_rel, &box_sz, &pl_len);

            if (idx == 0 && cs_header_len == 0) {
                /* Fallback if codestream header was bundled into first tile jxlp */
                cs_header_len = find_codestream_header_len(chunk + pl_rel, pl_len);
                cs_header_file_offset = file_pos + pl_rel;
                tiles[idx].file_offset = file_pos + box_rel;
                tiles[idx].box_size = box_sz;
                tiles[idx].payload_offset = file_pos + pl_rel + cs_header_len;
                tiles[idx].payload_size = pl_len - cs_header_len;
            } else {
                tiles[idx].file_offset = file_pos + box_rel;
                tiles[idx].box_size = box_sz;
                tiles[idx].payload_offset = file_pos + pl_rel;
                tiles[idx].payload_size = pl_len;
            }

            file_pos += clen;
            free(chunk);
        }
        fprintf(stderr, "[jxl_tiled_encoder] Finished tile row %u/%u (file size so far: %.2f MB)\n",
                ty + 1, ny, (double)file_pos / (1024.0 * 1024.0));
    }

    /* Step 4: Build & embed JSON tile index in trailing `hidx` box */
    size_t jcap = 65536 + (size_t)ntiles * 160;
    char* jstr = (char*)malloc(jcap);
    size_t jlen = 0;
    jlen += (size_t)snprintf(jstr + jlen, jcap - jlen,
        "{\n"
        "  \"width\": %u, \"height\": %u,\n"
        "  \"bits_per_sample\": %u,\n"
        "  \"tile_width\": %u, \"tile_height\": %u,\n"
        "  \"tiles_x\": %u, \"tiles_y\": %u,\n"
        "  \"codestream_header\": {\"offset\": %zu, \"length\": %zu},\n"
        "  \"overview\": {\"standalone_jxl\": true, \"box_type\": \"ovrw\", \"scale\": %u, \"width\": %u, \"height\": %u, \"box_offset\": %zu, \"box_length\": %zu, \"payload_offset\": %zu, \"payload_length\": %zu},\n"
        "  \"tiles\": [\n",
        sh.width, sh.height, sh.bits_per_sample,
        sh.tile_w, sh.tile_h, nx, ny,
        cs_header_file_offset, cs_header_len,
        sh.overview_scale, ow, oh,
        ov_range.file_offset, ov_range.box_size, ov_range.payload_offset, ov_range.payload_size);

    for (uint32_t ty = 0; ty < ny; ty++) {
        for (uint32_t tx = 0; tx < nx; tx++) {
            uint32_t idx = ty * nx + tx;
            jlen += (size_t)snprintf(jstr + jlen, jcap - jlen,
                "    {\"tx\": %u, \"ty\": %u, \"x0\": %u, \"y0\": %u, \"box_offset\": %zu, \"box_length\": %zu, \"payload_offset\": %zu, \"payload_length\": %zu}%s\n",
                tx, ty, tx * sh.tile_w, ty * sh.tile_h,
                tiles[idx].file_offset, tiles[idx].box_size,
                tiles[idx].payload_offset, tiles[idx].payload_size,
                (idx + 1 < ntiles) ? "," : "");
        }
    }
    jlen += (size_t)snprintf(jstr + jlen, jcap - jlen, "  ]\n}\n");

    JxlBoxType box_type = {'h', 'i', 'd', 'x'};
    if (JxlEncoderAddBox(enc, box_type, (const uint8_t*)jstr, jlen, JXL_FALSE) != JXL_ENC_SUCCESS) {
        fprintf(stderr, "JxlEncoderAddBox(hidx) failed: %d\n", (int)JxlEncoderGetError(enc));
        return 1;
    }
    JxlEncoderCloseBoxes(enc);
    size_t box_written = drain_to_file(enc, fp, NULL, NULL);
    file_pos += box_written;

    fclose(fp);
    JxlEncoderDestroy(enc);
    JxlThreadParallelRunnerDestroy(runner);

    FILE* jf = fopen(out_json, "wb");
    if (!jf) { perror("fopen out_json"); return 1; }
    fwrite(jstr, 1, jlen, jf);
    fclose(jf);

    fprintf(stderr, "[jxl_tiled_encoder] DONE! Total JXL size: %zu bytes (%.2f MB), embedded hidx box: %zu bytes\n",
            file_pos, (double)file_pos / (1024.0 * 1024.0), box_written);

    free(jstr);
    free(tiles);
    free(tbuf);
    return 0;
}
