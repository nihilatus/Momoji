use std::collections::HashMap;
use std::hash::Hash;

#[derive(Debug)]
struct LruEntry<K, V> {
    key: K,
    value: V,
    prev: Option<usize>,
    next: Option<usize>,
}

/// An O(1) LRU whose indices remain stable until their entries are removed.
/// The head is the most recently used entry and the tail is the eviction candidate.
#[derive(Debug)]
pub(crate) struct LruCache<K, V> {
    entries: Vec<Option<LruEntry<K, V>>>,
    indices: HashMap<K, usize>,
    free: Vec<usize>,
    head: Option<usize>,
    tail: Option<usize>,
}

impl<K, V> Default for LruCache<K, V> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            indices: HashMap::new(),
            free: Vec::new(),
            head: None,
            tail: None,
        }
    }
}

impl<K: Copy + Eq + Hash, V> LruCache<K, V> {
    pub(crate) fn with_capacity(capacity: usize) -> Self {
        Self {
            entries: Vec::with_capacity(capacity.min(1024)),
            indices: HashMap::with_capacity(capacity.min(1024)),
            free: Vec::new(),
            head: None,
            tail: None,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.indices.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    pub(crate) fn contains_key(&self, key: &K) -> bool {
        self.indices.contains_key(key)
    }

    pub(crate) fn get(&mut self, key: &K) -> Option<&V> {
        let index = self.indices.get(key).copied()?;
        self.touch(index);
        self.entries[index].as_ref().map(|entry| &entry.value)
    }

    pub(crate) fn insert(&mut self, key: K, value: V) -> Option<V> {
        if let Some(index) = self.indices.get(&key).copied() {
            let old_value = {
                let entry = self.entries[index]
                    .as_mut()
                    .expect("LRU index must reference a live entry");
                std::mem::replace(&mut entry.value, value)
            };
            self.touch(index);
            return Some(old_value);
        }

        let index = if let Some(index) = self.free.pop() {
            index
        } else {
            let index = self.entries.len();
            self.entries.push(None);
            index
        };
        self.entries[index] = Some(LruEntry {
            key,
            value,
            prev: None,
            next: None,
        });
        let previous = self.indices.insert(key, index);
        debug_assert!(previous.is_none());
        self.link_front(index);
        None
    }

    pub(crate) fn remove(&mut self, key: &K) -> Option<(K, V)> {
        let index = self.indices.remove(key)?;
        self.unlink(index);
        let entry = self.entries[index]
            .take()
            .expect("LRU index must reference a live entry");
        self.free.push(index);
        Some((entry.key, entry.value))
    }

    pub(crate) fn remove_lru(&mut self) -> Option<(K, V)> {
        let key = self.entries[self.tail?]
            .as_ref()
            .expect("LRU tail must reference a live entry")
            .key;
        self.remove(&key)
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.indices.clear();
        self.free.clear();
        self.head = None;
        self.tail = None;
    }

    pub(crate) fn peek(&self, key: &K) -> Option<&V> {
        let index = self.indices.get(key).copied()?;
        self.entries[index].as_ref().map(|entry| &entry.value)
    }

    /// Iterates live keys in slot order (not recency order).
    #[cfg(test)]
    pub(crate) fn keys(&self) -> impl Iterator<Item = &K> {
        self.entries
            .iter()
            .filter_map(|entry| entry.as_ref().map(|entry| &entry.key))
    }

    /// Combined allocated capacity of the entry/index storage.
    #[cfg(test)]
    pub(crate) fn total_capacity(&self) -> usize {
        self.entries.capacity() + self.indices.capacity()
    }

    fn touch(&mut self, index: usize) {
        if self.head == Some(index) {
            return;
        }
        self.unlink(index);
        self.link_front(index);
    }

    fn unlink(&mut self, index: usize) {
        let (prev, next) = {
            let entry = self.entries[index]
                .as_mut()
                .expect("LRU index must reference a live entry");
            let links = (entry.prev, entry.next);
            entry.prev = None;
            entry.next = None;
            links
        };
        if let Some(prev) = prev {
            self.entries[prev]
                .as_mut()
                .expect("LRU link must reference a live entry")
                .next = next;
        } else {
            self.head = next;
        }
        if let Some(next) = next {
            self.entries[next]
                .as_mut()
                .expect("LRU link must reference a live entry")
                .prev = prev;
        } else {
            self.tail = prev;
        }
    }

    fn link_front(&mut self, index: usize) {
        let old_head = self.head;
        {
            let entry = self.entries[index]
                .as_mut()
                .expect("LRU index must reference a live entry");
            entry.prev = None;
            entry.next = old_head;
        }
        if let Some(old_head) = old_head {
            self.entries[old_head]
                .as_mut()
                .expect("LRU link must reference a live entry")
                .prev = Some(index);
        } else {
            self.tail = Some(index);
        }
        self.head = Some(index);
    }
}
