#ifndef CAPSTAN_TAK_LIBAVUTIL_MEM_INTERNAL_H
#define CAPSTAN_TAK_LIBAVUTIL_MEM_INTERNAL_H

#if defined(_MSC_VER) && !defined(__clang__)
#define DECLARE_ALIGNED(n, t, v) __declspec(align(n)) t v
#else
#define DECLARE_ALIGNED(n, t, v) __attribute__((aligned(n))) t v
#endif

#endif
