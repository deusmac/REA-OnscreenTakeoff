//! Back and Forward history for jumps between places in the plan set, such as following a
//! hot link (OST-08-036: "the link stays at its original place and a Back button returns").
//! Generic over the place type so the UI decides what a place holds (page, zoom, pan).

/// Most places kept on each side; older ones drop off the bottom.
pub const DEFAULT_DEPTH: usize = 20;

/// Two bounded stacks: places to go Back to and places to go Forward to.
#[derive(Debug, Clone, PartialEq)]
pub struct NavHistory<T> {
    back: Vec<T>,
    forward: Vec<T>,
    depth: usize,
}

impl<T> Default for NavHistory<T> {
    fn default() -> Self {
        Self::new(DEFAULT_DEPTH)
    }
}

impl<T> NavHistory<T> {
    /// Empty history keeping at most `depth` places per side (at least one).
    pub fn new(depth: usize) -> Self {
        NavHistory {
            back: Vec::new(),
            forward: Vec::new(),
            depth: depth.max(1),
        }
    }

    fn push_bounded(stack: &mut Vec<T>, place: T, depth: usize) {
        stack.push(place);
        if stack.len() > depth {
            stack.remove(0);
        }
    }

    /// Records `from`, the place being left by a jump. A new jump clears Forward, as in a
    /// web browser.
    pub fn jumped_from(&mut self, from: T) {
        Self::push_bounded(&mut self.back, from, self.depth);
        self.forward.clear();
    }

    /// Goes Back: returns the place to show and keeps `current` for Forward. `None` (and
    /// `current` dropped) when there is nowhere to go back to.
    pub fn back(&mut self, current: T) -> Option<T> {
        let to = self.back.pop()?;
        Self::push_bounded(&mut self.forward, current, self.depth);
        Some(to)
    }

    /// Goes Forward: the mirror of [`NavHistory::back`].
    pub fn forward(&mut self, current: T) -> Option<T> {
        let to = self.forward.pop()?;
        Self::push_bounded(&mut self.back, current, self.depth);
        Some(to)
    }

    pub fn can_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    /// Forgets everything, for example when another project opens.
    pub fn clear(&mut self) {
        self.back.clear();
        self.forward.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// OST-08-036: Back returns to where a jump started, Forward redoes it.
    #[test]
    fn back_and_forward() {
        let mut h = NavHistory::default();
        assert!(!h.can_back());
        assert_eq!(h.back(1), None);
        // At 1, jump to 2, then to 3.
        h.jumped_from(1);
        h.jumped_from(2);
        assert_eq!(h.back(3), Some(2));
        assert_eq!(h.back(2), Some(1));
        assert_eq!(h.back(1), None);
        assert!(h.can_forward());
        assert_eq!(h.forward(1), Some(2));
        assert_eq!(h.forward(2), Some(3));
        assert_eq!(h.forward(3), None);
        assert_eq!(h.back(3), Some(2));
    }

    /// A new jump after going Back clears Forward.
    #[test]
    fn jump_clears_forward() {
        let mut h = NavHistory::default();
        h.jumped_from(1);
        assert_eq!(h.back(2), Some(1));
        assert!(h.can_forward());
        h.jumped_from(1);
        assert!(!h.can_forward());
        assert_eq!(h.back(5), Some(1));
    }

    /// The stacks are bounded; the oldest places drop off.
    #[test]
    fn depth_is_bounded() {
        let mut h = NavHistory::new(3);
        for p in 0..10 {
            h.jumped_from(p);
        }
        assert_eq!(h.back(10), Some(9));
        assert_eq!(h.back(9), Some(8));
        assert_eq!(h.back(8), Some(7));
        assert_eq!(h.back(7), None);
        // Depth zero is treated as one.
        let mut z = NavHistory::new(0);
        z.jumped_from('a');
        z.jumped_from('b');
        assert_eq!(z.back('c'), Some('b'));
        assert_eq!(z.back('b'), None);
        z.clear();
        assert!(!z.can_back() && !z.can_forward());
    }
}
