//! Lyrics that were found once, kept beside the downloads they belong to.
//!
//! Unlike the other lookups these do not expire: the words of a recording do
//! not change, and having them on disk is what lets them show offline.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use indexmap::IndexMap;
use serde_json::Value;

use crate::js::js_round;
use crate::lyrics::{Lyrics, Query, find_lyrics};
use crate::net::Sender;
use crate::paths::write_atomically;

/// A few kilobytes each, so a full file is still read in a moment.
const MAX: usize = 2_000;

/// Saving reads the file, adds to it and writes it back. Two at once would
/// lose one of them.
static SAVING: Mutex<()> = Mutex::new(());

/// Oldest first, which is the order they are dropped in.
type Entries = IndexMap<String, Value>;

/// A file rather than a folder: any folder in here is taken for a download.
fn file_in(root: &Path) -> PathBuf {
    root.join("lyrics.json")
}

/// What was asked, so that correcting a song's tags asks again.
fn key(query: &Query<'_>) -> String {
    let seconds = query.duration_seconds.map(|held| js_round(held) as i64);
    serde_json::json!([query.artist, query.track, query.album, seconds]).to_string()
}

fn load(root: &Path) -> Entries {
    std::fs::read_to_string(file_in(root))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save(root: &Path, key: String, lyrics: &Lyrics) -> std::io::Result<()> {
    let _one_at_a_time = SAVING.lock().unwrap_or_else(PoisonError::into_inner);
    let mut entries = load(root);
    entries.insert(key, serde_json::to_value(lyrics)?);
    while entries.len() > MAX {
        entries.shift_remove_index(0);
    }
    write_atomically(&file_in(root), &serde_json::to_string(&entries)?)
}

/// The lyrics on disk, or else the ones the service has, which are then saved.
///
/// Finding nothing is not saved, since somebody may add them tomorrow. Neither
/// is an answer reached while part of the service was failing: it may be the
/// second best, and it would stay forever.
pub fn lyrics_for(root: &Path, send: Sender<'_>, query: &Query<'_>) -> Option<Lyrics> {
    let key = key(query);
    if let Some(held) = load(root).shift_remove(&key)
        && let Ok(lyrics) = serde_json::from_value(held)
    {
        return Some(lyrics);
    }

    let failing = Cell::new(false);
    let found = find_lyrics(
        &|asking| {
            let answered = send(asking);
            if !matches!(&answered, Ok(answer) if answer.ok() || answer.status == 404) {
                failing.set(true);
            }
            answered
        },
        query,
    )?;
    if !failing.get() {
        // Not being able to save costs another request, not the lyrics.
        let _ = save(root, key, &found);
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::Answered;

    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("pullbox-lyrics-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const WORDS: &str = r#"{"syncedLyrics":"[00:01.50] Words"}"#;

    fn song(track: &str) -> Query<'_> {
        Query {
            track,
            artist: Some("Somebody"),
            album: None,
            duration_seconds: Some(213.4),
        }
    }

    /// Asks with a service that gives `/get` and `/search` these statuses and
    /// bodies. Answers the first line, and how many requests it took.
    fn ask(
        root: &Path,
        track: &str,
        get: (u16, &str),
        search: (u16, &str),
    ) -> (Option<String>, u32) {
        let requests = Cell::new(0);
        let found = lyrics_for(
            root,
            &|asking| {
                requests.set(requests.get() + 1);
                let (status, body) = if asking.url.contains("/get?") {
                    get
                } else {
                    search
                };
                Ok(Answered {
                    status,
                    headers: Vec::new(),
                    body: body.as_bytes().to_vec(),
                })
            },
            &song(track),
        );
        let line = found.map(|lyrics| format!("{} {}", lyrics.lines[0].at, lyrics.lines[0].text));
        (line, requests.get())
    }

    const DOWN: (u16, &str) = (503, "");
    const NONE: (u16, &str) = (404, "");

    #[test]
    fn found_once_is_never_asked_again() {
        let folder = Folder::new();
        let words = Some("1.5 Words".to_string());
        assert_eq!(
            ask(&folder.0, "Song", (200, WORDS), NONE),
            (words.clone(), 1)
        );
        assert_eq!(ask(&folder.0, "Song", DOWN, DOWN), (words, 0));
        // Another song is another question.
        assert_eq!(ask(&folder.0, "Other", DOWN, DOWN), (None, 2));
    }

    #[test]
    fn finding_nothing_is_asked_again() {
        let folder = Folder::new();
        assert_eq!(ask(&folder.0, "Song", NONE, (200, "[]")), (None, 2));
        assert_eq!(ask(&folder.0, "Song", (200, WORDS), NONE).1, 1);
    }

    #[test]
    fn a_second_best_from_a_failing_service_is_not_kept() {
        let folder = Folder::new();
        let other = r#"[{"plainLyrics":"Another version"}]"#;
        assert_eq!(
            ask(&folder.0, "Song", DOWN, (200, other)).0.as_deref(),
            Some("0 Another version")
        );
        assert_eq!(
            ask(&folder.0, "Song", (200, WORDS), NONE).0.as_deref(),
            Some("1.5 Words")
        );
    }

    #[test]
    fn a_damaged_file_costs_a_request_and_is_repaired() {
        let folder = Folder::new();
        std::fs::write(file_in(&folder.0), "{ half").unwrap();
        assert_eq!(ask(&folder.0, "Song", (200, WORDS), NONE).1, 1);
        assert_eq!(ask(&folder.0, "Song", DOWN, DOWN).1, 0);
    }

    #[test]
    fn the_oldest_make_room() {
        let folder = Folder::new();
        let row = serde_json::json!({ "lines": [{ "at": 0.0, "text": "La" }], "plain": true });
        let full: Entries = (0..MAX)
            .map(|index| (key(&song(&format!("Song {index}"))), row.clone()))
            .collect();
        std::fs::write(file_in(&folder.0), serde_json::to_string(&full).unwrap()).unwrap();

        ask(&folder.0, "New", (200, WORDS), NONE);
        assert_eq!(load(&folder.0).len(), MAX);
        assert_eq!(ask(&folder.0, "Song 0", DOWN, DOWN).0, None);
        assert_eq!(ask(&folder.0, "Song 1", DOWN, DOWN).1, 0);
        assert_eq!(ask(&folder.0, "New", DOWN, DOWN).1, 0);
    }
}
