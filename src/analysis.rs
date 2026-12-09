//! Structured analysis records for REQ-008 (stage 0-3): the
//! machine-readable form in which rt reports its structural
//! analysis of a composed line.
//!
//! The record separates the **fact layer** (engine verdicts and
//! deterministic position facts, classified with the R-A / R-D /
//! R-S vocabulary of EXPLANATION_SPEC sec. 5) from the
//! **interpretation layer** (technique names, each tied to the
//! observation it rests on). Every causal claim must name its
//! backing kind, and undecided places must be listed explicitly in
//! [`AnalysisRecord::undecided`] -- a record that hides an undecided
//! ply is invalid, and [`AnalysisRecord::validate`] rejects it.
//!
//! The full schema is documented in
//! `docs/research/muse/REQ008_ANALYSIS_SCHEMA.md` (with the
//! machine-readable JSON Schema beside it); this module is the
//! Rust-side constructor and structural validator. Serialisation is
//! hand-written JSON: the crate has no external dependencies.

use crate::board::Move;
use crate::sakui::{BudgetedSakuiReport, PlyAltRecord, SakuiOutcome};

/// Version of the analysis-record schema implemented here.
pub const ANALYSIS_SCHEMA_VERSION: u32 = 1;

/// The commit of the tool build that produced an analysis record
/// (REQ-008 stage 0-2). Stamped at build time by `build.rs` from
/// the `RT_TOOL_COMMIT` environment variable or the checkout's git
/// HEAD; the literal `unknown` when neither is available. Records
/// must carry this value verbatim (see
/// [`AnalysisRecord::tool_commit`]): the pilot found an old binary
/// returning different verdicts, so an unstamped record cannot be
/// trusted.
pub fn tool_commit() -> &'static str {
    env!("RT_TOOL_COMMIT")
}

/// Human-readable tool version: crate version plus [`tool_commit`].
pub fn tool_version() -> String {
    format!(
        "rust-tsume {} ({})",
        env!("CARGO_PKG_VERSION"),
        tool_commit()
    )
}

/// How a causal claim is backed. Every causal claim in a record
/// must carry exactly one kind; claims backed only by scan facts
/// are recorded as [`BackingKind::ScanFact`] and are *not* counted
/// as verified causal relations by the REQ-008 progress metrics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackingKind {
    /// The decider-backed verification (`verify_sakui` family)
    /// decided every alternative: outcome `Complete`.
    DeciderComplete,
    /// Exhaustive enumeration of legal moves (e.g. a defender ply
    /// with exactly one legal defence).
    FullEnumeration,
    /// A shortest-mate certification (e.g. `pv_minimal` with its
    /// proven bound).
    ShortestCertified,
    /// Position-scan facts only (captures, hand changes, checking
    /// piece): a suggestion, not a verified causal relation.
    ScanFact,
    /// Certification metadata of the line itself (proven bound,
    /// sakui-match classification).
    CertificationInfo,
}

impl BackingKind {
    /// The string used in the JSON record (see the schema doc).
    pub fn as_str(&self) -> &'static str {
        match self {
            BackingKind::DeciderComplete => "decider_complete",
            BackingKind::FullEnumeration => "full_enumeration",
            BackingKind::ShortestCertified => "shortest_certified",
            BackingKind::ScanFact => "scan_fact",
            BackingKind::CertificationInfo => "certification_info",
        }
    }
}

/// One recorded disagreement between the fast prover and the
/// decider at one alternative of a ply (schema v1, stage-2
/// extension; see [`crate::sakui::AltDiscrepancy`]). The decider's
/// verdict is the one the record's counts adopt; the entry exists
/// so the disagreement itself stays visible. The field is
/// optional in the schema: it is serialised inside `alt` only
/// when non-empty, so records without any disagreement stay
/// byte-identical in shape to earlier ones.
#[derive(Debug, Clone, PartialEq)]
pub struct AltDiscrepancySummary {
    /// The alternative move, in USI.
    pub alternative: String,
    /// The fast prover's verdict: `yes` / `no` / `unknown`.
    pub fast: String,
    /// The decider's verdict, which the record adopts.
    pub decider: String,
    /// Semantic classification of the discrepancy: `futile_interposition_fold`
    /// or `nominal_overturn` (optional for backward compatibility).
    pub kind: Option<String>,
}

/// Summary of the alternative checks at one ply, as recorded in the
/// fact layer. Mirrors [`PlyAltRecord`]; the budget/usage fields
/// are `None` for records converted from runs that did not meter
/// them (e.g. hand-converted pilot results).
#[derive(Debug, Clone, PartialEq)]
pub struct AltSummary {
    pub alternatives: usize,
    pub mating_alternatives: usize,
    pub unknown_alternatives: usize,
    /// True when every alternative was decided.
    pub decided: bool,
    pub fast_budget: Option<u64>,
    pub decider_pool: Option<u64>,
    pub fast_nodes_used: Option<u64>,
    pub decider_nodes_used: Option<u64>,
    /// Fast-prover / decider disagreements at this ply
    /// (stage-2 extension; see [`AltDiscrepancySummary`]).
    pub discrepancies: Vec<AltDiscrepancySummary>,
}

impl From<&PlyAltRecord> for AltSummary {
    fn from(r: &PlyAltRecord) -> AltSummary {
        AltSummary {
            alternatives: r.alternatives,
            mating_alternatives: r.mating_alternatives,
            unknown_alternatives: r.unknown_alternatives,
            decided: r.decided(),
            fast_budget: Some(r.fast_budget),
            decider_pool: Some(r.decider_pool),
            fast_nodes_used: Some(r.fast_nodes_used),
            decider_nodes_used: Some(r.decider_nodes_used),
            discrepancies: r
                .discrepancies
                .iter()
                .map(|d| AltDiscrepancySummary {
                    alternative: d.mv.to_usi(),
                    fast: d.fast.as_str().to_string(),
                    decider: d.decider.as_str().to_string(),
                    kind: Some(d.kind.as_str().to_string()),
                })
                .collect(),
        }
    }
}

/// One concrete variation line stored at a ply (schema v1,
/// stage-1 extension): an alternative move at this ply and the
/// continuation line that follows it, both in USI, with the
/// nominal length of the whole variation (the alternative move
/// itself plus its continuation). Only variations whose nominal
/// length was verified (the continuation replays and mates modulo
/// the futile-interposition rule at exactly the recorded length)
/// may be stored; a variation that was counted but not stored is
/// still reflected in `equal_length_variations`. The field is
/// optional in the schema: records without any `variations` entry
/// remain valid (backward compatible), and serialisation omits the
/// key when the list is empty.
#[derive(Debug, Clone, PartialEq)]
pub struct VariationLine {
    /// The alternative move at this ply, in USI.
    pub alternative: String,
    /// The full variation: the alternative move followed by its
    /// continuation, in USI.
    pub line: Vec<String>,
    /// Nominal plies of the variation (`line.len()` after the
    /// futile-interposition collapse; equal to `line.len()` when
    /// no pair collapses).
    pub nominal_plies: usize,
}

/// Fact layer for one ply: engine verdicts and deterministic
/// position facts only. No technique names live here.
#[derive(Debug, Clone, PartialEq)]
pub struct PlyFacts {
    /// 1-based ply number.
    pub ply: usize,
    /// The line move at this ply, in USI.
    pub mv: String,
    /// True for a defender ply, false for an attacker ply.
    pub defender: bool,
    /// R-A / R-D / R-S classification codes (EXPLANATION_SPEC
    /// sec. 5). May be empty when no classification has been
    /// assigned yet.
    pub codes: Vec<String>,
    /// Number of genuine (non-futile) alternative defences that mate
    /// in the same number of plies as the composed defence. **Required**
    /// when `codes` contains `R-D1` (longest defence): the pilot found
    /// the composed defence is not always the unique longest, so an
    /// R-D1 claim without this count is invalid.
    pub equal_length_variations: Option<usize>,
    /// Number of alternative defences at this ply classified as REQ-002
    /// futile interpositions (excluded from `equal_length_variations`).
    pub futile_interpositions: Option<usize>,
    /// Alternative-check summary for this ply, when run.
    pub alt: Option<AltSummary>,
    /// Verified concrete variation lines at this ply (stage-1
    /// extension; see [`VariationLine`]). Empty when none are
    /// stored.
    pub variations: Vec<VariationLine>,
}

/// One interpretation-layer entry: a technique name tied to the
/// fact-layer observation it rests on. An entry without an
/// observation is invalid.
#[derive(Debug, Clone, PartialEq)]
pub struct Interpretation {
    /// Technique name (e.g. the Japanese tesuji name).
    pub name: String,
    /// The observation the name rests on, stated in fact-layer
    /// terms.
    pub observation: String,
}

/// Fact layer plus interpretation layer for one ply.
#[derive(Debug, Clone, PartialEq)]
pub struct PlyAnalysis {
    pub facts: PlyFacts,
    pub interpretation: Vec<Interpretation>,
}

/// One causal claim about the work, with its backing kind.
#[derive(Debug, Clone, PartialEq)]
pub struct CausalClaim {
    /// The claim, in one sentence.
    pub claim: String,
    /// 1-based plies the claim is about. Non-empty.
    pub plies: Vec<usize>,
    /// How the claim is backed. Mandatory by construction.
    pub backing: BackingKind,
}

/// One explicitly undecided place in the analysis. Listing these
/// is mandatory: [`AnalysisRecord::undecided`] must be present
/// (possibly empty) in every record, and must be non-empty
/// whenever the outcome is not `Complete` or any ply has undecided
/// alternatives.
#[derive(Debug, Clone, PartialEq)]
pub struct UndecidedItem {
    /// 1-based ply the item is about, or `None` for a line-level
    /// item.
    pub ply: Option<usize>,
    /// Short scope label (e.g. `alternative_checks`,
    /// `move_necessity`).
    pub scope: String,
    /// What exactly is undecided, and why.
    pub detail: String,
}

/// A structured analysis record for one work (schema v1).
#[derive(Debug, Clone, PartialEq)]
pub struct AnalysisRecord {
    pub schema_version: u32,
    /// Work identifier (e.g. the corpus id).
    pub work_id: String,
    /// Tool build that produced the record; see [`tool_commit`].
    pub tool_commit: String,
    /// The analysed line, in USI, in ply order.
    pub line: Vec<String>,
    /// Three-valued summary of the alternative verification.
    pub outcome: SakuiOutcome,
    /// One entry per ply of the line, in ply order.
    pub plies: Vec<PlyAnalysis>,
    pub causal_claims: Vec<CausalClaim>,
    /// Explicitly undecided places. Mandatory; see
    /// [`UndecidedItem`].
    pub undecided: Vec<UndecidedItem>,
    /// Optional structural abstraction (repetitions, state
    /// transformations, substructure segments, and extended tesuji;
    /// stage 3). Omitted from JSON when `None`.
    pub structure: Option<crate::structure::LineStructure>,
    /// Optional counterfactual verification outcomes (stage 2/3).
    /// Omitted from JSON when empty.
    pub counterfactuals: Vec<crate::counterfactual::CfOutcome>,
}

impl AnalysisRecord {
    /// Build the fact-layer skeleton of a record from a
    /// [`BudgetedSakuiReport`]: per-ply alternative summaries and
    /// the undecided list are filled from the run; classification
    /// codes, interpretation and causal claims are left empty for
    /// the analysis stages that produce them. `tool_commit` is
    /// stamped from the current build.
    ///
    /// The skeleton always covers the whole line. When the
    /// underlying verification ended before the per-ply alternative
    /// checks ran (the composed line itself was refuted, or its
    /// verification exhausted the budget), the report carries no
    /// per-ply records at all; the missing plies are then filled
    /// with empty fact entries and the early termination is stated
    /// once at line level in `undecided`, so the record still
    /// satisfies [`AnalysisRecord::validate`] (stage-1 resolution
    /// of the stage-0 review carry-over).
    pub fn from_budgeted(
        work_id: &str,
        line: &[Move],
        report: &BudgetedSakuiReport,
    ) -> AnalysisRecord {
        let mut plies = Vec::with_capacity(line.len());
        let mut undecided: Vec<UndecidedItem> = Vec::new();
        for (idx, mv) in line.iter().enumerate() {
            let ply = idx + 1;
            let rec = report.plies.iter().find(|r| r.ply == ply);
            let alt = rec.map(AltSummary::from);
            if rec.is_none() && !report.plies.is_empty() {
                undecided.push(UndecidedItem {
                    ply: Some(ply),
                    scope: "alternative_checks".to_string(),
                    detail: "no alternative-check record was produced for this ply; \
                             no move-level necessity is claimed for this ply"
                        .to_string(),
                });
            }
            plies.push(PlyAnalysis {
                facts: PlyFacts {
                    ply,
                    mv: mv.to_usi(),
                    defender: ply % 2 == 0,
                    codes: Vec::new(),
                    equal_length_variations: None,
                    futile_interpositions: None,
                    alt,
                    variations: Vec::new(),
                },
                interpretation: Vec::new(),
            });
        }
        if report.plies.is_empty() {
            // The line-level verification ended before any per-ply
            // check ran: say so once, at line level, instead of
            // inventing per-ply records.
            let detail = match report.outcome {
                SakuiOutcome::Unknown => {
                    "the verification of the line itself was not decided within the \
                     applied budget, so no per-ply alternative checks were run; \
                     nothing about the line's alternatives is claimed"
                }
                SakuiOutcome::Incomplete => {
                    "the line itself was refuted, so no per-ply alternative checks \
                     were run; no per-ply claims are made"
                }
                SakuiOutcome::Complete => {
                    "no per-ply alternative-check records were produced; \
                     no per-ply claims are made"
                }
            };
            undecided.push(UndecidedItem {
                ply: None,
                scope: "line_verification".to_string(),
                detail: detail.to_string(),
            });
        }
        undecided.extend(report.undecided_plies.iter().map(|&ply| {
            UndecidedItem {
                ply: Some(ply),
                scope: "alternative_checks".to_string(),
                detail: "alternative checks at this ply were not all decided within the \
                     applied budget; no move-level necessity is claimed for this ply"
                    .to_string(),
            }
        }));
        AnalysisRecord {
            schema_version: ANALYSIS_SCHEMA_VERSION,
            work_id: work_id.to_string(),
            tool_commit: tool_commit().to_string(),
            line: line.iter().map(|m| m.to_usi()).collect(),
            outcome: report.outcome,
            plies,
            causal_claims: Vec::new(),
            undecided,
            structure: None,
            counterfactuals: Vec::new(),
        }
    }

    /// Structural validation against the schema's invariants.
    /// Returns the first violation found. This checks the record's
    /// internal consistency; it does not re-verify the analysis.
    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != ANALYSIS_SCHEMA_VERSION {
            return Err(format!(
                "schema_version {} != {}",
                self.schema_version, ANALYSIS_SCHEMA_VERSION
            ));
        }
        if self.work_id.is_empty() {
            return Err("work_id must not be empty".to_string());
        }
        if self.tool_commit.is_empty() {
            return Err("tool_commit must not be empty (stage 0-2 version stamp)".to_string());
        }
        if self.line.is_empty() {
            return Err("line must not be empty".to_string());
        }
        if self.plies.len() != self.line.len() {
            return Err(format!(
                "plies ({}) must cover the whole line ({})",
                self.plies.len(),
                self.line.len()
            ));
        }
        for (idx, p) in self.plies.iter().enumerate() {
            let ply = idx + 1;
            if p.facts.ply != ply {
                return Err(format!("plies[{idx}] has ply {} != {ply}", p.facts.ply));
            }
            if p.facts.mv != self.line[idx] {
                return Err(format!(
                    "plies[{idx}] move {} != line move {}",
                    p.facts.mv, self.line[idx]
                ));
            }
            if p.facts.defender != (ply % 2 == 0) {
                return Err(format!(
                    "plies[{idx}] defender flag {} inconsistent with ply parity",
                    p.facts.defender
                ));
            }
            for code in &p.facts.codes {
                if !is_known_code(code) {
                    return Err(format!("plies[{idx}] has unknown code {code}"));
                }
            }
            if p.facts.codes.iter().any(|c| c == "R-D1")
                && p.facts.equal_length_variations.is_none()
            {
                return Err(format!(
                    "plies[{idx}] claims R-D1 without equal_length_variations"
                ));
            }
            if let Some(alt) = &p.facts.alt {
                if alt.decided != (alt.unknown_alternatives == 0) {
                    return Err(format!(
                        "plies[{idx}] alt.decided inconsistent with unknown_alternatives"
                    ));
                }
                for (didx, d) in alt.discrepancies.iter().enumerate() {
                    if d.alternative.is_empty() {
                        return Err(format!(
                            "plies[{idx}] alt.discrepancies[{didx}] has an empty alternative"
                        ));
                    }
                    if d.alternative == p.facts.mv {
                        return Err(format!(
                            "plies[{idx}] alt.discrepancies[{didx}] alternative is the line move itself"
                        ));
                    }
                    if !is_verdict_str(&d.fast) || !is_verdict_str(&d.decider) {
                        return Err(format!(
                            "plies[{idx}] alt.discrepancies[{didx}] verdicts must be yes / no / unknown"
                        ));
                    }
                    if d.fast == d.decider {
                        return Err(format!(
                            "plies[{idx}] alt.discrepancies[{didx}] is not a disagreement (fast == decider)"
                        ));
                    }
                    if let Some(ref k) = d.kind {
                        if !matches!(k.as_str(), "futile_interposition_fold" | "nominal_overturn") {
                            return Err(format!(
                                "plies[{idx}] alt.discrepancies[{didx}] has unknown kind {k}"
                            ));
                        }
                    }
                }
            }
            for (vidx, v) in p.facts.variations.iter().enumerate() {
                if v.alternative.is_empty() {
                    return Err(format!(
                        "plies[{idx}] variations[{vidx}] has an empty alternative"
                    ));
                }
                if v.line.is_empty() || v.line[0] != v.alternative {
                    return Err(format!(
                        "plies[{idx}] variations[{vidx}] line must start with its alternative"
                    ));
                }
                if v.nominal_plies == 0 || v.nominal_plies > v.line.len() {
                    return Err(format!(
                        "plies[{idx}] variations[{vidx}] nominal_plies {} outside 1..={}",
                        v.nominal_plies,
                        v.line.len()
                    ));
                }
                if v.alternative == p.facts.mv {
                    return Err(format!(
                        "plies[{idx}] variations[{vidx}] alternative is the line move itself"
                    ));
                }
            }
            for interp in &p.interpretation {
                if interp.name.is_empty() || interp.observation.is_empty() {
                    return Err(format!(
                        "plies[{idx}] interpretation entry needs both name and observation"
                    ));
                }
            }
        }
        for (idx, c) in self.causal_claims.iter().enumerate() {
            if c.claim.is_empty() {
                return Err(format!("causal_claims[{idx}] has an empty claim"));
            }
            if c.plies.is_empty() {
                return Err(format!("causal_claims[{idx}] names no plies"));
            }
            for &ply in &c.plies {
                if ply == 0 || ply > self.line.len() {
                    return Err(format!(
                        "causal_claims[{idx}] names ply {ply} outside the line"
                    ));
                }
            }
        }
        for (idx, u) in self.undecided.iter().enumerate() {
            if u.scope.is_empty() || u.detail.is_empty() {
                return Err(format!("undecided[{idx}] needs both scope and detail"));
            }
            if let Some(ply) = u.ply {
                if ply == 0 || ply > self.line.len() {
                    return Err(format!("undecided[{idx}] names ply {ply} outside the line"));
                }
            }
        }
        // Outcome consistency: undecided work must be visible, and
        // a Complete outcome must not hide any.
        let any_alt_unknown = self.plies.iter().any(|p| {
            p.facts
                .alt
                .as_ref()
                .is_some_and(|a| a.unknown_alternatives > 0)
        });
        if any_alt_unknown && self.outcome == SakuiOutcome::Complete {
            return Err("outcome is Complete but some ply has undecided alternatives".to_string());
        }
        if any_alt_unknown && self.undecided.is_empty() {
            return Err("some ply has undecided alternatives but `undecided` is empty".to_string());
        }
        if self.outcome == SakuiOutcome::Unknown && self.undecided.is_empty() {
            return Err(
                "outcome is Unknown but `undecided` is empty: an undecided line-level \
                 result must name what is undecided"
                    .to_string(),
            );
        }
        if self.outcome == SakuiOutcome::Complete && !self.undecided.is_empty() {
            return Err("outcome is Complete but `undecided` is not empty".to_string());
        }
        if let Some(structure) = &self.structure {
            structure.validate(self.line.len())?;
        }
        for (idx, cf) in self.counterfactuals.iter().enumerate() {
            if cf.op.trim().is_empty() || cf.detail.trim().is_empty() {
                return Err(format!(
                    "counterfactuals[{idx}] needs non-empty op and detail"
                ));
            }
            if !matches!(cf.backing, "decider" | "legality_rule" | "none") {
                return Err(format!(
                    "counterfactuals[{idx}] has unknown backing {}",
                    cf.backing
                ));
            }
            if cf.legal != cf.verdict.is_some() {
                return Err(format!(
                    "counterfactuals[{idx}] legal flag inconsistent with verdict presence"
                ));
            }
        }
        Ok(())
    }

    /// Serialise to JSON in the schema v1 shape. Hand-written; the
    /// crate has no external dependencies.
    pub fn to_json(&self) -> String {
        let mut s = String::new();
        s.push_str("{\n");
        let _ = std::fmt::Write::write_fmt(
            &mut s,
            format_args!(
                "  \"schema_version\": {},\n  \"work_id\": {},\n  \"tool_commit\": {},\n",
                self.schema_version,
                json_str(&self.work_id),
                json_str(&self.tool_commit)
            ),
        );
        s.push_str("  \"line\": [");
        s.push_str(
            &self
                .line
                .iter()
                .map(|m| json_str(m))
                .collect::<Vec<_>>()
                .join(", "),
        );
        s.push_str("],\n");
        let outcome = match self.outcome {
            SakuiOutcome::Complete => "complete",
            SakuiOutcome::Incomplete => "incomplete",
            SakuiOutcome::Unknown => "unknown",
        };
        let _ = std::fmt::Write::write_fmt(
            &mut s,
            format_args!("  \"outcome\": \"{outcome}\",\n  \"plies\": [\n"),
        );
        for (i, p) in self.plies.iter().enumerate() {
            let f = &p.facts;
            s.push_str("    {\n");
            let _ = std::fmt::Write::write_fmt(
                &mut s,
                format_args!(
                    "      \"ply\": {},\n      \"move\": {},\n      \"defender\": {},\n      \"codes\": [{}],\n",
                    f.ply,
                    json_str(&f.mv),
                    f.defender,
                    f.codes
                        .iter()
                        .map(|c| json_str(c))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            );
            match f.equal_length_variations {
                Some(n) => {
                    let _ = std::fmt::Write::write_fmt(
                        &mut s,
                        format_args!("      \"equal_length_variations\": {n},\n"),
                    );
                }
                None => s.push_str("      \"equal_length_variations\": null,\n"),
            }
            if let Some(n) = f.futile_interpositions {
                let _ = std::fmt::Write::write_fmt(
                    &mut s,
                    format_args!("      \"futile_interpositions\": {n},\n"),
                );
            }
            match &f.alt {
                Some(a) => {
                    s.push_str("      \"alt\": {");
                    let _ = std::fmt::Write::write_fmt(
                        &mut s,
                        format_args!(
                            "\"alternatives\": {}, \"mating_alternatives\": {}, \"unknown_alternatives\": {}, \"decided\": {}",
                            a.alternatives, a.mating_alternatives, a.unknown_alternatives, a.decided
                        ),
                    );
                    for (key, v) in [
                        ("fast_budget", a.fast_budget),
                        ("decider_pool", a.decider_pool),
                        ("fast_nodes_used", a.fast_nodes_used),
                        ("decider_nodes_used", a.decider_nodes_used),
                    ] {
                        match v {
                            Some(n) => {
                                let _ = std::fmt::Write::write_fmt(
                                    &mut s,
                                    format_args!(", \"{key}\": {n}"),
                                );
                            }
                            None => {
                                let _ = std::fmt::Write::write_fmt(
                                    &mut s,
                                    format_args!(", \"{key}\": null"),
                                );
                            }
                        }
                    }
                    if !a.discrepancies.is_empty() {
                        s.push_str(", \"discrepancies\": [");
                        s.push_str(
                            &a.discrepancies
                                .iter()
                                .map(|d| match &d.kind {
                                    Some(k) => format!(
                                        "{{\"alternative\": {}, \"fast\": {}, \"decider\": {}, \"kind\": {}}}",
                                        json_str(&d.alternative),
                                        json_str(&d.fast),
                                        json_str(&d.decider),
                                        json_str(k)
                                    ),
                                    None => format!(
                                        "{{\"alternative\": {}, \"fast\": {}, \"decider\": {}}}",
                                        json_str(&d.alternative),
                                        json_str(&d.fast),
                                        json_str(&d.decider)
                                    ),
                                })
                                .collect::<Vec<_>>()
                                .join(", "),
                        );
                        s.push(']');
                    }
                    s.push_str("},\n");
                }
                None => s.push_str("      \"alt\": null,\n"),
            }
            if !f.variations.is_empty() {
                s.push_str("      \"variations\": [");
                s.push_str(
                    &f.variations
                        .iter()
                        .map(|v| {
                            format!(
                                "{{\"alternative\": {}, \"line\": [{}], \"nominal_plies\": {}}}",
                                json_str(&v.alternative),
                                v.line
                                    .iter()
                                    .map(|m| json_str(m))
                                    .collect::<Vec<_>>()
                                    .join(", "),
                                v.nominal_plies
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(", "),
                );
                s.push_str("],\n");
            }
            s.push_str("      \"interpretation\": [");
            s.push_str(
                &p.interpretation
                    .iter()
                    .map(|it| {
                        format!(
                            "{{\"name\": {}, \"observation\": {}}}",
                            json_str(&it.name),
                            json_str(&it.observation)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", "),
            );
            s.push_str("]\n    }");
            if i + 1 < self.plies.len() {
                s.push(',');
            }
            s.push('\n');
        }
        s.push_str("  ],\n  \"causal_claims\": [");
        s.push_str(
            &self
                .causal_claims
                .iter()
                .map(|c| {
                    format!(
                        "{{\"claim\": {}, \"plies\": [{}], \"backing\": \"{}\"}}",
                        json_str(&c.claim),
                        c.plies
                            .iter()
                            .map(|p| p.to_string())
                            .collect::<Vec<_>>()
                            .join(", "),
                        c.backing.as_str()
                    )
                })
                .collect::<Vec<_>>()
                .join(", "),
        );
        s.push_str("],\n  \"undecided\": [");
        s.push_str(
            &self
                .undecided
                .iter()
                .map(|u| {
                    let ply = match u.ply {
                        Some(p) => p.to_string(),
                        None => "null".to_string(),
                    };
                    format!(
                        "{{\"ply\": {ply}, \"scope\": {}, \"detail\": {}}}",
                        json_str(&u.scope),
                        json_str(&u.detail)
                    )
                })
                .collect::<Vec<_>>()
                .join(", "),
        );
        s.push(']');
        if let Some(structure) = &self.structure {
            s.push_str(",\n  \"structure\": ");
            s.push_str(&structure.to_json());
        }
        if !self.counterfactuals.is_empty() {
            s.push_str(",\n  \"counterfactuals\": [");
            s.push_str(
                &self
                    .counterfactuals
                    .iter()
                    .map(|cf| cf.to_json())
                    .collect::<Vec<_>>()
                    .join(", "),
            );
            s.push(']');
        }
        s.push_str("\n}\n");
        s
    }
}

/// The verdict vocabulary of the discrepancy entries
/// ([`AltDiscrepancySummary`]).
pub(crate) fn is_verdict_str(s: &str) -> bool {
    matches!(s, "yes" | "no" | "unknown")
}

/// The classification codes of the fact layer (EXPLANATION_SPEC
/// sec. 5 vocabulary, as used by the REQ-008 method spec).
pub(crate) fn is_known_code(code: &str) -> bool {
    matches!(
        code,
        "R-A1"
            | "R-A2"
            | "R-A3"
            | "R-A4"
            | "R-D1"
            | "R-D2"
            | "R-D3"
            | "R-D4"
            | "R-D5"
            | "R-S1"
            | "R-S2"
            | "R-S3"
    )
}

/// JSON string literal with the escapes JSON requires.
pub(crate) fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = std::fmt::Write::write_fmt(&mut out, format_args!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
