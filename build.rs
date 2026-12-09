//! Stamp the tool version into the binary (REQ-008 stage 0-2) and optionally
//! compile the vendored `shtsume` v1.2.7e C engine when feature `sh-native`
//! is enabled.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=RT_TOOL_COMMIT");
    println!("cargo:rerun-if-changed=.git/HEAD");
    let commit = std::env::var("RT_TOOL_COMMIT")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            Command::new("git")
                .args(["rev-parse", "HEAD"])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=RT_TOOL_COMMIT={commit}");

    if std::env::var_os("CARGO_FEATURE_SH_NATIVE").is_some() {
        build_sh_native();
    }
}

fn build_sh_native() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let sh_src_dir = manifest_dir.join("third_party/shtsume/source");
    let ffi_c = manifest_dir.join("third_party/shtsume_ffi.c");

    println!("cargo:rerun-if-changed=third_party/shtsume_ffi.c");
    println!("cargo:rerun-if-changed=third_party/shtsume/source");

    let c_files = [
        "base.c",
        "bitboard.c",
        "dtools.c",
        "global.c",
        "nbase.c",
        "ncheck.c",
        "ndtools.c",
        "nevasion.c",
        "nsearchinf.c",
        "ntbase.c",
        "nusi.c",
        "shtsume.c",
        "usi.c",
    ];

    let cc = std::env::var("CC").unwrap_or_else(|_| "cc".to_string());
    let mut objs = Vec::with_capacity(c_files.len() + 1);

    for name in &c_files {
        let src = sh_src_dir.join(name);
        let obj = out_dir.join(format!("sh_{name}.o"));
        let status = Command::new(&cc)
            .args([
                "-std=gnu11",
                "-D_POSIX_C_SOURCE=200809L",
                "-D_DEFAULT_SOURCE",
                "-O3",
                "-w",
                "-c",
            ])
            .arg(&src)
            .arg("-o")
            .arg(&obj)
            .status()
            .expect("failed to spawn C compiler for shtsume");
        assert!(status.success(), "failed to compile {}", src.display());
        objs.push(obj);
    }

    let ffi_obj = out_dir.join("sh_ffi.o");
    let status = Command::new(&cc)
        .args([
            "-std=gnu11",
            "-D_POSIX_C_SOURCE=200809L",
            "-D_DEFAULT_SOURCE",
            "-O3",
            "-w",
            "-I",
        ])
        .arg(manifest_dir.join("third_party"))
        .arg("-I")
        .arg(&sh_src_dir)
        .arg("-c")
        .arg(&ffi_c)
        .arg("-o")
        .arg(&ffi_obj)
        .status()
        .expect("failed to spawn C compiler for shtsume_ffi.c");
    assert!(status.success(), "failed to compile shtsume_ffi.c");
    objs.push(ffi_obj);

    let lib_path = out_dir.join("libshtsume_ffi.a");
    let status = Command::new("ar")
        .arg("rcs")
        .arg(&lib_path)
        .args(&objs)
        .status()
        .expect("failed to run ar");
    assert!(status.success(), "ar failed creating libshtsume_ffi.a");

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=shtsume_ffi");
}
