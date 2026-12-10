#ifndef CAPSTAN_TAK_AVCODEC_H
#define CAPSTAN_TAK_AVCODEC_H

#include <stdint.h>
#include "libavutil/channel_layout.h"
#include "libavutil/samplefmt.h"

#define AV_EF_CRCCHECK   (1 << 0)
#define AV_EF_COMPLIANT  (1 << 17)
#define AV_EF_EXPLODE    (1 << 3)

#define AVMEDIA_TYPE_AUDIO 1
#define AV_CODEC_ID_TAK    1

#define AV_CODEC_CAP_DR1           (1 << 1)
#define AV_CODEC_CAP_FRAME_THREADS (1 << 12)
#define AV_CODEC_CAP_CHANNEL_CONF  (1 << 10)

#define CAPSTAN_TAK_MAX_CHANNELS 16

typedef struct AVPacket {
    const uint8_t *data;
    int size;
} AVPacket;

typedef struct AVFrame {
    int nb_samples;
    uint8_t *extended_data[CAPSTAN_TAK_MAX_CHANNELS];
    uint8_t *backing;
    unsigned int backing_size;
} AVFrame;

typedef struct AVCodecContext {
    void *priv_data;
    int sample_rate;
    int bits_per_coded_sample;
    int bits_per_raw_sample;
    enum AVSampleFormat sample_fmt;
    AVChannelLayout ch_layout;
    int err_recognition;
} AVCodecContext;

#endif
