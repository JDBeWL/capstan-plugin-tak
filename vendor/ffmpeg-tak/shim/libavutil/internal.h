#ifndef CAPSTAN_TAK_LIBAVUTIL_INTERNAL_H
#define CAPSTAN_TAK_LIBAVUTIL_INTERNAL_H

#include <stddef.h>
#include <stdint.h>

#if defined(__wasm__)
void *memcpy(void *dst, const void *src, size_t n);
void *memmove(void *dst, const void *src, size_t n);
void *memset(void *dst, int c, size_t n);
#else
#include <string.h>
#endif

#ifndef ENOMEM
#define ENOMEM 12
#endif
#ifndef EINVAL
#define EINVAL 22
#endif

#define AVERROR(e) (-(e))
#define AVERROR_INVALIDDATA  (-1094995529)
#define AVERROR_PATCHWELCOME (-1163346256)

#define FF_ARRAY_ELEMS(a) (sizeof(a) / sizeof((a)[0]))
#define FFMIN(a, b) ((a) > (b) ? (b) : (a))
#define FFMAX(a, b) ((a) > (b) ? (a) : (b))
#define FFALIGN(x, a) (((x) + (a) - 1) & ~((a) - 1))
#define FFSWAP(type, a, b) do { type SWAP_tmp = (b); (b) = (a); (a) = SWAP_tmp; } while (0)

#define AV_LOG_ERROR   16
#define AV_LOG_WARNING 24
#define AV_LOG_VERBOSE 40
#define AV_LOG_DEBUG   48

#define av_log(ctx, level, ...) ((void)0)
#define avpriv_report_missing_feature(ctx, ...) ((void)0)

static inline int av_clip_intp2(int a, int p)
{
    if (((unsigned)a + (1U << p)) & ~((2U << p) - 1))
        return (a >> 31) ^ ((1 << p) - 1);
    return a;
}

#endif
