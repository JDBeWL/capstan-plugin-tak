#ifndef CAPSTAN_TAK_CODEC_INTERNAL_H
#define CAPSTAN_TAK_CODEC_INTERNAL_H

#include "avcodec.h"

#define CODEC_LONG_NAME(str) .p.long_name = str
#define FF_CODEC_DECODE_CB(fn) .decode = fn
#define UPDATE_THREAD_CONTEXT(fn) .update_thread_context = NULL

typedef struct FFCodecBase {
    const char *name;
    const char *long_name;
    int type;
    int id;
    int capabilities;
    const enum AVSampleFormat *sample_fmts;
} FFCodecBase;

typedef struct FFCodec {
    FFCodecBase p;
    int priv_data_size;
    int (*init)(AVCodecContext *avctx);
    int (*close)(AVCodecContext *avctx);
    int (*decode)(AVCodecContext *avctx, AVFrame *frame, int *got_frame_ptr, AVPacket *pkt);
    void *update_thread_context;
} FFCodec;

#endif
