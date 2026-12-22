//! Port of `src/lib/version-pairs.ts`: what is already known about which
//! uploads are two versions of one recording.
//!
//! Learning a pair costs a search and a probe, several seconds of waiting, and
//! the relation itself never changes — a YouTube id is permanent, and so is
//! the master a clip belongs to.
//!
//! The memory is symmetric: finding that A's counterpart is B also establishes
//! that B's is A, which is exactly the flip the user makes right after asking.

use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::paths::{download_root, write_atomically};
use crate::youtube_versions::VersionKind;

/// A found pair is permanent, so only misses expire: a label can publish an
/// art track months after the clip, and a search that failed then should not
/// keep failing for ever.
const MISS_TTL_MS: i64 = 14 * 24 * 60 * 60 * 1_000;
const MAX: usize = 500;

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    pub kind: VersionKind,
    pub video_id: String,
    pub url: String,
    pub title: String,
    pub duration: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct Pairing {
    /// What the video itself is.
    pub kind: VersionKind,
    /// The other version, or None when a search found none.
    pub counterpart: Option<Version>,
    pub at: i64,
}

fn file_in(root: &Path) -> PathBuf {
    root.join("version-pairs.json")
}

/// Ordered so a tie in `at` is broken the way the TypeScript breaks it, by the
/// file's own order, which its stable sort preserves.
type Store = IndexMap<String, Pairing>;

/// Missing or corrupt means nothing is known yet, which is a valid state.
///
/// One difference worth naming: the TypeScript keeps a row whenever `kind` is
/// merely present and then casts it unchecked, so a row saying `kind: 5`
/// survives there and is handed back as a pairing. Here it fails to decode and
/// is skipped. The fixture does not pin that case, because pinning it would
/// enshrine the unchecked cast as the intended behaviour.
fn load(root: &Path) -> Store {
    let mut store = Store::new();
    let Ok(raw) = std::fs::read_to_string(file_in(root)) else {
        return store;
    };
    // Ordered for the same reason as in `lookup_cache`, though here it only
    // decides how a tie in `at` is broken: through `Value` the keys would
    // arrive sorted and a tie would break alphabetically instead of by file
    // order, which is what the TypeScript's stable sort preserves.
    let Ok(parsed) = serde_json::from_str::<IndexMap<String, Value>>(&raw) else {
        return store;
    };
    for (id, row) in parsed {
        if let Ok(pairing) = serde_json::from_value::<Pairing>(row) {
            store.insert(id, pairing);
        }
    }
    store
}

/// Oldest first, so trimming drops what was learned longest ago.
///
/// By timestamp, unlike its sibling `lookup_cache`, which evicts by the file's
/// key order and never reads `at` for anything but expiry. Two policies in two
/// neighbouring modules, and each fixture seeds the keys against the clock so
/// the two cannot be mistaken for one another.
fn save(root: &Path, store: Store) -> std::io::Result<()> {
    let mut entries: Vec<(String, Pairing)> = store.into_iter().collect();
    entries.sort_by_key(|(_, pairing)| pairing.at);
    let surplus = entries.len().saturating_sub(MAX);
    entries.drain(..surplus);

    let trimmed: Store = entries.into_iter().collect();
    let body = serde_json::to_string(&trimmed).expect("the pairings serialise");

    // Failing to persist costs a repeated search later, which is not worth
    // failing the request over, so the caller is free to ignore this.
    write_atomically(&file_in(root), &body)
}

pub fn recall_in(root: &Path, video_id: &str, now: i64) -> Option<Pairing> {
    let known = load(root).shift_remove(video_id)?;
    if known.counterpart.is_none() && now - known.at > MISS_TTL_MS {
        return None;
    }
    Some(known)
}

/// Records what was learned, in both directions when there is a pair.
///
/// `self_version` describes the video that was asked about, so the reverse
/// entry can be written without probing it a second time.
pub fn remember_in(
    root: &Path,
    self_version: &Version,
    counterpart: Option<&Version>,
    now: i64,
) -> std::io::Result<()> {
    let mut store = load(root);

    store.insert(
        self_version.video_id.clone(),
        Pairing {
            kind: self_version.kind,
            counterpart: counterpart.cloned(),
            at: now,
        },
    );
    if let Some(other) = counterpart {
        store.insert(
            other.video_id.clone(),
            Pairing {
                kind: other.kind,
                counterpart: Some(self_version.clone()),
                at: now,
            },
        );
    }

    save(root, store)
}

pub fn recall(video_id: &str, now: i64) -> Option<Pairing> {
    recall_in(&download_root(), video_id, now)
}

pub fn remember(
    self_version: &Version,
    counterpart: Option<&Version>,
    now: i64,
) -> std::io::Result<()> {
    remember_in(&download_root(), self_version, counterpart, now)
}
