//! Opt-in, bounded observation of actual df-pn recursive selections.
use crate::board::Move;

#[derive(Clone, Copy, Debug, Default)]
pub struct Counters {
    pub expansions: u64,
    pub candidates: u64,
    pub settled: u64,
    pub tt_lookups: u64,
    pub tt_hits: u64,
    pub tt_replacements: u64,
    pub index_hits: u64,
    pub history_blocks: u64,
    pub repetitions: u64,
}
impl Counters {
    pub(super) fn delta(self, before: Self) -> Self {
        Self {
            expansions: self.expansions - before.expansions,
            candidates: self.candidates - before.candidates,
            settled: self.settled - before.settled,
            tt_lookups: self.tt_lookups - before.tt_lookups,
            tt_hits: self.tt_hits - before.tt_hits,
            tt_replacements: self.tt_replacements - before.tt_replacements,
            index_hits: self.index_hits - before.index_hits,
            history_blocks: self.history_blocks - before.history_blocks,
            repetitions: self.repetitions - before.repetitions,
        }
    }
}
#[derive(Clone, Debug)]
pub struct Event {
    pub id: usize,
    pub parent_event: Option<usize>,
    pub depth: usize,
    pub parent_node: usize,
    pub child_node: usize,
    pub selected_move: Move,
    pub attacker: bool,
    pub pre_pn: u32,
    pub pre_dn: u32,
    pub post_pn: u32,
    pub post_dn: u32,
    pub best: u32,
    pub second: u32,
    pub gap: u32,
    pub eligible_second: Option<u32>,
    pub eligible_gap: Option<u32>,
    pub pre_history: bool,
    pub post_history: bool,
    pub threshold_pn: u32,
    pub threshold_dn: u32,
    pub outcome: &'static str,
    pub elapsed_ns: u128,
    pub visits: u64,
    pub estimate_nodes: u64,
    pub counters: Counters,
}
#[derive(Default)]
pub struct Telemetry {
    pub events: Vec<Event>,
    pub dropped: u64,
    pub counters: Counters,
    pub boards: std::collections::BTreeMap<usize, String>,
    pub(super) stack: Vec<Option<usize>>,
}
impl Telemetry {
    pub const CAP: usize = 100_000;
}

impl Telemetry {
    /// Write a bounded event prefix and the referenced arena-node dictionary.
    /// All event costs are inclusive; summing nested events double-counts work.
    /// TT hits are hash-key hits, and this unbounded map has replacements, not evictions.
    pub fn export(&self, prefix: &str, visits: u64, estimate_nodes: u64) -> std::io::Result<()> {
        use std::io::{BufWriter, Write};
        let mut meta = BufWriter::new(std::fs::File::create(format!("{prefix}.meta.tsv"))?);
        writeln!(meta, "schema\tcap\trecorded\tdropped\troot_visits\troot_estimate_nodes\texpansions\tcandidates\tsettled\ttt_lookups\ttt_hits\ttt_replacements\tindex_hits\thistory_blocks\trepetitions")?;
        let c = self.counters;
        writeln!(
            meta,
            "1\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            Self::CAP,
            self.events.len(),
            self.dropped,
            visits,
            estimate_nodes,
            c.expansions,
            c.candidates,
            c.settled,
            c.tt_lookups,
            c.tt_hits,
            c.tt_replacements,
            c.index_hits,
            c.history_blocks,
            c.repetitions
        )?;
        let mut nodes = BufWriter::new(std::fs::File::create(format!("{prefix}.nodes.tsv"))?);
        writeln!(nodes, "node\tsfen")?;
        for (id, sfen) in &self.boards {
            writeln!(nodes, "{id}\t{sfen}")?;
        }
        let mut out = BufWriter::new(std::fs::File::create(format!("{prefix}.events.tsv"))?);
        writeln!(out, "id\tparent_event\tdepth\tparent_node\tchild_node\tmove\tattacker\tpre_pn\tpre_dn\tpost_pn\tpost_dn\tbest\tsecond\tgap\teligible_second\teligible_gap\tpre_history\tpost_history\tthreshold_pn\tthreshold_dn\toutcome\telapsed_ns\tvisits\testimate_nodes\texpansions\tcandidates\tsettled\ttt_lookups\ttt_hits\ttt_replacements\tindex_hits\thistory_blocks\trepetitions")?;
        for e in &self.events {
            let c = e.counters;
            writeln!(out, "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}", e.id, e.parent_event.map(|x| x.to_string()).unwrap_or_default(), e.depth, e.parent_node, e.child_node, e.selected_move.to_usi(), u8::from(e.attacker), e.pre_pn, e.pre_dn, e.post_pn, e.post_dn, e.best, e.second, e.gap, e.eligible_second.map(|x| x.to_string()).unwrap_or_default(), e.eligible_gap.map(|x| x.to_string()).unwrap_or_default(), u8::from(e.pre_history), u8::from(e.post_history), e.threshold_pn, e.threshold_dn, e.outcome, e.elapsed_ns, e.visits, e.estimate_nodes, c.expansions, c.candidates, c.settled, c.tt_lookups, c.tt_hits, c.tt_replacements, c.index_hits, c.history_blocks, c.repetitions)?;
        }
        out.flush()?;
        nodes.flush()?;
        meta.flush()
    }
}
