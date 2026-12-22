//! Timed lyrics, from LRCLIB.
//!
//! Chosen over the commercial providers because it needs no key and no
//! account: the request carries a song name, an artist and a length, and
//! nothing that identifies the person asking.

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::LazyLock;
use url::form_urlencoded::Serializer;

use crate::js::js_round;
use crate::net::{Asking, Sender};

const LRCLIB: &str = "https://lrclib.net/api";

/// Named so the service's operators can see what the traffic is.
const USER_AGENT: &str = "Pullbox (local media tool)";

/// The fraction separator accepts a colon as well as a point, so `[00:12:50]`
/// is twelve and a half seconds rather than twelve minutes fifty. The seconds
/// field is not range-checked either: `[00:99.00]` reads as ninety-nine.
static STAMP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\[(\d{1,3}):(\d{2})(?:[.:](\d{1,3}))?\]").expect("STAMP is a valid pattern")
});

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct LyricLine {
    /// Seconds from the start of the recording.
    pub at: f64,
    pub text: String,
}

/// JavaScript string positions count UTF-16 code units, not bytes, so a line
/// with accented text ahead of its stamp measures differently than `start()`.
fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

pub fn parse_lrc(source: &str) -> Vec<LyricLine> {
    let mut lines: Vec<LyricLine> = Vec::new();

    for raw in source
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
    {
        let mut stamps: Vec<f64> = Vec::new();

        for caps in STAMP.captures_iter(raw) {
            let whole = caps.get(0).expect("group zero always matches");

            // Only stamps at the front belong to this line's text. JavaScript
            // measures against the regex's lastIndex, which `exec` has already
            // advanced past this match, so from the second stamp onward the
            // bound sits beyond the match's own start and the test cannot
            // fire. In practice it drops a line whose *first* stamp starts
            // more than twelve units in, and accepts every stamp after that
            // wherever it sits.
            let position = utf16_len(&raw[..whole.start()]);
            let bound = if stamps.is_empty() {
                0
            } else {
                utf16_len(&raw[..whole.end()])
            };
            if position > bound + 12 {
                break;
            }

            let minutes: f64 = caps[1].parse().expect("one to three digits");
            let seconds: f64 = caps[2].parse().expect("exactly two digits");
            let fraction = caps.get(3).map_or(0.0, |digits| {
                format!("0.{}", digits.as_str())
                    .parse()
                    .expect("digits after a decimal point")
            });
            stamps.push(minutes * 60.0 + seconds + fraction);
        }

        if stamps.is_empty() {
            continue;
        }

        // The body starts after the last bracket on the line, so a `]` inside
        // the lyric swallows everything before it. A stamp cannot be read
        // without a bracket, so the fallback never runs in practice.
        let body = raw.rfind(']').map_or(raw, |end| &raw[end + 1..]).trim();

        // An empty stamped line is a real pause in the song, worth keeping so
        // the view can rest between verses.
        for at in stamps {
            lines.push(LyricLine {
                at,
                text: body.to_string(),
            });
        }
    }

    // Both languages sort stably, so two stamps on the same second keep the
    // order the file gave them.
    lines.sort_by(|left, right| left.at.total_cmp(&right.at));
    lines
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Lyrics {
    pub lines: Vec<LyricLine>,
    /// True when the source had no timings and the lines are only text.
    pub plain: bool,
}

fn read(body: &Value) -> Option<Lyrics> {
    let text = |key: &str| {
        body.get(key)
            .and_then(Value::as_str)
            .filter(|found| !found.trim().is_empty())
    };

    if let Some(synced) = text("syncedLyrics") {
        let lines = parse_lrc(synced);
        if !lines.is_empty() {
            return Some(Lyrics {
                lines,
                plain: false,
            });
        }
    }
    let flat = text("plainLyrics")?;
    Some(Lyrics {
        lines: flat
            .lines()
            .map(|line| LyricLine {
                at: 0.0,
                text: line.trim().to_string(),
            })
            .collect(),
        plain: true,
    })
}

/// A service that is down or slow must not take the player with it, so every
/// way of failing is the same as having no answer.
fn ask(send: Sender<'_>, path: &str, params: &[(&str, &str)]) -> Option<Value> {
    let query = Serializer::new(String::new()).extend_pairs(params).finish();
    let answered = send(&Asking {
        url: &format!("{LRCLIB}{path}?{query}"),
        accept: "application/json",
        user_agent: Some(USER_AGENT),
    })
    .ok()?;
    if !answered.ok() {
        return None;
    }
    serde_json::from_slice(&answered.body).ok()
}

pub struct Query<'a> {
    pub track: &'a str,
    pub artist: Option<&'a str>,
    pub album: Option<&'a str>,
    pub duration_seconds: Option<f64>,
}

/// Looks up one recording. The duration is what separates a song from the
/// remix, the live cut and the sped-up upload that share its name, so it is
/// sent when known — but a miss on the exact match falls back to a search,
/// because a transcoded file is rarely the same length as the release.
pub fn find_lyrics(send: Sender<'_>, query: &Query<'_>) -> Option<Lyrics> {
    if query.track.trim().is_empty() {
        return None;
    }
    let present = |value: Option<&'_ str>| value.filter(|text| !text.is_empty()).map(str::to_owned);

    let mut loose = vec![("track_name", query.track.to_string())];
    if let Some(artist) = present(query.artist) {
        loose.push(("artist_name", artist));
    }
    let mut exact = loose.clone();
    if let Some(album) = present(query.album) {
        exact.push(("album_name", album));
    }
    if let Some(seconds) = query.duration_seconds.filter(|seconds| *seconds > 0.0) {
        exact.push(("duration", (js_round(seconds) as i64).to_string()));
    }
    let ask = |path: &str, params: &[(&str, String)]| {
        let params: Vec<(&str, &str)> = params
            .iter()
            .map(|(key, value)| (*key, value.as_str()))
            .collect();
        ask(send, path, &params)
    };

    if let Some(found) = ask("/get", &exact).as_ref().and_then(read) {
        return Some(found);
    }

    // The list is ranked by the service; the first entry that actually carries
    // timings beats a closer name match that carries none.
    let results = ask("/search", &loose)?;
    let mut found: Vec<Lyrics> = results
        .as_array()?
        .iter()
        .take(10)
        .filter_map(read)
        .collect();
    let best = found.iter().position(|lyrics| !lyrics.plain).unwrap_or(0);
    (best < found.len()).then(|| found.swap_remove(best))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;
    use crate::net::Answered;

    const QUERY: Query<'_> = Query {
        track: "Song & Dance",
        artist: Some("Somebody"),
        album: Some("Record"),
        duration_seconds: Some(213.4),
    };

    /// Answers `/get` and `/search` from what it is given, and records what it
    /// was asked.
    fn look(get: Option<&str>, search: &str) -> (Option<Lyrics>, Vec<String>) {
        let asked = RefCell::new(Vec::new());
        let found = find_lyrics(
            &|asking| {
                asked.borrow_mut().push(asking.url.to_string());
                let body = if asking.url.contains("/get?") {
                    get
                } else {
                    Some(search)
                };
                Ok(Answered {
                    status: if body.is_some() { 200 } else { 404 },
                    headers: Vec::new(),
                    body: body.unwrap_or_default().as_bytes().to_vec(),
                })
            },
            &QUERY,
        );
        (found, asked.into_inner())
    }

    #[test]
    fn an_exact_match_is_the_end_of_it() {
        let (found, asked) = look(Some(r#"{"syncedLyrics":"[00:01.50] Words"}"#), "[]");
        let found = found.unwrap();
        assert!(!found.plain);
        assert_eq!(found.lines[0].at, 1.5);
        assert_eq!(asked.len(), 1);
        assert!(asked[0].ends_with(
            "/get?track_name=Song+%26+Dance&artist_name=Somebody&album_name=Record&duration=213"
        ));
    }

    #[test]
    fn a_miss_searches_without_the_album_or_the_length() {
        let (found, asked) = look(
            None,
            r#"[{"plainLyrics":"Only words"},{"syncedLyrics":"[00:02.00] Timed"}]"#,
        );
        assert!(asked[1].ends_with("/search?track_name=Song+%26+Dance&artist_name=Somebody"));
        // The later one, because it is the one that can be followed.
        assert_eq!(found.unwrap().lines[0].text, "Timed");
    }

    #[test]
    fn nothing_found_is_an_answer() {
        assert!(look(None, "[]").0.is_none());
        assert!(look(None, "not json").0.is_none());
    }
}
