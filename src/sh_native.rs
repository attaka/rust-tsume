//! Safe Rust FFI wrapper for the vendored `shtsume` v1.2.7e C engine
//! (MIT License, Copyright (c) 2022-2025 Hkijin).
//!
//! Because `shtsume` stores search state in C globals, all FFI invocations are
//! serialized behind a `Mutex<()>`. Soundness contract (Phase SH-4): raw
//! `shtsume` verdicts are **never** trusted without independent verification.

use crate::board::{Board, Move};
use crate::engine::{EngineConfig, EngineResult, EngineVerdict};
use crate::solver::{verify_pv, verify_pv_excl};
use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::sync::Mutex;
use std::time::Instant;

#[repr(C)]
struct ShFfiResult {
    verdict: i32,
    plies: i32,
    nodes: u64,
    tt_entries: u64,
    redundant: u32,
    pv_len: u32,
    pv_buf: [c_char; 8192],
}

unsafe extern "C" {
    fn sh_ffi_solve(
        sfen: *const c_char,
        tt_mb: u64,
        time_limit_ms: i32,
        search_level: u8,
        out: *mut ShFfiResult,
    );
}

static SH_FFI_LOCK: Mutex<()> = Mutex::new(());

pub fn solve_sh_native(board: &Board, cfg: &EngineConfig) -> EngineResult {
    let _guard = SH_FFI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let sfen = board.to_sfen();
    let c_sfen = CString::new(sfen).expect("SFEN contains no interior NUL");
    let mut raw = ShFfiResult {
        verdict: 0,
        plies: 0,
        nodes: 0,
        tt_entries: 0,
        redundant: 0,
        pv_len: 0,
        pv_buf: [0; 8192],
    };
    let timeout_ms = cfg
        .timeout_ms
        .map(|ms| ms.min(i32::MAX as u64) as i32)
        .unwrap_or(-1);

    let t0 = Instant::now();
    unsafe {
        sh_ffi_solve(
            c_sfen.as_ptr(),
            cfg.tt_mb.max(1) as u64,
            timeout_ms,
            cfg.search_level,
            &mut raw as *mut ShFfiResult,
        );
    }
    let elapsed_us = t0.elapsed().as_micros() as u64;

    let raw_verdict = match raw.verdict {
        1 => EngineVerdict::Mate,
        2 => EngineVerdict::NoMate,
        _ => EngineVerdict::Unknown,
    };

    let mut pv = Vec::new();
    if raw.verdict == 1 && raw.pv_len > 0 {
        let pv_str = unsafe { CStr::from_ptr(raw.pv_buf.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        for tok in pv_str.split_whitespace() {
            if let Some(mv) = Move::from_usi(tok) {
                pv.push(mv);
            } else {
                pv.clear();
                break;
            }
        }
    }

    // Phase SH-4 independent verification gate:
    // - A raw `Mate` is accepted only if the reconstructed PV passes
    //   independent replay verification (`verify_pv` or `verify_pv_excl`).
    // - A raw `NoMate` from shtsume is NEVER blindly certified under
    //   `verify_independently = true` because shtsume uses heuristic
    //   loop-nomate (`PRE_PROOF_MAX`) and `invalid_drops` pre-filtering.
    let (verdict, verified) = if !cfg.verify_independently {
        (raw_verdict, false)
    } else {
        match raw_verdict {
            EngineVerdict::Mate => {
                let ok = !pv.is_empty() && (verify_pv(board, &pv) || verify_pv_excl(board, &pv));
                if ok {
                    (EngineVerdict::Mate, true)
                } else {
                    (EngineVerdict::Unknown, false)
                }
            }
            EngineVerdict::NoMate => (EngineVerdict::Unknown, false),
            EngineVerdict::Unknown => (EngineVerdict::Unknown, false),
        }
    };

    EngineResult {
        verdict,
        raw_verdict,
        pv: if verdict == EngineVerdict::Mate {
            pv
        } else {
            Vec::new()
        },
        nodes: raw.nodes,
        tt_entries: raw.tt_entries,
        elapsed_us,
        verified,
    }
}
