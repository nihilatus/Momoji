use super::{InlineDiffKey, InlineDiffPerfStats, InlineDiffRanges};
use crate::sys_util::{duration_us, perf_debug_enabled, perf_us_display, LruCache};
use std::cell::{Cell, RefCell};
use std::time::Instant;

/// Maximum entries retained by [`InlineDiffCache`].
pub(super) const MAX_INLINE_DIFF_CACHE_ENTRIES: usize = 64;

/// Small LRU cache of Tier-2 inline diffs so every frame does not
/// recompute `diff_paragraph_inline` for each visible `Modified`
/// paragraph. Interior mutability (`RefCell`) keeps the render
/// contexts `Copy`; rendering is main-thread only and the compute
/// closure never re-enters the cache.
#[derive(Debug, Default)]
pub struct InlineDiffCache {
    inner: RefCell<LruCache<InlineDiffKey, InlineDiffRanges>>,
    perf_hits_since_miss: Cell<u64>,
}

impl InlineDiffCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.inner.borrow().len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.borrow().is_empty()
    }

    pub fn clear(&self) {
        self.inner.borrow_mut().clear();
    }

    /// Returns the cached ranges for `key`, or computes, stores and
    /// returns them. `compute` runs only on a miss and never while the
    /// cache is borrowed.
    pub fn get_or_compute(
        &self,
        key: InlineDiffKey,
        compute: impl FnOnce() -> InlineDiffRanges,
    ) -> InlineDiffRanges {
        self.get_or_compute_with_stats(key, || (compute(), None))
    }

    /// Same as [`Self::get_or_compute`], accepting optional explicit
    /// [`InlineDiffPerfStats`] from the compute closure for `[perf][diff]`
    /// diagnostics (no `thread_local!` side channel).
    pub fn get_or_compute_with_stats(
        &self,
        key: InlineDiffKey,
        compute: impl FnOnce() -> (InlineDiffRanges, Option<InlineDiffPerfStats>),
    ) -> InlineDiffRanges {
        let perf = perf_debug_enabled();
        if let Some(hit) = self.inner.borrow_mut().get(&key) {
            if perf {
                self.perf_hits_since_miss
                    .set(self.perf_hits_since_miss.get().saturating_add(1));
            }
            return hit.clone();
        }
        let t0 = perf.then(Instant::now);
        let (computed, inline_stats) = compute();
        let dur_us = t0.map(|s| duration_us(s.elapsed())).unwrap_or(0);
        let cache_len = {
            let mut cache = self.inner.borrow_mut();
            while cache.len() >= MAX_INLINE_DIFF_CACHE_ENTRIES {
                if cache.remove_lru().is_none() {
                    break;
                }
            }
            cache.insert(key, computed.clone());
            cache.len()
        };
        if perf {
            let prev_hits = self.perf_hits_since_miss.replace(0);
            let (lb, rb, lc, rc, lr, rr, degraded) = match inline_stats {
                Some(s) => (
                    s.left_bytes,
                    s.right_bytes,
                    s.left_clusters,
                    s.right_clusters,
                    s.left_rem,
                    s.right_rem,
                    s.degraded,
                ),
                None => (key.2 as usize, key.5 as usize, 0, 0, 0, 0, false),
            };
            eprintln!(
                "[perf][diff][inline_miss] dur={} bytes={}/{} clusters={}/{} rem={}/{} degraded={} ranges={}/{} cache_len={} hits_since_last={}",
                perf_us_display(dur_us),
                lb,
                rb,
                lc,
                rc,
                lr,
                rr,
                degraded,
                computed.0.len(),
                computed.1.len(),
                cache_len,
                prev_hits,
            );
        }
        computed
    }
}
