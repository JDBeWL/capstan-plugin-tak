use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let vendor_dir = manifest_dir.join("../vendor/ffmpeg-tak");
    let shim_dir = vendor_dir.join("shim");
    let upstream_dir = vendor_dir.join("upstream");

    for rel in [
        "tak_bridge.h",
        "tak_bridge.c",
        "upstream/tak.h",
        "upstream/tak.c",
        "upstream/takdsp.h",
        "upstream/takdsp.c",
        "upstream/takdec.c",
        "shim/config.h",
        "shim/get_bits.h",
        "shim/unary.h",
        "shim/audiodsp.h",
        "shim/avcodec.h",
        "shim/codec_internal.h",
        "shim/thread.h",
        "shim/libavutil/attributes.h",
        "shim/libavutil/channel_layout.h",
        "shim/libavutil/crc.h",
        "shim/libavutil/internal.h",
        "shim/libavutil/intreadwrite.h",
        "shim/libavutil/mem.h",
        "shim/libavutil/mem_internal.h",
        "shim/libavutil/samplefmt.h",
    ] {
        println!("cargo:rerun-if-changed={}", vendor_dir.join(rel).display());
    }
    println!("cargo:rerun-if-env-changed=WASI_SDK_PATH");
    println!("cargo:rerun-if-env-changed=CAPSTAN_TAK_CLANG");
    println!("cargo:rerun-if-env-changed=CAPSTAN_TAK_AR");

    let sources = [
        upstream_dir.join("tak.c"),
        upstream_dir.join("takdsp.c"),
        vendor_dir.join("tak_bridge.c"),
    ];

    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    if target_arch == "wasm32" {
        build_wasm32(&vendor_dir, &shim_dir, &upstream_dir, &sources);
    } else {
        build_native(&vendor_dir, &shim_dir, &upstream_dir, &sources);
    }
}

fn build_wasm32(vendor_dir: &Path, shim_dir: &Path, upstream_dir: &Path, sources: &[PathBuf]) {
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let (clang, ar) = locate_wasm_toolchain();

    let mut objs = Vec::with_capacity(sources.len());
    for src in sources {
        let stem = src
            .file_stem()
            .and_then(|s| s.to_str())
            .expect("source stem");
        let obj = out_dir.join(format!("{stem}.o"));
        let status = Command::new(&clang)
            .args([
                "--target=wasm32-unknown-unknown",
                "-O3",
                "-ffreestanding",
                "-fno-exceptions",
                "-Wno-shift-op-parentheses",
                "-Wno-pointer-sign",
                "-Wno-bitwise-op-parentheses",
                "-Wno-parentheses",
                "-Wno-switch",
            ])
            .arg("-I")
            .arg(shim_dir)
            .arg("-I")
            .arg(upstream_dir)
            .arg("-I")
            .arg(vendor_dir)
            .arg("-c")
            .arg(src)
            .arg("-o")
            .arg(&obj)
            .status()
            .unwrap_or_else(|err| {
                panic!(
                    "无法执行 {} 编译 {}：{err}（请设置 WASI_SDK_PATH）",
                    clang.display(),
                    src.display()
                )
            });
        assert!(
            status.success(),
            "编译 {} 失败，退出码 {:?}",
            src.display(),
            status.code()
        );
        objs.push(obj);
    }

    let archive = out_dir.join("libcapstan_tak.a");
    if archive.exists() {
        let _ = std::fs::remove_file(&archive);
    }
    let mut ar_cmd = Command::new(&ar);
    ar_cmd.arg("rcs").arg(&archive);
    for obj in &objs {
        ar_cmd.arg(obj);
    }
    let status = ar_cmd.status().unwrap_or_else(|err| {
        panic!("无法执行 {} 打包静态库：{err}", ar.display());
    });
    assert!(status.success(), "打包 libcapstan_tak.a 失败");

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=capstan_tak");
}

fn build_native(vendor_dir: &Path, shim_dir: &Path, upstream_dir: &Path, sources: &[PathBuf]) {
    let mut build = cc::Build::new();
    build
        .include(shim_dir)
        .include(upstream_dir)
        .include(vendor_dir)
        .warnings(false);
    for src in sources {
        build.file(src);
    }
    build.compile("capstan_tak");
}

fn locate_wasm_toolchain() -> (PathBuf, PathBuf) {
    if let (Ok(clang), Ok(ar)) = (env::var("CAPSTAN_TAK_CLANG"), env::var("CAPSTAN_TAK_AR")) {
        return (PathBuf::from(clang), PathBuf::from(ar));
    }

    let exe = if cfg!(windows) { ".exe" } else { "" };
    if let Some(sdk) = find_wasi_sdk() {
        let bin = sdk.join("bin");
        let clang = bin.join(format!("clang{exe}"));
        let ar = bin.join(format!("llvm-ar{exe}"));
        if clang.is_file() && ar.is_file() {
            return (clang, ar);
        }
    }

    (
        PathBuf::from(format!("clang{exe}")),
        PathBuf::from(format!("llvm-ar{exe}")),
    )
}

fn find_wasi_sdk() -> Option<PathBuf> {
    if let Ok(path) = env::var("WASI_SDK_PATH") {
        let p = PathBuf::from(path);
        if p.is_dir() {
            return Some(p);
        }
    }
    // Windows 下用户刚写入用户级环境变量而当前终端尚未重启时，尝试从注册表读取。
    #[cfg(windows)]
    {
        if let Ok(output) = Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                "[Environment]::GetEnvironmentVariable('WASI_SDK_PATH','User')",
            ])
            .output()
            && output.status.success()
        {
            let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if !text.is_empty() {
                let p = PathBuf::from(text);
                if p.is_dir() {
                    return Some(p);
                }
            }
        }
    }
    None
}
