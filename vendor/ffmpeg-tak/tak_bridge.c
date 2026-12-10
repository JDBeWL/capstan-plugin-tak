/*
 * Capstan TAK C Bridge (LGPL-2.1-or-later)
 *
 * 封装未修改的 FFmpeg LGPL `takdec.c` / `tak.c` / `takdsp.c` 为无 libc/WASI
 * 依赖的纯内存静态库，供 `capstan-plugin-tak` Rust guest 通过 FFI 调用。
 */

#include <stddef.h>
#include <stdint.h>

#include "config.h"
#include "libavutil/attributes.h"
#include "libavutil/crc.h"
#include "libavutil/intreadwrite.h"
#include "libavutil/internal.h"
#include "libavutil/mem.h"
#include "libavutil/samplefmt.h"
#include "audiodsp.h"
#include "avcodec.h"
#include "thread.h"
#include "tak_bridge.h"

/* ---------------- CRC-24 IEEE（与 FFmpeg libavutil/crc.c 逐位一致） ---------------- */

static AVCRC g_crc24_table[257];
static int g_crc24_ready = 0;

static void init_crc24_table(void)
{
    unsigned i, j;
    uint32_t c;
    const uint32_t poly = 0x864CFBU;
    const int bits = 24;

    if (g_crc24_ready)
        return;
    for (i = 0; i < 256; i++) {
        for (c = i << 24, j = 0; j < 8; j++)
            c = (c << 1) ^ ((poly << (32 - bits)) & (uint32_t)(((int32_t)c) >> 31));
        g_crc24_table[i] = av_bswap32(c);
    }
    g_crc24_table[256] = 1;
    g_crc24_ready = 1;
}

const AVCRC *av_crc_get_table(AVCRCId crc_id)
{
    (void)crc_id;
    init_crc24_table();
    return g_crc24_table;
}

uint32_t av_crc(const AVCRC *ctx, uint32_t crc, const uint8_t *buffer, size_t length)
{
    const uint8_t *end = buffer + length;
    while (buffer < end)
        crc = ctx[((uint8_t)crc) ^ *buffer++] ^ (crc >> 8);
    return crc;
}

/* ---------------- AudioDSP scalarproduct_int16 ---------------- */

static int32_t scalarproduct_int16_c(const int16_t *v1, const int16_t *v2, int order)
{
    unsigned res = 0;
    while (order--)
        res += (unsigned)((int32_t)(*v1++) * (int32_t)(*v2++));
    return (int32_t)res;
}

void ff_audiodsp_init(AudioDSPContext *c)
{
    c->scalarproduct_int16 = scalarproduct_int16_c;
}

/* ---------------- Frame backing allocator ---------------- */

int ff_thread_get_buffer(AVCodecContext *avctx, AVFrame *frame, int flags)
{
    int line = 0;
    int total;
    (void)flags;

    if (avctx->ch_layout.nb_channels <= 0 || avctx->ch_layout.nb_channels > CAPSTAN_TAK_MAX_CHANNELS)
        return AVERROR_INVALIDDATA;

    total = av_samples_get_buffer_size(&line,
                                       avctx->ch_layout.nb_channels,
                                       frame->nb_samples,
                                       avctx->sample_fmt,
                                       0);
    if (total < 0)
        return total;

    av_fast_malloc(&frame->backing, &frame->backing_size, (size_t)total);
    if (!frame->backing)
        return AVERROR(ENOMEM);

    return av_samples_fill_arrays(frame->extended_data,
                                  NULL,
                                  frame->backing,
                                  avctx->ch_layout.nb_channels,
                                  frame->nb_samples,
                                  avctx->sample_fmt,
                                  0);
}

/* 直接包含未修改的上游 FFmpeg LGPL takdec.c，以便零偏移强类型预填 TAKDecContext::ti。 */
#include "upstream/takdec.c"

struct CapstanTakDecoder {
    AVCodecContext avctx;
    TAKDecContext  priv;
    AVFrame        frame;
};

static void fill_frame_info(const TAKStreamInfo *ti, CapstanTakFrameInfo *out)
{
    out->flags              = ti->flags;
    out->frame_num          = ti->frame_num;
    out->sample_rate        = ti->sample_rate;
    out->channels           = ti->channels;
    out->bps                = ti->bps;
    out->frame_samples      = ti->frame_samples;
    out->last_frame_samples = ti->last_frame_samples;
    out->total_samples      = ti->samples;
}

int32_t capstan_tak_check_crc(const uint8_t *buf, uint32_t len)
{
    if (!buf)
        return AVERROR_INVALIDDATA;
    return ff_tak_check_crc(buf, len);
}

int32_t capstan_tak_parse_streaminfo(const uint8_t *buf, uint32_t len, CapstanTakFrameInfo *out)
{
    TAKStreamInfo ti;
    int ret;
    if (!buf || !out || len == 0 || len > 1024)
        return AVERROR_INVALIDDATA;
    memset(&ti, 0, sizeof(ti));
    ret = avpriv_tak_parse_streaminfo(&ti, buf, (int)len);
    if (ret < 0)
        return ret;
    fill_frame_info(&ti, out);
    return 0;
}

int32_t capstan_tak_probe_frame_header(const uint8_t *buf, uint32_t len, CapstanTakFrameInfo *out)
{
    GetBitContext gb;
    TAKStreamInfo ti;
    int ret;
    int hsize;

    if (!buf || len < TAK_MIN_FRAME_HEADER_BYTES || len > (0x7FFFFFFF / 8))
        return AVERROR_INVALIDDATA;
    if (buf[0] != 0xFF || buf[1] != 0xA0)
        return AVERROR_INVALIDDATA;

    memset(&ti, 0, sizeof(ti));
    if (init_get_bits8(&gb, buf, (int)len) < 0)
        return AVERROR_INVALIDDATA;
    ret = ff_tak_decode_frame_header(NULL, &gb, &ti, 0);
    if (ret < 0)
        return ret;
    hsize = get_bits_count(&gb) / 8;
    if (hsize < TAK_MIN_FRAME_HEADER_BYTES || (uint32_t)hsize > len)
        return AVERROR_INVALIDDATA;
    if (ff_tak_check_crc(buf, (unsigned int)hsize) != 0)
        return AVERROR_INVALIDDATA;

    if (out)
        fill_frame_info(&ti, out);
    return hsize;
}

CapstanTakDecoder *capstan_tak_create(const uint8_t *streaminfo, uint32_t streaminfo_len)
{
    CapstanTakDecoder *dec;
    TAKStreamInfo ti;

    if (!streaminfo || streaminfo_len == 0 || streaminfo_len > 1024)
        return NULL;
    memset(&ti, 0, sizeof(ti));
    if (avpriv_tak_parse_streaminfo(&ti, streaminfo, (int)streaminfo_len) < 0)
        return NULL;

    dec = (CapstanTakDecoder *)capstan_tak_alloc(sizeof(CapstanTakDecoder));
    if (!dec)
        return NULL;
    memset(dec, 0, sizeof(*dec));

    dec->avctx.priv_data             = &dec->priv;
    dec->avctx.sample_rate           = ti.sample_rate;
    dec->avctx.bits_per_coded_sample = ti.bps;
    dec->avctx.bits_per_raw_sample   = ti.bps;
    dec->avctx.ch_layout.nb_channels = ti.channels;
    dec->avctx.err_recognition       = AV_EF_CRCCHECK | AV_EF_EXPLODE;

    if (tak_decode_init(&dec->avctx) < 0) {
        capstan_tak_free(dec);
        return NULL;
    }

    /* 预填 STREAMINFO：确保 seek 到非 HAS_INFO 帧时 codec / sample_rate / frame_samples 均已就绪。 */
    dec->priv.ti = ti;
    return dec;
}

void capstan_tak_destroy(CapstanTakDecoder *dec)
{
    if (!dec)
        return;
    tak_decode_close(&dec->avctx);
    av_freep(&dec->frame.backing);
    capstan_tak_free(dec);
}

int32_t capstan_tak_decode_frame(CapstanTakDecoder *dec,
                                 const uint8_t *pkt,
                                 uint32_t pkt_len,
                                 float *out_f32,
                                 uint32_t max_floats)
{
    AVPacket avpkt;
    int got_frame = 0;
    int ret;
    int nb_samples;
    int channels;
    int i, ch;

    if (!dec || !pkt || !out_f32 || pkt_len < TAK_MIN_FRAME_HEADER_BYTES || pkt_len > 0x04000000U)
        return AVERROR_INVALIDDATA;

    avpkt.data = pkt;
    avpkt.size = (int)pkt_len;
    ret = tak_decode_frame(&dec->avctx, &dec->frame, &got_frame, &avpkt);
    if (ret < 0 || !got_frame)
        return ret < 0 ? ret : AVERROR_INVALIDDATA;

    nb_samples = dec->frame.nb_samples;
    channels   = dec->avctx.ch_layout.nb_channels;
    if (nb_samples <= 0 || channels <= 0)
        return AVERROR_INVALIDDATA;
    if ((uint64_t)nb_samples * (uint64_t)channels > (uint64_t)max_floats)
        return AVERROR(EINVAL);

    switch (dec->avctx.sample_fmt) {
    case AV_SAMPLE_FMT_U8P:
        for (i = 0; i < nb_samples; i++) {
            for (ch = 0; ch < channels; ch++) {
                const uint8_t *plane = dec->frame.extended_data[ch];
                out_f32[i * channels + ch] = ((float)((int32_t)plane[i] - 128)) * (1.0f / 128.0f);
            }
        }
        break;
    case AV_SAMPLE_FMT_S16P:
        for (i = 0; i < nb_samples; i++) {
            for (ch = 0; ch < channels; ch++) {
                const int16_t *plane = (const int16_t *)dec->frame.extended_data[ch];
                out_f32[i * channels + ch] = (float)plane[i] * (1.0f / 32768.0f);
            }
        }
        break;
    case AV_SAMPLE_FMT_S32P:
        for (i = 0; i < nb_samples; i++) {
            for (ch = 0; ch < channels; ch++) {
                const int32_t *plane = (const int32_t *)dec->frame.extended_data[ch];
                out_f32[i * channels + ch] = (float)plane[i] * (1.0f / 2147483648.0f);
            }
        }
        break;
    default:
        return AVERROR_INVALIDDATA;
    }

    return nb_samples;
}
