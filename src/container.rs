//! TAK 容器解复用与采样级定位（纯安全 Rust，经 `MediaReader` 抽象对接 `host-media-io`）。
//!
//! 严格对齐 FFmpeg `libavformat/takdec.c` 与 `libavcodec/tak_parser.c`：
//! * 跳过文件前导 `ID3v2` 标签；
//! * 校验 `tBaK` 魔数与元数据块链（`STREAMINFO` / `LAST_FRAME` / `END`）及 CRC-24；
//! * `LAST_FRAME` 的 40 位偏移量相对 `END` 块结束后的 `data_start` 计算；
//! * 帧边界以 `0xFF 0xA0` + 帧头 CRC-24 + 连续 `frame_num` 三重校验切分；
//! * `seek` 使用已发现帧索引 + 插值二分查找定位目标帧并精确裁掉帧内前导样本。

use std::collections::BTreeMap;

use capstan_tak_sys::{FrameInfo, TakDecoder};

/// 每次向宿主 `host-media-io::read-at` 读取的块大小（128 KiB，远低于 1 MiB 宿主上限）。
const READ_CHUNK: u32 = 128 * 1024;
/// 二分定位时每次探测的窗口大小（128 KiB，足以覆盖任意 250ms 无损 TAK 帧）。
const PROBE_WINDOW: u32 = 128 * 1024;
/// 单帧数据包体积上限（2 MiB），防止畸形文件导致线性内存无限扩张。
const MAX_FRAME_PACKET_BYTES: usize = 2 * 1024 * 1024;
/// TAK 帧头最大字节数（`TAK_MAX_FRAME_HEADER_BYTES` 约为 28 字节，留足余量）。
const MIN_HEADER_LOOKAHEAD: usize = 48;

mod meta_type {
    pub const END: u8 = 0;
    pub const STREAMINFO: u8 = 1;
    pub const LAST_FRAME: u8 = 7;
}

/// 媒体随机只读抽象。WASM 下由 `host-media-io` 实现，本机测试下由内存切片实现。
pub trait MediaReader {
    fn read_at(&mut self, offset: u64, max_bytes: u32) -> Result<Vec<u8>, String>;
    fn byte_len(&mut self) -> Option<u64>;
}

/// 解析好的 TAK 容器头信息。
#[derive(Clone, Debug)]
pub struct TakContainer {
    pub streaminfo: Vec<u8>,
    pub info: FrameInfo,
    pub data_start: u64,
    pub data_end: u64,
    pub last_frame_abs_pos: Option<u64>,
}

impl TakContainer {
    pub fn parse<R: MediaReader>(reader: &mut R) -> Result<Self, String> {
        let file_len = reader.byte_len();
        let mut pos = skip_id3v2(reader)?;

        let magic = read_exact_at(reader, pos, 4)?;
        if magic.as_slice() != b"tBaK" {
            return Err("不是有效的 TAK 文件（缺少 tBaK 魔数）".to_owned());
        }
        pos += 4;

        let mut streaminfo: Option<Vec<u8>> = None;
        let mut parsed_info: Option<FrameInfo> = None;
        let mut last_frame_rel: Option<(u64, u64)> = None;
        let mut found_end = false;

        for _ in 0..128 {
            let head = read_exact_at(reader, pos, 4)?;
            pos += 4;
            let kind = head[0] & 0x7f;
            let size = u32::from_le_bytes([head[1], head[2], head[3], 0]);

            if kind == meta_type::END {
                found_end = true;
                break;
            }
            if size < 3 {
                return Err(format!("TAK 元数据块 {kind} 长度非法：{size}"));
            }

            match kind {
                meta_type::STREAMINFO => {
                    if size > 1024 {
                        return Err(format!("TAK STREAMINFO 块过大：{size}"));
                    }
                    let block = read_exact_at(reader, pos, size)?;
                    pos += u64::from(size);
                    if !capstan_tak_sys::check_crc(&block) {
                        return Err("TAK STREAMINFO CRC-24 校验失败".to_owned());
                    }
                    let payload = &block[..block.len() - 3];
                    let info = capstan_tak_sys::parse_streaminfo(payload)
                        .ok_or_else(|| "无法解析 TAK STREAMINFO".to_owned())?;
                    streaminfo = Some(payload.to_vec());
                    parsed_info = Some(info);
                }
                meta_type::LAST_FRAME => {
                    if size != 11 {
                        return Err(format!("TAK LAST_FRAME 块长度异常：{size}"));
                    }
                    let block = read_exact_at(reader, pos, size)?;
                    pos += u64::from(size);
                    if !capstan_tak_sys::check_crc(&block) {
                        return Err("TAK LAST_FRAME CRC-24 校验失败".to_owned());
                    }
                    let payload = &block[..8];
                    let (rel_pos, rel_size) = parse_last_frame(payload);
                    last_frame_rel = Some((rel_pos, rel_size));
                }
                _ => {
                    pos = pos
                        .checked_add(u64::from(size))
                        .ok_or_else(|| "TAK 元数据块偏移溢出".to_owned())?;
                }
            }
        }

        if !found_end {
            return Err("TAK 文件缺少元数据 END 标记".to_owned());
        }
        let streaminfo =
            streaminfo.ok_or_else(|| "TAK 文件缺少 STREAMINFO 元数据块".to_owned())?;
        let info = parsed_info.ok_or_else(|| "TAK STREAMINFO 无效".to_owned())?;
        if info.sample_rate == 0 || info.channels == 0 || info.frame_samples == 0 {
            return Err("TAK STREAMINFO 音频参数无效".to_owned());
        }

        let data_start = pos;
        let (data_end, last_frame_abs_pos) = match last_frame_rel {
            Some((rel_pos, rel_size)) => {
                let abs_last = data_start.saturating_add(rel_pos);
                let mut end = abs_last.saturating_add(rel_size);
                if let Some(len) = file_len {
                    end = end.min(len);
                }
                (end.max(data_start), Some(abs_last))
            }
            None => (file_len.unwrap_or(u64::MAX), None),
        };

        Ok(Self {
            streaminfo,
            info,
            data_start,
            data_end,
            last_frame_abs_pos,
        })
    }
}

/// 完整的 TAK 解码会话：负责分帧、C 解码器调用、PCM 缓冲与采样级精准 `seek`。
pub struct TakSession<R: MediaReader> {
    reader: R,
    container: TakContainer,
    decoder: TakDecoder,
    /// 已读入的字节窗口及其在文件中的起始偏移。
    buf: Vec<u8>,
    buf_offset: u64,
    cursor: usize,
    /// 下一次向宿主 `read_at` 读取的文件偏移。
    next_read_offset: u64,
    reader_eof: bool,
    stream_eof: bool,
    /// 已知帧号 → 文件绝对字节偏移，避免重复二分。
    frame_offsets: BTreeMap<u32, u64>,
    /// 单帧解码工作缓冲，复用避免频繁分配。
    frame_pcm: Vec<f32>,
    /// 待吐出的交错 f32 样本缓冲。
    pending_pcm: Vec<f32>,
    pending_pos: usize,
    /// 当前待输出的首个样本对应的每声道帧号。
    current_frame: u64,
}

impl<R: MediaReader> TakSession<R> {
    pub fn open(mut reader: R) -> Result<Self, String> {
        let container = TakContainer::parse(&mut reader)?;
        let decoder = TakDecoder::new(&container.streaminfo)
            .ok_or_else(|| "初始化 TAK 解码器失败".to_owned())?;
        let max_frame_floats =
            usize::try_from(container.info.frame_samples.max(16_384)).unwrap_or(16_384)
                * usize::from(container.info.channels);

        let mut frame_offsets = BTreeMap::new();
        frame_offsets.insert(0, container.data_start);

        let data_start = container.data_start;
        Ok(Self {
            reader,
            container,
            decoder,
            buf: Vec::new(),
            buf_offset: data_start,
            cursor: 0,
            next_read_offset: data_start,
            reader_eof: false,
            stream_eof: false,
            frame_offsets,
            frame_pcm: vec![0.0; max_frame_floats],
            pending_pcm: Vec::new(),
            pending_pos: 0,
            current_frame: 0,
        })
    }

    #[must_use]
    pub const fn info(&self) -> FrameInfo {
        self.container.info
    }

    /// 解码至多 `max_frames` 帧交错 `f32` PCM，返回 `(frames, samples, is_eof)`。
    pub fn decode(&mut self, max_frames: u32) -> Result<(u32, Vec<f32>, bool), String> {
        let max_frames = usize::try_from(max_frames.max(1)).unwrap_or(4096);
        let channels = usize::from(self.container.info.channels);
        let max_floats = max_frames.saturating_mul(channels);
        let mut out = Vec::with_capacity(max_floats.min(65_536 * channels));

        while out.len() < max_floats {
            if self.pending_pos < self.pending_pcm.len() {
                let avail = self.pending_pcm.len() - self.pending_pos;
                let take = avail.min(max_floats - out.len());
                out.extend_from_slice(&self.pending_pcm[self.pending_pos..self.pending_pos + take]);
                self.pending_pos += take;
                if self.pending_pos >= self.pending_pcm.len() {
                    self.pending_pcm.clear();
                    self.pending_pos = 0;
                }
                continue;
            }

            if self.stream_eof {
                break;
            }

            match self.decode_next_frame_into_pending()? {
                true => {}
                false => {
                    self.stream_eof = true;
                    break;
                }
            }
        }

        let frames_out = out.len() / channels;
        self.current_frame = self.current_frame.saturating_add(frames_out as u64);
        let is_eof = self.stream_eof && self.pending_pos >= self.pending_pcm.len();
        Ok((u32::try_from(frames_out).unwrap_or(u32::MAX), out, is_eof))
    }

    /// 精准跳转到 `target_frame`（每声道样本帧号），返回实际落点帧号。
    pub fn seek(&mut self, target_frame: u64) -> Result<u64, String> {
        let total = self.container.info.total_samples;
        let clamped = if total > 0 {
            target_frame.min(total)
        } else {
            target_frame
        };

        self.pending_pcm.clear();
        self.pending_pos = 0;

        if total > 0 && clamped >= total {
            self.stream_eof = true;
            self.current_frame = total;
            return Ok(total);
        }

        let frame_samples = u64::from(self.container.info.frame_samples);
        let target_idx = u32::try_from(clamped / frame_samples).unwrap_or(u32::MAX);
        let skip_in_frame = usize::try_from(clamped % frame_samples).unwrap_or(0);

        let start_offset = self.locate_frame_offset(target_idx)?;
        self.reset_reader_at(start_offset);

        // 步进到目标帧（正常情况下就是第一帧；若定位落在略早的帧上，则顺序跨过少数几帧）。
        for _ in 0..64 {
            let Some((hdr, packet)) = self.read_next_packet()? else {
                self.stream_eof = true;
                self.current_frame = total;
                return Ok(self.current_frame);
            };
            if hdr.frame_num < target_idx {
                continue;
            }
            let decoded_frames = self.decode_packet_to_pending(&packet)?;
            let landed_frame_start = u64::from(hdr.frame_num).saturating_mul(frame_samples);
            let channels = usize::from(self.container.info.channels);
            if hdr.frame_num == target_idx {
                let drop_frames = skip_in_frame.min(decoded_frames);
                self.pending_pos = drop_frames * channels;
                self.current_frame = landed_frame_start + drop_frames as u64;
            } else {
                self.pending_pos = 0;
                self.current_frame = landed_frame_start;
            }
            return Ok(self.current_frame);
        }

        Err(format!("TAK 跳转到样本帧 {target_frame} 超出步进上限"))
    }

    fn reset_reader_at(&mut self, offset: u64) {
        self.buf.clear();
        self.buf_offset = offset;
        self.cursor = 0;
        self.next_read_offset = offset;
        self.reader_eof = offset >= self.container.data_end;
        self.stream_eof = false;
    }

    fn decode_next_frame_into_pending(&mut self) -> Result<bool, String> {
        let Some((_hdr, packet)) = self.read_next_packet()? else {
            return Ok(false);
        };
        let _ = self.decode_packet_to_pending(&packet)?;
        Ok(true)
    }

    fn decode_packet_to_pending(&mut self, packet: &[u8]) -> Result<usize, String> {
        let channels = usize::from(self.container.info.channels);
        let decoded_frames = self
            .decoder
            .decode_frame(packet, &mut self.frame_pcm)
            .map_err(|code| format!("TAK 帧解码失败（错误码 {code}）"))?;
        let float_count = decoded_frames.saturating_mul(channels);
        self.pending_pcm.clear();
        self.pending_pcm
            .extend_from_slice(&self.frame_pcm[..float_count]);
        self.pending_pos = 0;
        Ok(decoded_frames)
    }

    /// 填充底层字节缓冲，使 `buf[cursor..]` 至少有 `min_avail` 字节（或到达 `data_end`）。
    fn ensure_buffered(&mut self, min_avail: usize) -> Result<(), String> {
        // 丢弃已消费前缀，保持缓冲紧凑。
        if self.cursor > 0 && (self.cursor >= 64 * 1024 || self.buf.len() >= 256 * 1024) {
            self.buf.drain(..self.cursor);
            self.buf_offset = self.buf_offset.saturating_add(self.cursor as u64);
            self.cursor = 0;
        }

        while self.buf.len().saturating_sub(self.cursor) < min_avail && !self.reader_eof {
            if self.next_read_offset >= self.container.data_end {
                self.reader_eof = true;
                break;
            }
            let remaining = self.container.data_end - self.next_read_offset;
            let want = u32::try_from(remaining.min(u64::from(READ_CHUNK))).unwrap_or(READ_CHUNK);
            if want == 0 {
                self.reader_eof = true;
                break;
            }
            let chunk = self.reader.read_at(self.next_read_offset, want)?;
            if chunk.is_empty() {
                self.reader_eof = true;
                break;
            }
            self.next_read_offset = self.next_read_offset.saturating_add(chunk.len() as u64);
            self.buf.extend_from_slice(&chunk);
            if self.buf.len().saturating_sub(self.cursor) > MAX_FRAME_PACKET_BYTES {
                return Err("TAK 单帧体积超过 2 MiB 安全上限".to_owned());
            }
        }
        Ok(())
    }

    /// 从当前位置切出下一整帧 TAK 数据包（含帧头与帧尾 CRC-24）。
    fn read_next_packet(&mut self) -> Result<Option<(FrameInfo, Vec<u8>)>, String> {
        // 1. 定位当前帧起点。
        let (hdr_len, cur_info) = loop {
            self.ensure_buffered(MIN_HEADER_LOOKAHEAD)?;
            let avail = self.buf.len().saturating_sub(self.cursor);
            if avail < 8 {
                return Ok(None);
            }
            if let Some((offset_rel, hdr_len, info)) =
                find_frame_header(&self.buf[self.cursor..], None)
            {
                self.cursor += offset_rel;
                break (hdr_len, info);
            }
            if self.reader_eof {
                return Ok(None);
            }
            // 没找到有效帧头时，前进但保留末尾 48 字节避免跨块截断帧头。
            let advance = avail.saturating_sub(MIN_HEADER_LOOKAHEAD);
            if advance > 0 {
                self.cursor += advance;
            } else {
                self.ensure_buffered(avail + READ_CHUNK as usize)?;
            }
        };

        let cur_abs = self.buf_offset.saturating_add(self.cursor as u64);
        self.frame_offsets.insert(cur_info.frame_num, cur_abs);

        // 2. 若标记为最后一帧：若 `data_end` 已知，直接读完剩余有效字节。
        if cur_info.is_last() {
            if self.container.data_end < u64::MAX {
                let remain = self.container.data_end.saturating_sub(cur_abs);
                let target_len = usize::try_from(remain.min(MAX_FRAME_PACKET_BYTES as u64))
                    .unwrap_or(MAX_FRAME_PACKET_BYTES);
                self.ensure_buffered(target_len)?;
                let available = self.buf.len().saturating_sub(self.cursor);
                let take = available.min(target_len);
                let pkt = self.buf[self.cursor..self.cursor + take].to_vec();
                self.cursor += take;
                self.stream_eof = true;
                return Ok(Some((cur_info, pkt)));
            }
        }

        // 3. 扫描下一帧起点（要求 `frame_num == cur_info.frame_num + 1`），切出当前完整帧。
        let expected_next = cur_info.frame_num.saturating_add(1);
        let mut scan_from = hdr_len;
        loop {
            let need = scan_from.saturating_add(MIN_HEADER_LOOKAHEAD);
            self.ensure_buffered(need)?;
            let slice = &self.buf[self.cursor..];
            if slice.len() > scan_from {
                if let Some((rel, _next_hdr_len, next_info)) =
                    find_frame_header(&slice[scan_from..], Some(expected_next))
                {
                    let pkt_len = scan_from + rel;
                    let pkt = slice[..pkt_len].to_vec();
                    let next_abs = cur_abs.saturating_add(pkt_len as u64);
                    self.frame_offsets.insert(next_info.frame_num, next_abs);
                    self.cursor += pkt_len;
                    return Ok(Some((cur_info, pkt)));
                }
            }

            if self.reader_eof {
                // 到达有效音频尾：把剩余数据作为最后一帧吐出。
                let pkt = slice.to_vec();
                self.cursor = self.buf.len();
                self.stream_eof = true;
                return Ok((pkt.len() >= hdr_len).then_some((cur_info, pkt)));
            }

            // 下轮从刚扫描末尾回退 MIN_HEADER_LOOKAHEAD 字节继续，防止帧头跨读取块。
            let safe_end = slice.len().saturating_sub(MIN_HEADER_LOOKAHEAD);
            if safe_end > scan_from {
                scan_from = safe_end;
            }
            let grow_to = slice.len().saturating_add(READ_CHUNK as usize);
            if grow_to > MAX_FRAME_PACKET_BYTES {
                return Err("TAK 帧同步扫描超过单帧上限".to_owned());
            }
            self.ensure_buffered(grow_to)?;
        }
    }

    /// 定位目标帧号 `target_idx` 在文件中的字节偏移（命中缓存 → 末帧捷径 → 插值二分）。
    fn locate_frame_offset(&mut self, target_idx: u32) -> Result<u64, String> {
        if target_idx == 0 {
            return Ok(self.container.data_start);
        }
        if let Some(&exact) = self.frame_offsets.get(&target_idx) {
            return Ok(exact);
        }

        // 若目标落在已知最后一帧且有 `LAST_FRAME` 偏移，直接验证。
        if let Some(last_pos) = self.container.last_frame_abs_pos
            && let Some((found_offset, found_info)) = self.probe_first_frame_at(last_pos, 4096)?
        {
            self.frame_offsets
                .insert(found_info.frame_num, found_offset);
            if found_info.frame_num == target_idx {
                return Ok(found_offset);
            }
        }

        let total_frames_est = if self.container.info.total_samples > 0 {
            u32::try_from(
                self.container
                    .info
                    .total_samples
                    .div_ceil(u64::from(self.container.info.frame_samples)),
            )
            .unwrap_or(u32::MAX)
        } else {
            u32::MAX
        };

        let (mut lo_idx, mut lo_byte) = self
            .frame_offsets
            .range(..target_idx)
            .next_back()
            .map_or((0u32, self.container.data_start), |(&idx, &off)| (idx, off));
        let (mut hi_idx, mut hi_byte) = self
            .frame_offsets
            .range(target_idx..)
            .next()
            .map_or((total_frames_est, self.container.data_end), |(&idx, &off)| {
                (idx, off)
            });

        if hi_byte == u64::MAX {
            // 文件长度未知，只能从最近已知帧顺序前推。
            return Ok(lo_byte);
        }

        for iter in 0..24 {
            if target_idx.saturating_sub(lo_idx) <= 8 || hi_byte <= lo_byte + u64::from(PROBE_WINDOW)
            {
                return Ok(lo_byte);
            }

            let probe_pos = if iter < 4 && hi_idx < u32::MAX && hi_idx > lo_idx {
                let ratio_num = u64::from(target_idx - lo_idx);
                let ratio_den = u64::from(hi_idx - lo_idx);
                let span = hi_byte - lo_byte;
                let est = lo_byte + span.saturating_mul(ratio_num) / ratio_den;
                // 略往前偏半个窗口，提高一次命中或落在目标前方的概率。
                est.saturating_sub(u64::from(PROBE_WINDOW) / 4)
                    .clamp(lo_byte + 1, hi_byte - 1)
            } else {
                lo_byte + (hi_byte - lo_byte) / 2
            };

            let Some((found_off, found_info)) =
                self.probe_first_frame_at(probe_pos, PROBE_WINDOW)?
            else {
                // 探测窗口里没发现帧头，说明落在单帧内部或尾端；收缩上界。
                hi_byte = probe_pos;
                continue;
            };

            self.frame_offsets.insert(found_info.frame_num, found_off);

            if found_info.frame_num == target_idx {
                return Ok(found_off);
            }
            if found_info.frame_num < target_idx {
                if found_off <= lo_byte {
                    return Ok(lo_byte);
                }
                lo_idx = found_info.frame_num;
                lo_byte = found_off;
            } else {
                if found_off >= hi_byte {
                    return Ok(lo_byte);
                }
                hi_idx = found_info.frame_num;
                hi_byte = found_off;
            }
        }

        Ok(lo_byte)
    }

    fn probe_first_frame_at(
        &mut self,
        offset: u64,
        window: u32,
    ) -> Result<Option<(u64, FrameInfo)>, String> {
        if offset >= self.container.data_end {
            return Ok(None);
        }
        let max_len = self.container.data_end - offset;
        let to_read = u32::try_from(max_len.min(u64::from(window))).unwrap_or(window);
        if to_read < 8 {
            return Ok(None);
        }
        let chunk = self.reader.read_at(offset, to_read)?;
        let Some((rel, _hdr_len, info)) = find_frame_header(&chunk, None) else {
            return Ok(None);
        };
        Ok(Some((offset.saturating_add(rel as u64), info)))
    }
}

/// 在 `bytes` 中查找第一个通过 `0xFF 0xA0` + 帧头解析 + CRC-24 校验的 TAK 帧头。
/// 若提供 `expected_frame_num`，则额外要求帧号精确相等，彻底杜绝负载字节误同步。
fn find_frame_header(bytes: &[u8], expected_frame_num: Option<u32>) -> Option<(usize, usize, FrameInfo)> {
    let mut i = 0usize;
    while i + 8 <= bytes.len() {
        if bytes[i] == 0xFF && bytes[i + 1] == 0xA0 {
            if let Some((hdr_len, info)) = capstan_tak_sys::probe_frame_header(&bytes[i..]) {
                if expected_frame_num.is_none_or(|want| info.frame_num == want) {
                    return Some((i, hdr_len, info));
                }
            }
        }
        i += 1;
    }
    None
}

fn skip_id3v2<R: MediaReader>(reader: &mut R) -> Result<u64, String> {
    let head = reader.read_at(0, 10)?;
    if head.len() < 10 || &head[..3] != b"ID3" {
        return Ok(0);
    }
    let flags = head[5];
    let size = head[6..10]
        .iter()
        .fold(0u64, |acc, byte| (acc << 7) | u64::from(byte & 0x7f));
    let footer = u64::from(flags & 0x10 != 0) * 10;
    Ok(10 + size + footer)
}

fn read_exact_at<R: MediaReader>(
    reader: &mut R,
    offset: u64,
    len: u32,
) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
    let mut cur = offset;
    let mut remain = len;
    while remain > 0 {
        let chunk = reader.read_at(cur, remain)?;
        if chunk.is_empty() {
            return Err("读取 TAK 文件时遇到意外 EOF".to_owned());
        }
        let got = u32::try_from(chunk.len()).unwrap_or(remain);
        out.extend_from_slice(&chunk);
        cur = cur.saturating_add(u64::from(got));
        remain = remain.saturating_sub(got);
    }
    Ok(out)
}

/// 按 LSB-first 从 `LAST_FRAME` 8 字节负载中解出 40 位 `pos` 与 24 位 `size`。
fn parse_last_frame(payload: &[u8]) -> (u64, u64) {
    let raw = u64::from_le_bytes([
        payload[0], payload[1], payload[2], payload[3], payload[4], payload[5], payload[6],
        payload[7],
    ]);
    let rel_pos = raw & ((1u64 << 40) - 1);
    let rel_size = (raw >> 40) & ((1u64 << 24) - 1);
    (rel_pos, rel_size)
}
