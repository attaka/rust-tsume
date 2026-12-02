#[cfg(feature = "research-stagnation")]
mod independent_observer_checks {
    use super::*;
    use crate::oracle::{oracle_solve, OracleVerdict};
    use crate::proof::check_proof_dag;
    use crate::solver::verify_pv;
    use std::collections::BTreeMap;
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    const BLACK_MATE: &str = "8k/9/8P/9/9/9/9/9/7R1 b G 1";
    const WHITE_MATE: &str = "1r7/9/9/9/9/9/p8/9/K8 w g 1";
    const BARE_GOLD: &str = "9/9/9/9/4k4/9/9/9/9 b G 1";
    const ROOK_CYCLE: &str = "9/9/9/9/4k4/9/9/9/4R4 b - 1";
    const Z076: &str = "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1";
    const HARD: &str = "4k4/9/9/9/9/9/9/9/9 b B4G2S9P2rb2s4n4l9p 1";
    const BOUNDED: &str = "8k/7P1/7L1/9/9/9/9/9/9 b GP 1";

    fn solver(visits: u64, observe: bool, mode: SolveMode, shallow: bool) -> DfpnSolver {
        let mut s = DfpnSolver::new(visits);
        s.set_solve_mode(mode);
        s.set_stagnation_telemetry(observe);
        if shallow {
            s.set_est_config(0, 0, true);
        } else {
            s.set_est_config(EST_DEPTH, EST_BUDGET, false);
        }
        s.set_keep_proofs(true);
        s
    }

    fn work(c: &telemetry::Counters) -> [u64; 9] {
        [
            c.expansions,
            c.candidates,
            c.settled,
            c.tt_lookups,
            c.tt_hits,
            c.tt_replacements,
            c.index_hits,
            c.history_blocks,
            c.repetitions,
        ]
    }

    fn event_tuple(e: &telemetry::Event) -> [u128; 12] {
        let mut out = [0; 12];
        out[..3].copy_from_slice(&[e.visits.into(), e.estimate_nodes.into(), e.elapsed_ns]);
        for (field, n) in out[3..].iter_mut().zip(work(&e.counters)) {
            *field = n.into();
        }
        out
    }

    fn check_counters(s: &DfpnSolver, total: u64, replay: bool) {
        let t = s.stagnation_telemetry().unwrap();
        assert!(t.stack.is_empty());
        assert_eq!(t.events.len() as u64 + t.dropped, total.saturating_sub(1));
        assert_eq!(t.counters.history_blocks, s.hd_unshared());
        let mut direct_child_costs = vec![[0; 12]; t.events.len()];
        let mut roots = [0; 12];
        let mut ancestors = Vec::new();
        let boards: BTreeMap<_, _> = if replay {
            t.boards
                .iter()
                .map(|(&id, sfen)| {
                    let board = Board::from_sfen(sfen).unwrap();
                    assert_eq!(board.to_sfen(), *sfen);
                    (id, board)
                })
                .collect()
        } else {
            BTreeMap::new()
        };
        for (id, e) in t.events.iter().enumerate() {
            assert_eq!(e.id, id);
            assert!(e.depth >= 1 && e.depth <= ancestors.len() + 1);
            ancestors.truncate(e.depth - 1);
            assert_eq!(e.parent_event, ancestors.last().copied());
            if let Some(p) = e.parent_event {
                assert_eq!(t.events[p].child_node, e.parent_node);
                assert_ne!(t.events[p].attacker, e.attacker);
            } else {
                assert_eq!(e.parent_node, 0);
                assert!(!e.attacker);
            }
            ancestors.push(id);
            assert!(e.visits >= 1);
            assert!(e.pre_pn < e.threshold_pn && e.pre_dn < e.threshold_dn);
            assert_eq!(e.best, if e.attacker { e.pre_dn } else { e.pre_pn });
            assert_eq!(e.gap, e.second.saturating_sub(e.best));
            let chosen_threshold = if e.attacker {
                e.threshold_dn
            } else {
                e.threshold_pn
            };
            assert!(chosen_threshold <= e.second.saturating_add(1).min(INF));
            assert_eq!(
                e.eligible_gap,
                e.eligible_second.map(|second| {
                    assert!(second >= e.best);
                    second - e.best
                })
            );
            assert!(e.eligible_second.is_none_or(|second| e.second <= second));
            assert_ne!(e.outcome, "pending");
            assert!(e.counters.tt_hits <= e.counters.tt_lookups);
            assert!(e.counters.history_blocks <= e.counters.index_hits);
            assert!(e.counters.index_hits <= e.counters.candidates);
            assert!(e.counters.repetitions <= e.counters.candidates);
            if replay {
                let parent = &boards[&e.parent_node];
                let child = &boards[&e.child_node];
                assert_eq!(parent.apply(e.selected_move), *child);
                assert!(gen_moves(parent, !e.attacker).contains(&e.selected_move));
                assert_eq!(child.turn == s.attacker_color, e.attacker);
                assert_eq!(
                    Move::from_usi(&e.selected_move.to_usi()),
                    Some(e.selected_move)
                );
            }
            let parent_cost = if let Some(parent) = e.parent_event {
                &mut direct_child_costs[parent]
            } else {
                &mut roots
            };
            for (sum, cost) in parent_cost.iter_mut().zip(event_tuple(e)) {
                *sum += cost;
            }
        }
        let all_root_costs = [u128::from(total), s.est_nodes().into(), u128::MAX];
        for (cost, usage) in all_root_costs
            .into_iter()
            .chain(work(&t.counters).into_iter().map(u128::from))
            .zip(roots)
        {
            assert!(usage <= cost);
        }
        if t.dropped == 0 && total > 0 {
            assert_eq!(roots[0], u128::from(total - 1));
        }
        for (e, child_costs) in t.events.iter().zip(direct_child_costs) {
            let parent_cost = event_tuple(e);
            assert!(child_costs.iter().zip(parent_cost).all(|(&a, b)| a <= b));
            if t.dropped == 0 {
                assert_eq!(e.visits as u128 - child_costs[0], 1);
            }
        }
    }

    #[test]
    fn fixed_selection_order_and_exact_edge_replay() {
        for (name, sfen, budget, shallow) in [
            ("bounded", BOUNDED, 500, true),
            ("z076", Z076, 20_000, false),
            ("cycle", ROOK_CYCLE, 2_000, true),
        ] {
            let b = Board::from_sfen(sfen).unwrap();
            let mut off = solver(budget, false, SolveMode::ProofOnly, shallow);
            let mut on = solver(budget, true, SolveMode::ProofOnly, shallow);
            off.traversal_order = Some(Vec::new());
            on.traversal_order = Some(Vec::new());
            let a = off.solve(&b);
            let z = on.solve(&b);
            assert_eq!(format!("{a:?}"), format!("{z:?}"));
            assert_eq!(off.traversal_order, on.traversal_order);
            assert_eq!(off.est_nodes(), on.est_nodes());
            assert_eq!(off.max_depth(), on.max_depth());
            assert_eq!(off.hd_unshared(), on.hd_unshared());
            assert_eq!(off.dominance_hits(), on.dominance_hits());
            assert_eq!(off.last_proven_upper_bound(), on.last_proven_upper_bound());
            assert_eq!(
                off.last_timings().est_proofs_stored,
                on.last_timings().est_proofs_stored
            );
            let t = on.stagnation_telemetry().unwrap();
            let actual: Vec<_> = t
                .events
                .iter()
                .map(|e| (e.parent_node, e.child_node, e.selected_move))
                .collect();
            assert!(!actual.is_empty(), "{name} must select at least one move");
            assert_eq!(actual, off.traversal_order.take().unwrap(), "{name}");
            assert_eq!(t.dropped, 0);
            check_counters(&on, on.visits, true);
            if name == "z076" {
                let DfpnResult::Mate { pv, .. } = &z else {
                    panic!("missing positive nonempty PV");
                };
                assert!(verify_pv(&b, pv));
            }
            if name == "bounded" {
                assert!(matches!(z, DfpnResult::Unknown { visits: 501, .. }));
                assert!(t.events.iter().any(|e| e.outcome == "visit_budget"));
            }
            println!(
                "{name} visits={} events={} verdict={z:?}",
                on.visits,
                actual.len()
            );
        }
    }

    #[test]
    fn exact_oracle_and_proof_dag_cross_checks() {
        for (name, sfen, expected) in [
            ("black-mate", BLACK_MATE, OracleVerdict::Mate(1)),
            ("white-mate", WHITE_MATE, OracleVerdict::Mate(1)),
            ("bare-gold", BARE_GOLD, OracleVerdict::NoMate),
            ("rook-cycle", ROOK_CYCLE, OracleVerdict::NoMate),
        ] {
            let b = Board::from_sfen(sfen).unwrap();
            let (reference, states) = oracle_solve(&b, 200_000);
            assert_eq!(reference, expected);
            let mut a = solver(20_000_000, false, SolveMode::ProofOnly, false);
            let mut z = solver(20_000_000, true, SolveMode::ProofOnly, false);
            let off = a.solve(&b);
            let on = z.solve(&b);
            assert_eq!(format!("{off:?}"), format!("{on:?}"));
            check_counters(&z, z.visits, false);
            match name {
                "bare-gold" => assert!(matches!(on, DfpnResult::NoMate { .. })),
                "rook-cycle" => {
                    assert!(matches!(on, DfpnResult::Unknown { .. }));
                    assert!(!z.aborted);
                    assert!(z.nodes[0].history_dependent);
                    assert_eq!(z.nodes[0].dn, 0);
                }
                _ => {
                    let DfpnResult::Mate { pv, .. } = &on else {
                        panic!("{name}: {on:?}");
                    };
                    assert_eq!(pv.len(), 1);
                    assert!(verify_pv(&b, pv));
                    for observe in [false, true] {
                        let mut dag_solver =
                            solver(20_000, observe, SolveMode::ProofDagOnly, false);
                        let dag_result = dag_solver.solve(&b);
                        assert!(matches!(dag_result, DfpnResult::Mate { .. }));
                        assert!(check_proof_dag(&b, dag_solver.last_proof_dag().unwrap()));
                    }
                }
            }
            println!(
                "{name} oracle={reference:?} states={states} solver={on:?} counters={:?}",
                z.stagnation_telemetry().unwrap().counters
            );
        }
        let b = Board::from_sfen(Z076).unwrap();
        for observe in [false, true] {
            let mut s = solver(2_000_000, observe, SolveMode::ProofDagOnly, false);
            let ans = s.solve(&b);
            let DfpnResult::Mate { pv, .. } = &ans else {
                panic!("{ans:?}");
            };
            assert!(verify_pv(&b, pv));
            let dag = s.last_proof_dag().unwrap();
            assert!(check_proof_dag(&b, dag));
            assert!(dag.len() > 1);
            println!(
                "z076 ProofDagOnly observe={observe} DAG-nodes={} upper-bound={:?}",
                dag.len(),
                s.last_proven_upper_bound()
            );
        }
    }

    #[test]
    fn cancellation_deadline_and_arena_exit_keep_unknown() {
        let b = Board::from_sfen(HARD).unwrap();
        for case in ["cancelled", "deadline", "arena_cap"] {
            let mut results = Vec::new();
            for observe in [false, true] {
                let mut s = solver(10_000_000, observe, SolveMode::ProofOnly, true);
                match case {
                    "cancelled" => s.set_cancellation(Some(Arc::new(AtomicBool::new(true))), None),
                    "deadline" => {
                        s.set_cancellation(None, Some(Instant::now() - Duration::from_secs(1)))
                    }
                    _ => s.set_arena_cap(1),
                }
                let ans = s.solve(&b);
                assert!(matches!(ans, DfpnResult::Unknown { .. }), "{case}: {ans:?}");
                if observe {
                    check_counters(&s, s.visits, true);
                    let t = s.stagnation_telemetry().unwrap();
                    if case == "arena_cap" {
                        assert!(t.events.iter().any(|e| e.outcome == case));
                    } else {
                        assert!(t.events.is_empty());
                    }
                }
                println!("{case} observe={observe} result={ans:?}");
                results.push(format!("{ans:?}"));
            }
            assert_eq!(results[0], results[1]);
        }
    }

    #[test]
    fn selected_child_poll_reports_cancellation() {
        let b = Board::from_sfen(BOUNDED).unwrap();
        let mv = gen_moves(&b, true)[0];
        for case in ["cancelled", "deadline"] {
            let mut s = solver(500, true, SolveMode::ProofOnly, true);
            s.nodes.push(Node {
                board: b.clone(),
                attacker: true,
                pn: 1,
                dn: 1,
                state: NodeState::Expanded {
                    moves: vec![mv],
                    children: vec![(mv, 1)],
                },
                history_dependent: false,
                estimated: true,
            });
            s.nodes.push(Node {
                board: b.apply(mv),
                attacker: false,
                pn: 1,
                dn: 1,
                state: NodeState::Unexpanded,
                history_dependent: false,
                estimated: false,
            });
            s.visits = 62; // Root entry is 63. The selected child polls on entry 64.
            if case == "cancelled" {
                s.set_cancellation(Some(Arc::new(AtomicBool::new(true))), None);
            } else {
                s.set_cancellation(None, Some(Instant::now() - Duration::from_secs(1)));
            }
            assert_eq!(s.dfpn(0, INF, INF), case);
            assert!(s.aborted);
            assert_eq!(s.visits, 64);
            let [event] = &s.stagnation_telemetry().unwrap().events[..] else {
                panic!("one selected child expected");
            };
            assert_eq!(event.selected_move, mv);
            assert_eq!(event.outcome, case);
            assert_eq!(event.visits, 1);
            assert_eq!(event.estimate_nodes, 0);
            assert_eq!(event.pre_pn, event.post_pn);
            assert_eq!(event.pre_dn, event.post_dn);
            println!("selected child at visit 64: {case}");
        }
    }

    #[test]
    fn capped_trace_matches_independent_order_prefix_and_counts_calls() {
        let b = Board::from_sfen(HARD).unwrap();
        let mut a = solver(105_000, false, SolveMode::ProofOnly, true);
        let mut z = solver(105_000, true, SolveMode::ProofOnly, true);
        a.traversal_order = Some(Vec::new());
        let off = a.solve(&b);
        let on = z.solve(&b);
        assert_eq!(format!("{off:?}"), format!("{on:?}"));
        assert_eq!(a.est_nodes(), z.est_nodes());
        assert_eq!(a.max_depth(), z.max_depth());
        let t = z.stagnation_telemetry().unwrap();
        assert_eq!(t.events.len(), telemetry::Telemetry::CAP);
        assert!(t.dropped > 0);
        assert!(t.counters.expansions > 0 && t.counters.candidates > 0);
        assert!(t.counters.tt_hits > 0 && t.counters.tt_replacements > 0);
        assert!(t.counters.history_blocks > 0 && t.counters.repetitions > 0);
        let actual: Vec<_> = t
            .events
            .iter()
            .map(|e| (e.parent_node, e.child_node, e.selected_move))
            .collect();
        assert_eq!(actual, a.traversal_order.take().unwrap());
        check_counters(&z, z.visits, false);
        println!(
            "capped visits={} recorded={} dropped={} counters={:?}",
            z.visits,
            t.events.len(),
            t.dropped,
            t.counters
        );
    }
}

#[cfg(feature = "research-stagnation")]
#[test]
fn z010_observer_independent_proof_dag() {
    use crate::proof::check_proof_dag;
    use crate::solver::verify_pv;

    let b =
        Board::from_sfen("9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1").unwrap();
    let mut baseline = None;
    for observe in [false, true] {
        let mut s = DfpnSolver::new(10_000);
        s.set_solve_mode(SolveMode::ProofDagOnly);
        s.set_stagnation_telemetry(observe);
        s.set_est_config(EST_DEPTH, EST_BUDGET, false);
        s.set_keep_proofs(true);
        let result = s.solve(&b);
        let DfpnResult::Mate {
            pv,
            visits,
            nodes,
            pv_minimal,
        } = result
        else {
            panic!("z010 requires verified ProofDagOnly mate: {result:?}");
        };
        assert!(verify_pv(&b, &pv) && !pv_minimal);
        let dag = s.last_proof_dag().unwrap();
        assert!(check_proof_dag(&b, dag));
        assert_eq!(s.last_timings().refine_andor_us, 0);
        let bound = s.last_proven_upper_bound();
        println!("z010 observe={observe} visits={visits} nodes={nodes} pv_plies={} dag_nodes={} bound={bound:?} direct={}", pv.len(), dag.len(), s.last_timings().pp_root_extracted_direct);
        let result = (pv, visits, nodes, dag.len(), bound);
        if observe {
            assert_eq!(baseline, Some(result));
        } else {
            baseline = Some(result);
        }
    }
}
