//! Deezer's public search, tried ahead of MusicBrainz for ordinary lookups.
//!
//! It needs no key, answers in a few hundred milliseconds and has no
//! one-request-per-second budget to spend, so it carries the common case and
//! leaves MusicBrainz for what only MusicBrainz knows. Measured against this
//! library's own tracks it matched on the first result where an iTunes search
//! did not match at all.
//!
//! Nothing user-specific is sent: the query is the artist and title already
//! read from the file's own tags.

use std::collections::{BTreeSet, HashMap};

use serde_json::Value;

use crate::musicbrainz::{Suggestion, encode_component};
use crate::net::{Asking, Sender};

const DEEZER: &str = "https://api.deezer.com";

/// Deezer ranks its own results, so a handful is already the useful set.
const LIMIT: i64 = 8;

/// The release year lives on the album, one call away, and the search itself
/// omits it. Only the first few hits are worth that extra call; the rest are
/// rarely the one picked.
const DATED: usize = 4;

fn text(value: Option<&Value>) -> Option<String> {
    let trimmed = value?.as_str()?.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Deezer sends ids as numbers, and an id here goes into a key and a URL.
fn id(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::Number(number)) => {
            let value = number.as_f64()?;
            value.is_finite().then(|| {
                if value.fract() == 0.0 {
                    format!("{value:.0}")
                } else {
                    value.to_string()
                }
            })
        }
        other => text(other),
    }
}

fn get(send: Sender<'_>, url: &str) -> Result<Value, String> {
    let response = send(&Asking {
        url,
        accept: "application/json",
        user_agent: None,
    })?;
    if !response.ok() {
        return Err("Deezer did not answer that lookup.".to_string());
    }
    serde_json::from_str(&response.text())
        .map_err(|_| "Deezer did not answer that lookup.".to_string())
}

/// Asks the album endpoint for the years of the first few hits. One album can
/// back several tracks, so the ids are deduplicated first, and a failure is
/// answered with no year rather than losing the whole lookup over a field the
/// caller can live without.
///
/// Asked one after another, where the TypeScript starts them together. Nothing
/// observable turns on it beyond how long the lookup takes: the answers are
/// collected by album id, not by arrival.
fn years(send: Sender<'_>, album_ids: &[String]) -> HashMap<String, String> {
    let mut found = HashMap::new();
    // Deduplicated while keeping to the first few, which is what the
    // TypeScript's Set-then-slice does.
    let mut seen = BTreeSet::new();
    let wanted: Vec<&String> = album_ids
        .iter()
        .filter(|album_id| seen.insert((*album_id).clone()))
        .take(DATED)
        .collect();

    for album_id in wanted {
        let url = format!("{DEEZER}/album/{}", encode_component(album_id));
        // A missing year is a cosmetic loss; the suggestion is still usable.
        let Ok(body) = get(send, &url) else { continue };
        let Some(year) = text(body.get("release_date")).and_then(|date| {
            regex::Regex::new(r"\d{4}")
                .ok()?
                .find(&date)
                .map(|found| found.as_str().to_string())
        }) else {
            continue;
        };
        found.insert(album_id.clone(), year);
    }
    found
}

/// Deezer takes one free-text query rather than fields. Artist and title are
/// the pair that was measured to match; the album is deliberately left out,
/// because as loose text it drags the ranking towards compilations and
/// lullaby covers.
pub fn search_recordings(
    send: Sender<'_>,
    track: Option<&str>,
    artist: Option<&str>,
) -> Result<Vec<Suggestion>, String> {
    let Some(track) = text(track.map(Value::from).as_ref()) else {
        return Ok(Vec::new());
    };
    let artist = text(artist.map(Value::from).as_ref());
    let terms = match &artist {
        Some(artist) => format!("{artist} {track}"),
        None => track,
    };

    let body = get(
        send,
        &format!(
            "{DEEZER}/search?q={}&limit={LIMIT}",
            encode_component(&terms)
        ),
    )?;
    let Some(rows) = body.get("data").and_then(Value::as_array) else {
        return Ok(Vec::new());
    };

    let album_of = |row: &Value| row.get("album").and_then(|album| id(album.get("id")));
    let dated = years(
        send,
        &rows
            .iter()
            .take(DATED)
            .filter_map(album_of)
            .collect::<Vec<String>>(),
    );

    let mut suggestions = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let Some(track_id) = id(row.get("id")) else {
            continue;
        };
        let Some(title) = text(row.get("title")) else {
            continue;
        };
        let album = row.get("album");
        let album_id = album_of(row);

        suggestions.push(Suggestion {
            // Namespaced so a Deezer id can never collide with a MusicBrainz
            // one in the list's keys.
            id: format!("deezer:{track_id}"),
            title,
            artist: text(row.get("artist").and_then(|artist| artist.get("name"))),
            album: text(album.and_then(|album| album.get("title"))),
            year: album_id.and_then(|album_id| dated.get(&album_id).cloned()),
            cover_url: text(album.and_then(|album| album.get("cover_xl")))
                .or_else(|| text(album.and_then(|album| album.get("cover_big")))),
            // Deezer ranks its own results and publishes no comparable score,
            // so the rank is kept as one to preserve that order downstream.
            score: (LIMIT - index as i64).max(0),
        });
    }

    Ok(suggestions)
}
