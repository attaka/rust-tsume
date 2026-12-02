//! Counterexample-driven soundness verification testbed
//! (research branch `research/soundness-counterexamples`).
//!
//! This module deliberately does **not** modify the production
//! search. It provides three independent instruments and compares
//! them against each other and against the production solver:
//!
//! 1. A deterministic generator of small abstract AND/OR graphs
//!    ([`gen_graph`]) with cycles, confluence, duplicate edges and
//!    mate leaves, encoded in a compact string form ([`encode`] /
//!    [`decode`]) so a counterexample can be pasted into a
//!    regression test verbatim.
//! 2. An independent exact reference solver
//!    ([`reference_solve`]) based on bounded top-down recursion --
//!    a different algorithm from both the production df-pn and the
//!    bottom-up fixed point in [`crate::oracle`]. Local certificate
//!    checks ([`check_distances`], [`check_nomate_region`]) verify
//!    a claimed solution without trusting any solver.
//! 3. A miniature graph df-pn ([`GraphDfpn`]) that re-creates the
//!    production solver's *design decisions* (arena sharing,
//!    pn/dn summation, repetition-as-disproof leaves, the GHI
//!    stopgap and its unsafe counterpart) on abstract graphs, so
//!    structural counterexamples can be searched for at scale.
//!    It is a model, not the production code: a mismatch here is a
//!    candidate, and only a shogi-layer reproduction (see
//!    `tests/soundness_tests.rs`) promotes it to a production bug.
//!
//! The mathematical basis and the hypotheses under test (H1-H6)
//! are recorded in `SOUNDNESS.md`.

use crate::oracle::{Graph, NodeKind};
use std::collections::HashMap;

// ---------------------------------------------------------------------------
// Deterministic RNG (SplitMix64, same family as the oracle tests)
// ---------------------------------------------------------------------------

/// SplitMix64 PRNG: tiny, deterministic, seed-reproducible.
#[derive(Debug, Clone)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform integer in `0..n` (n must be positive).
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }

    /// True with probability `permille / 1000`.
    pub fn chance(&mut self, permille: u32) -> bool {
        (self.next_u64() % 1000) < permille as u64
    }
}

// ---------------------------------------------------------------------------
// Graph encoding: "O>1,2;A>3;A!;A>0"  ('!' = mate leaf, no '>' = no children)
// ---------------------------------------------------------------------------

/// Serialize a graph to its compact canonical form.
pub fn encode(graph: &Graph) -> String {
    let mut out = String::new();
    for i in 0..graph.kinds.len() {
        if i > 0 {
            out.push(';');
        }
        out.push(match graph.kinds[i] {
            NodeKind::Or => 'O',
            NodeKind::And => 'A',
        });
        if graph.mate_leaf[i] {
            out.push('!');
        }
        if !graph.children[i].is_empty() {
            out.push('>');
            for (j, c) in graph.children[i].iter().enumerate() {
                if j > 0 {
                    out.push(',');
                }
                out.push_str(&c.to_string());
            }
        }
    }
    out
}

/// Parse the compact form produced by [`encode`].
pub fn decode(text: &str) -> Graph {
    let mut kinds = Vec::new();
    let mut children = Vec::new();
    let mut mate_leaf = Vec::new();
    if text.trim().is_empty() {
        return Graph {
            kinds,
            children,
            mate_leaf,
        };
    }
    for part in text.split(';') {
        let part = part.trim();
        let (head, kids) = match part.split_once('>') {
            Some((h, k)) => (h, Some(k)),
            None => (part, None),
        };
        kinds.push(if head.starts_with('O') {
            NodeKind::Or
        } else {
            NodeKind::And
        });
        mate_leaf.push(head.contains('!'));
        children.push(match kids {
            Some(k) if !k.is_empty() => k.split(',').map(|x| x.trim().parse().unwrap()).collect(),
            _ => Vec::new(),
        });
    }
    Graph {
        kinds,
        children,
        mate_leaf,
    }
}

// ---------------------------------------------------------------------------
// Generator
// ---------------------------------------------------------------------------

/// Parameters of the random AND/OR graph generator. Probabilities
/// are per-mille so configurations stay integer-exact and portable.
#[derive(Debug, Clone, Copy)]
pub struct GenConfig {
    /// Number of nodes (root is node 0, always `Or`).
    pub nodes: usize,
    /// If true, kinds alternate by index parity (even = Or,
    /// odd = And), mirroring shogi plies. If false, kinds are
    /// drawn at random (root still Or).
    pub alternating: bool,
    /// Probability of each forward edge i -> j (j > i).
    pub forward_edge_permille: u32,
    /// Probability of each backward/self edge i -> j (j <= i);
    /// these create cycles and repetition opportunities.
    pub back_edge_permille: u32,
    /// Probability that an And node is a mate leaf (terminal).
    pub mate_leaf_permille: u32,
    /// If true, edges may be duplicated (the same child listed
    /// twice), probing aggregation over parallel edges.
    pub duplicate_edges: bool,
}

impl GenConfig {
    /// Shogi-like default: alternating kinds, moderate branching,
    /// some cycles, few mate leaves.
    pub fn shogi_like(nodes: usize) -> Self {
        Self {
            nodes,
            alternating: true,
            forward_edge_permille: 260,
            back_edge_permille: 90,
            mate_leaf_permille: 140,
            duplicate_edges: false,
        }
    }
}

/// Generate one graph deterministically from `seed` and `cfg`.
///
/// Construction notes: forward edges alone form a DAG; back edges
/// (including self loops) are added afterwards and are the only
/// source of cycles. Mate leaves are terminal: their children are
/// cleared, matching the oracle's seed semantics.
pub fn gen_graph(seed: u64, cfg: &GenConfig) -> Graph {
    let mut rng = SplitMix64::new(seed);
    let n = cfg.nodes;
    let mut kinds = Vec::with_capacity(n);
    for i in 0..n {
        let kind = if cfg.alternating {
            if i % 2 == 0 {
                NodeKind::Or
            } else {
                NodeKind::And
            }
        } else if i == 0 || rng.chance(500) {
            NodeKind::Or
        } else {
            NodeKind::And
        };
        kinds.push(kind);
    }
    let mut mate_leaf = vec![false; n];
    for i in 0..n {
        if kinds[i] == NodeKind::And && rng.chance(cfg.mate_leaf_permille) {
            mate_leaf[i] = true;
        }
    }
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); n];
    for i in 0..n {
        if mate_leaf[i] {
            continue;
        }
        for j in 0..n {
            if j == i {
                if rng.chance(cfg.back_edge_permille) {
                    children[i].push(j);
                }
            } else if j > i {
                if rng.chance(cfg.forward_edge_permille) {
                    children[i].push(j);
                    if cfg.duplicate_edges && rng.chance(120) {
                        children[i].push(j);
                    }
                }
            } else if rng.chance(cfg.back_edge_permille) {
                children[i].push(j);
            }
        }
    }
    Graph {
        kinds,
        children,
        mate_leaf,
    }
}

/// Structural statistics used to describe the searched space
/// honestly (how much of it actually contains cycles/confluence).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GraphStats {
    pub nodes: usize,
    pub edges: usize,
    /// Nodes with two or more distinct parents.
    pub confluent_nodes: usize,
    /// Nodes that can reach themselves (lie on a cycle).
    pub cyclic_nodes: usize,
    /// Nodes reachable from the root.
    pub reachable: usize,
}

pub fn graph_stats(graph: &Graph) -> GraphStats {
    let n = graph.kinds.len();
    let edges: usize = graph.children.iter().map(|c| c.len()).sum();
    let mut parents = vec![0usize; n];
    for cs in &graph.children {
        let mut seen: Vec<usize> = Vec::new();
        for &c in cs {
            if !seen.contains(&c) {
                seen.push(c);
                parents[c] += 1;
            }
        }
    }
    let confluent_nodes = parents.iter().filter(|&&p| p >= 2).count();
    // Reachability via iterative DFS from each node (test-scale n).
    let mut reachable_from = vec![vec![false; n]; n];
    for (s, row) in reachable_from.iter_mut().enumerate() {
        let mut stack = vec![s];
        while let Some(u) = stack.pop() {
            for &c in &graph.children[u] {
                if !row[c] {
                    row[c] = true;
                    stack.push(c);
                }
            }
        }
    }
    let cyclic_nodes = (0..n).filter(|&i| reachable_from[i][i]).count();
    let reachable = if n == 0 {
        0
    } else {
        reachable_from[0].iter().filter(|&&r| r).count() + 1
    };
    GraphStats {
        nodes: n,
        edges,
        confluent_nodes,
        cyclic_nodes,
        reachable,
    }
}

// ---------------------------------------------------------------------------
// Independent reference solver (bounded top-down recursion)
// ---------------------------------------------------------------------------

/// `mate_within[v][k]` memo table for one graph.
struct RefSolver<'a> {
    graph: &'a Graph,
    memo: HashMap<(usize, u32), bool>,
}

impl<'a> RefSolver<'a> {
    /// True iff the attacker forces mate from `v` within `k` plies.
    /// Bounded recursion: cycles cannot make this diverge because
    /// `k` strictly decreases. This is the *bounded attractor*:
    /// `mate_within(v, k)` holds iff the least-fixed-point distance
    /// of `v` is at most `k` (standard attractor induction).
    fn within(&mut self, v: usize, k: u32) -> bool {
        if self.graph.mate_leaf[v] {
            return true;
        }
        if k == 0 {
            return false;
        }
        if let Some(&hit) = self.memo.get(&(v, k)) {
            return hit;
        }
        // Guard against pathological recursion on large k: the
        // memo is keyed by (v, k) and k <= 2n by construction of
        // `reference_solve`, so depth is bounded by 2n.
        let kids = self.graph.children[v].clone();
        let result = match self.graph.kinds[v] {
            NodeKind::Or => kids.iter().any(|&c| self.within(c, k - 1)),
            NodeKind::And => !kids.is_empty() && kids.iter().all(|&c| self.within(c, k - 1)),
        };
        self.memo.insert((v, k), result);
        result
    }
}

/// Bounded mate predicate: true iff the attacker forces mate
/// from `v` within `k` plies. This is the Phase S invariant's
/// building block: a strict mate in `d` plies is only *shortest*
/// when `mate_within(root, d - 2)` (and every smaller bound) is
/// refuted, not merely when a proof of length `d` exists.
pub fn mate_within(graph: &Graph, v: usize, k: u32) -> bool {
    // Guard (PR #8 review follow-up): malformed graph shapes
    // and out-of-range node ids return false instead of
    // panicking. Long-term, a Result-typed API would surface
    // malformed input explicitly rather than as "no mate";
    // recorded as future work in docs/research/muse/NEXT.md.
    if !graph_shape_ok(graph) || v >= graph.kinds.len() {
        return false;
    }
    let mut solver = RefSolver {
        graph,
        memo: HashMap::new(),
    };
    solver.within(v, k)
}

/// Exact mate distances via the independent top-down solver.
/// Returns `Some(d)` with the exact distance in plies, or `None`
/// when the defender avoids mate forever.
///
/// Bound justification: attractor iteration closes within `n`
/// rounds on an `n`-node graph (each round adds at least one node
/// or the set is closed), and each round raises distances by at
/// most... distances are bounded by `n` for Or-roots in alternating
/// graphs; `2n` is used as a safe bound for arbitrary kind layouts.
pub fn reference_solve(graph: &Graph) -> Vec<Option<u32>> {
    if !graph_shape_ok(graph) {
        return vec![None; graph.kinds.len()];
    }
    let n = graph.kinds.len();
    let bound = 2 * n as u32;
    let mut solver = RefSolver {
        graph,
        memo: HashMap::new(),
    };
    let mut out = Vec::with_capacity(n);
    for v in 0..n {
        let mut found = None;
        for k in 0..=bound {
            if solver.within(v, k) {
                found = Some(k);
                break;
            }
        }
        out.push(found);
    }
    out
}

// ---------------------------------------------------------------------------
// Local certificate checks (trust no solver)
// ---------------------------------------------------------------------------

/// Verify a claimed distance assignment locally: every node's
/// claimed value must be justified by its children's claimed
/// values, and every `None` must be justified too (an Or node is
/// out only if all children are out; an And node is out only if
/// it is a non-mate terminal or has a child that is out).
/// These local conditions are necessary and sufficient for the
/// assignment to be the least fixed point.
/// Shape consistency of a [`Graph`]: the three parallel
/// arrays must have equal length and every child id must be
/// in range. Public entry points in this module validate
/// this first (PR #8 review follow-up): the certificate
/// checkers return `false` on a malformed graph, and the
/// solvers degrade to all-`None` / `Unknown` instead of
/// panicking on out-of-bounds indexing.
pub fn graph_shape_ok(graph: &Graph) -> bool {
    let n = graph.kinds.len();
    graph.children.len() == n
        && graph.mate_leaf.len() == n
        && graph.children.iter().flatten().all(|&c| c < n)
}

pub fn check_distances(graph: &Graph, dist: &[Option<u32>]) -> bool {
    if !graph_shape_ok(graph) {
        return false;
    }
    let n = graph.kinds.len();
    if dist.len() != n {
        return false;
    }
    for v in 0..n {
        if graph.mate_leaf[v] {
            if dist[v] != Some(0) {
                return false;
            }
            continue;
        }
        match (graph.kinds[v], dist[v]) {
            (NodeKind::Or, Some(d)) => {
                if d == 0 {
                    return false;
                }
                // The claimed distance must be the *minimum* over
                // the children: some child attains d - 1 and no
                // child is shorter. (Review P1: an `any` check
                // alone accepts inflated, non-shortest distances
                // whenever any child happens to match d - 1.)
                let min_child = graph.children[v].iter().filter_map(|&c| dist[c]).min();
                if min_child != Some(d - 1) {
                    return false;
                }
            }
            (NodeKind::Or, None) => {
                if graph.children[v].iter().any(|&c| dist[c].is_some()) {
                    return false;
                }
            }
            (NodeKind::And, Some(d)) => {
                if d == 0 || graph.children[v].is_empty() {
                    return false;
                }
                let mut max_child: Option<u32> = None;
                for &c in &graph.children[v] {
                    match dist[c] {
                        Some(cd) => {
                            max_child = Some(max_child.map_or(cd, |m| m.max(cd)));
                        }
                        None => return false,
                    }
                }
                if max_child != Some(d - 1) {
                    return false;
                }
            }
            (NodeKind::And, None) => {
                if graph.children[v].is_empty() {
                    // Non-mate terminal And node: correctly out.
                    continue;
                }
                if graph.children[v].iter().all(|&c| dist[c].is_some()) {
                    return false;
                }
            }
        }
    }
    true
}

/// Verify the defender's avoidance region directly: starting from
/// a `None` root, the defender has a strategy (a chosen child for
/// each And node in the region) such that every reachable node
/// stays `None` forever. This is the NoMate certificate, checked
/// by region closure rather than by any solver's fixed point.
///
/// Contract (pinned by Cycle 1 exhaustive tests, FAILURES.md
/// F5): this certifies the *visited region* only. Entries for
/// nodes the closure never visits are uninterpreted and may be
/// arbitrary. Callers needing a global certificate must pair
/// this with [`check_distances`].
pub fn check_nomate_region(graph: &Graph, dist: &[Option<u32>], root: usize) -> bool {
    if !graph_shape_ok(graph) {
        return false;
    }
    let n = graph.kinds.len();
    if dist.len() != n || root >= n {
        return false;
    }
    if graph.children.iter().flatten().any(|&c| c >= n) {
        return false;
    }
    if dist[root].is_some() {
        return false;
    }
    // Existence semantics (Cycle 1 adversarial review, F6): the
    // earlier implementation greedily committed to the first
    // None child of each And node, which can miss a valid
    // region for non-reference assignments. Compute instead
    // the greatest fixed point of "safe" nodes:
    //   safe(u) initially: dist[u] is None and not mate_leaf.
    //   Or node: safe iff every child is safe.
    //   And node: safe iff it is a non-mate terminal or some
    //   child is safe.
    // Iteratively remove unsafe nodes until stable. The
    // surviving set, when it contains the root, is itself a
    // closed avoidance region (every Or member's children are
    // members; every And member has a member child or is a
    // terminal), so acceptance exhibits a real defender
    // strategy; and any real closed region is contained in
    // the fixed point, so rejection proves none exists.
    let mut safe: Vec<bool> = (0..n)
        .map(|u| dist[u].is_none() && !graph.mate_leaf[u])
        .collect();
    loop {
        let mut changed = false;
        for u in 0..n {
            if !safe[u] {
                continue;
            }
            let ok = match graph.kinds[u] {
                NodeKind::Or => graph.children[u].iter().all(|&c| safe[c]),
                NodeKind::And => {
                    graph.children[u].is_empty() || graph.children[u].iter().any(|&c| safe[c])
                }
            };
            if !ok {
                safe[u] = false;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    safe[root]
}

// ---------------------------------------------------------------------------
// Miniature graph df-pn (a model of the production solver's design)
// ---------------------------------------------------------------------------

/// Proof/disproof number infinity (mirrors `dfpn::INF` scale).
pub const G_INF: u32 = 1_000_000_000;

/// Verdict of the graph df-pn model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GVerdict {
    Mate,
    NoMate,
    Unknown,
}

/// Configuration of [`GraphDfpn`]: each flag isolates one design
/// decision of the production solver.
#[derive(Debug, Clone, Copy)]
pub struct DfpnConfig {
    /// Visit (expansion) budget. Exhaustion yields `Unknown`,
    /// never `NoMate`.
    pub budget: u64,
    /// GHI stopgap: history-dependent nodes are not shared (a
    /// private copy is made instead) and a history-dependent
    /// root disproof is reported as `Unknown`.
    pub stopgap: bool,
    /// Arena sharing of graph nodes across parents (confluence).
    /// When false, every parent gets a private copy (tree search).
    pub share: bool,
}

impl DfpnConfig {
    pub fn production_like(budget: u64) -> Self {
        Self {
            budget,
            stopgap: true,
            share: true,
        }
    }
}

#[derive(Clone)]
struct GNode {
    gid: usize,
    pn: u32,
    dn: u32,
    expanded: bool,
    terminal: bool,
    children: Vec<usize>,
    history_dependent: bool,
    /// Component version at creation (SccIncrGeneration).
    ver: u64,
    /// Masked by certificate validation (SccIncrCertified).
    invalid: bool,
    /// Arena entries that list this entry as a child
    /// (Cycle 8 differential validation). Append-only:
    /// stale links are safe (over-inclusive ancestors),
    /// missing links would not be.
    parents: Vec<usize>,
}

/// Search strategy variants for the graph df-pn model
/// (Cycle 3: recovering disproofs lost to the GHI stopgap).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GMode {
    /// Production stopgap: history-dependent nodes are not
    /// shared, and a history-dependent root disproof is
    /// reported as Unknown.
    Stopgap,
    /// Naive sharing: all stored values trusted (unsound
    /// under GHI; the upper-bound reference).
    Unsafe,
    /// Repetition leaves are priced as Unknown (pn = dn =
    /// INF) instead of disproofs. Any definite verdict then
    /// rests on a repetition-free proof tree, which is a
    /// genuine proof; cycles simply fail to decide.
    Pessimistic,
    /// Production stopgap with *stale* history-dependence
    /// flags: `history_dependent` is set only by direct
    /// repetition events at expansion/selection time and is
    /// NOT re-propagated from children at aggregation time.
    /// This models the residual risk documented in GHI.md
    /// section 3: a node that finished aggregating before a
    /// child became history-dependent keeps the values (and
    /// the clean flag) it had.
    StaleStopgap,
    /// Incremental variant of [`GMode::SccConditioned`] for
    /// partially expanded graphs (Cycle 6): SCCs are computed
    /// over the *discovered* subgraph only (a node's outgoing
    /// edges become visible when it is first expanded) and
    /// recomputed at every expansion. Cache entries keep the
    /// key computed at their materialization time — entries
    /// are NOT invalidated when a newly discovered edge
    /// merges SCCs. Whether that naive policy is sound is
    /// exactly the question under test (C6-H1 predicts not).
    SccIncremental,
    /// SCC conditioning with an entry-point-only signature
    /// (Cycle 8): the key keeps only the first path node
    /// belonging to the node's SCC. Predicted unsound by
    /// C8-H1 (the blocked set inside the SCC is discarded).
    SccEntryPoint,
    /// Safety baseline for the incremental setting: the
    /// cache key is the node's *entire* path history. Sound
    /// by construction (an entry is only ever read under the
    /// exact history it was derived in) at maximal memory
    /// cost — the comparison anchor for Cycle 7.
    FullHistory,
    /// Incremental SCC conditioning with drop-all
    /// invalidation: whenever an SCC merge changes any
    /// node's component, the whole arena and shared map are
    /// reset. Simple, drastic (Cycle 7).
    SccIncrDropAll,
    /// Incremental SCC conditioning with per-node generation
    /// counters: when a node's component changes, its
    /// version bumps; arena entries carry the version at
    /// creation and stale entries are masked at every read
    /// (aggregation, selection, verdicts) and treated as
    /// misses at materialization (Cycle 7).
    SccIncrGeneration,
    /// Incremental SCC conditioning with certificate-based
    /// selective reuse: at each merge, every *decided* arena
    /// entry (pn == 0 or dn == 0) is re-validated against
    /// the exact solution of the current discovered graph,
    /// and kept only if it agrees AND its true reachable
    /// region is fully discovered (or it is terminal).
    /// Entries failing validation are masked like stale
    /// generations. Undecided entries are kept: in df-pn a
    /// false decided value requires a chain of decided
    /// values, so validating decided values suffices for
    /// verdict soundness (Cycle 7).
    SccIncrCertified,
    /// Sharing keyed by (node, path history restricted to
    /// the node's own SCC). Path dependence can only arise
    /// inside an SCC (a repetition closes a cycle, and a
    /// cycle lies within one SCC), so values are reused
    /// only under histories that agree on everything that
    /// can matter. Root disproofs are trusted (that is the
    /// claim under test).
    SccConditioned,
}

/// Strongly connected components via Tarjan's algorithm.
/// Returns the component id of every node; ids are assigned
/// in reverse topological order of the condensation
/// (a component's successors always have smaller ids...
/// concretely: components are numbered in the order their
/// roots finish, which is a valid reverse topological
/// order for processing sinks first).
pub fn tarjan_scc(graph: &Graph) -> Vec<usize> {
    struct Tarjan<'a> {
        graph: &'a Graph,
        index: Vec<usize>,
        low: Vec<usize>,
        on_stack: Vec<bool>,
        stack: Vec<usize>,
        comp: Vec<usize>,
        next_index: usize,
        next_comp: usize,
    }
    impl Tarjan<'_> {
        fn strongconnect(&mut self, v: usize) {
            self.index[v] = self.next_index;
            self.low[v] = self.next_index;
            self.next_index += 1;
            self.stack.push(v);
            self.on_stack[v] = true;
            let children = self.graph.children.get(v).cloned().unwrap_or_default();
            for w in children {
                if w >= self.graph.kinds.len() {
                    continue;
                }
                if self.index[w] == usize::MAX {
                    self.strongconnect(w);
                    self.low[v] = self.low[v].min(self.low[w]);
                } else if self.on_stack[w] {
                    self.low[v] = self.low[v].min(self.index[w]);
                }
            }
            if self.low[v] == self.index[v] {
                loop {
                    let w = self.stack.pop().unwrap();
                    self.on_stack[w] = false;
                    self.comp[w] = self.next_comp;
                    if w == v {
                        break;
                    }
                }
                self.next_comp += 1;
            }
        }
    }
    let n = graph.kinds.len();
    // Malformed shape (children.len() != n): missing rows are
    // treated as empty so this never panics; callers needing
    // validation should use graph_shape_ok.
    let mut t = Tarjan {
        graph,
        index: vec![usize::MAX; n],
        low: vec![0; n],
        on_stack: vec![false; n],
        stack: Vec::new(),
        comp: vec![usize::MAX; n],
        next_index: 0,
        next_comp: 0,
    };
    for v in 0..n {
        if t.index[v] == usize::MAX {
            t.strongconnect(v);
        }
    }
    t.comp
}

/// Exact solver organised by SCCs: components are processed
/// in Tarjan completion order (successors first), and each
/// component's distances are computed by attractor iteration
/// using already-final values for exits and iterating inside
/// the component. Must agree with [`reference_solve`]
/// everywhere (tested); it exists to measure the cost of
/// exact cycle resolution as a recovery mechanism.
pub fn scc_exact_solve(graph: &Graph) -> Vec<Option<u32>> {
    if !graph_shape_ok(graph) {
        return vec![None; graph.kinds.len()];
    }
    let n = graph.kinds.len();
    let comp = tarjan_scc(graph);
    let ncomp = comp.iter().max().map_or(0, |m| m + 1);
    let mut dist: Vec<Option<u32>> = vec![None; n];
    for v in 0..n {
        if graph.mate_leaf[v] {
            dist[v] = Some(0);
        }
    }
    // Tarjan ids: a component's successors have *larger* or
    // smaller ids? Roots finish in reverse topological order:
    // the first completed component is a sink. Ids therefore
    // increase away from sinks; process ids ascending.
    for c in 0..ncomp {
        let members: Vec<usize> = (0..n).filter(|&v| comp[v] == c).collect();
        // Attractor iteration inside the component.
        loop {
            let mut changed = false;
            for &v in &members {
                if graph.mate_leaf[v] {
                    continue;
                }
                let cand = match graph.kinds[v] {
                    NodeKind::Or => graph.children[v]
                        .iter()
                        .filter_map(|&ch| dist[ch])
                        .min()
                        .map(|m| m + 1),
                    NodeKind::And => {
                        if graph.children[v].is_empty() {
                            None
                        } else if graph.children[v].iter().all(|&ch| dist[ch].is_some()) {
                            graph.children[v]
                                .iter()
                                .filter_map(|&ch| dist[ch])
                                .max()
                                .map(|m| m + 1)
                        } else {
                            None
                        }
                    }
                };
                if cand != dist[v] && (dist[v].is_none() || cand < dist[v]) {
                    dist[v] = cand;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }
    dist
}

/// Depth-first proof-number search over an abstract AND/OR graph,
/// re-creating the production solver's structural decisions:
///
/// * one arena node per graph node, shared by all parents
///   (unless `share == false` or the stopgap unshares it);
/// * pn/dn aggregation Or: (min pn, sum dn), And: (sum pn, min dn),
///   saturating at [`G_INF`] -- shared subtrees are summed once
///   per parent edge (the known double-counting exposure);
/// * descending into a graph node already on the current path is
///   a repetition leaf (pn = INF, dn = 0, history-dependent),
///   matching the engine's "repetition = attacker failure" model;
/// * history dependence is re-propagated from *all* children at
///   every aggregation (the production stopgap's fix), but a node
///   that finished aggregating before a child became
///   history-dependent keeps its stored values -- the documented
///   residual risk in `GHI.md` section 3.
///
/// Deliberately not modelled (production-only machinery, covered
/// at the shogi layer instead): initial estimation, delayed
/// expansion, dominance, proof pieces.
/// Cycle 11-5: certification-failure-driven adaptive
/// sharing (C11_5_DESIGN.md). When certification of an
/// ancestor X fails on a repetition leaf inside a subtree
/// that was linked by an inclusion hit, blame is recorded
/// against the direct child E of X on the failing path:
/// "E requires ancestor t". Bans only ever REMOVE sharing
/// (fall back to fresh entries); they cannot create a
/// verdict. Variants V2–V5 of the design:
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BanMode {
    /// No failure memory (baseline behaviour).
    Off,
    /// V2: bans accumulate every blamed target, never expire.
    Permanent,
    /// V3: bans expire when the banned entry's derivation
    /// (its child links) is rewritten.
    Expiring,
    /// V4: minimal ban — only the FIRST blamed target (and
    /// the failing ancestor's context signature) is kept
    /// per entry key; later blames for the same key are
    /// ignored.
    Minimal,
    /// V5: no ban table — the first inclusion-attributable
    /// certification failure disables inclusion reuse for
    /// the rest of the solve.
    Fallback,
}

/// Cycle 11-5: one attributed certification failure.
/// Recorded whenever blame assignment succeeds (the
/// failing leaf is reachable through an inclusion-linked
/// direct child of the failing ancestor), whether or not
/// ban mode then acts on it.
#[derive(Clone, Debug)]
pub struct BlameEvent {
    /// validate_decided invocation count at the failure.
    pub round: u64,
    /// Arena index of the failing ancestor X.
    pub ancestor: usize,
    /// Arena index of the inclusion-linked direct child E.
    pub child: usize,
    /// Graph node id of the unfaithful repetition leaf t.
    pub leaf_gid: usize,
}

struct BanRecord {
    /// Required ancestors (graph node ids), sorted, deduped.
    targets: Vec<usize>,
    /// The banned entry's child links at ban time
    /// (V3 expiry fingerprint).
    fingerprint: Vec<usize>,
    /// Failing ancestor's stored signature at ban time
    /// (context; recorded for V4/reporting).
    context_sig: Vec<usize>,
}

pub struct GraphDfpn<'a> {
    graph: &'a Graph,
    cfg: DfpnConfig,
    mode: GMode,
    /// SCC id per graph node (SccConditioned: full graph,
    /// static; SccIncremental: discovered subgraph, refreshed
    /// at every expansion).
    scc: Vec<usize>,
    /// Graph nodes whose outgoing edges have been discovered
    /// (expanded at least once). Incremental modes only.
    discovered: Vec<bool>,
    /// Per-graph-node component version
    /// (SccIncrGeneration mode only).
    versions: Vec<u64>,
    /// Cycle 8 cost variants for SccIncrCertified.
    cert_no_exact: bool,
    /// Cycle 8: skip revalidation of repetition-free entries.
    cert_hd_gate: bool,
    /// Cycle 8: differential validation — at a merge, only
    /// entries whose graph node can reach the changed
    /// components are revalidated (C8-H7).
    cert_diff: bool,
    /// Cycle 9: certify via the Req-set DAG fixpoint
    /// instead of per-entry walks (walk remains as the
    /// fallback for anything the DAG does not certify).
    cert_dag: bool,
    /// Cycle 9 review F2: test-only cap overrides.
    dag_cap_override: usize,
    dag_pop_cap_override: usize,
    /// Cycle 9 profiling: entries certified by the DAG.
    pub dag_certified: u64,
    /// Cycle 9 profiling: entries that fell back to walks.
    pub dag_fallback: u64,
    /// Cycle 9 profiling: microseconds in the DAG pass.
    pub dag_us: u128,
    /// Causal table (E12): accumulated worklist pops.
    pub dag_pops_total: std::cell::Cell<u64>,
    /// Cycle 9 profiling: max antichain size seen.
    pub dag_max_antichain: usize,
    /// Cycle 11: signature-inclusion reuse (T1/T2 of
    /// C11_THEORY.md). On an exact-key miss, a stored
    /// entry whose signature is a SUBSET of the new
    /// path's signature may be returned instead of
    /// creating a new entry. Certification keeps using
    /// the entry's stored key, so the existing certifier
    /// remains the only soundness gate.
    cert_incl_reuse: bool,
    /// Cycle 11 positive control: the UNSOUND reverse
    /// direction (stored signature a SUPERSET of the new
    /// path's). For validating the counterexample hunt
    /// only; must produce FalseNoMate on the GHI family.
    cert_incl_reuse_rev: bool,
    /// Cycle 11 refinement (H4): restrict subset reuse to
    /// entries decided in at least one direction — reuse
    /// certificates, not undecided search nodes (T4).
    cert_incl_decided_only: bool,
    /// Cycle 11 adversarial theory test: TRUST mode. A
    /// reused entry is treated as certified without
    /// re-walking its derivation (certificate transfer,
    /// C11_THEORY T1/T2 taken literally). This is the
    /// discriminating experiment for the theory: subset
    /// transfer must stay sound, reverse transfer must
    /// produce false verdicts (positive control).
    cert_incl_trust: bool,
    /// Trust without epoch discipline: trust marks are
    /// honored even after graph updates (merges,
    /// discoveries, link rewrites, maskings). The naive
    /// arm isolates the graph-update gap.
    cert_incl_trust_naive: bool,
    /// Cycle 11 positive control, limiting case: reuse
    /// ANY decided entry of the same gid regardless of
    /// signature (signature-blind). Combined with trust
    /// this MUST break on GHI-shaped graphs if the
    /// failure mechanism is understood.
    cert_incl_blind: bool,
    /// Cycle 11 positive control, strongest form: return
    /// the first keyed entry for a gid on EVERY
    /// materialize (gid-only sharing dynamics inside the
    /// Certified shell, undecided entries included).
    /// This is where bogus values can FORM, not just
    /// transfer.
    cert_incl_blind_always: bool,
    /// Cycle 11 (C/E schemes): Req-inclusion reuse. A
    /// decided entry is reused on a new path when one of
    /// its PERSISTED Req sets (for its decided direction)
    /// is a subset of the new path's gid set — T2's exact
    /// condition, instead of B's signature inclusion.
    cert_req_reuse: bool,
    /// Persisted Req antichains per arena entry
    /// [pn, dn], refreshed at each validation round when
    /// cert_req_reuse is on. Stale entries are possible
    /// within a round; final certification remains the
    /// soundness gate, staleness costs hits only.
    req_store: Vec<Option<[Vec<Vec<usize>>; 2]>>,
    /// (struct_version, invalidations) at the last
    /// refresh_req_store; Req lookups skip the store
    /// when the arena has structurally changed since
    /// (review P2 staleness guard).
    req_store_snap: (u64, u64),
    pub req_store_refreshes: u64,
    pub req_store_nonconverged: u64,
    pub req_stale_skips: u64,
    pub req_us: u128,
    /// Set by incl_lookup: the hit came through the
    /// Req arm. Req hits are never trust-marked
    /// (review P2: the two shortcuts must not compose).
    incl_via_req: bool,
    /// Cycle 11-5: adaptive-sharing variant (Off = the
    /// mechanism does not exist behaviourally).
    ban_mode: BanMode,
    /// Cycle 11-5: record blame events without applying
    /// bans (pure observation; used by the causal trace).
    blame_trace: bool,
    /// Cycle 11-5: bans keyed by (gid, normalized stored
    /// signature of the banned entry).
    bans: std::collections::HashMap<(usize, Vec<usize>), BanRecord>,
    /// Cycle 11-5: (parent, child) arena links that were
    /// created by an inclusion hit (blame attribution).
    incl_links: std::collections::HashSet<(usize, usize)>,
    /// Cycle 11-5: set by materialize when the returned
    /// entry came from incl_lookup.
    last_mat_via_incl: bool,
    /// Cycle 11-5: arena index of the entry currently
    /// being expanded / re-linked, i.e. the parent whose
    /// certification context a materialize-time ban check
    /// must use. Set by expand and by the search
    /// re-materialize path around materialize calls.
    mat_parent: Option<usize>,
    /// Cycle 11-5 profiling: blamed links actively
    /// unlinked at validation time.
    pub ban_unlinks: u64,
    /// Cycle 11-5 (V5): inclusion reuse disabled after
    /// the first attributed failure.
    incl_disabled_fallback: bool,
    /// Cycle 11-5 profiling: attributed failures.
    pub blame_events: Vec<BlameEvent>,
    /// Cycle 11-5 profiling: walk-certification failures
    /// that blame could NOT attribute to an inclusion
    /// link: (round, ancestor, leaf gid if the failure
    /// was leaf-shaped but through a non-inclusion child,
    /// None if the failure was not leaf-shaped at all,
    /// arena path from ancestor to the failing leaf).
    pub unblamed_failures: Vec<(u64, usize, Option<usize>, Vec<usize>)>,
    /// Cycle 11-5 profiling: materialize hits rejected
    /// by a ban (adaptive rejects).
    pub ban_rejects: u64,
    /// Cycle 11-5 profiling: bans expired (V3).
    pub ban_expired: u64,
    /// Cycle 11-5 profiling: times the V5 fallback fired.
    pub fallback_fired: u64,
    /// Test-only override of the refresh sweep cap
    /// (None = default 100; Some(0) forces the
    /// non-convergence path deterministically).
    req_sweep_cap: Option<usize>,
    /// Cycle 11 profiling: Req-inclusion candidate tests.
    pub req_checks: u64,
    /// Cycle 11 profiling: entries with a stored Req at
    /// the last refresh, and total stored sets.
    pub req_certs_stored: u64,
    pub req_sets_stored: u64,
    /// Cycle 11 profiling: times a trust shortcut
    /// actually fired during certification.
    pub trust_fires: std::cell::Cell<u64>,
    /// Entries trusted at reuse time, with the
    /// (struct_version, invalidations) snapshot then.
    trusted: std::collections::HashMap<usize, (u64, u64)>,
    /// Bumped on graph updates that can invalidate a
    /// stored derivation: merge events, new-gid
    /// discoveries, parent-link rewrites.
    struct_version: u64,
    /// Cycle 11: per-gid keyed entries (signature, arena
    /// idx), kept sorted by signature length ascending
    /// (small signatures are the most reusable, T1).
    keyed_by_gid: Vec<Vec<(Vec<usize>, usize)>>,
    /// Cycle 11 profiling: inclusion-reuse hits.
    pub incl_hits: u64,
    /// Cycle 11 profiling: candidate subset checks.
    pub incl_checks: u64,
    /// Cycle 11 profiling: microseconds in inclusion
    /// scans.
    pub incl_us: u128,
    /// Cycle 9 profiling: antichain overflow count.
    pub dag_overflows: u64,
    /// Arena indices by graph node (Cycle 8).
    gid_index: Vec<Vec<usize>>,
    /// Entries whose values/structure changed since the
    /// last validation (Cycle 8 differential validation).
    dirty: Vec<usize>,
    /// Membership flags for `dirty`.
    in_dirty: Vec<bool>,
    /// Shared-cache hits in materialize (Cycle 8 stats).
    pub mat_hits: u64,
    /// Fresh nodes created through the shared cache.
    pub mat_news: u64,
    /// Decided entries skipped by differential validation.
    pub entries_skipped_diff: u64,
    /// solve_root validate/search rounds (Certified).
    pub solve_rounds: u64,
    /// Accumulated microseconds inside validate_decided.
    pub validate_us: u128,
    /// cert_rec call count (Cycle 8 profiling).
    pub cert_rec_calls: std::cell::Cell<u64>,
    /// Accumulated microseconds inside refresh_scc.
    pub refresh_us: u128,
    /// Accumulated microseconds inside validation exact solves.
    pub exact_us: u128,
    /// Cycle 9 profiling: walk leaf classification.
    pub leaf_genuine: std::cell::Cell<u64>,
    /// Cycle 9 profiling: repetition leaf faithful via walk.
    pub leaf_rep_walk: std::cell::Cell<u64>,
    /// Cycle 9 profiling: repetition leaf faithful via signature.
    pub leaf_rep_sig: std::cell::Cell<u64>,
    /// Cycle 9 profiling: repetition leaf unfaithful.
    pub leaf_rep_fail: std::cell::Cell<u64>,
    /// Cycle 9 profiling: certifications completed with no
    /// walk consultation (context-free subtrees).
    pub certs_independent: std::cell::Cell<u64>,
    /// Cycle 9 profiling: distinct arena entries touched by
    /// walks, summed over validation rounds.
    pub walk_distinct_total: std::cell::Cell<u64>,
    /// Cycle 9 profiling: touch epochs for distinct counting.
    touch_epoch: std::cell::RefCell<Vec<u32>>,
    touch_cur: std::cell::Cell<u32>,
    touched_list: std::cell::RefCell<Vec<usize>>,
    /// Signature vectors cloned building sig_of maps.
    pub sig_cloned: u64,
    /// Cycle 8: skip SCC refresh when no new edge closes a cycle.
    local_scc: bool,
    /// validate_decided call count (Cycle 8 stats).
    pub validations: u64,
    /// Decided entries that went through certification.
    pub entries_checked: u64,
    /// scc_exact_solve calls inside validation.
    pub exact_solves: u64,
    /// Full SCC refreshes performed.
    pub refresh_full: u64,
    /// SCC refreshes skipped by the cycle gate.
    pub refresh_skipped: u64,
    /// Signature length bound for SCC-signature modes
    /// (0 = unbounded). When a signature exceeds the bound,
    /// the key falls back to the full path history
    /// (Cycle 8, C8-H2).
    sig_bound: usize,
    /// Largest signature length computed (Cycle 8 stats).
    pub sig_max: usize,
    /// Sum of signature lengths computed (Cycle 8 stats).
    pub sig_total: u64,
    /// Number of signatures computed (Cycle 8 stats).
    pub sig_count: u64,
    /// Number of refreshes that changed some component.
    pub merge_events: u64,
    /// Entries masked by invalidation (Generation: bumped
    /// versions; Certified: failed validations).
    pub invalidations: u64,
    /// Full arena resets (SccIncrDropAll).
    pub resets: u64,
    arena: Vec<GNode>,
    shared: HashMap<(usize, Vec<usize>), usize>,
    visits: u64,
    /// Global search-step counter (loop iterations across all
    /// recursive calls). Classic df-pn progress arguments rely on
    /// threshold monotonicity that shared/cyclic graphs can defeat
    /// locally, so the model carries a hard step cap: exceeding it
    /// aborts the search and the verdict falls back to `Unknown`.
    steps: u64,
    step_cap: u64,
    pub unshared_copies: u64,
}

/// Cycle 11: sorted-set subset test (both inputs are
/// sorted, deduplicated signature vectors).
/// Normalized form of a signature for the INCLUSION
/// machinery (review P4): sorted, deduplicated. The
/// exact sharing key keeps its raw form (path order is
/// part of its identity); only inclusion comparisons
/// and the keyed index use this normalized set, so
/// is_subset's sorted-input precondition always holds.
fn norm_sig(v: &[usize]) -> Vec<usize> {
    let mut out = v.to_vec();
    out.sort_unstable();
    out.dedup();
    out
}

fn is_subset(a: &[usize], b: &[usize]) -> bool {
    if a.len() > b.len() {
        return false;
    }
    let mut j = 0;
    for &x in a {
        while j < b.len() && b[j] < x {
            j += 1;
        }
        if j >= b.len() || b[j] != x {
            return false;
        }
        j += 1;
    }
    true
}

impl<'a> GraphDfpn<'a> {
    pub fn new(graph: &'a Graph, cfg: DfpnConfig) -> Self {
        let mode = if cfg.stopgap {
            GMode::Stopgap
        } else {
            GMode::Unsafe
        };
        Self::with_mode(graph, cfg, mode)
    }

    pub fn with_mode(graph: &'a Graph, cfg: DfpnConfig, mode: GMode) -> Self {
        let scc = match mode {
            GMode::SccConditioned | GMode::SccEntryPoint => tarjan_scc(graph),
            GMode::SccIncremental
            | GMode::SccIncrDropAll
            | GMode::SccIncrGeneration
            | GMode::SccIncrCertified => {
                // Nothing expanded yet: the discovered
                // subgraph has no edges, every node is its
                // own component.
                (0..graph.kinds.len()).collect()
            }
            _ => Vec::new(),
        };
        Self {
            graph,
            cfg,
            mode,
            scc,
            discovered: vec![false; graph.kinds.len()],
            versions: vec![0; graph.kinds.len()],
            cert_no_exact: false,
            cert_hd_gate: false,
            cert_diff: false,
            cert_dag: false,
            dag_cap_override: usize::MAX,
            dag_pop_cap_override: 0,
            dag_certified: 0,
            dag_fallback: 0,
            dag_us: 0,
            dag_pops_total: std::cell::Cell::new(0),
            dag_max_antichain: 0,
            dag_overflows: 0,
            cert_incl_reuse: false,
            cert_incl_reuse_rev: false,
            cert_incl_decided_only: false,
            cert_incl_trust: false,
            cert_incl_trust_naive: false,
            cert_incl_blind: false,
            cert_incl_blind_always: false,
            cert_req_reuse: false,
            req_store: Vec::new(),
            req_store_snap: (0, 0),
            req_store_refreshes: 0,
            req_store_nonconverged: 0,
            req_stale_skips: 0,
            req_us: 0,
            incl_via_req: false,
            ban_mode: BanMode::Off,
            blame_trace: false,
            bans: std::collections::HashMap::new(),
            incl_links: std::collections::HashSet::new(),
            last_mat_via_incl: false,
            mat_parent: None,
            ban_unlinks: 0,
            incl_disabled_fallback: false,
            blame_events: Vec::new(),
            unblamed_failures: Vec::new(),
            ban_rejects: 0,
            ban_expired: 0,
            fallback_fired: 0,
            req_sweep_cap: None,
            req_checks: 0,
            req_certs_stored: 0,
            req_sets_stored: 0,
            trust_fires: std::cell::Cell::new(0),
            trusted: std::collections::HashMap::new(),
            struct_version: 0,
            keyed_by_gid: vec![Vec::new(); graph.kinds.len()],
            incl_hits: 0,
            incl_checks: 0,
            incl_us: 0,
            gid_index: vec![Vec::new(); graph.kinds.len()],
            dirty: Vec::new(),
            in_dirty: Vec::new(),
            mat_hits: 0,
            mat_news: 0,
            entries_skipped_diff: 0,
            solve_rounds: 0,
            validate_us: 0,
            cert_rec_calls: std::cell::Cell::new(0),
            refresh_us: 0,
            exact_us: 0,
            leaf_genuine: std::cell::Cell::new(0),
            leaf_rep_walk: std::cell::Cell::new(0),
            leaf_rep_sig: std::cell::Cell::new(0),
            leaf_rep_fail: std::cell::Cell::new(0),
            certs_independent: std::cell::Cell::new(0),
            walk_distinct_total: std::cell::Cell::new(0),
            touch_epoch: std::cell::RefCell::new(Vec::new()),
            touch_cur: std::cell::Cell::new(0),
            touched_list: std::cell::RefCell::new(Vec::new()),
            sig_cloned: 0,
            local_scc: false,
            validations: 0,
            entries_checked: 0,
            exact_solves: 0,
            refresh_full: 0,
            refresh_skipped: 0,
            sig_bound: 0,
            sig_max: 0,
            sig_total: 0,
            sig_count: 0,
            merge_events: 0,
            invalidations: 0,
            resets: 0,
            arena: Vec::new(),
            shared: HashMap::new(),
            visits: 0,
            steps: 0,
            step_cap: 300_000,
            unshared_copies: 0,
        }
    }

    /// Sharing key for `gid` reached under `path`: the graph
    /// node plus, in SccConditioned mode, the sorted set of
    /// path nodes belonging to gid's own SCC.
    fn is_incremental(&self) -> bool {
        matches!(
            self.mode,
            GMode::SccIncremental
                | GMode::SccIncrDropAll
                | GMode::SccIncrGeneration
                | GMode::SccIncrCertified
        )
    }

    /// Whether this arena entry's stored values must not be
    /// trusted (stale generation, or failed certification).
    fn masked(&self, idx: usize) -> bool {
        let node = &self.arena[idx];
        node.invalid
            || (self.mode == GMode::SccIncrGeneration && node.ver != self.versions[node.gid])
    }

    /// Effective (pn, dn) of an entry. Masked entries read
    /// as a fresh node's (1, 1) — "undecided, cheap to
    /// re-search" — not as (INF, INF). Reading them as
    /// infinitely hard both ways starves df-pn selection
    /// (a masked sibling makes the parent's thresholds
    /// degenerate and the proving branch is never selected;
    /// measured in Cycle 7). (1, 1) is verdict-safe:
    /// aggregation can only reach a decided 0 through a
    /// genuinely decided child, never through a masked one.
    fn eff(&self, idx: usize) -> (u32, u32) {
        if self.masked(idx) {
            (1, 1)
        } else {
            (self.arena[idx].pn, self.arena[idx].dn)
        }
    }

    fn share_key(&self, gid: usize, path: &[usize]) -> (usize, Vec<usize>) {
        if self.mode == GMode::FullHistory {
            return (gid, path.to_vec());
        }
        if self.mode == GMode::SccEntryPoint {
            let c = self.scc[gid];
            let sig: Vec<usize> = path
                .iter()
                .copied()
                .filter(|&p| p < self.scc.len() && self.scc[p] == c)
                .take(1)
                .collect();
            return (gid, sig);
        }
        if matches!(self.mode, GMode::SccConditioned) || self.is_incremental() {
            let c = self.scc[gid];
            let mut sig: Vec<usize> = path
                .iter()
                .copied()
                .filter(|&p| p < self.scc.len() && self.scc[p] == c)
                .collect();
            sig.sort_unstable();
            sig.dedup();
            if self.sig_bound > 0 && sig.len() > self.sig_bound {
                // Bounded-signature fallback (C8-H2): the
                // full path is an exact key.
                return (gid, path.to_vec());
            }
            (gid, sig)
        } else {
            (gid, Vec::new())
        }
    }

    /// Record that an arena entry's values or structure
    /// changed since the last validation (Cycle 8).
    fn mark_dirty(&mut self, idx: usize) {
        if idx >= self.in_dirty.len() {
            self.in_dirty.resize(idx + 1, false);
        }
        if !self.in_dirty[idx] {
            self.in_dirty[idx] = true;
            self.dirty.push(idx);
        }
    }

    fn fresh_node(&mut self, gid: usize) -> usize {
        let (pn, dn, terminal) = if self.graph.mate_leaf[gid] {
            (0, G_INF, true)
        } else {
            (1, 1, false)
        };
        let ver = self.versions.get(gid).copied().unwrap_or(0);
        self.arena.push(GNode {
            gid,
            pn,
            dn,
            expanded: terminal,
            terminal,
            children: Vec::new(),
            history_dependent: false,
            ver,
            invalid: false,
            parents: Vec::new(),
        });
        let idx = self.arena.len() - 1;
        if gid < self.gid_index.len() {
            self.gid_index[gid].push(idx);
        }
        self.mark_dirty(idx);
        idx
    }

    /// Cycle 11: is `idx` currently trusted (trust mode
    /// on, marked at reuse, and — unless naive — no
    /// graph update since)?
    fn trust_valid(&self, idx: usize) -> bool {
        if !self.cert_incl_trust {
            return false;
        }
        match self.trusted.get(&idx) {
            None => false,
            Some(_) if self.cert_incl_trust_naive => true,
            Some(&(v, inv)) => {
                v == self.struct_version && inv == self.invalidations
            }
        }
    }

    /// Cycle 11: record a keyed entry in the per-gid
    /// index, sorted by signature length ascending.
    fn keyed_insert(&mut self, gid: usize, sig: &[usize], idx: usize) {
        if gid >= self.keyed_by_gid.len() {
            return;
        }
        let list = &mut self.keyed_by_gid[gid];
        for e in list.iter_mut() {
            if e.0 == sig {
                e.1 = idx;
                return;
            }
        }
        let pos = list
            .iter()
            .position(|e| e.0.len() > sig.len())
            .unwrap_or(list.len());
        list.insert(pos, (sig.to_vec(), idx));
    }

    /// Cycle 11: find a reusable keyed entry for `gid`
    /// under the new signature `sig_new`. Sound direction
    /// (cert_incl_reuse): stored signature subset of
    /// sig_new. Reverse (cert_incl_reuse_rev, UNSOUND,
    /// positive control only): stored superset.
    fn incl_lookup(
        &mut self,
        gid: usize,
        sig_new: &[usize],
        path: &[usize],
    ) -> Option<usize> {
        self.incl_via_req = false;
        if gid >= self.keyed_by_gid.len() {
            return None;
        }
        // Cycle 11 C/E schemes: Req-inclusion. Scan the
        // keyed entries for a decided candidate whose
        // persisted Req set fits inside the new path.
        if self.cert_req_reuse {
            // Review P2: the store is a snapshot of the
            // arena at refresh time. Any structural
            // change since (merge, child-link rewrite,
            // masking change) invalidates it wholesale
            // until the next refresh.
            if (self.struct_version, self.invalidations) != self.req_store_snap {
                self.req_stale_skips += 1;
                return None;
            }
            let rt = std::time::Instant::now();
            let pathset: std::collections::HashSet<usize> =
                path.iter().copied().collect();
            let list = self.keyed_by_gid[gid].clone();
            for (sig_s, idx) in list {
                let n = &self.arena[idx];
                if (n.pn != 0 && n.dn != 0) || self.masked(idx) {
                    continue;
                }
                self.req_checks += 1;
                let stored = if idx < self.req_store.len() {
                    self.req_store[idx].clone()
                } else {
                    None
                };
                if let Some([pn_sets, dn_sets]) = stored {
                    let sets = if n.pn == 0 { &pn_sets } else { &dn_sets };
                    if sets
                        .iter()
                        .any(|a| a.iter().all(|x| pathset.contains(x)))
                    {
                        // Cycle 11-5: a ban removes this
                        // sharing opportunity in contexts
                        // missing a required ancestor.
                        if self.ban_blocks(gid, &sig_s) {
                            self.ban_rejects += 1;
                            continue;
                        }
                        self.req_us += rt.elapsed().as_micros();
                        self.incl_via_req = true;
                        return Some(idx);
                    }
                }
            }
            self.req_us += rt.elapsed().as_micros();
            return None;
        }
        let rev = self.cert_incl_reuse_rev;
        let blind = self.cert_incl_blind;
        let list = self.keyed_by_gid[gid].clone();
        for (sig_s, idx) in list {
            self.incl_checks += 1;
            let ok = if blind {
                let n = &self.arena[idx];
                n.pn == 0 || n.dn == 0
            } else if rev {
                is_subset(sig_new, &sig_s)
            } else {
                is_subset(&sig_s, sig_new)
            };
            if ok && !self.masked(idx) {
                if self.cert_incl_decided_only && !rev {
                    let n = &self.arena[idx];
                    if n.pn != 0 && n.dn != 0 {
                        continue;
                    }
                }
                // Cycle 11-5: ban-checked materialize.
                if self.ban_blocks(gid, &sig_s) {
                    self.ban_rejects += 1;
                    continue;
                }
                return Some(idx);
            }
        }
        None
    }

    /// Materialize the arena node for graph node `gid` as a child
    /// reached under `path` (graph ids from the root to the parent,
    /// inclusive of the parent).
    fn materialize(&mut self, gid: usize, path: &[usize]) -> usize {
        self.last_mat_via_incl = false;
        if self.cfg.share {
            // Cycle 11 positive control (strongest):
            // gid-only sharing — return the existing
            // keyed entry for this gid whatever its
            // signature or decidedness.
            if self.cert_incl_blind_always {
                if let Some(&(_, idx)) = self.keyed_by_gid[gid].first() {
                    if !self.masked(idx) {
                        self.incl_hits += 1;
                        if self.cert_incl_trust {
                            self.trusted.insert(
                                idx,
                                (self.struct_version, self.invalidations),
                            );
                        }
                        return idx;
                    }
                }
            }
            let key = self.share_key(gid, path);
            self.sig_count += 1;
            self.sig_total += key.1.len() as u64;
            self.sig_max = self.sig_max.max(key.1.len());
            if let Some(&idx) = self.shared.get(&key) {
                let polluted = self.arena[idx].history_dependent;
                if polluted && matches!(self.mode, GMode::Stopgap | GMode::StaleStopgap) {
                    // Stopgap: do not share a history-dependent node.
                    self.unshared_copies += 1;
                    return self.fresh_node(gid);
                }
                if !self.masked(idx) {
                    // Cycle 11-5: an exact hit can also be
                    // ban-blocked; fall through and replace
                    // it in the map, exactly as for a masked
                    // entry.
                    if self.bans.is_empty()
                        || !self.ban_blocks(gid, &norm_sig(&key.1))
                    {
                        self.mat_hits += 1;
                        return idx;
                    }
                }
                // Masked entry (stale generation or
                // decertified): fall through and replace it
                // in the map with a fresh node (Cycle 7).
            }
            // Cycle 11: on an exact miss, try
            // signature-inclusion reuse before creating a
            // new entry (subset = sound direction T1;
            // superset = positive-control reverse).
            if (self.cert_incl_reuse
                || self.cert_incl_reuse_rev
                || self.cert_incl_blind
                || self.cert_req_reuse)
                && !self.incl_disabled_fallback
            {
                let sig_incl = norm_sig(&key.1);
                let t = std::time::Instant::now();
                let cand = self.incl_lookup(gid, &sig_incl, path);
                self.incl_us += t.elapsed().as_micros();
                if let Some(idx) = cand {
                    self.incl_hits += 1;
                    self.last_mat_via_incl = true;
                    // Review P2: a Req-arm hit is justified
                    // by the persisted store, not by this
                    // entry's own links; never let the
                    // trust shortcut certify it later.
                    if self.cert_incl_trust && !self.incl_via_req {
                        self.trusted
                            .insert(idx, (self.struct_version, self.invalidations));
                    }
                    return idx;
                }
            }
            let idx = self.fresh_node(gid);
            self.mat_news += 1;
            self.keyed_insert(gid, &norm_sig(&key.1), idx);
            self.shared.insert(key, idx);
            return idx;
        }
        self.fresh_node(gid)
    }

    /// Recompute SCCs over the discovered subgraph
    /// (SccIncremental): only expanded nodes contribute
    /// their outgoing edges.
    fn discovered_graph(&self) -> Graph {
        Graph {
            kinds: self.graph.kinds.clone(),
            children: self
                .graph
                .children
                .iter()
                .enumerate()
                .map(|(v, ch)| {
                    if self.discovered[v] {
                        ch.clone()
                    } else {
                        Vec::new()
                    }
                })
                .collect(),
            mate_leaf: self.graph.mate_leaf.clone(),
        }
    }

    /// Recompute SCCs over the discovered subgraph; returns
    /// the graph nodes whose component membership changed.
    fn refresh_scc(&mut self) -> Vec<usize> {
        let rt = std::time::Instant::now();
        let out = self.refresh_scc_inner();
        self.refresh_us += rt.elapsed().as_micros();
        out
    }

    fn refresh_scc_inner(&mut self) -> Vec<usize> {
        fn member_sets(scc: &[usize]) -> std::collections::HashMap<usize, Vec<usize>> {
            let mut map: std::collections::HashMap<usize, Vec<usize>> =
                std::collections::HashMap::new();
            for (v, &c) in scc.iter().enumerate() {
                map.entry(c).or_default().push(v);
            }
            map
        }
        // Canonical diff (F15): compare each node's OWN
        // member set before and after. Keying the lookup by
        // the new component ID in the old map (the previous
        // code) misfires whenever Tarjan renumbers IDs.
        let new_scc = tarjan_scc(&self.discovered_graph());
        let old_scc = std::mem::replace(&mut self.scc, new_scc);
        let old = member_sets(&old_scc);
        let new = member_sets(&self.scc);
        (0..self.scc.len())
            .filter(|&v| old.get(&old_scc[v]) != new.get(&self.scc[v]))
            .collect()
    }

    /// React to an SCC merge under the mode's strategy.
    fn on_merge(&mut self, changed: &[usize]) {
        self.struct_version += 1;
        self.merge_events += 1;
        match self.mode {
            GMode::SccIncrDropAll => {
                self.resets += 1;
                self.shared.clear();
                let gids: Vec<usize> = self.arena.iter().map(|n| n.gid).collect();
                for (i, &g) in gids.iter().enumerate() {
                    let (pn, dn, terminal) = if self.graph.mate_leaf[g] {
                        (0, G_INF, true)
                    } else {
                        (1, 1, false)
                    };
                    let node = &mut self.arena[i];
                    node.pn = pn;
                    node.dn = dn;
                    node.expanded = terminal;
                    node.terminal = terminal;
                    node.children.clear();
                    node.history_dependent = false;
                    node.invalid = false;
                }
            }
            GMode::SccIncrGeneration => {
                for &g in changed {
                    self.versions[g] += 1;
                    self.invalidations += 1;
                }
            }
            GMode::SccIncrCertified => {
                if self.cert_diff {
                    let idxs: Vec<usize> = changed
                        .iter()
                        .flat_map(|&g| self.gid_index[g].iter().copied())
                        .collect();
                    for idx in idxs {
                        self.mark_dirty(idx);
                    }
                }
                self.validate_decided();
            }
            _ => {}
        }
    }

    /// Whether the *derivation* of the decided value at
    /// `idx` is a finite, fully discovered certificate that
    /// is faithful to the entry's cache key `sig`.
    /// The derivation region follows only deciding children
    /// (pn proof: Or needs one child, And needs all; dn
    /// proof: Or needs all, And needs one). A cycle in the
    /// walk is not a finite certificate and fails.
    ///
    /// Key faithfulness: a repetition leaf inside the
    /// derivation claims "this graph node is an ancestor".
    /// That claim is path-independent only when the target
    /// is an ancestor *within* the derivation itself, or
    /// belongs to the entry's signature `sig` — exactly the
    /// ancestors every reusing path is guaranteed to have.
    /// An external repetition leaf targeting a node outside
    /// `sig` makes the derivation non-reusable: some path
    /// hitting the same key lacks that ancestor, and the
    /// leaf's claim is false there. (This is the incremental
    /// GHI hole one level down, inside certification.)
    fn derivation_certifiable(&self, idx: usize, sig: Option<&[usize]>) -> bool {
        if self.trust_valid(idx) {
            self.trust_fires.set(self.trust_fires.get() + 1);
            return true;
        }
        let want_pn = self.arena[idx].pn == 0;
        let mut visiting = std::collections::HashSet::new();
        let (ok, dep) = self.cert_rec(idx, want_pn, sig, &[], &mut visiting, true);
        if !dep {
            self.certs_independent.set(self.certs_independent.get() + 1);
        }
        ok
    }

    fn cert_rec(
        &self,
        idx: usize,
        want_pn: bool,
        sig: Option<&[usize]>,
        walk: &[usize],
        visiting: &mut std::collections::HashSet<usize>,
        raw: bool,
    ) -> (bool, bool) {
        self.cert_rec_calls.set(self.cert_rec_calls.get() + 1);
        {
            let cur = self.touch_cur.get();
            let mut ep = self.touch_epoch.borrow_mut();
            if ep.len() <= idx {
                ep.resize(idx + 1, 0);
            }
            if ep[idx] != cur {
                ep[idx] = cur;
                self.touched_list.borrow_mut().push(idx);
            }
        }
        // The entry under certification is read raw (its
        // stored values are the claim being certified);
        // every other entry is read through eff(), so
        // masking propagates through the walk.
        let (pn, dn) = if raw {
            (self.arena[idx].pn, self.arena[idx].dn)
        } else {
            self.eff(idx)
        };
        if (want_pn && pn != 0) || (!want_pn && dn != 0) {
            return (false, false);
        }
        let node = &self.arena[idx];
        if node.terminal {
            // A repetition leaf (terminal, not a mate leaf,
            // graph node has children) asserts an ancestor
            // claim; check its faithfulness. Genuine
            // terminals are path-independent.
            let is_repetition_leaf =
                !self.graph.mate_leaf[node.gid] && !self.graph.children[node.gid].is_empty();
            if is_repetition_leaf {
                if walk.contains(&node.gid) {
                    self.leaf_rep_walk.set(self.leaf_rep_walk.get() + 1);
                    return (true, true);
                }
                if sig.map_or(false, |s| s.contains(&node.gid)) {
                    self.leaf_rep_sig.set(self.leaf_rep_sig.get() + 1);
                    return (true, false);
                }
                self.leaf_rep_fail.set(self.leaf_rep_fail.get() + 1);
                return (false, true);
            }
            self.leaf_genuine.set(self.leaf_genuine.get() + 1);
            return (true, false);
        }
        if !node.expanded || !self.discovered[node.gid] {
            return (false, false);
        }
        // Cycle 11 trust mode: a trusted (certificate-
        // transferred) entry stops the walk, exactly as a
        // genuine leaf would. Placed after decidedness,
        // terminal and discovery checks: trust never
        // manufactures a claim (T4).
        if !raw && self.trust_valid(idx) {
            self.trust_fires.set(self.trust_fires.get() + 1);
            return (true, true);
        }
        if !visiting.insert(idx) {
            return (false, true);
        }
        let mut child_walk: Vec<usize> = walk.to_vec();
        child_walk.push(node.gid);
        let mut dep = false;
        let ch = &self.arena[idx].children;
        let mut combine = |any: bool, nonempty: bool, s: &Self| -> (bool, bool) {
            let mut d = false;
            if nonempty && ch.is_empty() {
                return (false, d);
            }
            let mut acc = !any;
            for &c in ch {
                let r = s.cert_rec(c, want_pn, sig, &child_walk, visiting, false);
                d |= r.1;
                if any {
                    acc |= r.0;
                    if acc {
                        break;
                    }
                } else {
                    acc &= r.0;
                    if !acc {
                        break;
                    }
                }
            }
            (acc, d)
        };
        let (ok, d2) = match (self.graph.kinds[node.gid], want_pn) {
            (NodeKind::Or, true) => combine(true, false, self),
            (NodeKind::And, true) => combine(false, true, self),
            (NodeKind::Or, false) => combine(false, true, self),
            (NodeKind::And, false) => combine(true, false, self),
        };
        dep |= d2;
        visiting.remove(&idx);
        (ok, dep)
    }

    /// Cycle 11-5: does a recorded ban block linking the
    /// entry keyed (gid, sig_norm) under the entry
    /// currently being linked (`mat_parent`)? A ban
    /// records ancestors the entry's stored derivation
    /// provably uses. The check mirrors the certification
    /// rule: when parent X certifies, a repetition leaf
    /// inside the child's subtree is credited only if its
    /// target lies in sig(X) or on the walk from X, whose
    /// first step is X itself — so the context is
    /// sig(X) ∪ {gid(X)}. The design text prescribes the
    /// new path's gid set, but the causal trace showed
    /// the blamed target always lies on the full search
    /// path (it is in sig(child)), so the path test can
    /// never fire for the observed failure class; the
    /// parent-context test is the one matching
    /// certification semantics. The deviation and its
    /// trace evidence are recorded in the closure report.
    /// V3 records expire when the banned entry's child
    /// links no longer match the ban-time fingerprint.
    fn ban_blocks(&mut self, gid: usize, sig_norm: &[usize]) -> bool {
        if !matches!(
            self.ban_mode,
            BanMode::Permanent | BanMode::Expiring | BanMode::Minimal
        ) {
            return false;
        }
        let key = (gid, sig_norm.to_vec());
        if !self.bans.contains_key(&key) {
            return false;
        }
        if self.ban_mode == BanMode::Expiring {
            let fingerprint = self.bans[&key].fingerprint.clone();
            let cur = self.keyed_by_gid[gid]
                .iter()
                .find(|(s, _)| s.as_slice() == sig_norm)
                .map(|(_, idx)| self.arena[*idx].children.clone());
            if cur.as_deref() != Some(&fingerprint[..]) {
                self.bans.remove(&key);
                self.ban_expired += 1;
                return false;
            }
        }
        let (psig, pgid) = match self.mat_parent {
            Some(p) => (self.entry_sig(p).unwrap_or_default(), self.arena[p].gid),
            None => (Vec::new(), usize::MAX),
        };
        match self.bans.get(&key) {
            Some(rec) => rec
                .targets
                .iter()
                .any(|&t| t != pgid && !psig.contains(&t)),
            None => false,
        }
    }

    /// Cycle 11-5 blame assignment: a diagnostic mirror of
    /// cert_rec. Returns (certified, blame) where blame is
    /// (failing repetition-leaf gid, arena path from the
    /// entry under certification down to the leaf, both
    /// ends inclusive) for the first failure attributable
    /// to an unfaithful repetition leaf; failures of any
    /// other shape (decidedness, undiscovered, cycles)
    /// carry blame = None. Mirrors cert_rec's traversal
    /// and short-circuit rules exactly, so a Some blame
    /// implies the walk certification failed through that
    /// leaf.
    #[allow(clippy::too_many_arguments)]
    fn blame_rec(
        &self,
        idx: usize,
        want_pn: bool,
        sig: Option<&[usize]>,
        walk: &[usize],
        visiting: &mut std::collections::HashSet<usize>,
        raw: bool,
    ) -> (bool, Option<(usize, Vec<usize>)>) {
        let (pn, dn) = if raw {
            (self.arena[idx].pn, self.arena[idx].dn)
        } else {
            self.eff(idx)
        };
        if (want_pn && pn != 0) || (!want_pn && dn != 0) {
            return (false, None);
        }
        let node = &self.arena[idx];
        if node.terminal {
            let is_repetition_leaf =
                !self.graph.mate_leaf[node.gid] && !self.graph.children[node.gid].is_empty();
            if is_repetition_leaf {
                if walk.contains(&node.gid) {
                    return (true, None);
                }
                if sig.map_or(false, |s| s.contains(&node.gid)) {
                    return (true, None);
                }
                return (false, Some((node.gid, vec![idx])));
            }
            return (true, None);
        }
        if !node.expanded || !self.discovered[node.gid] {
            return (false, None);
        }
        if !raw && self.trust_valid(idx) {
            return (true, None);
        }
        if !visiting.insert(idx) {
            return (false, None);
        }
        let mut child_walk: Vec<usize> = walk.to_vec();
        child_walk.push(node.gid);
        let ch = &self.arena[idx].children;
        let (any, nonempty) = match (self.graph.kinds[node.gid], want_pn) {
            (NodeKind::Or, true) => (true, false),
            (NodeKind::And, true) => (false, true),
            (NodeKind::Or, false) => (false, true),
            (NodeKind::And, false) => (true, false),
        };
        let mut result = (true, None);
        if nonempty && ch.is_empty() {
            result = (false, None);
        } else if any {
            // Exists-child: success if any child certifies;
            // on total failure keep the first leaf blame.
            let mut acc = false;
            let mut first_blame: Option<(usize, Vec<usize>)> = None;
            for &c in ch {
                let r = self.blame_rec(c, want_pn, sig, &child_walk, visiting, false);
                if r.0 {
                    acc = true;
                    break;
                }
                if first_blame.is_none() {
                    first_blame = r.1.map(|(t, mut p)| {
                        let mut full = vec![idx];
                        full.append(&mut p);
                        (t, full)
                    });
                }
            }
            result = if acc { (true, None) } else { (false, first_blame) };
        } else {
            // All-children: the first failing child decides.
            let mut acc = true;
            let mut blame: Option<(usize, Vec<usize>)> = None;
            for &c in ch {
                let r = self.blame_rec(c, want_pn, sig, &child_walk, visiting, false);
                if !r.0 {
                    acc = false;
                    blame = r.1.map(|(t, mut p)| {
                        let mut full = vec![idx];
                        full.append(&mut p);
                        (t, full)
                    });
                    break;
                }
            }
            result = if acc { (true, None) } else { (false, blame) };
        }
        visiting.remove(&idx);
        result
    }

    /// Certificate re-validation of decided arena entries
    /// (SccIncrCertified). Two-phase: decisions are computed
    /// against the pre-round mask state with borrowed
    /// signatures, then applied; mask changes mark entries
    /// dirty so dependent ancestors are rechecked next
    /// round, and solve_root validates to a fixpoint before
    /// reading any verdict.
    /// Cycle 9: Req-set DAG certification.
    ///
    /// Soundness claim (for future formalization): entry i
    /// is certified for its claim iff the walk-based
    /// `derivation_certifiable` accepts it. The DAG pass
    /// computes, for every arena entry j in the targets'
    /// derivation cone and each claim direction w, an
    /// antichain Req_w(j) of minimal "required ancestor"
    /// graph-node sets: a repetition leaf for graph node g
    /// contributes {g}; combining at j discharges gid(j)
    /// (j is an ancestor of everything below it); a set S
    /// in Req_w(j) certifies j under a search signature
    /// sigma iff S is a subset of sigma (plus ancestors
    /// discharged on the way up). The least fixpoint over
    /// the arena DAG accepts exactly the entries with a
    /// finite derivation — cyclic requirement loops ground
    /// out as uncertifiable, so a cyclic "proof" is never
    /// accepted. Antichain overflow degrades to
    /// "not certified by DAG" (the walk fallback decides),
    /// never to acceptance.
    ///
    /// Returns (per-target certified flags, max antichain
    /// size seen, overflow count). Targets not certified
    /// here MUST be decided by the walk, unchanged.
    fn dag_certify(
        &self,
        targets: &[usize],
        sig_of: &std::collections::HashMap<usize, &Vec<usize>>,
    ) -> (std::collections::HashMap<usize, bool>, usize, u64) {
        use std::collections::HashMap;
        const CROSS_CAP: usize = 64;
        let cap = if self.dag_cap_override == usize::MAX {
            16
        } else {
            self.dag_cap_override
        };
        // 1. Cone: all arena entries reachable from targets
        // via derivation (children) links.
        let mut cone: Vec<usize> = Vec::new();
        let mut compact: HashMap<usize, usize> = HashMap::new();
        let mut stack: Vec<usize> = targets.to_vec();
        while let Some(v) = stack.pop() {
            if compact.contains_key(&v) {
                continue;
            }
            compact.insert(v, cone.len());
            cone.push(v);
            for &c in &self.arena[v].children {
                stack.push(c);
            }
        }
        let m = cone.len();
        // 2. Per-entry static data.
        let mut gid_of: Vec<u32> = Vec::with_capacity(m);
        let mut kids: Vec<Vec<usize>> = Vec::with_capacity(m);
        let mut base: Vec<[Option<Vec<Vec<u32>>>; 2]> = Vec::with_capacity(m);
        let mut combine_kind: Vec<[u8; 2]> = Vec::with_capacity(m); // 0 any, 1 all, 2 none(base)
        for &v in &cone {
            let node = &self.arena[v];
            let g = node.gid;
            gid_of.push(g as u32);
            kids.push(
                node.children
                    .iter()
                    .map(|c| compact[c])
                    .collect(),
            );
            let (epn, edn) = self.eff(v);
            let mut b: [Option<Vec<Vec<u32>>>; 2] = [None, None];
            let mut ck = [2u8, 2u8];
            for (wi, val_ok) in [(0usize, epn == 0), (1usize, edn == 0)] {
                if !val_ok {
                    b[wi] = Some(Vec::new());
                    continue;
                }
                if node.terminal {
                    // Terminal case precedes the discovered
                    // check, exactly as in cert_rec (Cycle 9
                    // review F3).
                    let is_rep = !self.graph.mate_leaf[g]
                        && !self.graph.children[g].is_empty();
                    b[wi] = Some(if is_rep {
                        vec![vec![g as u32]]
                    } else {
                        vec![Vec::new()]
                    });
                    continue;
                }
                if !self.discovered[g] || !node.expanded {
                    b[wi] = Some(Vec::new());
                    continue;
                }
                ck[wi] = match (self.graph.kinds[g], wi == 0) {
                    (NodeKind::Or, true) | (NodeKind::And, false) => 0,
                    _ => 1,
                };
            }
            base.push(b);
            combine_kind.push(ck);
        }
        // 3. Least fixpoint. Children are materialized after
        // their parents, so descending arena order is
        // nearly bottom-up; iterate to stability regardless.
        let mut req: Vec<[Vec<Vec<u32>>; 2]> =
            vec![[Vec::new(), Vec::new()]; m];
        for ci in 0..m {
            for wi in 0..2 {
                if let Some(b) = &base[ci][wi] {
                    req[ci][wi] = b.clone();
                }
            }
        }
        let minimize = |sets: Vec<Vec<u32>>| -> Vec<Vec<u32>> {
            let mut out: Vec<Vec<u32>> = Vec::new();
            for st in sets {
                if out.iter().any(|o: &Vec<u32>| o.len() <= st.len() && o.iter().all(|x| st.contains(x))) {
                    continue;
                }
                out.retain(|o| !(st.len() < o.len() && st.iter().all(|x| o.contains(x))));
                out.push(st);
            }
            out
        };
        let mut max_antichain = 0usize;
        let mut overflows = 0u64;
        // Worklist fixpoint (Cycle 9): seed with all
        // combining entries in descending arena order
        // (nearly bottom-up), then propagate changes to
        // cone parents only. Soundness invariant: every
        // set in every Req at every moment corresponds to
        // an actual finite derivation of that entry
        // requiring exactly those ancestors (base cases are
        // genuine; combination preserves genuineness;
        // minimization only drops sets). So even a capped,
        // partially converged state is a sound
        // under-approximation — the cap below only costs
        // completeness, which the walk fallback restores.
        let mut cone_parents: Vec<Vec<usize>> = vec![Vec::new(); m];
        for ci in 0..m {
            for &cc in &kids[ci] {
                cone_parents[cc].push(ci);
            }
        }
        let mut queue: std::collections::VecDeque<usize> = std::collections::VecDeque::new();
        let mut inqueue = vec![false; m];
        let mut seed_order: Vec<usize> = (0..m).collect();
        seed_order.sort_by_key(|&ci| std::cmp::Reverse(cone[ci]));
        for &ci in &seed_order {
            if base[ci][0].is_none() || base[ci][1].is_none() {
                queue.push_back(ci);
                inqueue[ci] = true;
            }
        }
        let mut pops = 0usize;
        let pop_cap = if self.dag_pop_cap_override > 0 {
            self.dag_pop_cap_override
        } else {
            30 * m + 100
        };
        while let Some(ci) = queue.pop_front() {
            inqueue[ci] = false;
            pops += 1;
            if pops > pop_cap {
                break;
            }
            let mut entry_changed = false;
            for wi in 0..2 {
                if base[ci][wi].is_some() {
                    continue;
                }
                let kind = combine_kind[ci][wi];
                let ch = &kids[ci];
                let mut out: Vec<Vec<u32>> = Vec::new();
                let mut overflow = false;
                if kind == 0 {
                    for &cc in ch {
                        for st in &req[cc][wi] {
                            out.push(st.clone());
                        }
                    }
                    if out.len() > CROSS_CAP {
                        overflow = true;
                    }
                } else if ch.is_empty() || ch.iter().any(|&cc| req[cc][wi].is_empty()) {
                    out = Vec::new();
                } else {
                    let mut acc: Vec<Vec<u32>> = vec![Vec::new()];
                    for &cc in ch {
                        let mut next: Vec<Vec<u32>> = Vec::new();
                        for a in &acc {
                            for bset in &req[cc][wi] {
                                let mut u: Vec<u32> = a.clone();
                                for &x in bset {
                                    if !u.contains(&x) {
                                        u.push(x);
                                    }
                                }
                                u.sort_unstable();
                                next.push(u);
                            }
                        }
                        acc = minimize(next);
                        if acc.len() > CROSS_CAP {
                            overflow = true;
                            break;
                        }
                    }
                    out = acc;
                }
                if !overflow && !out.is_empty() {
                    let g = gid_of[ci];
                    for st in out.iter_mut() {
                        st.retain(|&x| x != g);
                    }
                    out = minimize(out);
                    if out.len() > cap {
                        overflow = true;
                    }
                }
                if overflow {
                    overflows += 1;
                    out = Vec::new();
                }
                max_antichain = max_antichain.max(out.len());
                if out != req[ci][wi] {
                    req[ci][wi] = out;
                    entry_changed = true;
                }
            }
            if entry_changed {
                for &par in &cone_parents[ci] {
                    if !inqueue[par] {
                        queue.push_back(par);
                        inqueue[par] = true;
                    }
                }
            }
        }
        self.dag_pops_total
            .set(self.dag_pops_total.get() + pops as u64);
        let converged = queue.is_empty() && pops <= pop_cap;
        let mut result: HashMap<usize, bool> = HashMap::new();
        if !converged {
            for &t in targets {
                result.insert(t, false);
            }
            return (result, max_antichain, overflows);
        }
        // 4. Target evaluation: one combining step at the
        // root (read raw), children via their Req sets.
        for &t in targets {
            let node = &self.arena[t];
            let want_pn = node.pn == 0;
            let wi = if want_pn { 0 } else { 1 };
            let mut ok = false;
            if node.expanded && self.discovered[node.gid] && !node.children.is_empty()
                || (node.expanded
                    && self.discovered[node.gid]
                    && matches!(
                        (self.graph.kinds[node.gid], want_pn),
                        (NodeKind::Or, true) | (NodeKind::And, false)
                    ))
            {
                let sig: &[usize] = sig_of.get(&t).map(|v| &v[..]).unwrap_or(&[]);
                let g = node.gid;
                let child_ok = |c: usize| -> bool {
                    let cc = compact[&c];
                    req[cc][wi].iter().any(|st| {
                        st.iter()
                            .all(|&x| (x as usize) == g || sig.contains(&(x as usize)))
                    })
                };
                ok = match (self.graph.kinds[g], want_pn) {
                    (NodeKind::Or, true) | (NodeKind::And, false) => {
                        node.children.iter().any(|&c| child_ok(c))
                    }
                    _ => {
                        !node.children.is_empty()
                            && node.children.iter().all(|&c| child_ok(c))
                    }
                };
            }
            result.insert(t, ok);
        }
        (result, max_antichain, overflows)
    }

    /// Cycle 11: recompute the persisted Req antichains
    /// for all decided entries. Same operator as
    /// dag_certify (base cases, combination, discharge,
    /// minimization, caps), iterated over the arena in
    /// descending order to a fixpoint; any overflow
    /// degrades that entry to "no stored Req". If the
    /// sweep cap is exhausted WITHOUT convergence, the
    /// whole store is cleared (review P1: the previous
    /// code stored the intermediate state despite this
    /// comment; intermediate antichains are genuine
    /// derivations, so storing them would still be
    /// acceptance-safe, but the conservative contract
    /// is kept and the event is counted in
    /// req_store_nonconverged).
    fn refresh_req_store(&mut self) {
        const CAP: usize = 16;
        const CROSS_CAP: usize = 64;
        let n = self.arena.len();
        if self.req_store.len() < n {
            self.req_store.resize_with(n, || None);
        }
        // Base + combine per entry and direction.
        let base_of = |s: &Self, v: usize| -> [Vec<Vec<usize>>; 2] {
            let node = &s.arena[v];
            let g = node.gid;
            let (epn, edn) = s.eff(v);
            let mut out: [Vec<Vec<usize>>; 2] = [Vec::new(), Vec::new()];
            for (wi, val) in [(0usize, epn), (1usize, edn)] {
                if val != 0 {
                    continue;
                }
                if node.terminal {
                    let is_rep = !s.graph.mate_leaf[g]
                        && !s.graph.children[g].is_empty();
                    out[wi] = if is_rep { vec![vec![g]] } else { vec![Vec::new()] };
                }
            }
            out
        };
        let mut req: Vec<[Vec<Vec<usize>>; 2]> = vec![[Vec::new(), Vec::new()]; n];
        let mut is_base: Vec<[bool; 2]> = vec![[false; 2]; n];
        for v in 0..n {
            let node = &self.arena[v];
            let (epn, edn) = self.eff(v);
            for (wi, val) in [(0usize, epn), (1usize, edn)] {
                if val == 0 && (node.terminal || !node.expanded || !self.discovered[node.gid]) {
                    is_base[v][wi] = true;
                }
            }
            req[v] = base_of(self, v);
        }
        let minimize = |sets: Vec<Vec<usize>>| -> Vec<Vec<usize>> {
            let mut out: Vec<Vec<usize>> = Vec::new();
            for st in sets {
                if out.iter().any(|o: &Vec<usize>| {
                    o.len() <= st.len() && o.iter().all(|x| st.contains(x))
                }) {
                    continue;
                }
                out.retain(|o| {
                    !(st.len() < o.len() && st.iter().all(|x| o.contains(x)))
                });
                out.push(st);
            }
            out
        };
        self.req_store_refreshes += 1;
        let sweep_cap = self.req_sweep_cap.unwrap_or(100);
        let mut converged = false;
        for _sweep in 0..sweep_cap {
            let mut changed = false;
            for v in (0..n).rev() {
                let node = self.arena[v].clone();
                let g = node.gid;
                for wi in 0..2 {
                    if is_base[v][wi] {
                        continue;
                    }
                    let val = if wi == 0 { self.eff(v).0 } else { self.eff(v).1 };
                    if val != 0 || !node.expanded || !self.discovered[g] {
                        continue;
                    }
                    let any = matches!(
                        (self.graph.kinds[g], wi == 0),
                        (NodeKind::Or, true) | (NodeKind::And, false)
                    );
                    let mut out: Vec<Vec<usize>> = Vec::new();
                    let mut overflow = false;
                    if any {
                        for &c in &node.children {
                            for st in &req[c][wi] {
                                out.push(st.clone());
                            }
                        }
                        if out.len() > CROSS_CAP {
                            overflow = true;
                        }
                    } else if node.children.is_empty()
                        || node.children.iter().any(|&c| req[c][wi].is_empty())
                    {
                        out = Vec::new();
                    } else {
                        let mut acc: Vec<Vec<usize>> = vec![Vec::new()];
                        for &c in &node.children {
                            let mut next: Vec<Vec<usize>> = Vec::new();
                            for a in &acc {
                                for b in &req[c][wi] {
                                    let mut u: Vec<usize> = a.clone();
                                    for &x in b {
                                        if !u.contains(&x) {
                                            u.push(x);
                                        }
                                    }
                                    u.sort_unstable();
                                    next.push(u);
                                }
                            }
                            acc = next;
                            if acc.len() > CROSS_CAP {
                                overflow = true;
                                break;
                            }
                        }
                        out = acc;
                    }
                    if overflow {
                        out = Vec::new();
                    }
                    // Discharge own gid, minimize, cap.
                    for st in out.iter_mut() {
                        st.retain(|&x| x != g);
                    }
                    let mut out = minimize(out);
                    if out.len() > CAP {
                        out = Vec::new();
                    }
                    if out != req[v][wi] {
                        req[v][wi] = out;
                        changed = true;
                    }
                }
            }
            if !changed {
                converged = true;
                break;
            }
        }
        if !converged {
            self.req_store_nonconverged += 1;
            for slot in self.req_store.iter_mut() {
                *slot = None;
            }
            self.req_certs_stored = 0;
            self.req_sets_stored = 0;
            self.req_store_snap = (self.struct_version, self.invalidations);
            return;
        }
        let mut certs = 0u64;
        let mut sets = 0u64;
        for v in 0..n {
            let (epn, edn) = self.eff(v);
            if epn == 0 || edn == 0 {
                certs += 1;
                sets += (req[v][0].len() + req[v][1].len()) as u64;
                self.req_store[v] = Some(req[v].clone());
            } else {
                self.req_store[v] = None;
            }
        }
        self.req_certs_stored = certs;
        self.req_sets_stored = sets;
        self.req_store_snap = (self.struct_version, self.invalidations);
    }

    fn validate_decided(&mut self) {
        let vt = std::time::Instant::now();
        self.validations += 1;
        // Cone-level differential restriction (C8-H7
        // refined): a certification outcome depends only on
        // stored values and mask states inside the entry's
        // derivation cone. Entries outside the ancestor
        // closure of everything that changed since the last
        // validation (the dirty set) keep their previous
        // outcome — that retention is the validation-result
        // reuse (C8-H8). Preconditions: parent links are
        // append-only and complete (stale links only
        // over-include), every value/structure mutation
        // marks its entry dirty, and verdicts are read only
        // after validation reaches a fixpoint.
        let affected: Option<Vec<bool>> = if self.cert_diff {
            let seeds = std::mem::take(&mut self.dirty);
            for &idx in &seeds {
                if idx < self.in_dirty.len() {
                    self.in_dirty[idx] = false;
                }
            }
            let mut aff = vec![false; self.arena.len()];
            let mut stack: Vec<usize> = Vec::new();
            for &idx in &seeds {
                if idx < aff.len() && !aff[idx] {
                    aff[idx] = true;
                    stack.push(idx);
                }
            }
            while let Some(v) = stack.pop() {
                for &par in &self.arena[v].parents {
                    if !aff[par] {
                        aff[par] = true;
                        stack.push(par);
                    }
                }
            }
            Some(aff)
        } else {
            None
        };
        let dist = if self.cert_no_exact {
            None
        } else {
            self.exact_solves += 1;
            let et = std::time::Instant::now();
            let d = Some(scc_exact_solve(&self.discovered_graph()));
            self.exact_us += et.elapsed().as_micros();
            d
        };
        let trace = std::env::var("RT_TRACE").is_ok();
        self.touch_cur.set(self.touch_cur.get() + 1);
        self.touched_list.borrow_mut().clear();
        let mut decisions: Vec<(usize, bool)> = Vec::new();
        // Cycle 11-5: attributed failures collected inside
        // the borrowed-signature scope, applied after it.
        let mut pending_blame: Vec<(usize, usize, usize, Vec<usize>)> = Vec::new();
        let mut pending_unblamed: Vec<(usize, Option<usize>, Vec<usize>)> = Vec::new();
        {
            let mut sig_of: std::collections::HashMap<usize, &Vec<usize>> =
                std::collections::HashMap::new();
            for ((_, sig), &idx) in &self.shared {
                sig_of.insert(idx, sig);
            }
            let dag_map: std::collections::HashMap<usize, bool> = if self.cert_dag
                && self
                    .arena
                    .iter()
                    .filter(|n| !n.terminal && (n.pn == 0 || n.dn == 0))
                    .count()
                    >= 64
            {
                let mut tg: Vec<usize> = Vec::new();
                for i in 0..self.arena.len() {
                    let node = &self.arena[i];
                    if node.terminal || (node.pn != 0 && node.dn != 0) {
                        continue;
                    }
                    if let Some(aff) = &affected {
                        if !aff[i] {
                            continue;
                        }
                    }
                    if self.cert_hd_gate && !node.history_dependent {
                        continue;
                    }
                    tg.push(i);
                }
                let dt = std::time::Instant::now();
                let (map, mx, ov) = self.dag_certify(&tg, &sig_of);
                self.dag_us += dt.elapsed().as_micros();
                self.dag_max_antichain = self.dag_max_antichain.max(mx);
                self.dag_overflows += ov;
                map
            } else {
                std::collections::HashMap::new()
            };
            for i in 0..self.arena.len() {
                let node = &self.arena[i];
                if node.terminal || (node.pn != 0 && node.dn != 0) {
                    continue;
                }
                if let Some(aff) = &affected {
                    if !aff[i] {
                        self.entries_skipped_diff += 1;
                        continue;
                    }
                }
                if trace {
                    eprintln!(
                        "  validate arena[{i}] gid={} stored=({},{}) invalid={}",
                        node.gid, node.pn, node.dn, node.invalid
                    );
                }
                let g = node.gid;
                if self.cert_hd_gate && !node.history_dependent {
                    // Repetition-free derivation (C8-H5).
                    decisions.push((i, true));
                    continue;
                }
                self.entries_checked += 1;
                let agrees = match &dist {
                    None => true,
                    Some(dist) => {
                        if node.pn == 0 {
                            dist[g].is_some()
                        } else {
                            dist[g].is_none()
                        }
                    }
                };
                let ok = if self.cert_dag && dag_map.get(&i) == Some(&true) {
                    self.dag_certified += 1;
                    agrees
                } else {
                    if self.cert_dag {
                        self.dag_fallback += 1;
                    }
                    agrees
                        && self.derivation_certifiable(i, sig_of.get(&i).map(|v| &v[..]))
                };
                // Cycle 11-5 blame assignment: only when
                // the walk certifier itself fails (an
                // exact-solve disagreement is not a sharing
                // failure and earns no ban).
                if !ok && (self.ban_mode != BanMode::Off || self.blame_trace) {
                    let sig_i = sig_of.get(&i).map(|v| &v[..]);
                    if !self.derivation_certifiable(i, sig_i) {
                        let want_pn = self.arena[i].pn == 0;
                        let mut visiting = std::collections::HashSet::new();
                        let (_b, blame) =
                            self.blame_rec(i, want_pn, sig_i, &[], &mut visiting, true);
                        if let Some((t, apath)) = blame {
                            if apath.len() >= 2
                                && self.incl_links.contains(&(i, apath[1]))
                            {
                                pending_blame.push((
                                    i,
                                    apath[1],
                                    t,
                                    sig_i.map(|s| s.to_vec()).unwrap_or_default(),
                                ));
                            } else {
                                pending_unblamed.push((i, Some(t), apath));
                            }
                        } else {
                            pending_unblamed.push((i, None, Vec::new()));
                        }
                    }
                }
                decisions.push((i, ok));
            }
        }
        for (x, leaf, apath) in pending_unblamed {
            if self.unblamed_failures.len() < 100_000 {
                self.unblamed_failures.push((self.validations, x, leaf, apath));
            }
        }
        // Cycle 11-5: turn attributed failures into bans
        // (or fire the V5 fallback). Bans are consulted
        // only by materialize, so applying them here is
        // safe. Bans only remove sharing opportunities;
        // certification still gates every verdict.
        for (x, e, t, ctx_sig) in pending_blame {
            if self.blame_events.len() < 100_000 {
                self.blame_events.push(BlameEvent {
                    round: self.validations,
                    ancestor: x,
                    child: e,
                    leaf_gid: t,
                });
            }
            // Cycle 11-5: break the blamed link itself.
            // The design assumed the ancestor would be
            // re-materialized and the link dropped by the
            // search; the causal trace showed internal
            // entries are never re-materialized, so without
            // this replacement the identical failure repeats
            // every round and no ban is ever consulted.
            // The fresh replacement is undecided, so the
            // ancestor must be re-derived by search before
            // it can certify again. Bans still only remove
            // sharing opportunities; certification gates
            // every verdict.
            if self.ban_mode != BanMode::Off {
                let positions: Vec<usize> = self.arena[x]
                    .children
                    .iter()
                    .enumerate()
                    .filter(|(_, &c)| c == e)
                    .map(|(i, _)| i)
                    .collect();
                if !positions.is_empty() {
                    let gid_e = self.arena[e].gid;
                    let mut fresh = Vec::new();
                    for _ in &positions {
                        fresh.push(self.fresh_node(gid_e));
                    }
                    for (pos, f) in positions.into_iter().zip(fresh) {
                        self.arena[x].children[pos] = f;
                        self.arena[f].parents.push(x);
                    }
                    self.struct_version += 1;
                    self.mark_dirty(x);
                    self.ban_unlinks += 1;
                }
            }
            match self.ban_mode {
                BanMode::Off => {}
                BanMode::Fallback => {
                    if !self.incl_disabled_fallback {
                        self.incl_disabled_fallback = true;
                        self.fallback_fired += 1;
                    }
                }
                BanMode::Permanent | BanMode::Expiring | BanMode::Minimal => {
                    let gid_e = self.arena[e].gid;
                    let key_sig = self.keyed_by_gid[gid_e]
                        .iter()
                        .find(|(_, idx)| *idx == e)
                        .map(|(s, _)| s.clone());
                    if let Some(key_sig) = key_sig {
                        let fp = self.arena[e].children.clone();
                        let key = (gid_e, key_sig);
                        if self.ban_mode == BanMode::Minimal {
                            // V4: keep only the first blamed
                            // target per entry key.
                            self.bans.entry(key).or_insert_with(|| BanRecord {
                                targets: vec![t],
                                fingerprint: fp,
                                context_sig: ctx_sig,
                            });
                        } else {
                            let rec = self.bans.entry(key).or_insert_with(|| BanRecord {
                                targets: Vec::new(),
                                fingerprint: fp,
                                context_sig: ctx_sig,
                            });
                            if !rec.targets.contains(&t) {
                                rec.targets.push(t);
                                rec.targets.sort_unstable();
                            }
                        }
                    }
                }
            }
        }
        let mut failures = 0u64;
        self.walk_distinct_total
            .set(self.walk_distinct_total.get() + self.touched_list.borrow().len() as u64);
        for (i, ok) in decisions {
            if ok {
                if self.arena[i].invalid {
                    self.arena[i].invalid = false;
                    self.mark_dirty(i);
                }
            } else if !self.arena[i].invalid {
                self.arena[i].invalid = true;
                failures += 1;
                self.mark_dirty(i);
            }
        }
        self.invalidations += failures;
        // Cycle 11: keep the persisted Req store current
        // for Req-inclusion reuse (C/E schemes).
        if self.cert_req_reuse {
            self.refresh_req_store();
        }
        self.validate_us += vt.elapsed().as_micros();
    }

    /// Whether revealing `gid`'s edges can merge SCCs:
    /// some child of `gid` is `gid` itself or reaches `gid`
    /// through already-discovered nodes (Cycle 8, C8-H6).
    fn closes_cycle(&self, gid: usize) -> bool {
        for &c in &self.graph.children[gid] {
            if c == gid {
                return true;
            }
            if !self.discovered[c] {
                continue;
            }
            // DFS from c over discovered nodes.
            let mut seen = vec![false; self.graph.kinds.len()];
            let mut stack = vec![c];
            seen[c] = true;
            while let Some(v) = stack.pop() {
                if v == gid {
                    return true;
                }
                if self.discovered[v] {
                    for &w in &self.graph.children[v] {
                        if !seen[w] {
                            seen[w] = true;
                            stack.push(w);
                        }
                    }
                }
            }
        }
        false
    }

    fn expand(&mut self, idx: usize, path: &[usize]) {
        let gid = self.arena[idx].gid;
        if self.is_incremental() && !self.discovered[gid] {
            self.discovered[gid] = true;
            if self.local_scc && !self.closes_cycle(gid) {
                // No new edge closes a cycle: the SCC
                // partition is unchanged (C8-H6).
                self.refresh_skipped += 1;
            } else {
                self.refresh_full += 1;
                let changed = self.refresh_scc();
                if !changed.is_empty() {
                    self.on_merge(&changed);
                }
            }
        }
        let mut full_path: Vec<usize> = path.to_vec();
        full_path.push(gid);
        let gchildren = self.graph.children[gid].clone();
        let mut kids = Vec::with_capacity(gchildren.len());
        for cg in gchildren {
            if full_path.contains(&cg) {
                // Repetition leaf. Default: disproven and
                // history-dependent. Pessimistic mode prices it
                // as Unknown instead, so no verdict can rest
                // on it.
                let (dn, hd) = if self.mode == GMode::Pessimistic {
                    (G_INF, false)
                } else {
                    (0, true)
                };
                self.arena.push(GNode {
                    gid: cg,
                    pn: G_INF,
                    dn,
                    expanded: true,
                    terminal: true,
                    children: Vec::new(),
                    history_dependent: hd,
                    ver: self.versions.get(cg).copied().unwrap_or(0),
                    invalid: false,
                    parents: Vec::new(),
                });
                let leaf = self.arena.len() - 1;
                if cg < self.gid_index.len() {
                    self.gid_index[cg].push(leaf);
                }
                self.mark_dirty(leaf);
                kids.push(leaf);
            } else {
                // Cycle 11-5: ban checks inside materialize
                // are relative to this parent's certification
                // context.
                let saved_parent = self.mat_parent.replace(idx);
                let kid = self.materialize(cg, &full_path);
                self.mat_parent = saved_parent;
                // Cycle 11-5: remember which links were
                // created by an inclusion hit (blame
                // attribution at certification time).
                if self.last_mat_via_incl {
                    self.incl_links.insert((idx, kid));
                }
                kids.push(kid);
            }
        }
        for &k in &kids {
            self.arena[k].parents.push(idx);
        }
        {
            let node = &mut self.arena[idx];
            node.children = kids;
            node.expanded = true;
            if node.children.is_empty() && !node.terminal {
                // Or with no checking move, or And with no
                // evasion and not mated: the attacker fails
                // here, path-independently.
                node.pn = G_INF;
                node.dn = 0;
                node.terminal = true;
            }
        }
        self.mark_dirty(idx);
    }

    fn aggregate(&mut self, idx: usize) {
        let node = self.arena[idx].clone();
        if !node.expanded || node.terminal {
            return;
        }
        let mut hd = false;
        let (mut pn, mut dn) = match self.graph.kinds[node.gid] {
            NodeKind::Or => {
                let mut pn = G_INF;
                let mut dn = 0u32;
                for &c in &node.children {
                    let (cpn, cdn) = self.eff(c);
                    pn = pn.min(cpn);
                    dn = dn.saturating_add(cdn).min(G_INF);
                    hd |= self.arena[c].history_dependent;
                }
                (pn, dn)
            }
            NodeKind::And => {
                let mut pn = 0u32;
                let mut dn = G_INF;
                for &c in &node.children {
                    let (cpn, cdn) = self.eff(c);
                    pn = pn.saturating_add(cpn).min(G_INF);
                    dn = dn.min(cdn);
                    hd |= self.arena[c].history_dependent;
                }
                (pn, dn)
            }
        };
        if node.children.is_empty() {
            pn = G_INF;
            dn = 0;
        }
        let changed = node.pn != pn || node.dn != dn || node.history_dependent != hd;
        let cur = &mut self.arena[idx];
        cur.pn = pn;
        cur.dn = dn;
        if self.mode != GMode::StaleStopgap {
            cur.history_dependent = hd;
        }
        if changed {
            self.mark_dirty(idx);
        }
    }

    fn search(&mut self, idx: usize, pn_t: u32, dn_t: u32, path: &mut Vec<usize>) {
        let trace = std::env::var("RT_TRACE").is_ok();
        if trace {
            eprintln!(
                "search enter arena[{idx}] gid={} stored=({},{}) eff={:?} path={path:?}",
                self.arena[idx].gid,
                self.arena[idx].pn,
                self.arena[idx].dn,
                self.eff(idx)
            );
        }
        loop {
            self.steps += 1;
            if self.steps % 50_000 == 0 && std::env::var("RT_HEARTBEAT").is_ok() {
                eprintln!(
                    "HB steps={} visits={} arena={} idx={} gid={}",
                    self.steps,
                    self.visits,
                    self.arena.len(),
                    idx,
                    self.arena[idx].gid
                );
            }
            if self.steps > self.step_cap {
                return;
            }
            let node = self.arena[idx].clone();
            let (epn, edn) = self.eff(idx);
            if epn == 0 || edn == 0 {
                return;
            }
            if self.visits >= self.cfg.budget {
                return;
            }
            if !node.expanded {
                self.visits += 1;
                self.expand(idx, path);
                self.aggregate(idx);
                let (apn, adn) = self.eff(idx);
                if apn == 0 || adn == 0 || apn > pn_t || adn > dn_t {
                    return;
                }
                continue;
            }
            if node.children.is_empty() {
                return;
            }
            // Select the most-proving child and compute its
            // thresholds (classic df-pn MID formulas).
            let kind = self.graph.kinds[node.gid];
            let (mut best, pn_c, dn_c) = match kind {
                NodeKind::Or => {
                    let mut best = node.children[0];
                    let mut second_pn = G_INF;
                    for &c in &node.children {
                        let (cpn, _) = self.eff(c);
                        let (bpn, _) = self.eff(best);
                        if cpn < bpn {
                            second_pn = second_pn.min(bpn);
                            best = c;
                        } else {
                            second_pn = second_pn.min(cpn);
                        }
                    }
                    let (_, bdn) = self.eff(best);
                    let pn_c = pn_t.min(second_pn.saturating_add(1).min(G_INF));
                    let dn_c = dn_t.saturating_sub(edn.saturating_sub(bdn)).min(G_INF);
                    (best, pn_c, dn_c)
                }
                NodeKind::And => {
                    let mut best = node.children[0];
                    let mut second_dn = G_INF;
                    for &c in &node.children {
                        let (_, cdn) = self.eff(c);
                        let (_, bdn0) = self.eff(best);
                        if cdn < bdn0 {
                            second_dn = second_dn.min(bdn0);
                            best = c;
                        } else {
                            second_dn = second_dn.min(cdn);
                        }
                    }
                    let dn_c = dn_t.min(second_dn.saturating_add(1).min(G_INF));
                    let (bpn, _) = self.eff(best);
                    let pn_c = pn_t.saturating_sub(epn.saturating_sub(bpn)).min(G_INF);
                    (best, pn_c, dn_c)
                }
            };
            // A shared child whose graph node is already on the
            // path is a repetition for *this* descent: treat the
            // edge as a disproof leaf without touching stored
            // values, by aggregating with an override.
            let best_gid = self.arena[best].gid;
            if best_gid == node.gid || path.contains(&best_gid) {
                if self.mode == GMode::Pessimistic {
                    // Price the repeated child as Unknown
                    // (INF, INF) and recompute without any
                    // history dependence; the search then
                    // simply cannot use this edge on this path.
                    let (mut pn, mut dn) = match kind {
                        NodeKind::Or => (G_INF, 0u32),
                        NodeKind::And => (0u32, G_INF),
                    };
                    for &c in &node.children {
                        let ch = &self.arena[c];
                        let (cp, cd) = if c == best {
                            (G_INF, G_INF)
                        } else {
                            (ch.pn, ch.dn)
                        };
                        match kind {
                            NodeKind::Or => {
                                pn = pn.min(cp);
                                dn = dn.saturating_add(cd).min(G_INF);
                            }
                            NodeKind::And => {
                                pn = pn.saturating_add(cp).min(G_INF);
                                dn = dn.min(cd);
                            }
                        }
                    }
                    let cur = &mut self.arena[idx];
                    cur.pn = pn;
                    cur.dn = dn;
                    self.mark_dirty(idx);
                    return;
                }
                // Record the repetition directly on this node:
                // for Or it can never prove the node; for And it
                // disproves the node along this path.
                match kind {
                    NodeKind::And => {
                        let cur = &mut self.arena[idx];
                        cur.dn = 0;
                        cur.pn = G_INF;
                        cur.history_dependent = true;
                        self.mark_dirty(idx);
                    }
                    NodeKind::Or => {
                        // This child is unusable on this path. If it
                        // is the only child, the node is disproven
                        // along this path.
                        if node.children.len() == 1 {
                            let cur = &mut self.arena[idx];
                            cur.dn = 0;
                            cur.pn = G_INF;
                            cur.history_dependent = true;
                            self.mark_dirty(idx);
                        } else {
                            // Recompute this node's values with the
                            // repeated child priced as a disproof
                            // leaf (INF, 0) for this path, without
                            // touching the shared child's stored
                            // values.
                            let mut pn = G_INF;
                            let mut dn = 0u32;
                            for &c in &node.children {
                                let ch = &self.arena[c];
                                let (cp, cd) = if c == best {
                                    (G_INF, 0)
                                } else {
                                    (ch.pn, ch.dn)
                                };
                                pn = pn.min(cp);
                                dn = dn.saturating_add(cd).min(G_INF);
                            }
                            let cur = &mut self.arena[idx];
                            cur.history_dependent = true;
                            cur.pn = pn;
                            cur.dn = dn;
                            self.mark_dirty(idx);
                        }
                    }
                }
                return;
            }
            let before = (node.pn, node.dn);
            let child_before = (self.arena[best].pn, self.arena[best].dn);
            path.push(node.gid);
            // Cycle 7: a masked child (stale generation or
            // decertified) is re-materialized fresh under the
            // current path and the parent link rewritten,
            // mirroring production transposition-table
            // behavior — the stale entry is ignored and the
            // node re-searched in the current tree context.
            // Without this, the link stays frozen to the
            // entry's creation-context subtree (including its
            // repetition leaves) and no fresh derivation is
            // reachable through it.
            if self.masked(best) {
                let bg = self.arena[best].gid;
                if trace {
                    eprintln!("  rematerialize masked arena[{best}] gid={bg} under path={path:?}");
                }
                let saved_parent = self.mat_parent.replace(idx);
                let fresh = self.materialize(bg, path);
                self.mat_parent = saved_parent;
                if self.last_mat_via_incl {
                    self.incl_links.insert((idx, fresh));
                }
                if fresh != best {
                    self.struct_version += 1;
                    for c in &mut self.arena[idx].children {
                        if *c == best {
                            *c = fresh;
                        }
                    }
                    self.arena[fresh].parents.push(idx);
                    best = fresh;
                }
            }
            self.search(best, pn_c, dn_c, path);
            path.pop();
            self.aggregate(idx);
            let after = &self.arena[idx];
            if after.pn == 0 || after.dn == 0 || after.pn > pn_t || after.dn > dn_t {
                return;
            }
            // No-progress guard: if neither this node nor the
            // selected child changed value, re-selecting the same
            // child cannot help; stop instead of spinning.
            let child_after = (self.arena[best].pn, self.arena[best].dn);
            if (after.pn, after.dn) == before && child_after == child_before {
                return;
            }
        }
    }

    /// Solve the root (graph node 0). Returns the verdict and the
    /// number of expansions used.
    /// Cycle 8 cost-variant switches (SccIncrCertified).
    pub fn set_cert_no_exact(&mut self, on: bool) {
        self.cert_no_exact = on;
    }
    /// Cycle 9: enable Req-set DAG certification.
    pub fn set_cert_dag(&mut self, on: bool) {
        self.cert_dag = on;
    }
    /// Cycle 11: enable signature-inclusion reuse
    /// (sound subset direction, C11_THEORY T1/T2).
    pub fn set_cert_incl_reuse(&mut self, on: bool) {
        self.cert_incl_reuse = on;
    }
    /// Cycle 11: enable the UNSOUND reverse inclusion
    /// (positive control for the counterexample hunt).
    /// Test-only: override the refresh_req_store sweep
    /// cap (the default is 100). Passing 0 forces the
    /// non-convergence path deterministically; used by
    /// the review-P1 regression test.
    pub fn set_req_sweep_cap_override(&mut self, cap: usize) {
        self.req_sweep_cap = Some(cap);
    }

    #[cfg(feature = "research-unsound")]
    pub fn set_cert_incl_reuse_rev(&mut self, on: bool) {
        self.cert_incl_reuse_rev = on;
    }
    /// Cycle 11: restrict inclusion reuse to decided
    /// entries (certificates only, T4).
    pub fn set_cert_incl_decided_only(&mut self, on: bool) {
        self.cert_incl_decided_only = on;
    }
    /// Cycle 11 adversarial test: trust reused entries
    /// as certified (certificate transfer).
    #[cfg(feature = "research-unsound")]
    pub fn set_cert_incl_trust(&mut self, on: bool) {
        self.cert_incl_trust = on;
    }
    /// Cycle 11 adversarial test: honor trust marks
    /// across graph updates (naive arm).
    #[cfg(feature = "research-unsound")]
    pub fn set_cert_incl_trust_naive(&mut self, on: bool) {
        self.cert_incl_trust_naive = on;
    }
    /// Cycle 11 positive control: signature-blind reuse
    /// of decided entries (limiting case).
    #[cfg(feature = "research-unsound")]
    pub fn set_cert_incl_blind(&mut self, on: bool) {
        self.cert_incl_blind = on;
    }
    /// Cycle 11 positive control: gid-only sharing on
    /// every materialize (bogus-value formation arm).
    #[cfg(feature = "research-unsound")]
    pub fn set_cert_incl_blind_always(&mut self, on: bool) {
        self.cert_incl_blind_always = on;
    }
    /// Cycle 11 C/E schemes: Req-inclusion reuse driven
    /// by the persisted Req antichain store.
    /// Cycle 11-5: select the adaptive-sharing variant
    /// (V2 Permanent / V3 Expiring / V4 Minimal /
    /// V5 Fallback). Requires an inclusion arm
    /// (cert_incl_reuse or cert_req_reuse) to have
    /// anything to act on.
    pub fn set_cert_ban_mode(&mut self, mode: BanMode) {
        self.ban_mode = mode;
    }
    /// Cycle 11-5: record blame events without applying
    /// bans (causal-trace observation only).
    pub fn set_cert_blame_trace(&mut self, on: bool) {
        self.blame_trace = on;
    }
    /// Cycle 11-5: number of live ban records.
    pub fn ban_count(&self) -> usize {
        self.bans.len()
    }
    /// Graph node id of an arena entry (trace tooling).
    pub fn entry_gid(&self, idx: usize) -> usize {
        self.arena[idx].gid
    }
    /// Whether an arena entry is terminal (trace tooling).
    pub fn entry_terminal(&self, idx: usize) -> bool {
        self.arena[idx].terminal
    }
    /// Whether an arena entry is currently masked
    /// (trace tooling).
    pub fn entry_masked(&self, idx: usize) -> bool {
        self.masked(idx)
    }
    /// Snapshot of inclusion-created links as
    /// (parent arena idx, child arena idx) (trace tooling).
    pub fn incl_links_snapshot(&self) -> Vec<(usize, usize)> {
        self.incl_links.iter().copied().collect()
    }
    /// Stored sharing-key signature of an arena entry, if
    /// it is present in the shared map (trace tooling).
    pub fn entry_sig(&self, idx: usize) -> Option<Vec<usize>> {
        self.shared
            .iter()
            .find(|(_, &v)| v == idx)
            .map(|((_, sig), _)| sig.clone())
    }
    pub fn set_cert_req_reuse(&mut self, on: bool) {
        self.cert_req_reuse = on;
    }
    /// Cycle 9 review F2: test-only antichain cap override
    /// (usize::MAX = default 16; 0 forces all overflows),
    /// to exercise the overflow path.
    pub fn set_dag_cap_override(&mut self, cap: usize) {
        self.dag_cap_override = cap;
    }
    /// Cycle 9 review F2: test-only worklist pop-cap
    /// override (0 = default), to exercise the
    /// non-convergence fallback path.
    pub fn set_dag_pop_cap_override(&mut self, cap: usize) {
        self.dag_pop_cap_override = cap;
    }
    /// Cycle 8: gate validation on history dependence.
    pub fn set_cert_hd_gate(&mut self, on: bool) {
        self.cert_hd_gate = on;
    }
    /// Cycle 8: differential validation at merges.
    pub fn set_cert_diff(&mut self, on: bool) {
        self.cert_diff = on;
    }
    /// Cycle 8: cycle-gated local SCC refresh.
    pub fn set_local_scc(&mut self, on: bool) {
        self.local_scc = on;
    }

    /// Set the signature length bound (Cycle 8); 0 disables.
    pub fn set_sig_bound(&mut self, bound: usize) {
        self.sig_bound = bound;
    }

    /// Causal table (E12): number of distinct sharing
    /// keys materialized (unique signatures per gid,
    /// summed) = shared map size.
    pub fn shared_len(&self) -> usize {
        self.shared.len()
    }
    /// Causal table (E12): total DAG worklist pops
    /// across all certification rounds (recompute count
    /// for the DAG certifier).
    pub fn dag_pops(&self) -> u64 {
        self.dag_pops_total.get()
    }

    /// Cliff diagnostics (E11): total df-pn loop steps.
    pub fn steps(&self) -> u64 {
        self.steps
    }
    /// Cliff diagnostics (E11): largest parents list in
    /// the arena (per-iteration clone cost driver).
    pub fn max_parents(&self) -> usize {
        self.arena.iter().map(|n| n.parents.len()).max().unwrap_or(0)
    }

    /// Number of arena entries created (memory proxy).
    pub fn arena_len(&self) -> usize {
        self.arena.len()
    }

    /// Debug: explain the certification state of one arena
    /// entry (research diagnostics).
    pub fn debug_certify(&self, idx: usize) -> String {
        let dist = scc_exact_solve(&self.discovered_graph());
        let mut sig_of: std::collections::HashMap<usize, Vec<usize>> =
            std::collections::HashMap::new();
        for ((_, sig), &i) in &self.shared {
            sig_of.insert(i, sig.clone());
        }
        let node = &self.arena[idx];
        let g = node.gid;
        format!(
            "gid={g} pn={} dn={} dist={:?} sig={:?} certifiable={}",
            node.pn,
            node.dn,
            dist[g],
            sig_of.get(&idx),
            self.derivation_certifiable(idx, sig_of.get(&idx).map(|v| &v[..]))
        )
    }

    /// Debug dump of arena entries (research diagnostics).
    pub fn arena_dump(&self) -> String {
        let mut out = String::new();
        for (i, n) in self.arena.iter().enumerate() {
            out.push_str(&format!(
                "arena[{i}] gid={} pn={} dn={} expanded={} terminal={} invalid={} hd={} children={:?}\n",
                n.gid, n.pn, n.dn, n.expanded, n.terminal, n.invalid, n.history_dependent, n.children
            ));
        }
        out
    }

    pub fn solve_root(&mut self) -> (GVerdict, u64) {
        if self.graph.kinds.is_empty() || !graph_shape_ok(self.graph) {
            return (GVerdict::Unknown, 0);
        }
        let mut root = self.materialize(0, &[]);
        let mut path = Vec::new();
        // df-pn is run with full thresholds; the run either
        // solves the root or exhausts the visit budget.
        // Certified mode additionally validates after each
        // run: a verdict derived after the last merge has
        // not been validated yet, and if validation masks
        // the root, the search resumes with the masked
        // entries replaced — otherwise certification would
        // trade false verdicts for permanent Unknowns.
        let mut rounds = 0u32;
        loop {
            if self.masked(root) {
                root = self.materialize(0, &[]);
            }
            self.search(root, G_INF, G_INF, &mut path);
            if self.mode != GMode::SccIncrCertified {
                break;
            }
            let before = self.invalidations;
            self.solve_rounds = (rounds + 1) as u64;
            self.validate_decided();
            let (rpn, rdn) = self.eff(root);
            rounds += 1;
            if (rpn == 0 || rdn == 0)
                || self.invalidations == before
                || self.visits >= self.cfg.budget
                || rounds >= 128
            {
                break;
            }
        }
        let node = &self.arena[root];
        let (root_pn, root_dn) = self.eff(root);
        let verdict = if root_pn == 0 {
            GVerdict::Mate
        } else if root_dn == 0 {
            if node.history_dependent && matches!(self.mode, GMode::Stopgap | GMode::StaleStopgap) {
                GVerdict::Unknown
            } else {
                GVerdict::NoMate
            }
        } else {
            GVerdict::Unknown
        };
        (verdict, self.visits)
    }
}

// ---------------------------------------------------------------------------
// Comparison harness
// ---------------------------------------------------------------------------

/// A verdict mismatch between the model df-pn and the exact
/// reference solution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mismatch {
    /// Model says Mate, reference says NoMate.
    FalseMate,
    /// Model says NoMate, reference says Mate.
    FalseNoMate,
    /// Model says Mate/NoMate with a wrong... (verdicts only;
    /// distances are not compared for df-pn).
    None,
}

/// Compare one graph under one df-pn configuration against the
/// exact reference. `Unknown` from the model is never a mismatch
/// (it is the sound three-valued outcome); only definite verdicts
/// that contradict the reference count.
pub fn compare_graph(graph: &Graph, cfg: DfpnConfig) -> Option<Mismatch> {
    if graph.kinds.is_empty() {
        return None;
    }
    let reference = reference_solve(graph);
    let mut solver = GraphDfpn::new(graph, cfg);
    let (verdict, _) = solver.solve_root();
    match (verdict, reference[0]) {
        (GVerdict::Mate, None) => Some(Mismatch::FalseMate),
        (GVerdict::NoMate, Some(_)) => Some(Mismatch::FalseNoMate),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Counterexample shrinker
// ---------------------------------------------------------------------------

/// Renumber a graph keeping only nodes reachable from the root,
/// in BFS discovery order. Kinds and mate flags follow their node.
pub fn normalize_reachable(graph: &Graph) -> Graph {
    let n = graph.kinds.len();
    if n == 0 {
        return graph.clone();
    }
    let mut order: Vec<usize> = vec![0];
    let mut new_id: HashMap<usize, usize> = HashMap::new();
    new_id.insert(0, 0);
    let mut head = 0;
    while head < order.len() {
        let u = order[head];
        head += 1;
        for &c in &graph.children[u] {
            if let std::collections::hash_map::Entry::Vacant(e) = new_id.entry(c) {
                e.insert(order.len());
                order.push(c);
            }
        }
    }
    let m = order.len();
    let mut kinds = vec![NodeKind::Or; m];
    let mut mate_leaf = vec![false; m];
    let mut children = vec![Vec::new(); m];
    for (new, &old) in order.iter().enumerate() {
        kinds[new] = graph.kinds[old];
        mate_leaf[new] = graph.mate_leaf[old];
        children[new] = graph.children[old].iter().map(|c| new_id[c]).collect();
    }
    Graph {
        kinds,
        children,
        mate_leaf,
    }
}

/// Greedily shrink a graph while `pred` keeps holding: try removing
/// each edge, clearing each mate flag, and removing each non-root
/// node (with renumbering), in rounds, until no single step helps.
/// The result is 1-minimal for these moves, not globally minimal.
pub fn shrink<F: Fn(&Graph) -> bool>(graph: &Graph, pred: F) -> Graph {
    let mut cur = normalize_reachable(graph);
    loop {
        let mut improved = false;
        // Remove one edge.
        'edges: for i in 0..cur.kinds.len() {
            for j in 0..cur.children[i].len() {
                let mut cand = cur.clone();
                cand.children[i].remove(j);
                let cand = normalize_reachable(&cand);
                if cand.kinds.len() <= cur.kinds.len() && pred(&cand) {
                    cur = cand;
                    improved = true;
                    break 'edges;
                }
            }
        }
        if improved {
            continue;
        }
        // Clear one mate flag (only if the node then keeps meaning:
        // a cleared leaf becomes a childless node).
        for i in 0..cur.kinds.len() {
            if cur.mate_leaf[i] {
                let mut cand = cur.clone();
                cand.mate_leaf[i] = false;
                if pred(&cand) {
                    cur = cand;
                    improved = true;
                    break;
                }
            }
        }
        if improved {
            continue;
        }
        // Remove one non-root node entirely.
        for victim in 1..cur.kinds.len() {
            let mut cand = cur.clone();
            for cs in cand.children.iter_mut() {
                cs.retain(|&c| c != victim);
            }
            cand.kinds.remove(victim);
            cand.mate_leaf.remove(victim);
            cand.children.remove(victim);
            for cs in cand.children.iter_mut() {
                for c in cs.iter_mut() {
                    if *c > victim {
                        *c -= 1;
                    }
                }
            }
            let cand = normalize_reachable(&cand);
            if pred(&cand) {
                cur = cand;
                improved = true;
                break;
            }
        }
        if !improved {
            return cur;
        }
    }
}

// ---------------------------------------------------------------------------
// Cycle 1: exhaustive certificate enumeration and mutation testing
// ---------------------------------------------------------------------------

/// Enumerate every assignment `dist: V -> None | Some(0..=max_val)`
/// accepted by [`check_distances`]. Feasible only for small
/// graphs ((max_val + 2)^n assignments).
///
/// Bound argument: in any accepted assignment, a node with
/// value d has a witness chain (Or: follow a min child; And:
/// follow a max child) of d strictly decreasing steps ending
/// at a mate leaf, and strictly decreasing values cannot
/// repeat a node, so d <= n - 1. Enumerating to 2n is
/// therefore generous: if the checker is correct, the unique
/// accepted assignment is the true one.
pub fn accepted_assignments(graph: &Graph, max_val: u32) -> Vec<Vec<Option<u32>>> {
    let n = graph.kinds.len();
    let base = (max_val + 2) as u64;
    let total = base.pow(n as u32);
    let mut out = Vec::new();
    let mut dist = vec![None; n];
    for code in 0..total {
        let mut x = code;
        for cell in dist.iter_mut() {
            let digit = (x % base) as u32;
            *cell = if digit == 0 { None } else { Some(digit - 1) };
            x /= base;
        }
        if check_distances(graph, &dist) {
            out.push(dist.clone());
        }
    }
    out
}

/// All single-node mutations of `dist`: for each node, every
/// replacement value in `None | Some(0..=max_val)` different
/// from the current one.
pub fn single_mutations(dist: &[Option<u32>], max_val: u32) -> Vec<Vec<Option<u32>>> {
    let mut out = Vec::new();
    for v in 0..dist.len() {
        for digit in 0..=(max_val + 1) {
            let val = if digit == 0 { None } else { Some(digit - 1) };
            if val != dist[v] {
                let mut m = dist.to_vec();
                m[v] = val;
                out.push(m);
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Cycle 2: structural GHI counterexample generation
// ---------------------------------------------------------------------------

/// The hand-built GHI counterexample from Cycle 0, as an
/// encoded graph. Node 5 is the shared, polluted node.
pub const GHI_COUNTEREXAMPLE: &str =
    "O>1,2;A>3,4;A>5,6;O>7,8;O>12;O>9;O>10;A>5;A>11;A>3;A!;O>13;A;A!";

/// All single-edge additions: for every ordered pair (u, c)
/// not already an edge, the graph with edge u -> c added.
pub fn add_edge_mutations(graph: &Graph) -> Vec<Graph> {
    let n = graph.kinds.len();
    let mut out = Vec::new();
    for u in 0..n {
        for c in 0..n {
            if !graph.children[u].contains(&c) {
                let mut g = graph.clone();
                g.children[u].push(c);
                out.push(g);
            }
        }
    }
    out
}

/// All single-edge deletions.
pub fn remove_edge_mutations(graph: &Graph) -> Vec<Graph> {
    let mut out = Vec::new();
    for u in 0..graph.kinds.len() {
        for idx in 0..graph.children[u].len() {
            let mut g = graph.clone();
            g.children[u].remove(idx);
            out.push(g);
        }
    }
    out
}

/// Split node `v` into two copies with identical kind, mate
/// flag, and children; parents of `v` are divided between the
/// copies by `second_half`: parents whose index in the parent
/// list is >= the split point point at the new node. The root
/// (node 0) is never re-pointed (it has no parents). Returns
/// None when `v` has fewer than 2 parents.
pub fn duplicate_node(graph: &Graph, v: usize) -> Option<Graph> {
    let n = graph.kinds.len();
    let parents: Vec<usize> = (0..n).filter(|&u| graph.children[u].contains(&v)).collect();
    if parents.len() < 2 {
        return None;
    }
    let mut g = graph.clone();
    g.kinds.push(graph.kinds[v]);
    g.mate_leaf.push(graph.mate_leaf[v]);
    g.children.push(graph.children[v].clone());
    let new_id = n;
    // Re-point the second half of the parents at the copy.
    for &p in &parents[parents.len() / 2..] {
        for c in g.children[p].iter_mut() {
            if *c == v {
                *c = new_id;
            }
        }
    }
    Some(g)
}

/// Biased generator for the pollution topology, v3
/// (Cycle 2; v1 = F8, v2 = F9 in FAILURES.md). Mirrors the
/// anatomy of the known counterexample:
///   0 Or root -> [1, 2]
///   1 And (polluter P) -> [3, 4]
///   2 And (critical M) -> [5, Z]      (requires X and Z)
///   3 Or (A, repetition target) -> [6, 8]
///   4 Or (decoy D) -> [12] or [3] (seed bit 0)
///   5 Or (X, polluted; parents 6 and 2) -> [7]
///   6 And (Q) -> [5]
///   7 And (Y) -> [3]                  (X's route loops via A)
///   8 And (E, A's clean exit) -> [9]
///   9 And mate leaf
///   10 Or (Z) -> [11]
///   11 And mate leaf
///   12 And terminal (non-mate)
/// `pad` inserts Or/And pairs (ids from 13) on the edge
/// from M to Z, lengthening M's clean branch.
pub fn gen_ghi_biased(seed: u64, pad: usize) -> Graph {
    let decoy_cycle = seed % 2 == 1;
    let n = 13 + 2 * pad;
    let mut kinds = vec![NodeKind::Or; n];
    let mut mate_leaf = vec![false; n];
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); n];
    kinds[0] = NodeKind::Or;
    children[0] = vec![1, 2];
    kinds[1] = NodeKind::And;
    children[1] = vec![3, 4];
    kinds[2] = NodeKind::And;
    let z_entry = if pad == 0 { 10 } else { 13 };
    children[2] = vec![5, z_entry];
    kinds[3] = NodeKind::Or;
    children[3] = vec![6, 8];
    kinds[4] = NodeKind::Or;
    children[4] = if decoy_cycle { vec![3] } else { vec![12] };
    kinds[5] = NodeKind::Or;
    children[5] = vec![7];
    kinds[6] = NodeKind::And;
    children[6] = vec![5];
    kinds[7] = NodeKind::And;
    children[7] = vec![3];
    kinds[8] = NodeKind::And;
    children[8] = vec![9];
    kinds[9] = NodeKind::And;
    mate_leaf[9] = true;
    kinds[10] = NodeKind::Or;
    children[10] = vec![11];
    kinds[11] = NodeKind::And;
    mate_leaf[11] = true;
    kinds[12] = NodeKind::And;
    for i in 0..pad {
        let or_node = 13 + 2 * i;
        let and_node = or_node + 1;
        kinds[or_node] = NodeKind::Or;
        kinds[and_node] = NodeKind::And;
        children[or_node] = vec![and_node];
        children[and_node] = vec![if i + 1 == pad { 10 } else { or_node + 2 }];
    }
    Graph {
        kinds,
        children,
        mate_leaf,
    }
}
