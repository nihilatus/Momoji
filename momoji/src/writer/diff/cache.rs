use super::{InlineDiffKey, InlineDiffPerfStats, InlineDiffRanges};
use crate::sys_util::{duration_us, perf_debug_enabled, perf_us_display, LruCache};
use std::time::Instant;

/// Maximum entries retained by [`InlineDiffCache`].
pub(super) const MAX_INLINE_DIFF_CACHE_ENTRIES: usize = 64;

/// Small LRU cache of Tier-2 inline diffs so every frame does not
/// recompute `diff_paragraph_inline` for each visible `Modified`
/// paragraph. Callers borrow it mutably during pre-render frame prep
/// before invoking the read-only `ui/` layer.
#[derive(Debug, Default)]
pub struct InlineDiffCache {
    inner: LruCache<InlineDiffKey, InlineDiffRanges>,
    perf_hits_since_miss: u64,
}

impl InlineDiffCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.inner.len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    pub fn clear(&mut self) {
        self.inner.clear();
    }

    /// Returns the cached ranges for `key`, or computes, stores and
    /// returns them. `compute` runs only on a miss.
    pub fn get_or_compute(
        &mut self,
        key: InlineDiffKey,
        compute: impl FnOnce() -> InlineDiffRanges,
    ) -> InlineDiffRanges {
        self.get_or_compute_with_stats(key, || (compute(), None))
    }

    /// Same as [`Self::get_or_compute`], accepting optional explicit
    /// [`InlineDiffPerfStats`] from the compute closure for `[perf][diff]`
    /// diagnostics (no `thread_local!` side channel).
    pub fn get_or_compute_with_stats(
        &mut self,
        key: InlineDiffKey,
        compute: impl FnOnce() -> (InlineDiffRanges, Option<InlineDiffPerfStats>),
    ) -> InlineDiffRanges {
        let perf = perf_debug_enabled();
        if let Some(hit) = self.inner.get(&key) {
            if perf {
                self.perf_hits_since_miss = self.perf_hits_since_miss.saturating_add(1);
            }
            return hit.clone();
        }
        let t0 = perf.then(Instant::now);
        let (computed, inline_stats) = compute();
        let dur_us = t0.map(|s| duration_us(s.elapsed())).unwrap_or(0);
        while self.inner.len() >= MAX_INLINE_DIFF_CACHE_ENTRIES {
            if self.inner.remove_lru().is_none() {
                break;
            }
        }
        self.inner.insert(key, computed.clone());
        let cache_len = self.inner.len();
        if perf {
            let prev_hits = std::mem::take(&mut self.perf_hits_since_miss);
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
