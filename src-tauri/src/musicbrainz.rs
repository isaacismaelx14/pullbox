//! MusicBrainz's search, and the cover archive behind it.
//!
//! MusicBrainz requires a descriptive agent and will block a client without
//! one. It identifies the program, nothing about the person running it: no
//! name, no address, no machine. Nothing user-specific is ever added here.
//!
//! Their policy also asks for a way to reach whoever runs the client, and
//! throttles harder when there is none. The contact is that way: set it to a
//! URL or address you are willing to publish and it is appended verbatim. It
//! is empty by default rather than filled with a guess, because a contact
//! nobody answers is worse than no contact at all.

use std::sync::Mutex;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::music::{CoverImage, MAX_COVER_BYTES, sniff_image_type};
use crate::net::{Answered, Asking, Sender};

const MUSICBRAINZ: &str = "https://musicbrainz.org/ws/2";
const COVER_ART: &str = "https://coverartarchive.org";

/// One request per second is the published limit and the condition for using
/// the service at all, so it is enforced here rather than hoped for in the UI.
/// 1100ms leaves room for clock drift; a burst of edits queues instead of
/// being dropped.
const MIN_INTERVAL_MS: i64 = 1100;

/// Extra quiet added to the queue after the service asks us to slow down.
const BACKOFF_MS: i64 = 2_500;

/// Covers hosted by the archive itself, which is where its own links point,
/// plus Deezer's image CDN, which is where the covers on Deezer's suggestions
/// live. The list stays an allowlist: a URL arriving back through the browser
/// still cannot aim this at an arbitrary endpoint.
const COVER_HOSTS: [&str; 4] = [
    "coverartarchive.org",
    "archive.org",
    "ia600000.us.archive.org",
    "cdn-images.dzcdn.net",
];

/// The agent string, which is the one thing every request here carries.
///
/// The TypeScript reads the contact out of the environment once, at import.
/// Here it is an argument, so a caller holds it and a test can name it.
pub fn user_agent(contact: Option<&str>) -> String {
    match contact.map(str::trim).filter(|value| !value.is_empty()) {
        Some(contact) => format!("Pullbox/0.1 (local media tool; {contact})"),
        None => "Pullbox/0.1 (local media tool)".to_string(),
    }
}

/* -------------------------------------------------------------------------- */
/* The budget                                                                 */
/* -------------------------------------------------------------------------- */

/// Spaces the starts of every outbound call, and carries the penalty when the
/// service asks for one.
///
/// A value somebody holds, where the TypeScript parks it on `globalThis`. That
/// shape is there because a dev-server reload re-evaluates the module and a
/// second limiter would hand out a second budget; nothing re-evaluates a Rust
/// module. One of these per client is the point.
#[derive(Default)]
pub struct Gate {
    last_start: Mutex<i64>,
}

impl Gate {
    pub fn new() -> Self {
        Self::default()
    }

    fn locked(&self) -> std::sync::MutexGuard<'_, i64> {
        self.last_start
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Waits out whatever is left of the last call's second, then marks this
    /// one as started.
    ///
    /// The lock is held across the wait, so a second caller queues rather than
    /// racing — which is what the TypeScript's promise chain does, by other
    /// means. The queue advances on the delay and not on the response, so one
    /// slow lookup does not stall the next second's budget.
    fn take(&self, now: &dyn Fn() -> i64, rest: &dyn Fn(i64)) {
        let mut last_start = self.locked();
        let wait = *last_start + MIN_INTERVAL_MS - now();
        if wait > 0 {
            rest(wait);
        }
        *last_start = now();
    }

    fn penalise(&self, now: &dyn Fn() -> i64) {
        *self.locked() = now() + BACKOFF_MS;
    }
}

/// Everything a call to either service needs beyond its own URL.
pub struct Client<'a> {
    pub send: Sender<'a>,
    pub gate: &'a Gate,
    pub now: &'a dyn Fn() -> i64,
    /// What `setTimeout` does over there: go quiet for this long.
    pub rest: &'a dyn Fn(i64),
    pub contact: Option<&'a str>,
}

impl Client<'_> {
    fn send_once(&self, url: &str, accept: &str) -> Result<Answered, String> {
        self.gate.take(self.now, self.rest);
        (self.send)(&Asking {
            url,
            accept,
            user_agent: Some(&user_agent(self.contact)),
        })
    }

    /// MusicBrainz answers 503 when it wants a client to ease off, and backing
    /// down is the documented response rather than hammering on. The penalty
    /// goes onto the shared gate, so everything queued behind this call waits
    /// too, and there is exactly one retry: two polite attempts, never a loop.
    fn request(&self, url: &str, accept: &str) -> Result<Answered, String> {
        let first = self.send_once(url, accept)?;
        if first.status != 503 {
            return Ok(first);
        }
        self.gate.penalise(self.now);
        self.send_once(url, accept)
    }
}

/* -------------------------------------------------------------------------- */
/* Searching                                                                  */
/* -------------------------------------------------------------------------- */

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    /// The recording MBID, used only as a key in a list.
    pub id: String,
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub year: Option<String>,
    /// Where a cover might be. The archive answers 404 when there is none.
    pub cover_url: Option<String>,
    pub score: i64,
}

/// Lucene treats a dozen characters as syntax. A track called "C++ (Pt. 2)"
/// is a search term, not a query, so everything meaningful is escaped before
/// it goes inside the quotes.
fn escape_lucene(value: &str) -> String {
    const SYNTAX: &str = r#"+-&|!(){}[]^"~*?:\/"#;
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        if SYNTAX.contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn term(field: &str, value: Option<&str>) -> Option<String> {
    let value = value?;
    let trimmed: String = value.trim().chars().take(200).collect();
    if trimmed.is_empty() {
        return None;
    }
    Some(format!("{field}:\"{}\"", escape_lucene(&trimmed)))
}

/// `encodeURIComponent`, which leaves more alone than most escapers do.
pub fn encode_component(value: &str) -> String {
    const KEEP: &str = "-_.!~*'()";
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        let c = *byte as char;
        if c.is_ascii_alphanumeric() || KEEP.contains(c) {
            out.push(c);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn text(value: Option<&Value>) -> Option<String> {
    let value = value?.as_str()?;
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.chars().take(300).collect())
}

/// An album release beats a compilation or a single, because someone correcting
/// a track's credits almost always wants the record it came from rather than
/// the first radio mix the archive happens to list.
fn best_release(releases: Option<&Value>) -> Option<&Value> {
    let releases = releases?.as_array()?;
    let album = releases.iter().find(|release| {
        release
            .get("release-group")
            .and_then(|group| group.get("primary-type"))
            .and_then(Value::as_str)
            == Some("Album")
    });
    album.or_else(|| releases.first())
}

fn first_year(date: Option<String>) -> Option<String> {
    static YEAR: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new(r"\d{4}").expect("a literal pattern"));
    YEAR.find(&date?).map(|found| found.as_str().to_string())
}

pub struct Query<'a> {
    pub track: Option<&'a str>,
    pub artist: Option<&'a str>,
    pub album: Option<&'a str>,
}

pub fn lookup_recordings(
    client: &Client<'_>,
    query: &Query<'_>,
) -> Result<Vec<Suggestion>, String> {
    let terms: Vec<String> = [
        term("recording", query.track),
        term("artist", query.artist),
        term("release", query.album),
    ]
    .into_iter()
    .flatten()
    .collect();

    if terms.is_empty() {
        return Ok(Vec::new());
    }

    let url = format!(
        "{MUSICBRAINZ}/recording?query={}&fmt=json&limit=8",
        encode_component(&terms.join(" AND "))
    );

    let response = client.request(&url, "application/json")?;
    if response.status == 503 {
        return Err("MusicBrainz is asking us to slow down. Try again shortly.".to_string());
    }
    if !response.ok() {
        return Err("MusicBrainz did not answer that lookup.".to_string());
    }

    let body: Value = serde_json::from_str(&response.text())
        .map_err(|_| "MusicBrainz did not answer that lookup.".to_string())?;
    let recordings = body
        .get("recordings")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut suggestions = Vec::new();
    for recording in &recordings {
        let Some(id) = text(recording.get("id")) else {
            continue;
        };
        let Some(title) = text(recording.get("title")) else {
            continue;
        };

        let credits: Vec<String> = recording
            .get("artist-credit")
            .and_then(Value::as_array)
            .map(|credits| {
                credits
                    .iter()
                    .filter_map(|credit| text(credit.get("name")))
                    .collect()
            })
            .unwrap_or_default();

        let release = best_release(recording.get("releases"));
        let release_id = release.and_then(|release| text(release.get("id")));
        let group_id = release
            .and_then(|release| release.get("release-group"))
            .and_then(|group| text(group.get("id")));
        let date = release.and_then(|release| text(release.get("date")));

        suggestions.push(Suggestion {
            id,
            title,
            artist: (!credits.is_empty()).then(|| credits.join(", ")),
            album: release.and_then(|release| text(release.get("title"))),
            year: first_year(date),
            cover_url: match (release_id, group_id) {
                (Some(release_id), _) => {
                    Some(format!("{COVER_ART}/release/{release_id}/front-500"))
                }
                (None, Some(group_id)) => {
                    Some(format!("{COVER_ART}/release-group/{group_id}/front-500"))
                }
                (None, None) => None,
            },
            score: recording
                .get("score")
                .and_then(Value::as_i64)
                .unwrap_or_default(),
        });
    }

    Ok(suggestions)
}

/* -------------------------------------------------------------------------- */
/* Covers                                                                     */
/* -------------------------------------------------------------------------- */

fn is_cover_host(hostname: &str) -> bool {
    let host = hostname.to_lowercase();
    COVER_HOSTS.contains(&host.as_str())
        || host.ends_with(".archive.org")
        || host.ends_with(".dzcdn.net")
}

/// Enough of a URL to answer the two questions asked of one here. A parser is
/// not the thing being ported, and the one in the TypeScript is the platform's.
fn split_url(raw: &str) -> Option<(String, String)> {
    let (scheme, rest) = raw.split_once("://")?;
    if scheme.is_empty() || rest.is_empty() {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    // Credentials and a port are not part of the host.
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let host = match host.rsplit_once(':') {
        Some((before, after)) if after.chars().all(|c| c.is_ascii_digit()) => before,
        _ => host,
    };
    (!host.is_empty()).then(|| (scheme.to_lowercase(), host.to_string()))
}

/// Fetches a cover so it can be embedded. The host is checked against a fixed
/// list first, so a URL coming back through the browser cannot aim this at an
/// arbitrary endpoint, and the bytes are checked to be an actual image before
/// they are handed to ffmpeg.
pub fn fetch_cover(client: &Client<'_>, raw: &str) -> Result<CoverImage, String> {
    let Some((scheme, host)) = split_url(raw) else {
        return Err("That is not a valid cover link.".to_string());
    };
    if scheme != "https" || !is_cover_host(&host) {
        return Err("That cover is not on a host Pullbox fetches from.".to_string());
    }

    let response = client.request(raw, "image/*")?;
    if response.status == 404 {
        return Err("The archive has no cover for that release.".to_string());
    }
    if !response.ok() {
        return Err("Could not download that cover.".to_string());
    }

    // What the server claims, which saves reading a body that was never going
    // to be usable...
    if let Some(declared) = response
        .header("content-length")
        .and_then(|value| value.parse::<usize>().ok())
        && declared > MAX_COVER_BYTES
    {
        return Err("That cover is too large to embed.".to_string());
    }
    // ...and then what it actually sent, which is the check that holds.
    if response.body.len() > MAX_COVER_BYTES {
        return Err("That cover is too large to embed.".to_string());
    }

    let Some(content_type) = sniff_image_type(&response.body) else {
        return Err("That link did not return a JPEG or PNG.".to_string());
    };
    Ok(CoverImage {
        bytes: response.body,
        content_type,
    })
}
