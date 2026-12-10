#ifndef CAPSTAN_TAK_LIBAVUTIL_CHANNEL_LAYOUT_H
#define CAPSTAN_TAK_LIBAVUTIL_CHANNEL_LAYOUT_H

#include <stdint.h>

#define AV_CH_FRONT_LEFT              0x00000001ULL
#define AV_CH_FRONT_RIGHT             0x00000002ULL
#define AV_CH_FRONT_CENTER            0x00000004ULL
#define AV_CH_LOW_FREQUENCY           0x00000008ULL
#define AV_CH_BACK_LEFT               0x00000010ULL
#define AV_CH_BACK_RIGHT              0x00000020ULL
#define AV_CH_FRONT_LEFT_OF_CENTER    0x00000040ULL
#define AV_CH_FRONT_RIGHT_OF_CENTER   0x00000080ULL
#define AV_CH_BACK_CENTER             0x00000100ULL
#define AV_CH_SIDE_LEFT               0x00000200ULL
#define AV_CH_SIDE_RIGHT              0x00000400ULL
#define AV_CH_TOP_CENTER              0x00000800ULL
#define AV_CH_TOP_FRONT_LEFT          0x00001000ULL
#define AV_CH_TOP_FRONT_CENTER        0x00002000ULL
#define AV_CH_TOP_FRONT_RIGHT         0x00004000ULL
#define AV_CH_TOP_BACK_LEFT           0x00008000ULL
#define AV_CH_TOP_BACK_CENTER         0x00010000ULL
#define AV_CH_TOP_BACK_RIGHT          0x00020000ULL

enum AVChannelOrder {
    AV_CHANNEL_ORDER_UNSPEC = 0,
    AV_CHANNEL_ORDER_NATIVE = 1,
};

typedef struct AVChannelLayout {
    enum AVChannelOrder order;
    int nb_channels;
    uint64_t mask;
} AVChannelLayout;

static inline void av_channel_layout_uninit(AVChannelLayout *ch)
{
    ch->order = AV_CHANNEL_ORDER_UNSPEC;
    ch->nb_channels = 0;
    ch->mask = 0;
}

static inline int av_channel_layout_from_mask(AVChannelLayout *ch, uint64_t mask)
{
    int count = 0;
    uint64_t m = mask;
    while (m) {
        count += (int)(m & 1ULL);
        m >>= 1;
    }
    ch->order = AV_CHANNEL_ORDER_NATIVE;
    ch->nb_channels = count;
    ch->mask = mask;
    return 0;
}

#endif
