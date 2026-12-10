#ifndef CAPSTAN_TAK_LIBAVUTIL_MEM_H
#define CAPSTAN_TAK_LIBAVUTIL_MEM_H

#include <stddef.h>
#include <stdint.h>

/* 内存分配由 Rust 宿主侧全局分配器提供，wasm32-unknown-unknown 下零 libc/WASI 依赖。 */
void *capstan_tak_alloc(size_t size);
void capstan_tak_free(void *ptr);

static inline void av_freep(void *arg)
{
    void **ptr = (void **)arg;
    if (ptr && *ptr) {
        capstan_tak_free(*ptr);
        *ptr = NULL;
    }
}

static inline void av_fast_malloc(void *ptr, unsigned int *size, size_t min_size)
{
    void **p = (void **)ptr;
    if (min_size <= *size && *p)
        return;
    if (*p) {
        capstan_tak_free(*p);
        *p = NULL;
    }
    *size = 0;
    if (min_size == 0)
        return;
    *p = capstan_tak_alloc(min_size);
    if (*p)
        *size = (unsigned int)min_size;
}

#endif
