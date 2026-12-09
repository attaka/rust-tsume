//! Unified budget, memory-limit, deadline, and cancellation control
//! shared across search, proof building, proof verification, and
//! post-processing (Phase A-4).

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// Why an operation stopped before finishing normally.
///
/// Note: `MemoryBudget` is currently scaffolding for Phase F-2; actual
/// arena/RSS enforcement is not yet wired into `DfpnSolver`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    NodeBudget,
    MemoryBudget,
    Deadline,
    Cancelled,
}

/// Shared cooperative execution control.
///
/// Tracks node consumption against an optional budget, optional RSS/data
/// memory cap, wall-clock deadline, and external `AtomicBool` stop flag.
/// Once stopped, subsequent checks return the sticky `StopReason` so
/// callers never confuse an aborted computation with a mathematical
/// negative verdict (`NoMate` or invalid proof).
pub struct Control<'a> {
    stop: Option<&'a AtomicBool>,
    secondary_stop: Option<&'a AtomicBool>,
    deadline: Option<Instant>,
    node_budget: Option<u64>,
    shared_nodes: Option<(&'a std::sync::atomic::AtomicU64, u64)>,
    memory_budget_bytes: Option<usize>,
    nodes_used: u64,
    stopped: Option<StopReason>,
}

impl<'a> Control<'a> {
    pub fn new(
        stop: Option<&'a AtomicBool>,
        deadline: Option<Instant>,
        node_budget: Option<u64>,
    ) -> Control<'a> {
        Control {
            stop,
            secondary_stop: None,
            deadline,
            node_budget,
            shared_nodes: None,
            memory_budget_bytes: None,
            nodes_used: 0,
            stopped: None,
        }
    }

    pub fn unlimited() -> Control<'static> {
        Control {
            stop: None,
            secondary_stop: None,
            deadline: None,
            node_budget: None,
            shared_nodes: None,
            memory_budget_bytes: None,
            nodes_used: 0,
            stopped: None,
        }
    }

    pub fn with_memory_budget(mut self, bytes: usize) -> Self {
        self.memory_budget_bytes = Some(bytes);
        self
    }

    /// Charge one work step and check budgets, cancellation flag, and
    /// deadline.
    pub fn step(&mut self) -> Result<(), StopReason> {
        if let Some(reason) = self.stopped {
            return Err(reason);
        }
        self.nodes_used += 1;
        if let Some((shared_used, shared_limit)) = self.shared_nodes {
            let prev = shared_used.fetch_add(1, Ordering::Relaxed);
            if prev >= shared_limit {
                self.stopped = Some(StopReason::NodeBudget);
                return Err(StopReason::NodeBudget);
            }
        }
        if let Some(limit) = self.node_budget {
            if self.nodes_used > limit {
                self.stopped = Some(StopReason::NodeBudget);
                return Err(StopReason::NodeBudget);
            }
        }
        if self.nodes_used == 1 || self.nodes_used.is_multiple_of(64) {
            if let Some(s) = self.stop {
                if s.load(Ordering::Relaxed) {
                    self.stopped = Some(StopReason::Cancelled);
                    return Err(StopReason::Cancelled);
                }
            }
            if let Some(s) = self.secondary_stop {
                if s.load(Ordering::Relaxed) {
                    self.stopped = Some(StopReason::Cancelled);
                    return Err(StopReason::Cancelled);
                }
            }
        }
        if self.nodes_used == 1 || self.nodes_used.is_multiple_of(256) {
            if let Some(d) = self.deadline {
                if Instant::now() >= d {
                    self.stopped = Some(StopReason::Deadline);
                    return Err(StopReason::Deadline);
                }
            }
        }
        Ok(())
    }

    /// Immediately check stop flag, deadline, and budget without charging
    /// a step.
    pub fn check_now(&mut self) -> Result<(), StopReason> {
        if let Some(reason) = self.stopped {
            return Err(reason);
        }
        if let Some(s) = self.stop {
            if s.load(Ordering::Relaxed) {
                self.stopped = Some(StopReason::Cancelled);
                return Err(StopReason::Cancelled);
            }
        }
        if let Some(s) = self.secondary_stop {
            if s.load(Ordering::Relaxed) {
                self.stopped = Some(StopReason::Cancelled);
                return Err(StopReason::Cancelled);
            }
        }
        if let Some(d) = self.deadline {
            if Instant::now() >= d {
                self.stopped = Some(StopReason::Deadline);
                return Err(StopReason::Deadline);
            }
        }
        if let Some((shared_used, shared_limit)) = self.shared_nodes {
            if shared_used.load(Ordering::Relaxed) >= shared_limit {
                self.stopped = Some(StopReason::NodeBudget);
                return Err(StopReason::NodeBudget);
            }
        }
        if let Some(limit) = self.node_budget {
            if self.nodes_used > limit || limit == 0 {
                self.stopped = Some(StopReason::NodeBudget);
                return Err(StopReason::NodeBudget);
            }
        }
        Ok(())
    }

    /// Check an externally measured byte count against `memory_budget_bytes`.
    pub fn check_memory(&mut self, used_bytes: usize) -> Result<(), StopReason> {
        if let Some(reason) = self.stopped {
            return Err(reason);
        }
        if let Some(limit) = self.memory_budget_bytes {
            if used_bytes > limit {
                self.stopped = Some(StopReason::MemoryBudget);
                return Err(StopReason::MemoryBudget);
            }
        }
        Ok(())
    }

    pub fn nodes_used(&self) -> u64 {
        self.nodes_used
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    pub fn stop_flag(&self) -> Option<&'a AtomicBool> {
        self.stop
    }

    /// Charge `n` externally counted nodes/visits against this control's budget.
    pub fn charge_nodes(&mut self, n: u64) {
        self.nodes_used = self.nodes_used.saturating_add(n);
        if self.stopped.is_none() {
            if let Some(limit) = self.node_budget {
                if self.nodes_used > limit {
                    self.stopped = Some(StopReason::NodeBudget);
                }
            }
        }
    }

    pub fn remaining_budget(&self) -> Option<u64> {
        self.node_budget
            .map(|limit| limit.saturating_sub(self.nodes_used))
    }

    pub fn stop_reason(&self) -> Option<StopReason> {
        self.stopped
    }

    pub fn is_aborted_externally(&self) -> bool {
        matches!(
            self.stopped,
            Some(StopReason::Cancelled | StopReason::Deadline)
        )
    }

    /// Derive a child control capped at `min(remaining_budget, cap)`,
    /// sharing the same stop flag, deadline, and memory budget.
    pub fn sub_budget(&self, cap: u64) -> Control<'a> {
        let sub_limit = match self.remaining_budget() {
            Some(rem) => Some(rem.min(cap)),
            None => Some(cap),
        };
        Control {
            stop: self.stop,
            secondary_stop: self.secondary_stop,
            deadline: self.deadline,
            node_budget: sub_limit,
            shared_nodes: self.shared_nodes,
            memory_budget_bytes: self.memory_budget_bytes,
            nodes_used: 0,
            stopped: self.stopped,
        }
    }

    /// Derive a worker control sharing the parent's stop flag, deadline,
    /// remaining budget (atomically enforced via `shared_used` across all
    /// workers and proof extraction), and memory budget, plus an additional
    /// cooperative `secondary_stop` flag (e.g., sibling cancellation in
    /// parallel search).
    pub(crate) fn sub_parallel<'b>(
        &'b self,
        secondary_stop: &'b AtomicBool,
        shared_used: &'b std::sync::atomic::AtomicU64,
    ) -> Control<'b> {
        let rem = self.remaining_budget();
        Control {
            stop: self.stop,
            secondary_stop: Some(secondary_stop),
            deadline: self.deadline,
            node_budget: rem,
            shared_nodes: rem.map(|limit| (shared_used, limit)),
            memory_budget_bytes: self.memory_budget_bytes,
            nodes_used: 0,
            stopped: self.stopped,
        }
    }

    /// Derive a child control sharing the parent's external `stop`, `deadline`,
    /// remaining budget (via `shared_used`), and memory budget WITHOUT any
    /// sibling `secondary_stop` flag (used by the winning worker to extract its
    /// `ProofDag` after signalling sibling cancellation).
    pub(crate) fn sub_without_secondary<'b>(
        &'b self,
        shared_used: &'b std::sync::atomic::AtomicU64,
    ) -> Control<'b> {
        let rem = self.remaining_budget();
        Control {
            stop: self.stop,
            secondary_stop: None,
            deadline: self.deadline,
            node_budget: rem,
            shared_nodes: rem.map(|limit| (shared_used, limit)),
            memory_budget_bytes: self.memory_budget_bytes,
            nodes_used: 0,
            stopped: self.stopped,
        }
    }

    /// Charge a finished parallel worker's consumption back to `self`.
    /// Unlike [`Self::absorb_child`], a worker `Cancelled` stop caused solely
    /// by the sibling `secondary_stop` flag does not poison `self` when
    /// `self`'s own external `stop` flag is still unset.
    pub(crate) fn absorb_parallel_worker(
        &mut self,
        child_nodes: u64,
        child_stop: Option<StopReason>,
    ) {
        self.nodes_used = self.nodes_used.saturating_add(child_nodes);
        match child_stop {
            Some(
                r @ (StopReason::Deadline | StopReason::MemoryBudget | StopReason::NodeBudget),
            ) => {
                self.stopped = Some(r);
            }
            Some(StopReason::Cancelled) if self.stop.is_some_and(|s| s.load(Ordering::Relaxed)) => {
                self.stopped = Some(StopReason::Cancelled);
            }
            _ => {}
        }
        if self.stopped.is_none() {
            if let Some(limit) = self.node_budget {
                if self.nodes_used > limit {
                    self.stopped = Some(StopReason::NodeBudget);
                }
            }
        }
    }

    /// Charge a finished child control's actual consumption back to
    /// `self` and propagate external/memory stops (not a child's local
    /// `NodeBudget` cap unless `self`'s own budget is now exceeded).
    pub fn absorb_child(&mut self, child: &Control) {
        self.nodes_used = self.nodes_used.saturating_add(child.nodes_used);
        if let Some(r @ (StopReason::Cancelled | StopReason::Deadline | StopReason::MemoryBudget)) =
            child.stopped
        {
            self.stopped = Some(r);
        }
        if self.stopped.is_none() {
            if let Some(limit) = self.node_budget {
                if self.nodes_used > limit {
                    self.stopped = Some(StopReason::NodeBudget);
                }
            }
        }
    }
}
