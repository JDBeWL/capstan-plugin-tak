#ifndef CAPSTAN_TAK_GET_BITS_H
#define CAPSTAN_TAK_GET_BITS_H

#include <stdint.h>
#include "libavutil/internal.h"

/*
 * 专用于 TAK 的 LSB-first 位流读取器（对应 FFmpeg 的 BITSTREAM_READER_LE）。
 * 所有读取严格做字节边界检查：越界读取返回 0 并继续推进 index，
 * 以便上游 `get_bits_left(gb) < 0` 正常感知而不产生内存越界访问。
 */
typedef struct GetBitContext {
    const uint8_t *buffer;
    int            buffer_len;
    int            index;
    int            size_in_bits;
} GetBitContext;

static inline int init_get_bits8(GetBitContext *s, const uint8_t *buffer, int byte_size)
{
    if (!buffer || byte_size < 0 || byte_size > (0x7FFFFFFF / 8)) {
        s->buffer = NULL;
        s->buffer_len = 0;
        s->index = 0;
        s->size_in_bits = 0;
        return AVERROR_INVALIDDATA;
    }
    s->buffer = buffer;
    s->buffer_len = byte_size;
    s->index = 0;
    s->size_in_bits = byte_size * 8;
    return 0;
}

static inline int get_bits_count(const GetBitContext *s)
{
    return s->index;
}

static inline int get_bits_left(const GetBitContext *s)
{
    return s->size_in_bits - s->index;
}

static inline void skip_bits(GetBitContext *s, int n)
{
    s->index += n;
}

static inline void align_get_bits(GetBitContext *s)
{
    int rem = (-s->index) & 7;
    if (rem)
        s->index += rem;
}

static inline unsigned int get_bits1(GetBitContext *s)
{
    int idx = s->index++;
    int byte_pos = idx >> 3;
    if (idx < 0 || byte_pos >= s->buffer_len)
        return 0;
    return (unsigned int)((s->buffer[byte_pos] >> (idx & 7)) & 1U);
}

static inline uint32_t get_bits_long(GetBitContext *s, int n)
{
    int idx;
    int byte_pos;
    int bit_off;
    uint64_t acc = 0;
    int i;

    if (n <= 0)
        return 0;
    if (n > 32)
        n = 32;

    idx = s->index;
    s->index = idx + n;
    if (idx < 0)
        return 0;

    byte_pos = idx >> 3;
    bit_off = idx & 7;

    if (byte_pos + 8 <= s->buffer_len) {
        const uint8_t *p = s->buffer + byte_pos;
        acc = (uint64_t)p[0]
            | ((uint64_t)p[1] << 8)
            | ((uint64_t)p[2] << 16)
            | ((uint64_t)p[3] << 24)
            | ((uint64_t)p[4] << 32)
            | ((uint64_t)p[5] << 40)
            | ((uint64_t)p[6] << 48)
            | ((uint64_t)p[7] << 56);
    } else {
        int needed = (bit_off + n + 7) >> 3;
        for (i = 0; i < needed && byte_pos + i < s->buffer_len; i++) {
            acc |= (uint64_t)s->buffer[byte_pos + i] << (8 * i);
        }
    }

    acc >>= bit_off;
    if (n == 32)
        return (uint32_t)acc;
    return (uint32_t)(acc & ((1ULL << n) - 1ULL));
}

static inline unsigned int get_bits(GetBitContext *s, int n)
{
    return get_bits_long(s, n);
}

static inline uint64_t get_bits64(GetBitContext *s, int n)
{
    if (n <= 32)
        return (uint64_t)get_bits_long(s, n);
    {
        uint64_t lo = (uint64_t)get_bits_long(s, 32);
        uint64_t hi = (uint64_t)get_bits_long(s, n - 32);
        return lo | (hi << 32);
    }
}

static inline int32_t get_sbits(GetBitContext *s, int n)
{
    uint32_t v;
    unsigned int shift;
    if (n <= 0)
        return 0;
    v = get_bits_long(s, n);
    shift = 32U - (unsigned int)n;
    return (int32_t)(v << shift) >> shift;
}

#endif
