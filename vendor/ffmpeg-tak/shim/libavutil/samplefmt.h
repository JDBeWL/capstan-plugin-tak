#ifndef CAPSTAN_TAK_LIBAVUTIL_SAMPLEFMT_H
#define CAPSTAN_TAK_LIBAVUTIL_SAMPLEFMT_H

#include <stddef.h>
#include <stdint.h>
#include "libavutil/internal.h"

enum AVSampleFormat {
    AV_SAMPLE_FMT_NONE = -1,
    AV_SAMPLE_FMT_U8P  = 5,
    AV_SAMPLE_FMT_S16P = 6,
    AV_SAMPLE_FMT_S32P = 7,
};

static inline int av_get_bytes_per_sample(enum AVSampleFormat fmt)
{
    switch (fmt) {
    case AV_SAMPLE_FMT_U8P:  return 1;
    case AV_SAMPLE_FMT_S16P: return 2;
    case AV_SAMPLE_FMT_S32P: return 4;
    default:                 return 0;
    }
}

static inline int av_samples_get_buffer_size(int *linesize, int nb_channels,
                                             int nb_samples,
                                             enum AVSampleFormat sample_fmt,
                                             int align)
{
    int bps = av_get_bytes_per_sample(sample_fmt);
    int line;
    (void)align;
    if (bps <= 0 || nb_channels <= 0 || nb_samples <= 0)
        return AVERROR(EINVAL);
    if (nb_samples > 0x1FFFFFFF / bps)
        return AVERROR(EINVAL);
    line = FFALIGN(nb_samples * bps, 16);
    if (linesize)
        *linesize = line;
    if (nb_channels > 0x7FFFFFFF / line)
        return AVERROR(EINVAL);
    return line * nb_channels;
}

static inline int av_samples_fill_arrays(uint8_t **audio_data, int *linesize,
                                         const uint8_t *buf, int nb_channels,
                                         int nb_samples,
                                         enum AVSampleFormat sample_fmt,
                                         int align)
{
    int line = 0;
    int total = av_samples_get_buffer_size(&line, nb_channels, nb_samples, sample_fmt, align);
    int ch;
    if (total < 0)
        return total;
    for (ch = 0; ch < nb_channels; ch++)
        audio_data[ch] = (uint8_t *)(buf + (size_t)ch * (size_t)line);
    if (linesize)
        *linesize = line;
    return total;
}

#endif
