#!/usr/bin/env python3
"""Validator for REQ-008 structured analysis records (schema v1).

Checks a JSON record against the required fields, enumerations and
consistency rules of docs/research/muse/REQ008_ANALYSIS_SCHEMA.md
(the machine-readable form is req008_analysis_schema.json beside
it). Standard library only; this is a focused checker for the
documented rules, not a general JSON Schema engine.

Usage: validate_req008_analysis.py <record.json> [<record.json> ...]
Exit status: 0 when every file is valid, 1 otherwise.
"""

import json
import sys

CODES = {
    "R-A1", "R-A2", "R-A3", "R-A4",
    "R-D1", "R-D2", "R-D3", "R-D4", "R-D5",
    "R-S1", "R-S2", "R-S3",
}
BACKINGS = {
    "decider_complete", "full_enumeration", "shortest_certified",
    "scan_fact", "certification_info",
}
OUTCOMES = {"complete", "incomplete", "unknown"}
ANALYSIS_MODES_V2 = {"fast", "rigorous", "legacy_unknown"}
COMPLETENESS_V2 = {"proven_complete", "proven_incomplete", "indeterminate"}
EVIDENCE_KINDS_V2 = {
    "covering_proof_dag",
    "unbounded_disproof_cert",
    "bounded_disproof_cert",
    "verified_witness_line",
    "exact_branch_min_max",
    "deterministic_enumeration",
    "operational_decider_complete",
    "sound_pruning",
}
REASON_KINDS_V2 = {
    "budget_exhausted",
    "time_limit_reached",
    "enumeration_omitted",
    "search_incomplete",
    "boundary_open",
    "independent_verification_pending",
    "convention_policy_undetermined",
    "legacy_metadata_missing",
}
DEFECT_KINDS_V2 = {
    "invalid_init", "invalid_composed_line", "side_solution",
    "defender_escape_or_longer", "non_limited_defence",
    "mainline_surplus_hand", "convention_violation",
}
FAST_OMISSION_KINDS_V2 = {
    "fast_exact_branch_skipped",
    "fast_exact_branch_capped",
    "fast_alternative_cutoff",
}
CHECK_ITEM_KINDS_V2 = {
    "valid_init",
    "composed_line_validity",
    "attacker_uniqueness",
    "defender_completeness",
    "defender_equal_length_variation",
    "mainline_surplus_hand",
    "convention_extra_same_length_surplus",
    "convention_extra_variable_length",
    "branch_composed_length_measurement",
}
BRANCH_PROPOSITIONS_V2 = {
    "attacker_alt_mates_within",
    "defender_alt_exceeds_or_escapes",
    "defender_alt_equal_length",
    "defender_alt_exact_composed_length",
    "defender_alt_futile_interposition",
}
BLOCKING_BRANCH_PROPOSITIONS_V2 = {
    "attacker_alt_mates_within",
    "defender_alt_exceeds_or_escapes",
}
ALLOWED_PROPOSITIONS_BY_ITEM_KIND_V2 = {
    "valid_init": set(),
    "composed_line_validity": set(),
    "attacker_uniqueness": {"attacker_alt_mates_within"},
    "defender_completeness": {"defender_alt_exceeds_or_escapes"},
    "defender_equal_length_variation": {
        "defender_alt_equal_length",
        "defender_alt_futile_interposition",
    },
    "mainline_surplus_hand": set(),
    "convention_extra_same_length_surplus": set(),
    "convention_extra_variable_length": set(),
    "branch_composed_length_measurement": {"defender_alt_exact_composed_length"},
}


def is_int(v):
    return isinstance(v, int) and not isinstance(v, bool)


# Rust's usize is pointer-sized. Python integers are arbitrary precision, so
# reject values Rust could not construct on the same host.
def _is_usize(v):
    return is_int(v) and 0 <= v <= 2 * sys.maxsize + 1


def _has_typed_field(obj, key, predicate, optional=False):
    return key in obj and ((optional and obj[key] is None) or predicate(obj[key]))


def _is_string_list(v):
    return isinstance(v, list) and all(isinstance(item, str) for item in v)


def _is_nonempty_str(v):
    return isinstance(v, str) and bool(v.strip())


def _is_nonempty_str_list(v):
    return isinstance(v, list) and len(v) > 0 and all(_is_nonempty_str(x) for x in v)


def check_sound_pruning_proof_v2(proof, where, errs):
    if not isinstance(proof, dict):
        errs.append(f"{where}.evidence.artifact.proof must be an object")
        return
    pk = proof.get("pruning_kind")
    if pk == "upper_bound_strictly_below_target":
        target = proof.get("target_total")
        bound = proof.get("proven_bound_strict")
        nodes = proof.get("proof_dag_nodes")
        cert_id = proof.get("proof_dag_cert_id")
        if (
            not _is_nonempty_str(cert_id)
            or not _is_usize(nodes)
            or nodes <= 0
            or not _is_usize(target)
            or not _is_usize(bound)
            or 1 + bound >= target
        ):
            errs.append(f"{where}.evidence.artifact.proof invalid upper_bound_strictly_below_target")
    elif pk == "floor_attained":
        floor = proof.get("floor")
        wline = proof.get("witness_line_usi")
        if floor not in (1, 2) or not is_int(floor) or not _is_nonempty_str_list(wline):
            errs.append(f"{where}.evidence.artifact.proof invalid floor_attained")
    elif pk == "futile_interposition_dominated":
        cap = proof.get("capture_move_usi")
        wline = proof.get("witness_line_usi")
        if (not _is_nonempty_str(cap) or not _is_nonempty_str_list(wline)
                or not _is_usize(proof.get("shortened_composed_plies"))):
            errs.append(f"{where}.evidence.artifact.proof invalid futile_interposition_dominated")
    elif pk == "two_sided_bound_closed":
        plies = proof.get("exact_composed_plies")
        ucert = proof.get("upper_cert_id")
        lcert = proof.get("lower_cert_id")
        if (
            not _is_usize(plies)
            or plies <= 0
            or not _is_nonempty_str(ucert)
            or not _is_nonempty_str(lcert)
        ):
            errs.append(f"{where}.evidence.artifact.proof invalid two_sided_bound_closed")
    elif pk == "unbounded_disproof_certified":
        dcert = proof.get("disproof_cert_id")
        if not _is_nonempty_str(dcert):
            errs.append(f"{where}.evidence.artifact.proof invalid unbounded_disproof_certified")
    else:
        errs.append(f"{where}.evidence.artifact.proof.pruning_kind invalid: {pk!r}")


def check_evidence_v2(ev, where, errs):
    if not isinstance(ev, dict):
        errs.append(f"{where}.evidence must be a non-null object")
        return
    for k in ("kind", "independently_verified", "artifact", "provenance"):
        if k not in ev:
            errs.append(f"{where}.evidence missing required field: {k}")
    if not isinstance(ev.get("kind"), str) or ev["kind"] not in EVIDENCE_KINDS_V2:
        errs.append(f"{where}.evidence.kind invalid: {ev.get('kind')!r}")
    if not isinstance(ev.get("independently_verified"), bool):
        errs.append(f"{where}.evidence.independently_verified must be boolean")
    art = ev.get("artifact")
    if not isinstance(art, dict) or not _is_nonempty_str(art.get("artifact_kind")):
        errs.append(f"{where}.evidence.artifact must be an object with artifact_kind")
    else:
        ak = art.get("artifact_kind")
        if ak == "witness_line":
            if (
                not _is_usize(art.get("ply"))
                or not _has_typed_field(art, "alternative", lambda v: isinstance(v, str), optional=True)
                or not _is_nonempty_str_list(art.get("line_usi"))
                or not _is_usize(art.get("composed_plies"))
                or art["composed_plies"] <= 0
            ):
                errs.append(
                    f"{where}.evidence.artifact witness_line needs non-empty line_usi and composed_plies > 0"
                )
        elif ak == "certificate":
            if (
                not _is_nonempty_str(art.get("cert_id"))
                or not _is_usize(art.get("node_count"))
                or art["node_count"] <= 0
                or not _has_typed_field(art, "proven_bound_strict", _is_usize, optional=True)
            ):
                errs.append(
                    f"{where}.evidence.artifact certificate needs non-empty cert_id and node_count > 0"
                )
        elif ak == "sound_pruning_proof":
            check_sound_pruning_proof_v2(art.get("proof"), where, errs)
        elif ak == "counterexample":
            if (
                not isinstance(art.get("defect"), str) or art["defect"] not in DEFECT_KINDS_V2
                or not _has_typed_field(art, "ply", _is_usize, optional=True)
                or not _has_typed_field(art, "mv_usi", lambda v: isinstance(v, str), optional=True)
                or not _has_typed_field(art, "witness_line_usi", _is_string_list, optional=True)
                or not _has_typed_field(art, "composed_bound", _is_usize, optional=True)
            ):
                errs.append(f"{where}.evidence.artifact invalid counterexample fields")
        elif ak == "decider_summary":
            if (
                not _has_typed_field(art, "ply", _is_usize, optional=True)
                or not _is_usize(art.get("checked_count"))
                or not isinstance(art.get("decider_mode"), str)
            ):
                errs.append(f"{where}.evidence.artifact invalid decider_summary fields")
        else:
            errs.append(f"{where}.evidence.artifact.artifact_kind invalid: {ak!r}")
    prov = ev.get("provenance")
    if not isinstance(prov, dict):
        errs.append(f"{where}.evidence.provenance must be an object")
    else:
        if not isinstance(prov.get("tool_commit"), str) or not prov["tool_commit"].strip():
            errs.append(f"{where}.evidence.provenance.tool_commit must be non-empty")
        if not isinstance(prov.get("mudaai_model"), str):
            errs.append(f"{where}.evidence.provenance.mudaai_model must be a string")
        if not isinstance(prov.get("ruleset_label"), str) or not prov["ruleset_label"].strip():
            errs.append(f"{where}.evidence.provenance.ruleset_label must be non-empty")


def check_verdict_v2(v, where, errs):
    if not isinstance(v, dict):
        errs.append(f"{where} must be an object")
        return
    st = v.get("state")
    if st in ("confirmed_present", "confirmed_absent"):
        check_evidence_v2(v.get("evidence"), where, errs)
    elif st == "undetermined":
        reason = v.get("reason")
        if not isinstance(reason, dict) or (not isinstance(reason.get("kind"), str) or reason["kind"] not in REASON_KINDS_V2):
            errs.append(f"{where}.reason.kind invalid: {reason!r}")
        if not isinstance(v.get("detail"), str) or not v["detail"].strip():
            errs.append(f"{where}.detail must be non-empty")
    else:
        errs.append(f"{where}.state invalid: {st!r}")


def check_record(rec):
    errs = []
    if not isinstance(rec, dict):
        return ["record is not a JSON object"]
    sv = rec.get("schema_version")
    if sv == 2:
        return check_record_v2(rec)
    if sv != 1:
        return [f"schema_version must be 1 or 2, got {sv!r}"]
    for key in ("schema_version", "work_id", "tool_commit", "line",
                "outcome", "plies", "causal_claims", "undecided"):
        if key not in rec:
            errs.append(f"missing required field: {key}")
    if errs:
        return errs
    if not isinstance(rec["work_id"], str) or not rec["work_id"]:
        errs.append("work_id must be a non-empty string")
    if not isinstance(rec["tool_commit"], str) or not rec["tool_commit"]:
        errs.append("tool_commit must be a non-empty string (stage 0-2 stamp)")
    line = rec["line"]
    if not isinstance(line, list) or not line or \
            not all(isinstance(m, str) and m for m in line):
        errs.append("line must be a non-empty array of USI strings")
        return errs
    if not isinstance(rec["outcome"], str) or rec["outcome"] not in OUTCOMES:
        errs.append(f"outcome must be one of {sorted(OUTCOMES)}")
    plies = rec["plies"]
    if not isinstance(plies, list) or len(plies) != len(line):
        errs.append("plies must be an array with the same length as line")
        return errs
    any_unknown = check_plies_and_claims(rec, line, plies, errs)

    undecided = rec["undecided"]
    if not isinstance(undecided, list):
        errs.append("undecided must be an array (possibly empty)")
        undecided = []
    else:
        for j, u in enumerate(undecided):
            where = f"undecided[{j}]"
            if not isinstance(u, dict):
                errs.append(f"{where} is not an object")
                continue
            if "ply" not in u or not u.get("scope") or not u.get("detail"):
                errs.append(f"{where} needs ply, scope and detail")
            elif u["ply"] is not None and \
                    (not is_int(u["ply"]) or u["ply"] < 1 or u["ply"] > len(line)):
                errs.append(f"{where}.ply is outside the line")

    if any_unknown and rec.get("outcome") == "complete":
        errs.append("outcome is complete but some ply has undecided alternatives")
    if any_unknown and isinstance(undecided, list) and not undecided:
        errs.append("some ply has undecided alternatives but undecided is empty")
    if rec.get("outcome") == "unknown" and isinstance(undecided, list) and not undecided:
        errs.append("outcome is unknown but undecided is empty: an undecided "
                    "line-level result must name what is undecided")
    if rec.get("outcome") == "complete" and undecided:
        errs.append("outcome is complete but undecided is not empty")

    check_structure_and_cf(rec, line, errs)
    return errs


def check_record_v2(rec):
    errs = []
    required = (
        "schema_version", "work_id", "tool_commit", "analysis_mode", "ruleset",
        "line", "outcome", "completeness", "completeness_claimable",
        "display_label", "defects", "check_items", "undetermined",
        "undetermined_summary", "omitted_enumerations", "budget_usage",
        "cache_telemetry", "plies", "causal_claims",
    )
    for key in required:
        if key not in rec:
            errs.append(f"missing required v2 field: {key}")
    if errs:
        return errs

    if rec["schema_version"] != 2:
        errs.append(f"schema_version must be 2, got {rec['schema_version']!r}")
    if not isinstance(rec["work_id"], str) or not rec["work_id"].strip():
        errs.append("work_id must be a non-empty string")
    if not isinstance(rec["tool_commit"], str) or not rec["tool_commit"].strip():
        errs.append("tool_commit must be a non-empty string")
    mode = rec["analysis_mode"]
    if not isinstance(mode, str) or mode not in ANALYSIS_MODES_V2:
        errs.append(f"analysis_mode must be one of {sorted(ANALYSIS_MODES_V2)}")
    if not isinstance(rec["ruleset"], dict) or not rec["ruleset"].get("id"):
        errs.append("ruleset must be an object with id")
    line = rec["line"]
    if not isinstance(line, list) or not line or not all(isinstance(m, str) and m for m in line):
        errs.append("line must be a non-empty array of USI strings")
        return errs
    if not isinstance(rec["outcome"], str) or rec["outcome"] not in OUTCOMES:
        errs.append(f"outcome must be one of {sorted(OUTCOMES)}")
    comp = rec["completeness"]
    if not isinstance(comp, str) or comp not in COMPLETENESS_V2:
        errs.append(f"completeness must be one of {sorted(COMPLETENESS_V2)}")
    claimable = rec["completeness_claimable"]
    if not isinstance(claimable, bool):
        errs.append("completeness_claimable must be boolean")
    if not isinstance(rec["display_label"], str) or not rec["display_label"].strip():
        errs.append("display_label must be non-empty string")

    defects = rec["defects"]
    if not isinstance(defects, list):
        errs.append("defects must be an array")
        defects = []
    else:
        for idx, d in enumerate(defects):
            if not isinstance(d, dict):
                errs.append(f"defects[{idx}] is not an object")
                continue
            if not isinstance(d.get("kind"), str) or d["kind"] not in DEFECT_KINDS_V2:
                errs.append(f"defects[{idx}].kind invalid")
            if not _has_typed_field(d, "ply", _is_usize, optional=True):
                errs.append(f"defects[{idx}].ply must be an integer or null")
            if not _has_typed_field(d, "alternative", lambda v: isinstance(v, str), optional=True):
                errs.append(f"defects[{idx}].alternative must be a string or null")
            if not isinstance(d.get("detail"), str) or not d["detail"].strip():
                errs.append(f"defects[{idx}].detail must be non-empty")
            check_evidence_v2(d.get("evidence"), f"defects[{idx}]", errs)

    check_items = rec["check_items"]
    if not isinstance(check_items, list):
        errs.append("check_items must be an array")
        check_items = []
    else:
        for idx, it in enumerate(check_items):
            where = f"check_items[{idx}]"
            if not isinstance(it, dict):
                errs.append(f"{where} is not an object")
                continue
            item_kind = it.get("kind")
            if not isinstance(item_kind, str) or item_kind not in CHECK_ITEM_KINDS_V2:
                errs.append(f"{where}.kind invalid: {item_kind!r}")
            if it.get("scope") not in ("work", "ply"):
                errs.append(f"{where}.scope invalid: {it.get('scope')!r}")
            if not isinstance(it.get("required_for_completeness"), bool):
                errs.append(f"{where}.required_for_completeness must be boolean")
            check_verdict_v2(it.get("detection"), f"{where}.detection", errs)
            if it.get("defect_verdict") is not None:
                check_verdict_v2(it["defect_verdict"], f"{where}.defect_verdict", errs)
            bjs = it.get("branch_judgments")
            if not isinstance(bjs, list):
                errs.append(f"{where}.branch_judgments must be an array")
            else:
                for bidx, bj in enumerate(bjs):
                    bwhere = f"{where}.branch_judgments[{bidx}]"
                    if not isinstance(bj, dict):
                        errs.append(f"{bwhere} is not an object")
                        continue
                    if not isinstance(bj.get("alternative"), str) or not bj["alternative"].strip():
                        errs.append(f"{bwhere}.alternative must be non-empty")
                    prop = bj.get("proposition")
                    if not isinstance(prop, str) or prop not in BRANCH_PROPOSITIONS_V2:
                        errs.append(
                            f"{bwhere}.proposition must be a known branch proposition: {prop!r}"
                        )
                    elif (
                        isinstance(item_kind, str) and item_kind in ALLOWED_PROPOSITIONS_BY_ITEM_KIND_V2
                        and prop not in ALLOWED_PROPOSITIONS_BY_ITEM_KIND_V2[item_kind]
                    ):
                        errs.append(
                            f"{bwhere}.proposition '{prop}' is not allowed for check_item kind '{item_kind}'"
                        )
                    check_verdict_v2(bj.get("verdict"), f"{bwhere}.verdict", errs)

    und = rec["undetermined"]
    if not isinstance(und, list):
        errs.append("undetermined must be an array")
        und = []
    else:
        for idx, u in enumerate(und):
            where = f"undetermined[{idx}]"
            if not isinstance(u, dict):
                errs.append(f"{where} is not an object")
                continue
            r = u.get("reason")
            if not isinstance(r, dict) or (not isinstance(r.get("kind"), str) or r["kind"] not in REASON_KINDS_V2):
                errs.append(f"{where}.reason.kind invalid")
            if not isinstance(u.get("scope"), str) or not u["scope"].strip():
                errs.append(f"{where}.scope must be non-empty")
            if not isinstance(u.get("detail"), str) or not u["detail"].strip():
                errs.append(f"{where}.detail must be non-empty")
            if not isinstance(u.get("blocks_completeness"), bool):
                errs.append(f"{where}.blocks_completeness must be boolean")

    expected_us = {
        "total": len(und),
        "blocking_total": 0,
        "budget_exhausted": 0,
        "time_limit_reached": 0,
        "enumeration_omitted": 0,
        "search_incomplete": 0,
        "boundary_open": 0,
        "independent_verification_pending": 0,
        "convention_policy_undetermined": 0,
        "legacy_metadata_missing": 0,
    }
    for u in und:
        if not isinstance(u, dict):
            continue
        if u.get("blocks_completeness") is True:
            expected_us["blocking_total"] += 1
        r = u.get("reason")
        if isinstance(r, dict) and isinstance(r.get("kind"), str) and r["kind"] in REASON_KINDS_V2:
            expected_us[r["kind"]] += 1

    us = rec["undetermined_summary"]
    if not isinstance(us, dict):
        errs.append("undetermined_summary must be an object")
    else:
        for key, expected_val in expected_us.items():
            actual_val = us.get(key)
            if not is_int(actual_val) or actual_val != expected_val:
                errs.append(
                    f"undetermined_summary.{key} ({actual_val!r}) does not match "
                    f"recomputed value ({expected_val})"
                )
    oe = rec["omitted_enumerations"]
    if not isinstance(oe, dict) or not isinstance(oe.get("any_omitted"), bool):
        errs.append("omitted_enumerations.any_omitted must be boolean")
    else:
        entries = oe.get("entries")
        if not isinstance(entries, list) or oe.get("count") != len(entries):
            errs.append("omitted_enumerations.count must equal len(entries)")
        elif oe["any_omitted"] != (oe.get("count", 0) > 0):
            errs.append("omitted_enumerations.any_omitted inconsistent with count")
        elif mode == "rigorous" and any(
            isinstance(e, dict) and isinstance(e.get("omission_kind"), str) and e["omission_kind"] in FAST_OMISSION_KINDS_V2
            for e in entries
        ):
            errs.append("rigorous mode must never emit fast omission entries")

    if mode == "fast":
        if claimable:
            errs.append("fast mode must never set completeness_claimable=True")
        if comp == "proven_complete":
            errs.append("fast mode must never report proven_complete")
    elif mode == "legacy_unknown":
        if claimable:
            errs.append("legacy_unknown mode must never set completeness_claimable=True")
        if comp == "proven_complete":
            errs.append("legacy_unknown mode must never report proven_complete")
        if not any(
            isinstance(u, dict)
            and isinstance(u.get("reason"), dict)
            and u["reason"].get("kind") == "legacy_metadata_missing"
            for u in und
        ):
            errs.append("legacy_unknown must include legacy_metadata_missing in undetermined")

    if comp in ("proven_complete", "proven_incomplete"):
        for idx, it in enumerate(check_items):
            if isinstance(it, dict) and it.get("required_for_completeness") is True:
                detection = it.get("detection")
                if isinstance(detection, dict) and detection.get("state") == "undetermined":
                    errs.append(f"{comp} requires check_items[{idx}].detection to be determined")
        if expected_us["blocking_total"] != 0 or any(
            isinstance(u, dict) and u.get("blocks_completeness") is True for u in und
        ):
            errs.append(f"{comp} requires zero blocking undetermined items")
        ruleset = rec["ruleset"] if isinstance(rec["ruleset"], dict) else {}
        required_slots = [
            ("valid_init", "work", None),
            ("composed_line_validity", "work", None),
            ("mainline_surplus_hand", "work", None),
        ]
        for ply in range(1, len(line) + 1):
            required_slots.append((
                "attacker_uniqueness" if ply % 2 == 1 else "defender_completeness",
                "ply",
                ply,
            ))
        if ruleset.get("variable_length_defence") != "allowed_note":
            required_slots.append(("convention_extra_variable_length", "work", None))
        if ruleset.get("same_length_surplus_hand") != "allowed_note":
            required_slots.append(("convention_extra_same_length_surplus", "work", None))

        for req_kind, req_scope, req_ply in required_slots:
            found_required = False
            for idx, it in enumerate(check_items):
                if (
                    isinstance(it, dict)
                    and it.get("kind") == req_kind
                    and it.get("scope") == req_scope
                    and it.get("ply") == req_ply
                ):
                    if it.get("required_for_completeness") is not True:
                        errs.append(
                            f"{comp} requires check_items[{idx}] "
                            f"({req_kind}, {req_scope}, {req_ply}) to have "
                            f"required_for_completeness=True"
                        )
                    else:
                        found_required = True
            if not found_required:
                errs.append(
                    f"{comp} is missing required check "
                    f"({req_kind}, {req_scope}, {req_ply})"
                )

    if comp == "proven_complete":
        if mode != "rigorous" or not claimable or defects:
            errs.append("proven_complete requires rigorous mode, claimable=True, defects=[]")
        for idx, it in enumerate(check_items):
            if isinstance(it, dict) and it.get("required_for_completeness"):
                dv = it.get("defect_verdict")
                if not isinstance(dv, dict) or dv.get("state") != "confirmed_absent":
                    errs.append(f"proven_complete requires check_items[{idx}] confirmed_absent")
                else:
                    ev = dv.get("evidence") or {}
                    if (
                        not isinstance(ev, dict) or ev.get("independently_verified") is not True
                        or ev.get("kind") == "operational_decider_complete"
                    ):
                        errs.append(
                            f"proven_complete check_items[{idx}] fails independent verification gate"
                        )
                bjs = it.get("branch_judgments")
                if isinstance(bjs, list):
                    allowed_props = ALLOWED_PROPOSITIONS_BY_ITEM_KIND_V2.get(
                        it.get("kind") if isinstance(it.get("kind"), str) else "", set()
                    )
                    for bidx, bj in enumerate(bjs):
                        if not isinstance(bj, dict):
                            continue
                        prop = bj.get("proposition")
                        if not isinstance(prop, str) or prop not in BRANCH_PROPOSITIONS_V2 or prop not in allowed_props:
                            errs.append(
                                f"proven_complete check_items[{idx}]."
                                f"branch_judgments[{bidx}] has invalid proposition {prop!r}"
                            )
                            continue
                        if prop in BLOCKING_BRANCH_PROPOSITIONS_V2:
                            bv = bj.get("verdict")
                            if not isinstance(bv, dict) or bv.get("state") != "confirmed_absent":
                                errs.append(
                                    f"proven_complete requires check_items[{idx}]."
                                    f"branch_judgments[{bidx}] confirmed_absent"
                                )
                            else:
                                bev = bv.get("evidence") or {}
                                if (
                                    not isinstance(bev, dict) or bev.get("independently_verified") is not True
                                    or bev.get("kind") == "operational_decider_complete"
                                ):
                                    errs.append(
                                        f"proven_complete check_items[{idx}]."
                                        f"branch_judgments[{bidx}] fails independent "
                                        f"verification gate"
                                    )
    elif comp == "proven_incomplete":
        # Match the defects reconstructed by the Rust aggregate, including duplicates.
        remaining = list(defects)
        default_kinds = {
            "valid_init": "invalid_init", "composed_line_validity": "invalid_composed_line",
            "attacker_uniqueness": "side_solution", "defender_completeness": "defender_escape_or_longer",
            "defender_equal_length_variation": "non_limited_defence",
            "mainline_surplus_hand": "mainline_surplus_hand",
            "convention_extra_same_length_surplus": "convention_violation",
            "convention_extra_variable_length": "convention_violation",
            "branch_composed_length_measurement": "convention_violation",
        }
        for it in check_items:
            if not isinstance(it, dict) or it.get("required_for_completeness") is not True:
                continue
            verdict = it.get("defect_verdict")
            if not isinstance(verdict, dict) or verdict.get("state") != "confirmed_present":
                continue
            evidence = verdict.get("evidence")
            kind = it.get("kind")
            if not isinstance(kind, str) or kind not in default_kinds or not isinstance(evidence, dict):
                continue
            artifact = evidence.get("artifact")
            defect_kind = default_kinds[kind]
            ply = it.get("ply") if it.get("scope") == "ply" else None
            alternative = None
            if isinstance(artifact, dict) and artifact.get("artifact_kind") == "counterexample":
                defect_kind = artifact.get("defect")
                ply = artifact.get("ply") if artifact.get("ply") is not None else ply
                alternative = artifact.get("mv_usi")
            expected = {"kind": defect_kind, "ply": ply, "alternative": alternative,
                        "detail": f"defect {defect_kind} confirmed in {kind}", "evidence": evidence}
            for index, defect in enumerate(remaining):
                if isinstance(defect, dict) and all(defect.get(k) == v for k, v in expected.items()):
                    remaining.pop(index)
                    break
            else:
                errs.append("proven_incomplete defect does not match required confirmed_present verdict")
        if remaining:
            errs.append("proven_incomplete contains unmatched defects")
        if not defects or claimable:
            errs.append("proven_incomplete requires non-empty defects and claimable=False")
        if not any(
            isinstance(it, dict)
            and it.get("required_for_completeness") is True
            and isinstance(it.get("defect_verdict"), dict)
            and it["defect_verdict"].get("state") == "confirmed_present"
            for it in check_items
        ):
            errs.append("proven_incomplete requires a required confirmed_present defect verdict")
        for idx, it in enumerate(check_items):
            if not isinstance(it, dict) or not it.get("required_for_completeness"):
                continue
            dv = it.get("defect_verdict")
            state = dv.get("state") if isinstance(dv, dict) else None
            where = f"check_items[{idx}]"
            if state not in ("confirmed_present", "confirmed_absent"):
                errs.append(f"proven_incomplete requires {where} to have a determined defect verdict")
            elif state == "confirmed_absent":
                ev = dv.get("evidence") or {}
                if not isinstance(ev, dict) or ev.get("independently_verified") is not True or ev.get("kind") == "operational_decider_complete":
                    errs.append(f"proven_incomplete {where} fails independent verification gate")
            branches = it.get("branch_judgments")
            for bidx, bj in enumerate(branches if isinstance(branches, list) else []):
                if (not isinstance(bj, dict) or not isinstance(bj.get("proposition"), str)
                        or bj["proposition"] not in BLOCKING_BRANCH_PROPOSITIONS_V2):
                    continue
                bv = bj.get("verdict")
                bstate = bv.get("state") if isinstance(bv, dict) else None
                bwhere = f"{where}.branch_judgments[{bidx}]"
                if bstate not in ("confirmed_present", "confirmed_absent"):
                    errs.append(f"proven_incomplete requires {bwhere} to be determined")
                elif bstate == "confirmed_present" and state != "confirmed_present":
                    errs.append(f"proven_incomplete {bwhere} contradicts parent defect verdict")
                elif bstate == "confirmed_absent":
                    ev = bv.get("evidence") or {}
                    if not isinstance(ev, dict) or ev.get("independently_verified") is not True or ev.get("kind") == "operational_decider_complete":
                        errs.append(f"proven_incomplete {bwhere} fails independent verification gate")
    elif comp == "indeterminate":
        if defects or claimable:
            errs.append("indeterminate requires empty defects and claimable=False")
        if mode != "fast" and not und:
            errs.append("indeterminate outside fast mode requires non-empty undetermined")

    plies = rec["plies"]
    if not isinstance(plies, list) or len(plies) != len(line):
        errs.append("plies must be an array with the same length as line")
        return errs
    check_plies_and_claims(rec, line, plies, errs)
    check_structure_and_cf(rec, line, errs)
    return errs


def check_plies_and_claims(rec, line, plies, errs):

    any_unknown = False
    for idx, p in enumerate(plies):
        ply = idx + 1
        where = f"plies[{idx}]"
        if not isinstance(p, dict):
            errs.append(f"{where} is not an object")
            continue
        for key in ("ply", "move", "defender", "codes",
                    "equal_length_variations", "alt", "interpretation"):
            if key not in p:
                errs.append(f"{where} missing required field: {key}")
        if p.get("ply") != ply:
            errs.append(f"{where}.ply must be {ply}, got {p.get('ply')!r}")
        if p.get("move") != line[idx]:
            errs.append(f"{where}.move {p.get('move')!r} != line move {line[idx]!r}")
        if p.get("defender") != (ply % 2 == 0):
            errs.append(f"{where}.defender inconsistent with ply parity")
        codes = p.get("codes")
        if not isinstance(codes, list) or any(not isinstance(c, str) or c not in CODES for c in codes or []):
            errs.append(f"{where}.codes must be an array of known R-A/R-D/R-S codes")
            codes = []
        if "R-D1" in codes and p.get("equal_length_variations") is None:
            errs.append(f"{where} claims R-D1 without equal_length_variations")
        elv = p.get("equal_length_variations")
        if elv is not None and not (is_int(elv) and elv >= 0):
            errs.append(f"{where}.equal_length_variations must be a non-negative integer or null")
        alt = p.get("alt")
        if alt is not None:
            if not isinstance(alt, dict):
                errs.append(f"{where}.alt is not an object")
            else:
                for key in ("alternatives", "mating_alternatives",
                            "unknown_alternatives", "decided", "fast_budget",
                            "decider_pool", "fast_nodes_used", "decider_nodes_used"):
                    if key not in alt:
                        errs.append(f"{where}.alt missing required field: {key}")
                unk = alt.get("unknown_alternatives")
                if is_int(unk):
                    if unk > 0:
                        any_unknown = True
                    if alt.get("decided") != (unk == 0):
                        errs.append(f"{where}.alt.decided inconsistent with unknown_alternatives")
                for key in ("alternatives", "mating_alternatives", "unknown_alternatives"):
                    if not (is_int(alt.get(key)) and alt[key] >= 0):
                        errs.append(f"{where}.alt.{key} must be a non-negative integer")
                for key in ("fast_budget", "decider_pool", "fast_nodes_used", "decider_nodes_used"):
                    v = alt.get(key)
                    if v is not None and not (is_int(v) and v >= 0):
                        errs.append(f"{where}.alt.{key} must be a non-negative integer or null")
                disc = alt.get("discrepancies")
                if disc is not None:
                    if not isinstance(disc, list):
                        errs.append(f"{where}.alt.discrepancies must be an array when present")
                    else:
                        for j, d in enumerate(disc):
                            dwhere = f"{where}.alt.discrepancies[{j}]"
                            if not isinstance(d, dict):
                                errs.append(f"{dwhere} is not an object")
                                continue
                            for key in ("alternative", "fast", "decider"):
                                if key not in d:
                                    errs.append(f"{dwhere} missing required field: {key}")
                            dmv = d.get("alternative")
                            if not isinstance(dmv, str) or not dmv:
                                errs.append(f"{dwhere}.alternative must be a non-empty string")
                            elif dmv == p.get("move"):
                                errs.append(f"{dwhere}.alternative is the line move itself")
                            for key in ("fast", "decider"):
                                if d.get(key) not in ("yes", "no", "unknown"):
                                    errs.append(f"{dwhere}.{key} must be yes / no / unknown")
                            if d.get("fast") is not None and d.get("fast") == d.get("decider"):
                                errs.append(f"{dwhere} is not a disagreement (fast == decider)")
        variations = p.get("variations")
        if variations is not None:
            if not isinstance(variations, list):
                errs.append(f"{where}.variations must be an array when present")
            else:
                for j, v in enumerate(variations):
                    vwhere = f"{where}.variations[{j}]"
                    if not isinstance(v, dict):
                        errs.append(f"{vwhere} is not an object")
                        continue
                    for key in ("alternative", "line", "nominal_plies"):
                        if key not in v:
                            errs.append(f"{vwhere} missing required field: {key}")
                    alt_mv = v.get("alternative")
                    vline = v.get("line")
                    if not isinstance(alt_mv, str) or not alt_mv:
                        errs.append(f"{vwhere}.alternative must be a non-empty string")
                    if not isinstance(vline, list) or not vline or \
                            not all(isinstance(m, str) and m for m in vline):
                        errs.append(f"{vwhere}.line must be a non-empty array of USI strings")
                    elif alt_mv and vline[0] != alt_mv:
                        errs.append(f"{vwhere}.line must start with its alternative")
                    if isinstance(vline, list) and alt_mv and alt_mv == p.get("move"):
                        errs.append(f"{vwhere}.alternative is the line move itself")
                    np_ = v.get("nominal_plies")
                    if not is_int(np_) or np_ < 1 or \
                            (isinstance(vline, list) and vline and np_ > len(vline)):
                        errs.append(f"{vwhere}.nominal_plies must be an integer in 1..len(line)")
        interp = p.get("interpretation")
        if not isinstance(interp, list):
            errs.append(f"{where}.interpretation must be an array")
        else:
            for j, it in enumerate(interp):
                if not isinstance(it, dict) or not it.get("name") or not it.get("observation"):
                    errs.append(
                        f"{where}.interpretation[{j}] needs non-empty name and observation")

    claims = rec["causal_claims"]
    if not isinstance(claims, list):
        errs.append("causal_claims must be an array")
    else:
        for j, c in enumerate(claims):
            where = f"causal_claims[{j}]"
            if not isinstance(c, dict):
                errs.append(f"{where} is not an object")
                continue
            if not c.get("claim"):
                errs.append(f"{where}.claim must be a non-empty string")
            cp = c.get("plies")
            if not isinstance(cp, list) or not cp:
                errs.append(f"{where}.plies must be a non-empty array")
            elif any(not is_int(x) or x < 1 or x > len(line) for x in cp):
                errs.append(f"{where}.plies names a ply outside the line")
            if not isinstance(c.get("backing"), str) or c["backing"] not in BACKINGS:
                errs.append(f"{where}.backing must be one of {sorted(BACKINGS)}")

    return any_unknown


def check_structure_and_cf(rec, line, errs):

    structure = rec.get("structure")
    if structure is not None:
        if not isinstance(structure, dict):
            errs.append("structure must be an object when present")
        else:
            def validate_transform(t, where):
                if not isinstance(t, dict):
                    errs.append(f"{where} must be an object")
                    return
                for k in (
                    "ply_start", "ply_end", "king_start", "king_end",
                    "king_delta", "attacker_hand_delta", "defender_hand_delta",
                    "captures", "drops", "promotions",
                ):
                    if k not in t:
                        errs.append(f"{where} missing required field: {k}")
                ps, pe = t.get("ply_start"), t.get("ply_end")
                if not (is_int(ps) and is_int(pe) and 1 <= ps <= pe <= len(line)):
                    errs.append(f"{where} has invalid ply span")
                kd = t.get("king_delta")
                if not (isinstance(kd, list) and len(kd) == 2 and all(is_int(x) for x in kd)):
                    errs.append(f"{where}.king_delta must be [int, int]")
                for hk in ("attacker_hand_delta", "defender_hand_delta"):
                    hd = t.get(hk)
                    if not (isinstance(hd, list) and len(hd) == 7 and all(is_int(x) for x in hd)):
                        errs.append(f"{where}.{hk} must be 7 ints")
                for ck in ("captures", "drops", "promotions"):
                    v = t.get(ck)
                    if not (is_int(v) and v >= 0):
                        errs.append(f"{where}.{ck} must be a non-negative int")

            for key in ("total_transform", "repetitions", "segments", "tesuji"):
                if key not in structure:
                    errs.append(f"structure missing required field: {key}")
            if "total_transform" in structure:
                validate_transform(structure.get("total_transform"), "structure.total_transform")

            reps = structure.get("repetitions")
            if not isinstance(reps, list):
                errs.append("structure.repetitions must be an array")
            else:
                for j, r in enumerate(reps):
                    if not isinstance(r, dict):
                        errs.append(f"structure.repetitions[{j}] is not an object")
                        continue
                    ps, pe = r.get("ply_start"), r.get("ply_end")
                    pp, rc = r.get("period_plies"), r.get("repetitions")
                    if not (is_int(ps) and is_int(pe) and 1 <= ps <= pe <= len(line)):
                        errs.append(f"structure.repetitions[{j}] has invalid ply span")
                    if not (is_int(pp) and pp >= 1):
                        errs.append(f"structure.repetitions[{j}].period_plies must be >= 1")
                    if not (is_int(rc) and rc >= 2):
                        errs.append(f"structure.repetitions[{j}].repetitions must be >= 2")
                    if (
                        is_int(ps) and is_int(pe) and is_int(pp) and is_int(rc)
                        and pe - ps + 1 < pp * rc
                    ):
                        errs.append(f"structure.repetitions[{j}] span shorter than period_plies * repetitions")
                    ksd = r.get("king_step_delta")
                    if not (isinstance(ksd, list) and len(ksd) == 2 and all(is_int(x) for x in ksd)):
                        errs.append(f"structure.repetitions[{j}].king_step_delta must be [int, int]")
                    obs = r.get("observation")
                    if not (isinstance(obs, str) and obs.strip()):
                        errs.append(f"structure.repetitions[{j}] needs non-empty observation")

            segs = structure.get("segments")
            if not isinstance(segs, list):
                errs.append("structure.segments must be an array")
            else:
                for j, s in enumerate(segs):
                    if not isinstance(s, dict):
                        errs.append(f"structure.segments[{j}] is not an object")
                        continue
                    ps, pe = s.get("ply_start"), s.get("ply_end")
                    if not (is_int(ps) and is_int(pe) and 1 <= ps <= pe <= len(line)):
                        errs.append(f"structure.segments[{j}] has invalid ply span")
                    if s.get("kind") not in (
                        "repetition_block",
                        "capture_reuse_chain",
                        "forced_skeleton",
                        "mating_net",
                    ):
                        errs.append(f"structure.segments[{j}] has unknown kind")
                    if not isinstance(s.get("backing"), str) or s["backing"] not in BACKINGS:
                        errs.append(f"structure.segments[{j}].backing invalid")
                    summ = s.get("summary")
                    if not (isinstance(summ, str) and summ.strip()):
                        errs.append(f"structure.segments[{j}] needs non-empty summary")
                    validate_transform(s.get("transform"), f"structure.segments[{j}].transform")

            tesuji = structure.get("tesuji")
            if not isinstance(tesuji, list):
                errs.append("structure.tesuji must be an array")
            else:
                for j, t in enumerate(tesuji):
                    if not isinstance(t, dict):
                        errs.append(f"structure.tesuji[{j}] is not an object")
                        continue
                    tp = t.get("ply")
                    if not (is_int(tp) and 1 <= tp <= len(line)):
                        errs.append(f"structure.tesuji[{j}].ply outside line")
                    if t.get("kind") not in (
                        "sacrifice",
                        "non_promotion",
                        "limited_drop",
                        "clearance",
                        "uchifuzume_avoidance",
                    ):
                        errs.append(f"structure.tesuji[{j}] has unknown kind")
                    nm, obs = t.get("name"), t.get("observation")
                    if not (isinstance(nm, str) and nm.strip() and isinstance(obs, str) and obs.strip()):
                        errs.append(f"structure.tesuji[{j}] needs name and observation")

    cfs = rec.get("counterfactuals")
    if cfs is not None:
        if not isinstance(cfs, list):
            errs.append("counterfactuals must be an array when present")
        else:
            for j, cf in enumerate(cfs):
                if not isinstance(cf, dict):
                    errs.append(f"counterfactuals[{j}] is not an object")
                    continue
                op, backing, detail = cf.get("op"), cf.get("backing"), cf.get("detail")
                if not (isinstance(op, str) and op.strip() and isinstance(detail, str) and detail.strip()):
                    errs.append(f"counterfactuals[{j}] needs non-empty op and detail")
                if backing not in ("decider", "legality_rule", "none"):
                    errs.append(f"counterfactuals[{j}].backing must be decider / legality_rule / none")
                if "verdict" not in cf:
                    errs.append(f"counterfactuals[{j}] missing required field: verdict")
                legal = cf.get("legal")
                verdict = cf.get("verdict")
                if not isinstance(legal, bool):
                    errs.append(f"counterfactuals[{j}].legal must be boolean")
                elif legal and verdict not in ("holds", "fails", "undetermined"):
                    errs.append(f"counterfactuals[{j}].verdict invalid for legal op")
                elif not legal and verdict is not None:
                    errs.append(f"counterfactuals[{j}].verdict must be null for illegal op")


def main(argv):
    if len(argv) < 2:
        print(__doc__)
        return 2
    status = 0
    for path in argv[1:]:
        try:
            with open(path, encoding="utf-8") as f:
                rec = json.load(f)
        except (OSError, json.JSONDecodeError) as e:
            print(f"{path}: INVALID (cannot read: {e})")
            status = 1
            continue
        errs = check_record(rec)
        if errs:
            status = 1
            print(f"{path}: INVALID")
            for e in errs:
                print(f"  - {e}")
        else:
            print(f"{path}: OK")
    return status


if __name__ == "__main__":
    sys.exit(main(sys.argv))
