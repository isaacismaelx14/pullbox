//! YouTube Music publishes most releases twice: the label's master as an "art
//! track" (what the Song tab plays) and the official clip (the Video tab). They
//! are separate videos with separate ids, and the clip usually carries intro or
//! outro dialogue the master does not.
//!
//! This tells the two apart and, when it is confident, finds the other one, so
//! a pasted link can offer both.

use std::collections::BTreeSet;
use std::sync::LazyLock;
use std::time::Duration;

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;
use url::Url;

pub use crate::jobs::MusicTags;
use crate::jobs::{ProbeResult, auth_args};
use crate::musicbrainz::encode_component;
use crate::spawn::{self, Outcome};
use crate::version_pairs::Version;

const SEARCH_TIMEOUT: Duration = Duration::from_secs(20);

/// How many candidates are worth a probe before the search is simply wrong.
const MAX_CONFIRMATIONS: usize = 3;

/// How many results are asked for.
const SEARCH_LIMIT: usize = 5;

static ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_-]{11}$").expect("ID is a valid pattern"));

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

/* -------------------------------------------------------------------------- */
/* Naming the recording                                                       */
/* -------------------------------------------------------------------------- */

/// Dashes and pipes an uploader uses to fence off parts of a title.
static SEPARATOR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\s[-–—|｜]\s|\s*[|｜]\s*").expect("SEPARATOR is a valid pattern")
});

/// Markers a clip's title carries and a master's never does.
static CLIP_MARKER: LazyLock<Regex> = LazyLock::new(|| {
    RegexBuilder::new(
        r"\b(official\s+(music\s+)?video|video\s+oficial|videoclip|official\s+visuali[sz]er|visuali[sz]er)\b|\bmv\b",
    )
    .case_insensitive(true)
    .build()
    .expect("CLIP_MARKER is a valid pattern")
});

/// Suffixes that decorate a title without naming the recording.
static DECORATION: LazyLock<Regex> = LazyLock::new(|| {
    RegexBuilder::new(
        r"\s*[(\[][^)\]]*(official|oficial|video|visuali[sz]er|lyric|letra|audio|hd|4k|remaster|explicit|feat\.?|ft\.?|con|with)[^)\]]*[)\]]\s*",
    )
    .case_insensitive(true)
    .build()
    .expect("DECORATION is a valid pattern")
});

/// Case, accents, punctuation and decoration all removed.
fn normalize(raw: &str) -> String {
    let plain: String = DECORATION
        .replace_all(raw, " ")
        .nfd()
        .filter(|found| !('\u{300}'..='\u{36f}').contains(found))
        .flat_map(char::to_lowercase)
        .map(|found| {
            if found.is_ascii_alphanumeric() {
                found
            } else {
                ' '
            }
        })
        .collect();
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The names this upload could be calling its recording.
///
/// A master is tagged, so its name is known exactly. A clip is not: its title
/// is free text that usually reads "Artist - Song (Video Oficial)", and which
/// side of the dash holds the song varies by uploader. Rather than guess, every
/// segment is offered and a match on any counts — the artist and kind checks in
/// `confirm` are what keep that from being loose.
fn recording_names(title: &str, music: Option<&MusicTags>) -> BTreeSet<String> {
    if let Some(track) = music
        .and_then(|tags| tags.track.as_deref())
        .filter(|track| !track.is_empty())
    {
        return BTreeSet::from([normalize(track)]);
    }
    std::iter::once(title)
        .chain(SEPARATOR.split(title))
        .map(normalize)
        .filter(|name| !name.is_empty())
        .collect()
}

/// The first credited performer, which is the one a title tends to lead with.
fn lead_artist(music: Option<&MusicTags>, uploader: Option<&str>) -> String {
    let first = music
        .and_then(|tags| tags.artist.as_deref())
        .and_then(|artist| artist.split(',').next());
    normalize(first.or(uploader).unwrap_or_default())
}

/* -------------------------------------------------------------------------- */
/* Finding the other one                                                      */
/* -------------------------------------------------------------------------- */

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub video_id: String,
    pub title: String,
}

/// Runs a search through yt-dlp. One that fails found nothing: the caller only
/// loses an optional affordance.
pub fn search(ytdlp: &str, cookies: Option<&str>, url: &str) -> Vec<Candidate> {
    let mut args = vec![
        "--flat-playlist".to_string(),
        "--no-warnings".to_string(),
        "--playlist-end".to_string(),
        SEARCH_LIMIT.to_string(),
        "--print".to_string(),
        "%(id)s\t%(title)s".to_string(),
    ];
    args.extend(auth_args(cookies));
    args.push("--".to_string());
    args.push(url.to_string());

    let Outcome::Done {
        ok: true, stdout, ..
    } = spawn::run(ytdlp, &args, SEARCH_TIMEOUT)
    else {
        return Vec::new();
    };
    stdout
        .lines()
        .filter_map(|line| {
            let (id, title) = line.split_once('\t')?;
            let (id, title) = (id.trim(), title.trim());
            // Channels and shelves come back in the same list; only videos
            // have an id.
            (ID.is_match(id) && !title.is_empty()).then(|| Candidate {
                video_id: id.to_string(),
                title: title.to_string(),
            })
        })
        .collect()
}

/// Art tracks are hidden from ordinary YouTube search, so the master is only
/// findable through the Music front end. Clips are the other way round.
fn search_url(want: VersionKind, query: &str) -> String {
    match want {
        VersionKind::Song => format!(
            "https://music.youtube.com/search?q={}",
            encode_component(query)
        ),
        VersionKind::Video => format!("ytsearch{SEARCH_LIMIT}:{query} official video"),
    }
}

/// Reads a link's own metadata, as `jobs::probe` does.
pub type Probe<'a> = &'a (dyn Fn(&str) -> Result<ProbeResult, String> + Sync);

/// Confirms a candidate really is the other version of this recording, by
/// reading its own metadata rather than trusting the search that produced it.
/// A near-miss here means a remix or a reupload, which is worse than offering
/// nothing at all, so every test must pass.
fn confirm(
    probe: Probe<'_>,
    candidate: &Candidate,
    want: VersionKind,
    names: &BTreeSet<String>,
    artist: &str,
) -> Option<Version> {
    let url = format!("https://www.youtube.com/watch?v={}", candidate.video_id);
    let meta = probe(&url).ok()?;
    let music = meta.music.as_ref();

    if classify(music) != want {
        return None;
    }
    // The recording has to be the same one, not merely a similar title.
    if recording_names(&meta.title, music).is_disjoint(names) {
        return None;
    }
    // And by the same act: a cover shares a name but not a performer.
    let theirs = lead_artist(music, meta.uploader.as_deref());
    if !artist.is_empty()
        && !theirs.is_empty()
        && !theirs.contains(artist)
        && !artist.contains(&theirs)
    {
        return None;
    }
    // A clip has to look like one. A master never announces itself.
    if want == VersionKind::Video && !CLIP_MARKER.is_match(&meta.title) {
        return None;
    }

    Some(Version {
        kind: want,
        video_id: candidate.video_id.clone(),
        url,
        title: meta.title,
        duration: meta.duration,
    })
}

/// The other version of what was pasted, or None when there is no confident
/// match — which is the common case, since most uploads exist only once.
pub fn find_counterpart(
    video_id: &str,
    current: &ProbeResult,
    search: &dyn Fn(&str) -> Vec<Candidate>,
    probe: Probe<'_>,
) -> Option<Version> {
    let music = current.music.as_ref();
    let want = match classify(music) {
        VersionKind::Song => VersionKind::Video,
        VersionKind::Video => VersionKind::Song,
    };

    let names = recording_names(&current.title, music);
    let artist = lead_artist(music, current.uploader.as_deref());

    // One of the readings is just the artist — "Rick Astley - Never Gonna Give
    // You Up" yields both — and it is never the recording's name. Dropping it
    // first matters because the artist is often the shorter of the two, and the
    // shortest reading is the one taken as the bare song name below.
    let readings: BTreeSet<String> = names
        .iter()
        .filter(|name| **name != artist)
        .cloned()
        .collect();
    let wanted = if readings.is_empty() { names } else { readings };
    let song = wanted.iter().min_by_key(|name| name.len())?.clone();

    let query = format!("{artist} {song}").trim().to_string();
    let worth: Vec<Candidate> = search(&search_url(want, &query))
        .into_iter()
        .filter(|candidate| candidate.video_id != video_id)
        // Cheap reject before paying for a probe: the title must at least
        // mention the recording.
        .filter(|candidate| normalize(&candidate.title).contains(&song))
        .take(MAX_CONFIRMATIONS)
        .collect();

    // Each confirmation is a network round trip of its own, so they run
    // together and the earliest-ranked winner is taken: the answer costs one
    // round trip however many candidates are worth checking.
    std::thread::scope(|scope| {
        let checking: Vec<_> = worth
            .iter()
            .map(|candidate| {
                let (wanted, artist) = (&wanted, artist.as_str());
                scope.spawn(move || confirm(probe, candidate, want, wanted, artist))
            })
            .collect();
        checking
            .into_iter()
            .map(|checked| checked.join().ok().flatten())
            .collect::<Vec<_>>()
            .into_iter()
            .flatten()
            .next()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn upload(title: &str, uploader: &str, track: Option<&str>) -> ProbeResult {
        ProbeResult {
            title: title.into(),
            thumbnail: None,
            duration: Some(200.0),
            uploader: Some(uploader.into()),
            extractor: None,
            heights: Vec::new(),
            apple_native: Vec::new(),
            music: track.map(|track| MusicTags {
                track: Some(track.into()),
                artist: Some(uploader.into()),
                album: Some("Record".into()),
                release_year: None,
                genre: None,
            }),
            is_music: true,
            playlist: None,
        }
    }

    /// Looks for the master of a clip among `offered`, each answering to its
    /// own id.
    fn master_among(offered: &[(&str, ProbeResult)]) -> Option<Version> {
        let clip = upload("Somebody - The Song (Official Video)", "Somebody", None);
        find_counterpart(
            "clipclipcli",
            &clip,
            &|query| {
                assert!(query.starts_with("https://music.youtube.com/search?q="));
                offered
                    .iter()
                    .map(|(id, meta)| Candidate {
                        video_id: id.to_string(),
                        title: meta.title.clone(),
                    })
                    .collect()
            },
            &|url| {
                offered
                    .iter()
                    .find(|(id, _)| url.ends_with(id))
                    .map(|(_, meta)| meta.clone())
                    .ok_or_else(|| "gone".to_string())
            },
        )
    }

    #[test]
    fn a_clip_finds_its_master() {
        let found = master_among(&[(
            "mastermaste",
            upload("The Song", "Somebody", Some("The Song")),
        )])
        .unwrap();
        assert_eq!(found.video_id, "mastermaste");
        assert_eq!(found.kind, VersionKind::Song);
    }

    #[test]
    fn a_near_miss_is_not_offered() {
        // Another act, another recording, and the upload that was pasted.
        assert_eq!(
            master_among(&[
                (
                    "covercoverc",
                    upload("The Song", "Nobody", Some("The Song"))
                ),
                ("othersonger", upload("Else", "Somebody", Some("Else"))),
                (
                    "clipclipcli",
                    upload("The Song", "Somebody", Some("The Song"))
                ),
            ]),
            None
        );
    }
}
