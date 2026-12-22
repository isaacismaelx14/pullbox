//! Port of the pure part of `src/lib/lookup-cache.ts`.
//!
//! A small on-disk memo of finished track lookups. The same album gets tagged
//! a track at a time, and without this every one of those is another round
//! trip to a service that rations them.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use unicode_normalization::UnicodeNormalization;

use crate::paths::{download_root, write_atomically};

/// The same classes the TypeScript uses. Rust's regex crate carries the
/// Unicode tables for them, so this is the identical set rather than an
/// approximation — unlike `track_name`, whose source hard-codes a code point
/// range and is mirrored as written.
///
/// The width of `Diacritic` is load-bearing, and the Japanese cases in the
/// golden are what hold it: NFD splits a voiced kana into a base plus U+3099,
/// which is a diacritic but sits outside U+0300..036F, so narrowing this to
/// that range leaves the mark to become a space and keys パンダ as ハ ンタ.
static DIACRITIC: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\p{Diacritic}").expect("DIACRITIC is a valid pattern"));
static NOT_ALPHANUMERIC: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[^\p{Letter}\p{Number}]+").expect("NOT_ALPHANUMERIC is a valid pattern")
});

/// Accents, case and punctuation vary between what a tag says and what a user
/// types, and none of it changes which recording is meant.
///
/// The order is the TypeScript's: decompose, drop the marks, then lowercase.
/// No case in the golden distinguishes it from lowercasing first, and probing
/// the hard candidates — Turkish İ, a final sigma, the sharp S, the Latin
/// digraphs — found none that does either, because a case mapping that emits a
/// combining mark emits one this then strips anyway. It is kept as written
/// because it mirrors the source, not because a case defends it.
fn normalise(value: Option<&str>) -> Option<String> {
    let decomposed: String = value?.nfd().collect();
    let stripped = DIACRITIC.replace_all(&decomposed, "");
    let flattened = NOT_ALPHANUMERIC
        .replace_all(&stripped.to_lowercase(), " ")
        .trim()
        .to_string();
    (!flattened.is_empty()).then_some(flattened)
}

/// None when there is no track name, because then there is nothing to look up.
/// A missing artist still leaves the separator, so a key is never ambiguous
/// about which side is absent.
pub fn cache_key(track: Option<&str>, artist: Option<&str>) -> Option<String> {
    let track = normalise(track)?;
    Some(format!("{}|{track}", normalise(artist).unwrap_or_default()))
}

/// Release metadata barely moves, so a month-old answer is still a good one.
const TTL_MS: i64 = 30 * 24 * 60 * 60 * 1_000;

/// Plenty for a large library's distinct lookups, and still tiny on disk.
const MAX: usize = 500;

/// One candidate recording, as the lookup returned it.
///
/// The TypeScript validates the id and the title and stores the row exactly as
/// it arrived, so the remaining fields are kept verbatim rather than named.
/// Naming all seven of `Suggestion` would reject a sparse row and drop a field
/// nobody declared, which would quietly change what the cache can hold.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct Suggestion {
    pub id: String,
    pub title: String,
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Entry {
    pub at: i64,
    pub suggestions: Vec<Suggestion>,
}

fn file_in(root: &Path) -> PathBuf {
    root.join("lookup-cache.json")
}

/// The file's own key order is the eviction order, so this has to be a map
/// that keeps it. `serde_json`'s own object is sorted, which would silently
/// evict by alphabet instead.
type Entries = IndexMap<String, Entry>;

/// Reads what is on disk, skipping whatever cannot be trusted.
///
/// Each row is judged on its own, as the TypeScript's filter does: one
/// unreadable entry costs a repeated lookup, while refusing the whole file
/// would cost every lookup in the library.
fn load(root: &Path) -> Entries {
    let mut entries = Entries::new();
    let Ok(raw) = std::fs::read_to_string(file_in(root)) else {
        return entries;
    };
    // Read through an ordered map, NOT through `Value`: serde_json's own
    // object is sorted, so parsing that way would hand this loop the keys in
    // alphabetical order and quietly make the eviction below alphabetical too.
    let Ok(parsed) = serde_json::from_str::<IndexMap<String, Value>>(&raw) else {
        return entries;
    };

    for (key, row) in parsed {
        // An entry with no numeric timestamp cannot be aged, so it cannot be
        // trusted to expire and is not kept.
        let Some(at) = row.get("at").and_then(Value::as_i64) else {
            continue;
        };
        let Some(list) = row.get("suggestions").and_then(Value::as_array) else {
            continue;
        };
        let suggestions: Vec<Suggestion> = list
            .iter()
            .filter_map(|item| serde_json::from_value(item.clone()).ok())
            .collect();
        if !suggestions.is_empty() {
            entries.insert(key, Entry { at, suggestions });
        }
    }
    entries
}

fn persist(root: &Path, entries: &Entries) -> std::io::Result<()> {
    let body = serde_json::to_string(entries).expect("the entries serialise");
    write_atomically(&file_in(root), &body)
}

/// The memoised answer, or None when there is none worth having.
///
/// The TypeScript drops an expired entry from its in-memory map here. Nothing
/// is cached between calls on this side, so there is no map to drop it from;
/// the next write rewrites the file without it either way.
pub fn read_cached_in(root: &Path, key: &str, now: i64) -> Option<Vec<Suggestion>> {
    let entry = load(root).shift_remove(key)?;
    (now - entry.at <= TTL_MS).then_some(entry.suggestions)
}

/// Records an answer, evicting the least recently written when full.
pub fn write_cached_in(
    root: &Path,
    key: &str,
    suggestions: Vec<Suggestion>,
    now: i64,
) -> std::io::Result<()> {
    let mut entries = load(root);

    // Removed before being re-inserted so the key moves to the end, which is
    // what makes the eviction below drop the least recently written.
    // `shift_remove` keeps the order of everything else; `swap_remove` would
    // pull the last entry into the hole and scramble exactly what matters.
    entries.shift_remove(key);
    entries.insert(
        key.to_string(),
        Entry {
            at: now,
            suggestions,
        },
    );
    while entries.len() > MAX {
        entries.shift_remove_index(0);
    }

    persist(root, &entries)
}

pub fn read_cached(key: &str, now: i64) -> Option<Vec<Suggestion>> {
    read_cached_in(&download_root(), key, now)
}

pub fn write_cached(key: &str, suggestions: Vec<Suggestion>, now: i64) -> std::io::Result<()> {
    write_cached_in(&download_root(), key, suggestions, now)
}
