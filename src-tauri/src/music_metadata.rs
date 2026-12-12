//! One lookup, three places it can come from: the memo on disk, then Deezer,
//! then MusicBrainz.
//!
//! The order is about cost. The memo is free. Deezer is fast, keyless and
//! ungated, and on this library's own tracks it answered correctly on the
//! first result. MusicBrainz is the one that rations requests, so it is asked
//! last, and only when the two ahead of it came back empty, which is also
//! where its deeper catalogue earns the wait.

use std::path::Path;

use crate::lookup_cache::{self, Suggestion as Stored};
use crate::musicbrainz::{self, Client, Query};

/// Answers come back in the shape the memo can hold, which names the two
/// fields everything downstream needs and keeps the rest as it found them.
/// It is the only honest type for a value that may have come off disk, where
/// nothing guarantees it was written by a version of this code that knew the
/// same fields.
fn stored(suggestions: Vec<musicbrainz::Suggestion>) -> Vec<Stored> {
    suggestions
        .into_iter()
        .filter_map(|suggestion| {
            serde_json::to_value(suggestion)
                .ok()
                .and_then(|value| serde_json::from_value(value).ok())
        })
        .collect()
}

pub fn lookup_recordings(
    client: &Client<'_>,
    root: &Path,
    query: &Query<'_>,
) -> Result<Vec<Stored>, String> {
    let now = (client.now)();
    let key = lookup_cache::cache_key(query.track, query.artist);
    if let Some(key) = &key
        && let Some(cached) = lookup_cache::read_cached_in(root, key, now)
    {
        return Ok(cached);
    }

    // Deezer being slow or down is no reason to answer nothing: what follows
    // is the service that was here first and still knows more.
    let mut suggestions = crate::deezer::search_recordings(client.send, query.track, query.artist)
        .unwrap_or_default();

    if suggestions.is_empty() {
        // Any error here is the caller's to show, because at this point
        // nothing else is left to try.
        suggestions = musicbrainz::lookup_recordings(client, query)?;
    }

    let answer = stored(suggestions);
    if let Some(key) = &key
        && !answer.is_empty()
    {
        // The TypeScript does not wait for this: the answer is ready, and a
        // failed memo only costs the next lookup its shortcut. Here it is
        // written before returning, because there is nothing to gain from
        // handing a file write to another thread and no caller that would
        // notice the difference — what both are held to is that the memo holds
        // the key afterwards.
        let _ = lookup_cache::write_cached_in(root, key, answer.clone(), now);
    }

    Ok(answer)
}
