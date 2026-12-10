//! # capstan-plugin-tak
//!
//! Capstan 的 TAK（Tom's lossless Audio Kompressor）WASM Component 解码插件。
//!
//! * 契约：`capstan:decoder@0.3.0`（`crates/capstan-plugin-api/wit/capstan-decoder-v3.wit`）；
//! * 零 WASI 导入：只依赖 `host-media-io`（单文件只读 `read-at` / `byte-len`）与 `host-log`；
//! * 许可：LGPL-2.1-or-later（链接未修改的 FFmpeg LGPL `takdec.c` / `tak.c` / `takdsp.c` 子集），
//!   独立发布为 `.capstan-pkg`，与主程序（MIT OR Apache-2.0）严格隔离。

#![deny(unsafe_code)]

pub mod container;

/// 宿主要求的格式标识，与 `manifest.toml` 的 `decoder_formats` 一致。
pub const DECODER_FORMAT: &str = "tak";

/// 单次 `decode` 建议返回的帧数上限，避免一次分配过大线性内存。
pub const DECODE_CHUNK_FRAMES: u32 = 8192;

#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
mod guest {
    use std::sync::{Mutex, OnceLock, PoisonError};

    use crate::DECODER_FORMAT;
    use crate::container::{MediaReader, TakSession};

    wit_bindgen::generate!({
        path: "../../crates/capstan-plugin-api/wit/capstan-decoder-v3.wit",
        world: "audio-decoder-plugin",
        generate_all,
    });

    use exports::capstan::decoder::audio_decoder::{DecodedChunk, Guest, StreamInfo};

    struct HostMediaIo;

    impl MediaReader for HostMediaIo {
        fn read_at(&mut self, offset: u64, max_bytes: u32) -> Result<Vec<u8>, String> {
            capstan::decoder::host_media_io::read_at(offset, max_bytes)
        }

        fn byte_len(&mut self) -> Option<u64> {
            capstan::decoder::host_media_io::byte_len()
        }
    }

    fn session_slot() -> &'static Mutex<Option<TakSession<HostMediaIo>>> {
        static SLOT: OnceLock<Mutex<Option<TakSession<HostMediaIo>>>> = OnceLock::new();
        SLOT.get_or_init(|| Mutex::new(None))
    }

    struct TakDecoderGuest;

    impl Guest for TakDecoderGuest {
        fn open(file_name: String) -> Result<StreamInfo, String> {
            let session = TakSession::open(HostMediaIo)?;
            let info = session.info();
            capstan::plugin::host_log::log(
                "info",
                &format!(
                    "已打开 TAK：{file_name} ({}Hz {}ch {}bit, {} frames)",
                    info.sample_rate, info.channels, info.bit_depth, info.total_samples
                ),
            );
            let mut slot = session_slot()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *slot = Some(session);
            Ok(StreamInfo {
                format: DECODER_FORMAT.to_owned(),
                sample_rate: info.sample_rate,
                channels: info.channels,
                bit_depth: (info.bit_depth > 0).then_some(info.bit_depth),
                total_frames: (info.total_samples > 0).then_some(info.total_samples),
            })
        }

        fn decode(max_frames: u32) -> Result<DecodedChunk, String> {
            let mut slot = session_slot()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let Some(session) = slot.as_mut() else {
                return Err("TAK 解码会话尚未打开".to_owned());
            };
            let (frames, interleaved_f32, is_eof) = session.decode(max_frames)?;
            Ok(DecodedChunk {
                frames,
                interleaved_f32,
                is_eof,
            })
        }

        fn seek(target_frame: u64) -> Result<u64, String> {
            let mut slot = session_slot()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let Some(session) = slot.as_mut() else {
                return Err("TAK 解码会话尚未打开".to_owned());
            };
            session.seek(target_frame)
        }

        fn close() {
            let mut slot = session_slot()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *slot = None;
        }
    }

    export!(TakDecoderGuest);
}

#[cfg(test)]
mod tests {
    use crate::container::{MediaReader, TakSession};

    struct SliceReader(Vec<u8>);

    impl MediaReader for SliceReader {
        fn read_at(&mut self, offset: u64, max_bytes: u32) -> Result<Vec<u8>, String> {
            let Ok(start) = usize::try_from(offset) else {
                return Ok(Vec::new());
            };
            if start >= self.0.len() {
                return Ok(Vec::new());
            }
            let end = start.saturating_add(max_bytes as usize).min(self.0.len());
            Ok(self.0[start..end].to_vec())
        }

        fn byte_len(&mut self) -> Option<u64> {
            Some(self.0.len() as u64)
        }
    }

    /// 精确的 FFmpeg `AV_CRC_24_IEEE`（poly 0x864CFB, init 0xCE04B7），用于测试构造合法 TAK 位流。
    fn tak_crc24(bytes: &[u8]) -> [u8; 3] {
        let mut table = [0u32; 256];
        for i in 0..256u32 {
            let mut c = i << 24;
            for _ in 0..8 {
                let mask = if (c & 0x8000_0000) != 0 {
                    0x864CFB00u32
                } else {
                    0
                };
                c = (c << 1) ^ mask;
            }
            table[i as usize] = c.swap_bytes();
        }
        let mut crc = 0xCE04B7u32;
        for &b in bytes {
            crc = table[((crc as u8) ^ b) as usize] ^ (crc >> 8);
        }
        [
            ((crc >> 16) & 0xff) as u8,
            ((crc >> 8) & 0xff) as u8,
            (crc & 0xff) as u8,
        ]
    }

    struct BitWriter {
        bytes: Vec<u8>,
        bit_pos: usize,
    }

    impl BitWriter {
        fn new() -> Self {
            Self {
                bytes: Vec::new(),
                bit_pos: 0,
            }
        }

        fn put(&mut self, val: u64, bits: u32) {
            for i in 0..bits as usize {
                let byte_idx = self.bit_pos / 8;
                let bit_off = self.bit_pos % 8;
                if byte_idx >= self.bytes.len() {
                    self.bytes.push(0);
                }
                if ((val >> i) & 1) != 0 {
                    self.bytes[byte_idx] |= 1 << bit_off;
                }
                self.bit_pos += 1;
            }
        }

        fn put_signed(&mut self, val: i32, bits: u32) {
            let mask = (1u64 << bits) - 1;
            self.put((val as i64 as u64) & mask, bits);
        }

        fn align(&mut self) {
            let rem = self.bit_pos % 8;
            if rem != 0 {
                self.put(0, (8 - rem) as u32);
            }
        }
    }

    fn build_streaminfo(sample_rate: u32, channels: u16, bps: u8, total_samples: u64) -> Vec<u8> {
        let mut bw = BitWriter::new();
        bw.put(2, 6); // codec = TAK_CODEC_MONO_STEREO
        bw.put(0, 4); // profile
        bw.put(7, 4); // frame_type = 7 => 512 samples/frame
        bw.put(total_samples, 35);
        bw.put(0, 3); // data_type = 0 (integer PCM)
        bw.put(u64::from(sample_rate - 6000), 18);
        bw.put(u64::from(bps - 8), 5);
        bw.put(u64::from(channels - 1), 4);
        bw.put(0, 1); // no extended format / layout
        bw.align();
        bw.bytes
    }

    fn build_meta_block(kind: u8, payload: &[u8]) -> Vec<u8> {
        if kind == 0 {
            return vec![0, 0, 0, 0];
        }
        let crc = tak_crc24(payload);
        let size = (payload.len() + 3) as u32;
        let mut out = Vec::with_capacity(4 + size as usize);
        out.push(kind);
        out.push((size & 0xff) as u8);
        out.push(((size >> 8) & 0xff) as u8);
        out.push(((size >> 16) & 0xff) as u8);
        out.extend_from_slice(payload);
        out.extend_from_slice(&crc);
        out
    }

    /// 构造一帧合法 TAK 帧（`nb_samples < 16` 直接原始采样编码，或 `nb_samples == 512` 零残差静音帧）。
    fn build_raw_last_frame(
        frame_num: u32,
        streaminfo: &[u8],
        left: &[i16],
        right: &[i16],
    ) -> Vec<u8> {
        assert_eq!(left.len(), right.len());
        assert!(left.len() < 16 && !left.is_empty());

        let mut hdr = BitWriter::new();
        hdr.put(0xA0FF, 16); // sync id
        hdr.put(0x3, 3); // flags = IS_LAST | HAS_INFO
        hdr.put(u64::from(frame_num), 21);
        hdr.put((left.len() - 1) as u64, 14);
        hdr.put(0, 2); // padding after last_frame_samples
        // 内嵌 STREAMINFO（按字节写回原样位流）
        for &b in streaminfo {
            hdr.put(u64::from(b), 8);
        }
        hdr.put(0, 6); // no extra header field
        hdr.align();
        let hdr_crc = tak_crc24(&hdr.bytes);

        let mut body = BitWriter::new();
        for &s in left {
            body.put_signed(i32::from(s), 16);
        }
        for &s in right {
            body.put_signed(i32::from(s), 16);
        }
        body.align();
        let body_crc = tak_crc24(&body.bytes);

        let mut pkt = Vec::new();
        pkt.extend_from_slice(&hdr.bytes);
        pkt.extend_from_slice(&hdr_crc);
        pkt.extend_from_slice(&body.bytes);
        pkt.extend_from_slice(&body_crc);
        pkt
    }

    /// 构造一帧 512 样本的完整编码帧（首样本 + 全零残差 + LPC 0 + 立体声无去相关）。
    fn build_encoded_frame(frame_num: u32, first_l: i16, first_r: i16) -> Vec<u8> {
        let mut hdr = BitWriter::new();
        hdr.put(0xA0FF, 16);
        hdr.put(0x0, 3); // flags = normal frame
        hdr.put(u64::from(frame_num), 21);
        hdr.align();
        let hdr_crc = tak_crc24(&hdr.bytes);

        let mut body = BitWriter::new();
        for first in [first_l, first_r] {
            body.put(0, 1); // sample_shift = 0 (esc4: bit0=0)
            body.put_signed(i32::from(first), 16); // first sample
            body.put(0, 2); // lpc_mode = 0
            body.put(0, 3); // nb_subframes = 1 (0 + 1)
            // subframe 0:
            body.put(0, 1); // no predictor -> decode_residues
            body.put(0, 1); // single segment
            body.put(0, 6); // mode = 0 (all zeros)
        }
        // stereo decorrelation header:
        body.put(0, 1); // nb_subframes = 1
        body.put(0, 3); // dmode = 0 (none)
        body.align();
        let body_crc = tak_crc24(&body.bytes);

        let mut pkt = Vec::new();
        pkt.extend_from_slice(&hdr.bytes);
        pkt.extend_from_slice(&hdr_crc);
        pkt.extend_from_slice(&body.bytes);
        pkt.extend_from_slice(&body_crc);
        pkt
    }

    #[test]
    fn decodes_multiframe_tak_bitstream_and_seeks_sample_accurately() {
        let last_l: [i16; 4] = [16384, -16384, 8192, -8192];
        let last_r: [i16; 4] = [-8192, 8192, 16384, -16384];
        let total_samples = 512 * 3 + 4;
        let streaminfo = build_streaminfo(44_100, 2, 16, total_samples);

        let f0 = build_encoded_frame(0, 1000, -1000);
        let f1 = build_encoded_frame(1, 2000, -2000);
        let f2 = build_encoded_frame(2, 3000, -3000);
        let f3 = build_raw_last_frame(3, &streaminfo, &last_l, &last_r);

        let last_rel_pos = (f0.len() + f1.len() + f2.len()) as u64;
        let last_rel_size = f3.len() as u64;
        let last_packed = last_rel_pos | (last_rel_size << 40);
        let last_payload = last_packed.to_le_bytes();

        let mut file = Vec::new();
        // 前导 ID3v2.3 标签，验证容器能跳过 ID3v2。
        file.extend_from_slice(b"ID3\x03\x00\x00\x00\x00\x00\x08");
        file.extend_from_slice(&[0u8; 8]);
        file.extend_from_slice(b"tBaK");
        file.extend_from_slice(&build_meta_block(1, &streaminfo));
        file.extend_from_slice(&build_meta_block(7, &last_payload));
        file.extend_from_slice(&build_meta_block(0, &[]));
        file.extend_from_slice(&f0);
        file.extend_from_slice(&f1);
        file.extend_from_slice(&f2);
        file.extend_from_slice(&f3);

        let mut session = TakSession::open(SliceReader(file)).expect("打开 TAK 会话");
        assert_eq!(session.info().sample_rate, 44_100);
        assert_eq!(session.info().channels, 2);
        assert_eq!(session.info().bit_depth, 16);
        assert_eq!(session.info().total_samples, total_samples);

        // 1. 顺序完整解码全部 1540 帧。
        let mut all = Vec::new();
        loop {
            let (n, chunk, eof) = session.decode(300).expect("解码块");
            assert_eq!(chunk.len(), n as usize * 2);
            all.extend_from_slice(&chunk);
            if eof {
                break;
            }
        }
        assert_eq!(all.len(), total_samples as usize * 2);
        // 核对第 0/1/2 帧的首样本与第 3 帧全部 4 组立体声采样精确值。
        assert!((all[0] - 1000.0 / 32768.0).abs() < 1e-6);
        assert!((all[1] + 1000.0 / 32768.0).abs() < 1e-6);
        assert!((all[512 * 2] - 2000.0 / 32768.0).abs() < 1e-6);
        assert!((all[1024 * 2] - 3000.0 / 32768.0).abs() < 1e-6);
        assert!((all[1536 * 2] - 0.5).abs() < 1e-6);
        assert!((all[1536 * 2 + 1] + 0.25).abs() < 1e-6);
        assert!((all[1539 * 2] + 0.25).abs() < 1e-6);
        assert!((all[1539 * 2 + 1] + 0.5).abs() < 1e-6);

        // 2. 采样级精准跳转到最后一帧内部第 2 个样本（frame 1538）。
        let landed = session.seek(1538).expect("精准 seek");
        assert_eq!(landed, 1538);
        let (n, tail, eof) = session.decode(16).expect("seek 后解码");
        assert_eq!(n, 2);
        assert!(eof);
        assert!((tail[0] - 0.25).abs() < 1e-6);
        assert!((tail[1] - 0.5).abs() < 1e-6);
        assert!((tail[2] + 0.25).abs() < 1e-6);
        assert!((tail[3] + 0.5).abs() < 1e-6);

        // 3. 跳回第 1 帧开头（frame 512）。
        let landed = session.seek(512).expect("跳回中间帧");
        assert_eq!(landed, 512);
        let (n, mid, eof) = session.decode(4).expect("解码中间帧");
        assert_eq!(n, 4);
        assert!(!eof);
        assert!((mid[0] - 2000.0 / 32768.0).abs() < 1e-6);
        assert!((mid[1] + 2000.0 / 32768.0).abs() < 1e-6);
    }
}
