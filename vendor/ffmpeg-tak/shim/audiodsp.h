#ifndef CAPSTAN_TAK_AUDIODSP_H
#define CAPSTAN_TAK_AUDIODSP_H

#include <stdint.h>

typedef struct AudioDSPContext {
    int32_t (*scalarproduct_int16)(const int16_t *v1, const int16_t *v2, int order);
} AudioDSPContext;

void ff_audiodsp_init(AudioDSPContext *c);

#endif
