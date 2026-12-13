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
    /// True iff a `step()` rejection of an over-budget probe contributed the
    /// one increment that tripped the cap. That increment did not execute
    /// work, so `executed_nodes()` excludes it.
    ///
    /// This identification is *not* invalidated by later real consumption
    /// (`charge_nodes` / `absorb_child`) or by `absorb_child` overwriting
    /// `stopped` with an external/memory stop (`Cancelled`, `Deadline`,
    /// `MemoryBudget`): the probe stays non-executed in `nodes_used`, while
    /// genuinely executed nodes are added on top of it. Clearing or ignoring
    /// the flag there would bill the rejected increment back and over-count.
    /// At most one probe can be recorded per `Control`, because a rejected
    /// probe stops `step()` and the raw counter never decreases.
    rejected_step_probe: bool,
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
            rejected_step_probe: false,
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
            rejected_step_probe: false,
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
                // This increment is the rejected probe: it tripped the
                // cap before any work was done for it.
                self.rejected_step_probe = true;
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

    /// Executed nodes, excluding the single rejected over-budget probe
    /// recorded by `step()`.
    ///
    /// The exclusion is a property of the raw counter, independent of the
    /// current `stopped` reason: the probe increment is present in
    /// `nodes_used` forever — even if `absorb_child` later overwrites
    /// `stopped` with `Cancelled`, `Deadline`, or `MemoryBudget` — while
    /// real consumption added later through `charge_nodes` / `absorb_child`
    /// is returned in full. Dropping a real node would under-count the
    /// parent; billing the probe would over-count it.
    pub fn executed_nodes(&self) -> u64 {
        if self.rejected_step_probe {
            self.nodes_used.saturating_sub(1)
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
    ///
    /// A pending rejected-step-probe exclusion is preserved: these nodes were
    /// really executed and are billed in full on top of the probe, while the
    /// rejected `step()` increment remains excluded by `executed_nodes()`.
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
            // The child starts fresh: its own consumption/refusal is
            // tracked on the child and never inherited from the parent.
            rejected_step_probe: false,
        }
    }

    /// Derive a child control capped at `min(remaining_budget, cap)`,
    /// sharing the same stop flag and memory budget, whose deadline is
    /// the tighter of this control's deadline and `deadline`.
    ///
    /// This keeps a sub-phase's own wall-clock cap effective when the
    /// enclosing shared control has a looser deadline (e.g. the root
    /// proof-DAG rebuild's `max_ms` under `solve_controlled`).
    pub fn sub_budget_with_deadline(&self, cap: u64, deadline: Option<Instant>) -> Control<'a> {
        let mut child = self.sub_budget(cap);
        child.deadline = match (self.deadline, deadline) {
            (Some(parent), Some(own)) => Some(parent.min(own)),
            (parent, own) => parent.or(own),
        };
        child
    }

    /// Charge a finished child control's actual consumption back to
    /// `self` and propagate external/memory stops (not a child's local
    /// `NodeBudget` cap unless `self`'s own budget is now exceeded).
    pub fn absorb_child(&mut self, child: &Control) {
        let child_executed = child.executed_nodes();
        // The parent's own rejected probe (if any) is unrelated to the
        // child: it stays excluded even if `child.stopped` overwrites
        // `self.stopped`, while the child's executed nodes are billed in
        // full.
        self.nodes_used = self.nodes_used.saturating_add(child_executed);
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn sub_budget_with_deadline_takes_tighter_deadline() {
        let base = Instant::now();
        let far = base + Duration::from_secs(600);
        let near = base + Duration::from_secs(10);

        // Parent looser: the sub-phase deadline wins.
        let parent = Control::new(None, Some(far), Some(100));
        let child = parent.sub_budget_with_deadline(50, Some(near));
        assert_eq!(child.deadline(), Some(near));
        assert_eq!(child.remaining_budget(), Some(50));

        // Parent tighter: the parent deadline wins.
        let parent = Control::new(None, Some(near), Some(100));
        let child = parent.sub_budget_with_deadline(50, Some(far));
        assert_eq!(child.deadline(), Some(near));

        // Missing deadlines fall back to the present one.
        let parent = Control::new(None, Some(far), Some(100));
        assert_eq!(
            parent.sub_budget_with_deadline(50, None).deadline(),
            Some(far)
        );
        let parent = Control::new(None, None, Some(100));
        assert_eq!(
            parent.sub_budget_with_deadline(50, Some(near)).deadline(),
            Some(near)
        );
        assert_eq!(
            Control::unlimited()
                .sub_budget_with_deadline(50, None)
                .deadline(),
            None
        );
    }

    #[test]
    fn sub_budget_with_deadline_still_shares_stop_and_memory() {
        let stop = AtomicBool::new(false);
        let parent = Control::new(Some(&stop), None, Some(10)).with_memory_budget(1_000);
        let mut child = parent.sub_budget_with_deadline(5, None);
        assert_eq!(child.remaining_budget(), Some(5));
        assert!(child.stop_flag().is_some());
        assert!(child.check_memory(2_000).is_err());
    }
}
