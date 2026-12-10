#ifndef CAPSTAN_TAK_THREAD_H
#define CAPSTAN_TAK_THREAD_H

#include "avcodec.h"

int ff_thread_get_buffer(AVCodecContext *avctx, AVFrame *frame, int flags);
static inline void ff_thread_finish_setup(AVCodecContext *avctx) { (void)avctx; }

#endif
