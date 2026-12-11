//! Port of the pure part of `src/lib/lookup-cache.ts`.
//!
//! The key a finished track lookup is memoised under. The entries themselves
//! live on disk and wait for the fixture that pins their expiry and eviction;
//! only the key is here, which is what the golden covers.

use std::sync::LazyLock;

use regex::Regex;
use unicode_normalization::UnicodeNormalization;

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
