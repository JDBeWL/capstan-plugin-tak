#ifndef CAPSTAN_TAK_UNARY_H
#define CAPSTAN_TAK_UNARY_H

#include "get_bits.h"

static inline int get_unary(GetBitContext *gb, int stop, int len)
{
    int i;
    for (i = 0; i < len && (int)get_bits1(gb) != stop; i++)
        ;
    return i;
}

#endif
