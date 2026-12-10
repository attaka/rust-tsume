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
    deadline: Option<Instant>,
    node_budget: Option<u64>,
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
            deadline,
            node_budget,
            memory_budget_bytes: None,
            nodes_used: 0,
            stopped: None,
        }
    }

    pub fn unlimited() -> Control<'static> {
        Control {
            stop: None,
            deadline: None,
            node_budget: None,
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
        if let Some(d) = self.deadline {
            if Instant::now() >= d {
                self.stopped = Some(StopReason::Deadline);
                return Err(StopReason::Deadline);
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

    /// Executed nodes, excluding a rejected over-budget probe when
    /// `step` stopped with `NodeBudget` after incrementing. Charging
    /// this to a parent keeps the parent's accounting from exceeding
    /// its budget by the rejected probe.
    pub fn executed_nodes(&self) -> u64 {
        if self.stopped == Some(StopReason::NodeBudget)
            && self
                .node_budget
                .is_some_and(|limit| self.nodes_used > limit)
        {
            self.nodes_used - 1
        } else {
            self.nodes_used
        }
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
            deadline: self.deadline,
            node_budget: sub_limit,
            memory_budget_bytes: self.memory_budget_bytes,
            nodes_used: 0,
            stopped: self.stopped,
        }
    }

    /// Charge a finished child control's actual consumption back to
    /// `self` and propagate external/memory stops (not a child's local
    /// `NodeBudget` cap unless `self`'s own budget is now exceeded).
    pub fn absorb_child(&mut self, child: &Control) {
        self.nodes_used = self.nodes_used.saturating_add(child.executed_nodes());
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
