//! Port of the decisions in `src/lib/youtube-versions.ts`.
//!
//! YouTube Music publishes most releases twice: the label's master as an "art
//! track" and the official clip, as separate videos with separate ids. That
//! module tells the two apart and hunts for the other one.
//!
//! Only the two parts that decide something on their own are here. The search
//! and the confirmation read a candidate's metadata through yt-dlp, which
//! belongs to `jobs` and `probe-cache`; neither has been ported, and writing
//! their private helpers now would add Rust that nothing calls and no golden
//! covers.

use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

use regex::Regex;
use url::Url;

static ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_-]{11}$").expect("ID is a valid pattern"));

/// What YouTube reports about a recording. `jobs.ts` owns this type in the
/// TypeScript; it moves when that module lands.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicTags {
    pub track: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub release_year: Option<i64>,
    pub genre: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum VersionKind {
    Song,
    Video,
}

/// The eleven-character id in a watch, share or Music link, or None for
/// anything else — including a host that merely looks close, like
/// `m.youtube.com`.
pub fn video_id_from(url: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    let host = parsed
        .host_str()?
        .strip_prefix("www.")
        .unwrap_or(parsed.host_str()?)
        .to_lowercase();

    if host == "youtu.be" {
        // A share link carries the id as its whole path, so anything deeper
        // fails the test rather than being read as an id with extra on the end.
        let id = parsed.path().strip_prefix('/').unwrap_or_default();
        return ID.is_match(id).then(|| id.to_string());
    }
    if host != "youtube.com" && host != "music.youtube.com" {
        return None;
    }
    let id = parsed
        .query_pairs()
        .find(|(key, _)| key == "v")
        .map(|(_, value)| value.into_owned())?;
    ID.is_match(&id).then_some(id)
}

/// An art track is the only upload carrying a track name AND an album:
/// YouTube derives both from the label's delivery. A clip uploaded by the
/// artist has neither, whatever its title claims.
pub fn classify(music: Option<&MusicTags>) -> VersionKind {
    // JavaScript tests both tags for truthiness, so an empty string counts as
    // no tag there and has to count as none here. A delivery with a blank
    // track name is a clip, not a master.
    fn present(field: &Option<String>) -> bool {
        field.as_deref().is_some_and(|value| !value.is_empty())
    }
    match music {
        Some(tags) if present(&tags.track) && present(&tags.album) => VersionKind::Song,
        _ => VersionKind::Video,
    }
}
