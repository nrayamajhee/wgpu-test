/*
 * jxl_range_decode.c
 *
 * Standalone HTTP Range frame decoder for ISO/IEC 18181-2 tiled JPEG XL heightmaps.
 *
 * Usage:
 *   jxl_range_decode <earth.jxl> <hdr_off> <hdr_len> <payload_off> <payload_len> <out.u16> [stride]
 *
 * Reads ONLY (hdr_len + payload_len) bytes from <earth.jxl>, concatenates
 * [codestream_header + frame_payload], decodes with JxlDecoderSetCoalescing(dec, JXL_FALSE),
 * and writes decoded 9-bit integers (as uint16_t 0..510).
 *
 * If [stride] > 1 (e.g. 8 for the 1:8 upsampled overview frame), uses
 * JxlDecoderSetImageOutCallback to subsample directly into (out_w/stride x out_h/stride)
 * without allocating the full upsampled canvas!
 */

#include <stdio.h>
#include <stdlib.h>
#include <stdint.h>
#include <string.h>
#include <jxl/decode.h>

typedef struct {
    uint16_t* dst;
    uint32_t dst_w;
    uint32_t dst_h;
    uint32_t stride;
} SubsampleCtx;

static void subsample_cb(void* opaque, size_t x, size_t y, size_t num_pixels, const void* pixels) {
    SubsampleCtx* ctx = (SubsampleCtx*)opaque;
    if ((y % ctx->stride) != 0) return;
    uint32_t dy = (uint32_t)(y / ctx->stride);
    if (dy >= ctx->dst_h) return;
    const uint16_t* src = (const uint16_t*)pixels;
    uint16_t* row = ctx->dst + (size_t)dy * ctx->dst_w;
    size_t start_i = (x % ctx->stride == 0) ? 0 : (ctx->stride - (x % ctx->stride));
    for (size_t i = start_i; i < num_pixels; i += ctx->stride) {
        uint32_t dx = (uint32_t)((x + i) / ctx->stride);
        if (dx < ctx->dst_w) {
            row[dx] = (uint16_t)(((uint32_t)src[i] * 511u + 32767u) / 65535u);
        }
    }
}

int main(int argc, char** argv) {
    if (argc < 7) {
        fprintf(stderr, "Usage: %s <jxl> <hdr_off> <hdr_len> <pl_off> <pl_len> <out.u16> [stride]\n", argv[0]);
        return 1;
    }
    const char* jxl_path = argv[1];
    size_t hdr_off = strtoull(argv[2], NULL, 10);
    size_t hdr_len = strtoull(argv[3], NULL, 10);
    size_t pl_off  = strtoull(argv[4], NULL, 10);
    size_t pl_len  = strtoull(argv[5], NULL, 10);
    const char* out_path = argv[6];
    uint32_t stride = (argc >= 8) ? (uint32_t)strtoul(argv[7], NULL, 10) : 1;
    if (stride == 0) stride = 1;

    FILE* fp = fopen(jxl_path, "rb");
    if (!fp) { perror("fopen jxl"); return 1; }

    size_t total = hdr_len + pl_len;
    uint8_t* buf = (uint8_t*)malloc(total);
    if (!buf) { fprintf(stderr, "OOM\n"); return 1; }

    if (fseeko(fp, (off_t)hdr_off, SEEK_SET) != 0 || fread(buf, 1, hdr_len, fp) != hdr_len) {
        fprintf(stderr, "Failed reading header range\n"); return 1;
    }
    if (fseeko(fp, (off_t)pl_off, SEEK_SET) != 0 || fread(buf + hdr_len, 1, pl_len, fp) != pl_len) {
        fprintf(stderr, "Failed reading payload range\n"); return 1;
    }
    fclose(fp);

    JxlDecoder* dec = JxlDecoderCreate(NULL);
    JxlDecoderSetCoalescing(dec, JXL_FALSE);
    JxlDecoderSubscribeEvents(dec, JXL_DEC_BASIC_INFO | JXL_DEC_FRAME | JXL_DEC_FULL_IMAGE);
    JxlDecoderSetInput(dec, buf, total);
    JxlDecoderCloseInput(dec);

    JxlBasicInfo info;
    JxlFrameHeader fh;
    char fname[64] = {0};
    JxlPixelFormat fmt = {1, JXL_TYPE_UINT16, JXL_NATIVE_ENDIAN, 0};
    uint16_t* pixels = NULL;
    uint32_t frame_w = 0, frame_h = 0;
    uint32_t out_w = 0, out_h = 0;
    SubsampleCtx ctx = {0};
    int got_image = 0;

    for (;;) {
        JxlDecoderStatus st = JxlDecoderProcessInput(dec);
        if (st == JXL_DEC_BASIC_INFO) {
            JxlDecoderGetBasicInfo(dec, &info);
        } else if (st == JXL_DEC_FRAME) {
            JxlDecoderGetFrameHeader(dec, &fh);
            if (fh.name_length > 0 && fh.name_length < sizeof(fname)) {
                JxlDecoderGetFrameName(dec, fname, fh.name_length + 1);
            }
            frame_w = fh.layer_info.have_crop ? fh.layer_info.xsize : info.xsize;
            frame_h = fh.layer_info.have_crop ? fh.layer_info.ysize : info.ysize;
            out_w = frame_w / stride;
            out_h = frame_h / stride;
        } else if (st == JXL_DEC_NEED_IMAGE_OUT_BUFFER) {
            pixels = (uint16_t*)calloc((size_t)out_w * out_h, sizeof(uint16_t));
            if (!pixels) { fprintf(stderr, "OOM pixels\n"); return 1; }
            if (stride == 1) {
                JxlDecoderSetImageOutBuffer(dec, &fmt, pixels, (size_t)out_w * out_h * sizeof(uint16_t));
            } else {
                ctx.dst = pixels;
                ctx.dst_w = out_w;
                ctx.dst_h = out_h;
                ctx.stride = stride;
                JxlDecoderSetImageOutCallback(dec, &fmt, subsample_cb, &ctx);
            }
        } else if (st == JXL_DEC_FULL_IMAGE) {
            got_image = 1;
            break;
        } else if (st == JXL_DEC_ERROR) {
            fprintf(stderr, "JxlDecoder error\n");
            return 1;
        } else if (st == JXL_DEC_SUCCESS || st == JXL_DEC_NEED_MORE_INPUT) {
            break;
        }
    }

    if (!got_image || !pixels) {
        fprintf(stderr, "Failed to decode frame\n");
        return 1;
    }

    uint32_t maxv = (1u << info.bits_per_sample) - 1u;
    size_t npix = (size_t)out_w * (size_t)out_h;
    if (stride == 1 && info.bits_per_sample < 16) {
        for (size_t i = 0; i < npix; i++) {
            pixels[i] = (uint16_t)(((uint32_t)pixels[i] * maxv + 32767u) / 65535u);
        }
    }

    FILE* of = fopen(out_path, "wb");
    if (!of) { perror("fopen out"); return 1; }
    fwrite(pixels, sizeof(uint16_t), npix, of);
    fclose(of);

    printf("name=%s bits=%u canvas=%ux%u crop=(%d,%d) frame=%ux%u out=%ux%u bytes_read=%zu\n",
           fname, info.bits_per_sample, info.xsize, info.ysize, fh.layer_info.crop_x0, fh.layer_info.crop_y0,
           frame_w, frame_h, out_w, out_h, total);

    free(pixels);
    free(buf);
    JxlDecoderDestroy(dec);
    return 0;
}
