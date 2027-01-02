//! Remembers what neighbouring chunks need from each other, while they are being made.

use crate::world::ChunkPos;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

/// Entries are made once, even if several threads ask at the same time. They are
/// forgotten when every neighbour had them, or when they have not been used for long.
pub struct Cache<T> {
    inner: Mutex<Inner<T>>,
    limit: usize,
    /// How often an entry is needed.
    uses: u32,
}

struct Inner<T> {
    entries: HashMap<ChunkPos, Entry<T>>,
    clock: u64,
    /// The clock when old entries were last forgotten.
    looked: u64,
}

struct Entry<T> {
    used: u64,
    left: u32,
    value: Arc<OnceLock<Arc<T>>>,
}

impl<T> Cache<T> {
    /// Keeps up to `limit` entries, each until it was used `uses` times.
    pub fn new(limit: usize, uses: u32) -> Self {
        let inner = Mutex::new(Inner {
            entries: HashMap::new(),
            clock: 0,
            looked: 0,
        });
        Self { inner, limit, uses }
    }

    fn lock(&self) -> MutexGuard<'_, Inner<T>> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn get(&self, at: ChunkPos, make: impl FnOnce() -> T) -> Arc<T> {
        let value = {
            let mut inner = self.lock();
            inner.clock += 1;
            let now = inner.clock;
            if inner.entries.len() >= self.limit && !inner.entries.contains_key(&at) {
                // A quarter at once, so that this does not happen for every chunk.
                let mut used: Vec<_> = inner.entries.values().map(|e| e.used).collect();
                let (_, middle, _) = used.select_nth_unstable(self.limit / 4);
                let oldest = *middle;
                inner.entries.retain(|_, e| e.used > oldest);
            }
            let entry = inner.entries.entry(at).or_insert_with(|| Entry {
                used: 0,
                left: self.uses,
                value: Arc::default(),
            });
            entry.used = now;
            entry.left -= 1;
            let value = entry.value.clone();
            if entry.left == 0 {
                inner.entries.remove(&at);
            }
            value
        };
        value.get_or_init(|| Arc::new(make())).clone()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.lock().entries.len()
    }

    /// Forgets what was not used since the last time.
    pub fn forget_old(&self) {
        let mut inner = self.lock();
        let before = inner.looked;
        inner.looked = inner.clock;
        inner.entries.retain(|_, e| e.used > before);
        inner.entries.shrink_to_fit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_is_used() {
        let cache = Cache::new(8, 1000);
        for i in 0..100 {
            assert_eq!(*cache.get((i, 0), || i), i);
            assert_eq!(*cache.get((0, 0), || unreachable!()), 0);
        }
        assert!(cache.lock().entries.len() <= 8);
        cache.forget_old();
        assert_eq!(*cache.get((0, 0), || unreachable!()), 0);
        cache.forget_old();
        assert_eq!(cache.lock().entries.len(), 1);
    }

    #[test]
    fn forgets_what_is_used_up() {
        let cache = Cache::new(8, 3);
        for i in 0..9 {
            assert_eq!(*cache.get((0, 0), || i), i / 3 * 3);
        }
        assert!(cache.lock().entries.is_empty());
    }
}
