//! Undo for the Bid window: the estimate is part of the undo snapshot, and each committed
//! Bid window edit (a field left, a drag released, a button pressed) is one undo step.

use rea_bid::Estimate;

use super::Doc;

impl Doc {
    /// Replaces the estimate as one undo step (nothing happens when it is unchanged).
    pub fn set_estimate(&mut self, est: Option<Estimate>) {
        if self.estimate == est {
            return;
        }
        self.checkpoint();
        self.estimate = est;
    }

    /// Records a Bid window edit already copied into `self.estimate` while it was typed or
    /// dragged: undo brings back `before`, the estimate as it was ahead of the edit.
    pub fn record_estimate_edit(&mut self, before: Option<Estimate>) {
        if self.estimate == before {
            return;
        }
        let after = std::mem::replace(&mut self.estimate, before);
        self.checkpoint();
        self.estimate = after;
    }

    /// True once after an undo or redo changed the estimate, so the Bid window shows it.
    pub fn take_estimate_restored(&mut self) -> bool {
        std::mem::take(&mut self.estimate_restored)
    }
}
