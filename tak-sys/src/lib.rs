//! FFmpeg LGPL `takdec` 子集的薄 FFI 封装。
//!
//! 本 crate 隔离了全部 `unsafe` 边界：
//! * 向 C 侧提供基于 Rust 全局分配器的 16 字节对齐 `capstan_tak_alloc` / `capstan_tak_free`，
//!   避免在 `wasm32-unknown-unknown` 上引入任何 libc / WASI 依赖；
//! * 向上层 `capstan-plugin-tak` 暴露 100% 安全的 Rust API。

use std::alloc::{Layout, alloc, dealloc};
use std::ffi::c_void;
use std::ptr::NonNull;

/// 16 字节对齐，满足 `takdec.c` 中 `DECLARE_ALIGNED(16, ...)` 的要求。
const ALLOC_ALIGN: usize = 16;

#[repr(C)]
struct RawFrameInfo {
    flags: i32,
    frame_num: i32,
    sample_rate: i32,
    channels: i32,
    bps: i32,
    frame_samples: i32,
    last_frame_samples: i32,
    total_samples: i64,
}

#[repr(C)]
struct CapstanTakDecoder {
    _private: [u8; 0],
}

/// 供 C 侧 `av_fast_malloc` 与解码器上下文使用的对齐分配器（头部存总字节数，便于释放）。
#[unsafe(no_mangle)]
pub extern "C" fn capstan_tak_alloc(size: usize) -> *mut c_void {
    let Some(total) = size.checked_add(ALLOC_ALIGN) else {
        return std::ptr::null_mut();
    };
    let Ok(layout) = Layout::from_size_align(total, ALLOC_ALIGN) else {
        return std::ptr::null_mut();
    };
    // SAFETY: layout 大小非零且对齐合法（16 字节，为 2 的幂）。
    let raw = unsafe { alloc(layout) };
    if raw.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: raw 至少有 ALLOC_ALIGN 字节且 16 字节对齐，足够存放 usize。
    unsafe {
        raw.cast::<usize>().write(total);
        raw.add(ALLOC_ALIGN).cast::<c_void>()
    }
}

/// 释放由 [`capstan_tak_alloc`] 分配的内存块。
#[unsafe(no_mangle)]
pub extern "C" fn capstan_tak_free(ptr: *mut c_void) {
    if ptr.is_null() {
        return;
    }
    // SAFETY: ptr 来自 capstan_tak_alloc，向前退 ALLOC_ALIGN 即头部，存有精确 total 字节数。
    unsafe {
        let base = ptr.cast::<u8>().sub(ALLOC_ALIGN);
        let total = base.cast::<usize>().read();
        if let Ok(layout) = Layout::from_size_align(total, ALLOC_ALIGN) {
            dealloc(base, layout);
        }
    }
}

unsafe extern "C" {
    fn capstan_tak_check_crc(buf: *const u8, len: u32) -> i32;
    fn capstan_tak_parse_streaminfo(
        buf: *const u8,
        len: u32,
        out: *mut RawFrameInfo,
    ) -> i32;
    fn capstan_tak_probe_frame_header(
        buf: *const u8,
        len: u32,
        out: *mut RawFrameInfo,
    ) -> i32;
    fn capstan_tak_create(streaminfo: *const u8, streaminfo_len: u32) -> *mut CapstanTakDecoder;
    fn capstan_tak_destroy(dec: *mut CapstanTakDecoder);
    fn capstan_tak_decode_frame(
        dec: *mut CapstanTakDecoder,
        pkt: *const u8,
        pkt_len: u32,
        out_f32: *mut f32,
        max_floats: u32,
    ) -> i32;
}

/// 从 `STREAMINFO` 或帧头解析出的 TAK 流/帧参数。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameInfo {
    pub flags: i32,
    pub frame_num: u32,
    pub sample_rate: u32,
    pub channels: u16,
    pub bit_depth: u8,
    pub frame_samples: u32,
    pub last_frame_samples: u32,
    pub total_samples: u64,
}

impl FrameInfo {
    pub const FLAG_IS_LAST: i32 = 0x1;
    pub const FLAG_HAS_INFO: i32 = 0x2;

    fn from_raw(raw: RawFrameInfo) -> Self {
        Self {
            flags: raw.flags,
            frame_num: u32::try_from(raw.frame_num).unwrap_or(0),
            sample_rate: u32::try_from(raw.sample_rate).unwrap_or(0),
            channels: u16::try_from(raw.channels).unwrap_or(0),
            bit_depth: u8::try_from(raw.bps).unwrap_or(0),
            frame_samples: u32::try_from(raw.frame_samples).unwrap_or(0),
            last_frame_samples: u32::try_from(raw.last_frame_samples).unwrap_or(0),
            total_samples: u64::try_from(raw.total_samples).unwrap_or(0),
        }
    }

    #[must_use]
    pub const fn is_last(&self) -> bool {
        (self.flags & Self::FLAG_IS_LAST) != 0
    }
}

/// 校验 TAK CRC-24（`buf` 含末尾 3 字节大端 CRC）。
#[must_use]
pub fn check_crc(buf: &[u8]) -> bool {
    let Ok(len) = u32::try_from(buf.len()) else {
        return false;
    };
    // SAFETY: 只读传递有效切片指针与长度。
    unsafe { capstan_tak_check_crc(buf.as_ptr(), len) == 0 }
}

/// 解析容器 `STREAMINFO` 块负载（不含末尾 3 字节 CRC）。
#[must_use]
pub fn parse_streaminfo(buf: &[u8]) -> Option<FrameInfo> {
    let len = u32::try_from(buf.len()).ok()?;
    let mut raw = RawFrameInfo {
        flags: 0,
        frame_num: 0,
        sample_rate: 0,
        channels: 0,
        bps: 0,
        frame_samples: 0,
        last_frame_samples: 0,
        total_samples: 0,
    };
    // SAFETY: buf 与 raw 指针有效。
    let ret = unsafe { capstan_tak_parse_streaminfo(buf.as_ptr(), len, &mut raw) };
    (ret == 0).then(|| FrameInfo::from_raw(raw))
}

/// 解析并 CRC 校验位于 `buf` 开头的 TAK 帧头；成功返回 `(帧头字节数, FrameInfo)`。
#[must_use]
pub fn probe_frame_header(buf: &[u8]) -> Option<(usize, FrameInfo)> {
    let len = u32::try_from(buf.len()).ok()?;
    let mut raw = RawFrameInfo {
        flags: 0,
        frame_num: 0,
        sample_rate: 0,
        channels: 0,
        bps: 0,
        frame_samples: 0,
        last_frame_samples: 0,
        total_samples: 0,
    };
    // SAFETY: buf 与 raw 指针有效。
    let hsize = unsafe { capstan_tak_probe_frame_header(buf.as_ptr(), len, &mut raw) };
    usize::try_from(hsize)
        .ok()
        .filter(|size| *size > 0)
        .map(|size| (size, FrameInfo::from_raw(raw)))
}

/// 单流 TAK 帧解码器句柄。
pub struct TakDecoder {
    raw: NonNull<CapstanTakDecoder>,
}

// SAFETY: 解码器状态完全独立，不依赖任何全局可变状态（CRC-24 表只读初始化一次）。
unsafe impl Send for TakDecoder {}

impl TakDecoder {
    /// 以容器 `STREAMINFO` 负载（不含末尾 3 字节 CRC）创建解码器。
    #[must_use]
    pub fn new(streaminfo: &[u8]) -> Option<Self> {
        let len = u32::try_from(streaminfo.len()).ok()?;
        // SAFETY: streaminfo 指针与长度有效。
        let ptr = unsafe { capstan_tak_create(streaminfo.as_ptr(), len) };
        NonNull::new(ptr).map(|raw| Self { raw })
    }

    /// 解码一整帧 TAK 数据包并输出归一化交错 `f32` 到 `out`。成功返回每声道采样帧数。
    pub fn decode_frame(&mut self, pkt: &[u8], out: &mut [f32]) -> Result<usize, i32> {
        let pkt_len = u32::try_from(pkt.len()).map_err(|_| -22)?;
        let max_floats = u32::try_from(out.len()).map_err(|_| -22)?;
        // SAFETY: self.raw、pkt 与 out 均有效且互不重叠。
        let ret = unsafe {
            capstan_tak_decode_frame(
                self.raw.as_ptr(),
                pkt.as_ptr(),
                pkt_len,
                out.as_mut_ptr(),
                max_floats,
            )
        };
        usize::try_from(ret).map_err(|_| ret)
    }
}

impl Drop for TakDecoder {
    fn drop(&mut self) {
        // SAFETY: self.raw 由 capstan_tak_create 创建且只在 Drop 释放一次。
        unsafe {
            capstan_tak_destroy(self.raw.as_ptr());
        }
    }
}
