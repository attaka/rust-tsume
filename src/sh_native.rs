//! Safe Rust FFI wrapper for the vendored `shtsume` v1.2.7e C engine
//! (MIT License, Copyright (c) 2022-2025 Hkijin).
//!
//! Because `shtsume` stores search state in C globals, all FFI invocations are
//! serialized behind a `Mutex<()>`. Soundness contract (Phase SH-4): raw
//! `shtsume` verdicts are **never** trusted without independent `ProofDag`
//! extraction (covering 100% of legal defender evasions) and verification via
//! `check_proof_dag_for_controlled` + `verify_proof_dag_covering`.

use crate::board::{Board, Move};
use crate::control::{Control, StopReason};
use crate::engine::{EngineConfig, EngineResult, EngineVerdict};
use crate::movegen::{checking_moves, evasion_moves, is_mated};
use crate::piece::Piece;
use crate::proof::{
    check_proof_dag_for_controlled, verify_proof_dag_covering, BoardCoreKey, ExactBoardKey,
    ProofDag, ProofId, StrictHandEnvelope,
};
use crate::sh_rust::ShRustSolver;
use crate::solver::{verify_pv, verify_pv_excl};
use crate::tt_dfpn::pack_hand;
use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_EXTRACT_DEPTH: usize = 2048;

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

    fn sh_ffi_query_or_proof_moves(
        sfen: *const c_char,
        out_moves_buf: *mut c_char,
        out_buf_size: u32,
    ) -> i32;
}

static SH_FFI_LOCK: Mutex<()> = Mutex::new(());

/// Query `g_tbase` (while `SH_FFI_LOCK` is held) for checking moves at `board`
/// whose child is proven in `g_tbase`, filtered strictly through Rust's own
/// `checking_moves(board)` so upstream SH movegen bugs can never inject illegal
/// moves.
fn query_sh_tt_or_candidates(board: &Board, legal_checks: &[Move]) -> Vec<Move> {
    let sfen = board.to_sfen();
    let Ok(c_sfen) = CString::new(sfen) else {
        return Vec::new();
    };
    let mut buf = [0 as c_char; 4096];
    let n = unsafe { sh_ffi_query_or_proof_moves(c_sfen.as_ptr(), buf.as_mut_ptr(), 4096) };
    if n <= 0 {
        return Vec::new();
    }
    let s = unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy();
    let mut out = Vec::with_capacity(n as usize);
    for tok in s.split_whitespace() {
        if let Some(mv) = Move::from_usi(tok) {
            if legal_checks.contains(&mv) && !out.contains(&mv) {
                out.push(mv);
            }
        }
    }
    out
}

/// Phase SH-4: Extract a strictly acyclic `ProofDag` from `sh-native`'s live
/// `g_tbase` while enumerating **100% of legal defender evasions** in Rust
/// (`evasion_moves`). Any evasion branch omitted by `shtsume`'s heuristic
/// `invalid_drops` (or evicted by GC) is proved on demand via `fallback_solver`.
#[allow(clippy::too_many_arguments)]
fn extract_sh_native_dag_rec(
    board: &mut Board,
    is_or: bool,
    dag: &mut ProofDag,
    memo: &mut HashMap<BoardCoreKey, Vec<(ProofId, StrictHandEnvelope)>>,
    on_stack: &mut HashSet<ExactBoardKey>,
    fallback: &mut Option<ShRustSolver>,
    attacker: crate::piece::Color,
    deadline: Option<Instant>,
    ctl: &mut Control,
    depth: usize,
) -> Result<Option<(ProofId, StrictHandEnvelope)>, StopReason> {
    if depth > MAX_EXTRACT_DEPTH {
        return Ok(None);
    }
    ctl.step()?;
    let std_hands = crate::proof::hands_within_standard_bounds(board);
    let core_key = BoardCoreKey::from_board(board);
    if std_hands {
        let cur_atk = pack_hand(board.hand(attacker));
        let cur_def = pack_hand(board.hand(attacker.opp()));
        if let Some(entries) = memo.get(&core_key) {
            for &(pid, env) in entries {
                if env.covers(cur_atk, cur_def) {
                    return Ok(Some((pid, env)));
                }
            }
        }
    }
    let key = ExactBoardKey::from_board(board);
    if !on_stack.insert(key) {
        return Ok(None);
    }

    let out = if !is_or {
        if is_mated(board) {
            Ok(Some((
                ProofDag::MATED_ID,
                StrictHandEnvelope::for_mated(board, attacker),
            )))
        } else {
            let (mut evs, inter) = evasion_moves(board);
            evs.extend(inter);
            if evs.is_empty() {
                Ok(Some((
                    ProofDag::MATED_ID,
                    StrictHandEnvelope::for_mated(board, attacker),
                )))
            } else {
                let mut replies = Vec::with_capacity(evs.len());
                let mut envs_buf: Vec<(Move, Option<Piece>, StrictHandEnvelope)> =
                    Vec::with_capacity(evs.len());
                let mut all_ok = true;
                for mv in evs {
                    let captured = if mv.from.is_some() {
                        board.squares[mv.to as usize]
                    } else {
                        None
                    };
                    let undo = board.make_move(mv);
                    let sub = extract_sh_native_dag_rec(
                        board,
                        true,
                        dag,
                        memo,
                        on_stack,
                        fallback,
                        attacker,
                        deadline,
                        ctl,
                        depth + 1,
                    );
                    board.unmake_move(mv, undo);
                    match sub? {
                        Some((cid, cenv)) => {
                            replies.push((mv, cid));
                            envs_buf.push((mv, captured, cenv));
                        }
                        None => {
                            all_ok = false;
                            break;
                        }
                    }
                }
                if all_ok {
                    let env = StrictHandEnvelope::for_defend(board, attacker, &envs_buf);
                    Ok(Some((dag.add_defend(replies), env)))
                } else {
                    Ok(None)
                }
            }
        }
    } else {
        let checks = checking_moves(board);
        let mut found = None;

        // 1. Immediate 1-ply mate check in pure Rust (zero FFI call).
        for &mv in &checks {
            let undo = board.make_move(mv);
            let mated = is_mated(board);
            let cenv = if mated {
                Some(StrictHandEnvelope::for_mated(board, attacker))
            } else {
                None
            };
            board.unmake_move(mv, undo);
            if let Some(ce) = cenv {
                let env = StrictHandEnvelope::for_attack(board, attacker, mv, ce);
                found = Some((dag.add_attack(mv, ProofDag::MATED_ID), env));
                break;
            }
        }

        // 2. Query `g_tbase` for TT-proven checking moves (sorted by `sh` asc).
        if found.is_none() && !checks.is_empty() {
            let tt_cands = query_sh_tt_or_candidates(board, &checks);
            for mv in tt_cands {
                let undo = board.make_move(mv);
                let sub = extract_sh_native_dag_rec(
                    board,
                    false,
                    dag,
                    memo,
                    on_stack,
                    fallback,
                    attacker,
                    deadline,
                    ctl,
                    depth + 1,
                );
                board.unmake_move(mv, undo);
                if let Some((cid, cenv)) = sub? {
                    let env = StrictHandEnvelope::for_attack(board, attacker, mv, cenv);
                    found = Some((dag.add_attack(mv, cid), env));
                    break;
                }
            }
        }

        // 3. Fallback: if `g_tbase` missed this OR node (e.g., defender evasion
        //    omitted by `invalid_drops`, or TT GC eviction), prove and extract
        //    this subtree on demand with a lazily-allocated `ShRustSolver`.
        if found.is_none() && !checks.is_empty() {
            let fb = fallback.get_or_insert_with(|| {
                ShRustSolver::with_deadline(attacker, 4, 1_000_000, deadline)
            });
            on_stack.remove(&key);
            let sub = fb.prove_or_into_dag(board, dag, memo, on_stack, ctl, depth);
            on_stack.insert(key);
            found = sub?;
        }

        Ok(found)
    };

    on_stack.remove(&key);
    if std_hands {
        if let Ok(Some(entry)) = out {
            let slot = memo.entry(core_key).or_default();
            if slot.len() < 16 {
                slot.push(entry);
            }
        }
    }
    out
}

fn extract_sh_native_proof_dag(
    root: &Board,
    _tt_mb: usize,
    deadline: Option<Instant>,
    ctl: &mut Control,
) -> Result<Option<ProofDag>, StopReason> {
    let mut dag = ProofDag::new();
    let mut memo: HashMap<BoardCoreKey, Vec<(ProofId, StrictHandEnvelope)>> = HashMap::new();
    let mut on_stack: HashSet<ExactBoardKey> = HashSet::new();
    let mut fallback: Option<ShRustSolver> = None;
    let mut work = root.clone();
    let Some((root_id, _)) = extract_sh_native_dag_rec(
        &mut work,
        true,
        &mut dag,
        &mut memo,
        &mut on_stack,
        &mut fallback,
        root.turn,
        deadline,
        ctl,
        0,
    )?
    else {
        return Ok(None);
    };
    dag.set_root(root_id);
    Ok(Some(dag))
}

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
    let deadline = cfg
        .timeout_ms
        .map(|ms| Instant::now() + Duration::from_millis(ms));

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
    let search_us = t0.elapsed().as_micros() as u64;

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
    // - A raw `Mate` is accepted ONLY if a complete, strictly acyclic `ProofDag`
    //   covering 100% of legal defender evasions is extracted and passes BOTH
    //   `check_proof_dag_for_controlled` and `verify_proof_dag_covering`, AND
    //   the returned PV passes independent replay verification.
    // - A raw `NoMate` from shtsume is NEVER blindly certified under
    //   `verify_independently = true` because shtsume uses heuristic
    //   loop-nomate (`PRE_PROOF_MAX`) and `invalid_drops` pre-filtering.
    let (verdict, verified, final_pv, proof_dag, proven_bound) = if !cfg.verify_independently {
        (raw_verdict, false, pv, None, None)
    } else {
        match raw_verdict {
            EngineVerdict::Mate => {
                let mut ext_ctl = Control::new(None, deadline, Some(4_000_000));
                let cert =
                    match extract_sh_native_proof_dag(board, cfg.tt_mb, deadline, &mut ext_ctl) {
                        Ok(Some(dag)) => {
                            let mut chk_ctl = Control::new(None, deadline, Some(4_000_000));
                            let strict_ok = check_proof_dag_for_controlled(
                                board,
                                &dag,
                                board.turn,
                                &mut chk_ctl,
                            )
                            .unwrap_or(false);
                            let cov = if strict_ok {
                                let mut cov_ctl = Control::new(None, deadline, Some(4_000_000));
                                verify_proof_dag_covering(board, &dag, board.turn, &mut cov_ctl)
                                    .ok()
                                    .flatten()
                            } else {
                                None
                            };
                            cov.map(|vp| (dag, vp))
                        }
                        _ => None,
                    };
                if let Some((dag, vp)) = cert {
                    let chosen_pv = if !pv.is_empty()
                        && (verify_pv(board, &pv) || verify_pv_excl(board, &pv))
                    {
                        pv
                    } else if !vp.pv.is_empty() && verify_pv(board, &vp.pv) {
                        vp.pv
                    } else {
                        Vec::new()
                    };
                    if !chosen_pv.is_empty() {
                        (
                            EngineVerdict::Mate,
                            true,
                            chosen_pv,
                            Some(Arc::new(dag)),
                            Some(vp.upper_bound),
                        )
                    } else {
                        (EngineVerdict::Unknown, false, Vec::new(), None, None)
                    }
                } else {
                    (EngineVerdict::Unknown, false, Vec::new(), None, None)
                }
            }
            EngineVerdict::NoMate => (EngineVerdict::Unknown, false, Vec::new(), None, None),
            EngineVerdict::Unknown => (EngineVerdict::Unknown, false, Vec::new(), None, None),
        }
    };

    let elapsed_us = t0.elapsed().as_micros() as u64;
    EngineResult {
        verdict,
        raw_verdict,
        pv: final_pv,
        nodes: raw.nodes,
        tt_entries: raw.tt_entries,
        search_us,
        elapsed_us,
        verified,
        proof_dag,
        proven_bound,
    }
}
