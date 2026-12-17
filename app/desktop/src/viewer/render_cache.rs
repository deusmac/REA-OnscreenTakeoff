//! A small most-recently-used cache of whole-page renders, so flipping back to a page seen
//! a moment ago shows it at once instead of rendering it again.

/// What a whole-page render depends on. Scale is kept as a bucket (eighths of a doubling)
/// so float noise in the scale does not miss the cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RenderKey {
    /// Index of the opened plan file and the page within it.
    pub file: usize,
    pub file_page: usize,
    pub scale_bucket: i32,
    /// Clockwise quarter turns, 0 to 3.
    pub quarters: u32,
    /// Deskew in degrees, by bit pattern (0.0 and -0.0 both mean none).
    pub skew_bits: u64,
}

impl RenderKey {
    pub fn new(file: usize, file_page: usize, scale: f32, quarters: u32, skew_deg: f64) -> Self {
        let scale_bucket = if scale.is_finite() && scale > 0.0 {
            (scale.log2() * 8.0).round() as i32
        } else {
            i32::MIN
        };
        let skew = if skew_deg == 0.0 || !skew_deg.is_finite() {
            0.0
        } else {
            skew_deg
        };
        RenderKey {
            file,
            file_page,
            scale_bucket,
            quarters: quarters % 4,
            skew_bits: skew.to_bits(),
        }
    }
}

/// Least recently used eviction over at most `cap` entries; few entries, so a vector.
pub struct Lru<K, V> {
    cap: usize,
    /// Oldest first.
    items: Vec<(K, V)>,
}

impl<K: PartialEq, V> Lru<K, V> {
    pub fn new(cap: usize) -> Self {
        Lru {
            cap: cap.max(1),
            items: Vec::new(),
        }
    }

    /// The entry for `key`, marked as just used.
    pub fn get(&mut self, key: &K) -> Option<&V> {
        let i = self.items.iter().position(|(k, _)| k == key)?;
        let item = self.items.remove(i);
        self.items.push(item);
        self.items.last().map(|(_, v)| v)
    }

    /// Adds or replaces `key`, dropping the least recently used entry when full.
    pub fn insert(&mut self, key: K, value: V) {
        self.items.retain(|(k, _)| k != &key);
        if self.items.len() >= self.cap {
            self.items.remove(0);
        }
        self.items.push((key, value));
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.items.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_bucket_scale_and_fold_turns_and_no_skew() {
        let a = RenderKey::new(0, 3, 1.0, 1, 0.0);
        assert_eq!(a, RenderKey::new(0, 3, 1.0001, 5, -0.0));
        assert_eq!(a, RenderKey::new(0, 3, 1.0, 1, f64::NAN));
        assert_ne!(a, RenderKey::new(0, 3, 2.0, 1, 0.0));
        assert_ne!(a, RenderKey::new(0, 3, 1.0, 2, 0.0));
        assert_ne!(a, RenderKey::new(0, 3, 1.0, 1, 0.5));
        assert_ne!(a, RenderKey::new(1, 3, 1.0, 1, 0.0));
        assert_ne!(a, RenderKey::new(0, 4, 1.0, 1, 0.0));
        // A bad scale still makes a key, which simply never matches a good one.
        assert_ne!(RenderKey::new(0, 3, 0.0, 1, 0.0), a);
    }

    #[test]
    fn lru_evicts_the_least_recently_used() {
        let mut c = Lru::new(3);
        c.insert(1, "a");
        c.insert(2, "b");
        c.insert(3, "c");
        assert_eq!(c.get(&1), Some(&"a")); // 1 is now the newest
        c.insert(4, "d"); // evicts 2
        assert_eq!(c.len(), 3);
        assert_eq!(c.get(&2), None);
        assert_eq!(c.get(&3), Some(&"c"));
        c.insert(3, "C"); // replacing does not grow or evict
        assert_eq!(c.len(), 3);
        assert_eq!(c.get(&3), Some(&"C"));
        assert_eq!(c.get(&1), Some(&"a"));
        assert_eq!(c.get(&4), Some(&"d"));
        assert_eq!(Lru::<u8, u8>::new(0).cap, 1);
    }
}
