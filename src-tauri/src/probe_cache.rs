//! A short-lived memory of what yt-dlp said about a link.
//!
//! Reading a YouTube link costs a network round trip of roughly three
//! seconds, and the page asks about the same link more than once: the options
//! panel probes it, then the version lookup wants the same facts. Without this
//! the second question pays full price for an answer given moments earlier.
//!
//! Two shapes differ from the TypeScript, and both are arguments rather than
//! translations. The clock and the probe arrive as arguments, where the
//! TypeScript reaches for `Date.now` and imports `probe` from `jobs`: a
//! module-level cache keyed to one clock cannot be tested without faking the
//! process's clock, and the import would make this module wait for `jobs`.
//! And the cache is a value the caller owns rather than a module-level Map,
//! because the one static instance belongs beside `probe` — which is to say
//! in `jobs`, when `jobs` is ported.

use std::future::Future;
use std::sync::Mutex;

use indexmap::IndexMap;

use crate::validate::Source;

const TTL_MS: i64 = 5 * 60_000;
const MAX: usize = 40;

struct Entry<V> {
    at: i64,
    value: V,
}

pub struct ProbeCache<V> {
    entries: Mutex<IndexMap<String, Entry<V>>>,
}

impl<V> ProbeCache<V> {
    pub fn new() -> Self {
        Self {
            entries: Mutex::new(IndexMap::new()),
        }
    }
}

impl<V> Default for ProbeCache<V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<V: Clone> ProbeCache<V> {
    fn locked(&self) -> std::sync::MutexGuard<'_, IndexMap<String, Entry<V>>> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn fresh(&self, key: &str, now: i64) -> Option<V> {
        let entries = self.locked();
        let hit = entries.get(key)?;
        (now - hit.at < TTL_MS).then(|| hit.value.clone())
    }

    fn store(&self, key: String, value: V, now: &dyn Fn() -> i64) {
        let mut entries = self.locked();

        // `insert` leaves a key the map already holds where it is, which is
        // what a JS Map's `set` does: an entry refreshed a moment ago is still
        // the first one evicted when the cache fills.
        entries.insert(key, Entry { at: now(), value });

        // Read again, because the TypeScript reads again: the stamp and the
        // sweep's cutoff are two calls to `Date.now`. Nothing can tell the
        // difference — it is a millisecond of cutoff — and leaving it as one
        // call would be a question nobody can answer later.
        let cutoff = now() - TTL_MS;
        entries.retain(|_, entry| entry.at >= cutoff);

        // `shift_remove_index` keeps the order of the rest, and the front is
        // the oldest.
        while entries.len() > MAX {
            entries.shift_remove_index(0);
        }
    }

    pub async fn cached_probe<P, F, E>(
        &self,
        url: &str,
        source: Option<Source>,
        now: &dyn Fn() -> i64,
        probe: P,
    ) -> Result<V, E>
    where
        P: FnOnce(&str, Option<Source>) -> F,
        F: Future<Output = Result<V, E>>,
    {
        let key = format!("{} {url}", source.map_or("-", Source::as_str));
        if let Some(hit) = self.fresh(&key, now()) {
            return Ok(hit);
        }

        // No lock is held across this await, and nothing is written before it:
        // a probe that fails leaves nothing behind, and two callers asking at
        // once both pay. Neither is an oversight; both are what the page gets
        // today.
        let value = probe(url, source).await?;
        self.store(key, value.clone(), now);
        Ok(value)
    }
}
