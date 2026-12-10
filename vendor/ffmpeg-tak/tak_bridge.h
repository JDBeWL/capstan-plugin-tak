#ifndef CAPSTAN_TAK_BRIDGE_H
#define CAPSTAN_TAK_BRIDGE_H

#include <stdint.h>

typedef struct CapstanTakDecoder CapstanTakDecoder;

typedef struct CapstanTakFrameInfo {
    int32_t flags;
    int32_t frame_num;
    int32_t sample_rate;
    int32_t channels;
    int32_t bps;
    int32_t frame_samples;
    int32_t last_frame_samples;
    int64_t total_samples;
} CapstanTakFrameInfo;

/* 校验 TAK CRC-24（buf 含末尾 3 字节大端 CRC）。返回 0 表示校验通过。 */
int32_t capstan_tak_check_crc(const uint8_t *buf, uint32_t len);

/* 解析 STREAMINFO 负载（不含末尾 3 字节 CRC）。返回 0 表示成功。 */
int32_t capstan_tak_parse_streaminfo(const uint8_t *buf, uint32_t len, CapstanTakFrameInfo *out);

/* 解析并校验一帧帧头（含 0xFF 0xA0 同步字与帧头 CRC-24）。成功返回帧头字节数 (>0)，失败返回负值。 */
int32_t capstan_tak_probe_frame_header(const uint8_t *buf, uint32_t len, CapstanTakFrameInfo *out);

/* 创建解码器实例，并以容器 STREAMINFO 预填充状态，确保任意帧跳转后立即可解。 */
CapstanTakDecoder *capstan_tak_create(const uint8_t *streaminfo, uint32_t streaminfo_len);

/* 释放解码器实例。 */
void capstan_tak_destroy(CapstanTakDecoder *dec);

/* 解码一整帧 TAK 数据包，并输出归一化交错 f32 到 out_f32。返回每声道帧数 (>0) 或负错误码。 */
int32_t capstan_tak_decode_frame(CapstanTakDecoder *dec,
                                 const uint8_t *pkt,
                                 uint32_t pkt_len,
                                 float *out_f32,
                                 uint32_t max_floats);

#endif
