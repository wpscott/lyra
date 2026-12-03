//! In-memory LRU of resolved lyrics.
//!
//! The disk cache avoids the network across runs; this one avoids it within a
//! run, which is what matters when a track is paused, seeked, re-selected or
//! played twice in a session. A thousand entries hold the last thousand songs,
//! which is far more than a listening session touches.
//!
//! The list is a doubly linked list threaded through a `Vec` rather than
//! `Rc<RefCell<…>>`, so promotion and eviction are both O(1) and nothing here
//! needs `unsafe`.

use std::collections::HashMap;

use crate::cache;
use crate::TrackKey;

/// Entries kept before the least recently used is dropped.
pub const DEFAULT_CAPACITY: usize = 1000;

/// One cached lookup.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub lyrics: lyra_parse::Lyrics,
    /// Where the lyrics came from, for logs and the UI.
    pub source: crate::Source,
    pub detail: String,
    /// What to refuse if these turn out to be the wrong song.
    pub origin: cache::Origin,
}

impl Entry {
    /// What an unused slot holds.
    fn blank() -> Self {
        Entry {
            lyrics: lyra_parse::Lyrics::default(),
            source: crate::Source::Cache,
            detail: String::new(),
            origin: cache::Origin::default(),
        }
    }
}

#[derive(Debug)]
struct Slot {
    key: TrackKey,
    hash: u64,
    entry: Entry,
    /// More recently used neighbour.
    newer: Option<usize>,
    /// Less recently used neighbour.
    older: Option<usize>,
}

/// A capacity-bounded least-recently-used map of track to lyrics.
#[derive(Debug, Default)]
pub struct MemoryCache {
    slots: Vec<Slot>,
    free: Vec<usize>,
    /// Track hash to slot. The key is compared on lookup, so a hash collision
    /// costs a miss rather than serving the wrong song.
    index: HashMap<u64, usize>,
    /// Most recently used.
    newest: Option<usize>,
    /// Least recently used, and therefore the next eviction.
    oldest: Option<usize>,
    capacity: usize,
    hits: u64,
    misses: u64,
    evictions: u64,
}

impl MemoryCache {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            ..Self::default()
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn len(&self) -> usize {
        self.index.len()
    }

    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    /// Hits, misses and evictions since construction.
    pub fn stats(&self) -> (u64, u64, u64) {
        (self.hits, self.misses, self.evictions)
    }

    /// Look a track up, marking it as most recently used.
    pub fn get(&mut self, key: &TrackKey) -> Option<&Entry> {
        let hash = cache::hash(key);
        let Some(&slot) = self.index.get(&hash) else {
            self.misses += 1;
            return None;
        };
        // A different song can share the hash; that is a miss, not a wrong lyric.
        if self.slots[slot].key != *key {
            self.misses += 1;
            return None;
        }
        self.hits += 1;
        self.promote(slot);
        Some(&self.slots[slot].entry)
    }

    /// Remember a lookup, replacing any earlier one for the same track.
    pub fn put(&mut self, key: &TrackKey, entry: Entry) {
        if self.capacity == 0 {
            return;
        }
        let hash = cache::hash(key);
        if let Some(&slot) = self.index.get(&hash) {
            if self.slots[slot].key == *key {
                self.slots[slot].entry = entry;
                self.promote(slot);
                return;
            }
        }

        let slot = match self.free.pop() {
            Some(slot) => {
                self.slots[slot].key = key.clone();
                self.slots[slot].hash = hash;
                self.slots[slot].entry = entry;
                self.slots[slot].newer = None;
                self.slots[slot].older = None;
                slot
            }
            None => {
                self.slots.push(Slot {
                    key: key.clone(),
                    hash,
                    entry,
                    newer: None,
                    older: None,
                });
                self.slots.len() - 1
            }
        };
        self.index.insert(hash, slot);
        self.push_newest(slot);

        while self.index.len() > self.capacity {
            if !self.evict_oldest() {
                break;
            }
        }
    }

    /// Forget one track, for a match the user says is wrong.
    pub fn remove(&mut self, key: &TrackKey) {
        let hash = cache::hash(key);
        let Some(&slot) = self.index.get(&hash) else {
            return;
        };
        if self.slots[slot].key != *key {
            return;
        }
        self.unlink(slot);
        self.index.remove(&hash);
        self.slots[slot].key = TrackKey::default();
        self.slots[slot].entry = Entry::blank();
        self.free.push(slot);
    }

    /// Drop everything, for a settings change or a test.
    pub fn clear(&mut self) {
        self.slots.clear();
        self.free.clear();
        self.index.clear();
        self.newest = None;
        self.oldest = None;
    }

    fn promote(&mut self, slot: usize) {
        if self.newest == Some(slot) {
            return;
        }
        self.unlink(slot);
        self.push_newest(slot);
    }

    /// Append at the newest end of the list.
    fn push_newest(&mut self, slot: usize) {
        self.slots[slot].newer = None;
        self.slots[slot].older = self.newest;
        if let Some(newest) = self.newest {
            self.slots[newest].newer = Some(slot);
        }
        self.newest = Some(slot);
        if self.oldest.is_none() {
            self.oldest = Some(slot);
        }
    }

    /// Remove from the list without touching the index.
    fn unlink(&mut self, slot: usize) {
        let newer = self.slots[slot].newer;
        let older = self.slots[slot].older;
        match older {
            Some(older) => self.slots[older].newer = newer,
            None => self.oldest = newer,
        }
        match newer {
            Some(newer) => self.slots[newer].older = older,
            None => self.newest = older,
        }
        self.slots[slot].newer = None;
        self.slots[slot].older = None;
    }

    fn evict_oldest(&mut self) -> bool {
        let Some(slot) = self.oldest else {
            return false;
        };
        self.unlink(slot);
        self.index.remove(&self.slots[slot].hash);
        // Keep the slot for reuse rather than shrinking the arena.
        self.slots[slot].key = TrackKey::default();
        self.slots[slot].entry = Entry::blank();
        self.free.push(slot);
        self.evictions += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(title: &str) -> TrackKey {
        TrackKey {
            title: title.to_string(),
            artist: "art".to_string(),
            album: String::new(),
            duration_ms: Some(200_000),
        }
    }

    fn entry(title: &str) -> Entry {
        Entry {
            source: crate::Source::Netease,
            detail: title.to_string(),
            ..Entry::blank()
        }
    }

    #[test]
    fn a_hit_returns_what_was_stored() {
        let mut cache = MemoryCache::new(4);
        cache.put(&key("a"), entry("a"));
        assert_eq!(cache.get(&key("a")).map(|e| e.detail.as_str()), Some("a"));
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn a_miss_counts_and_returns_nothing() {
        let mut cache = MemoryCache::new(4);
        assert!(cache.get(&key("missing")).is_none());
        let (hits, misses, _) = cache.stats();
        assert_eq!((hits, misses), (0, 1));
    }

    #[test]
    fn the_capacity_bound_holds() {
        let mut cache = MemoryCache::new(3);
        for title in ["a", "b", "c", "d", "e"] {
            cache.put(&key(title), entry(title));
        }
        assert_eq!(cache.len(), 3);
        let (_, _, evictions) = cache.stats();
        assert_eq!(evictions, 2);
    }

    #[test]
    fn the_least_recently_used_goes_first() {
        let mut cache = MemoryCache::new(2);
        cache.put(&key("a"), entry("a"));
        cache.put(&key("b"), entry("b"));
        cache.put(&key("c"), entry("c"));
        assert!(cache.get(&key("a")).is_none(), "a was the oldest");
        assert!(cache.get(&key("b")).is_some());
        assert!(cache.get(&key("c")).is_some());
    }

    #[test]
    fn reading_a_track_protects_it_from_eviction() {
        let mut cache = MemoryCache::new(2);
        cache.put(&key("a"), entry("a"));
        cache.put(&key("b"), entry("b"));
        // Touch a, so b becomes the least recently used.
        assert!(cache.get(&key("a")).is_some());
        cache.put(&key("c"), entry("c"));
        assert!(cache.get(&key("a")).is_some(), "a survived by being read");
        assert!(cache.get(&key("b")).is_none(), "b was dropped instead");
    }

    #[test]
    fn storing_the_same_track_twice_updates_in_place() {
        let mut cache = MemoryCache::new(4);
        cache.put(&key("a"), entry("first"));
        cache.put(&key("a"), entry("second"));
        assert_eq!(cache.len(), 1);
        assert_eq!(
            cache.get(&key("a")).map(|e| e.detail.as_str()),
            Some("second")
        );
    }

    #[test]
    fn a_zero_capacity_cache_stores_nothing() {
        let mut cache = MemoryCache::new(0);
        cache.put(&key("a"), entry("a"));
        assert!(cache.is_empty());
        assert!(cache.get(&key("a")).is_none());
    }

    #[test]
    fn clearing_forgets_everything() {
        let mut cache = MemoryCache::new(4);
        cache.put(&key("a"), entry("a"));
        cache.clear();
        assert!(cache.is_empty());
        assert!(cache.get(&key("a")).is_none());
    }

    #[test]
    fn a_cycle_of_evictions_keeps_the_arena_bounded() {
        // Slots are reused, so a long run must not grow the arena past capacity.
        let mut cache = MemoryCache::new(2);
        for index in 0..100 {
            cache.put(&key(&format!("t{index}")), entry("x"));
        }
        assert_eq!(cache.len(), 2);
        assert!(
            cache.slots.len() <= 4,
            "arena grew to {}",
            cache.slots.len()
        );
    }

    #[test]
    fn the_default_holds_a_thousand_songs() {
        assert_eq!(DEFAULT_CAPACITY, 1000);
    }
}
