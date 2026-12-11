//! Port of `src/lib/track-name.ts`, pinned by
//! `tests/golden/expected/track-name.json`.
//!
//! A download from YouTube carries the video's title, not the track's: the file
//! for "SEXO NAMA" arrives called
//! "Anuel AA ft De la Rose - SEXO NAMA ( Video Oficial ) | R.H.L.M 2", which
//! matches nothing at MusicBrainz. This reads the song back out of it.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use unicode_normalization::UnicodeNormalization;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ParsedTrackName {
    /// The song, with the upload's packaging taken off.
    pub title: String,
    /// The lead credit, when the title carried one.
    pub artist: Option<String>,
    /// Names that followed a "feat."-style marker, lead excluded.
    pub featured: Vec<String>,
}

/// Bracketed asides that describe the upload rather than the recording. A
/// bracket is dropped only when its whole content is one of these, so
/// "(Remix)", "(En Vivo)" and "(feat. Ozuna)" — which do name a different
/// recording — survive. Applied to already-folded text, hence no case flag.
static PACKAGING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:(?:official|oficial)\s+)?(?:(?:music|hd|4k|8k|full\s*hd|uhd)\s+)*(?:video\s*clip|videoclip|video|audio|lyrics?|lyrics?\s+video|letra|letras|con\s+letra|visuali[sz]er|clip|mv|hq|hd|4k|8k)(?:\s+(?:official|oficial))?$",
    )
    .expect("PACKAGING is a valid pattern")
});

/// Feature markers, split in two on purpose. "con" and "x" separate names in a
/// credit ("Bad Bunny con Jhay Cortez") but are ordinary words inside a song
/// name, and treating them the same turned "HABLÉ CON DIOS" into "HABLÉ".
static FEATURE_CREDIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:\s*[,&]\s*|\s+(?:feat\.?|ft\.?|featuring|with|con|x)\s+)")
        .expect("FEATURE_CREDIT is a valid pattern")
});

static FEATURE_TITLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\s+(?:feat\.?|ft\.?|featuring)\s+").expect("FEATURE_TITLE is a valid pattern")
});

/// Quality markers left bare once their bracket is gone, as in
/// "SEXO NAMA (Audio Oficial) 4K".
static TRAILING_QUALITY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:\s+(?:4k|8k|hd|uhd|hq|full\s*hd|mv|audio|oficial|official))+$")
        .expect("TRAILING_QUALITY is a valid pattern")
});

/// Dividers an upload uses between the credit and the song.
static DIVIDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s+[-–—]\s+").expect("DIVIDER is a valid pattern"));

static WHITESPACE_RUN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s+").expect("whitespace run is a valid pattern"));

static DOTS_OR_UNDERSCORES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[._]+").expect("dots pattern is a valid pattern"));

/// Emoji and other pictographs. Uploads end in them often enough that leaving
/// them in poisons every search term built from the title.
static PICTOGRAPHS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[\p{Extended_Pictographic}\p{Emoji_Presentation}\u{FE0F}]")
        .expect("pictograph pattern is a valid pattern")
});

const TIDY_EDGE: [char; 8] = ['-', '–', '—', '|', '/', ',', ':', ';'];

/// Platform categories that arrive in the genre tag. "Music" is what YouTube
/// calls the whole category, so it says nothing a genre should say.
static CATEGORIES: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    HashSet::from([
        "music",
        "musica",
        "entertainment",
        "entretenimiento",
        "people & blogs",
        "people and blogs",
        "film & animation",
        "gaming",
        "education",
        "howto & style",
        "news & politics",
        "sports",
        "comedy",
        "autos & vehicles",
        "science & technology",
        "travel & events",
        "nonprofits & activism",
        "pets & animals",
    ])
});

/// Lowercase, unaccented, single-spaced — for comparing, never for display.
/// The NFD pass is what lets "Música" reach "musica"; stripping bytes instead
/// would leave the accent attached and the category unrecognised.
fn fold(value: &str) -> String {
    let decomposed: String = value.nfd().filter(|c| !is_combining_mark(*c)).collect();
    let lowered = decomposed.to_lowercase();
    let spaced = DOTS_OR_UNDERSCORES.replace_all(&lowered, " ");
    WHITESPACE_RUN.replace_all(&spaced, " ").trim().to_string()
}

/// `[̀-ͯ]`, the combining diacritical marks NFD leaves behind.
fn is_combining_mark(character: char) -> bool {
    ('\u{300}'..='\u{36F}').contains(&character)
}

fn strip_pictographs(value: &str) -> String {
    PICTOGRAPHS.replace_all(value, "").into_owned()
}

fn tidy(value: &str) -> String {
    let collapsed = WHITESPACE_RUN.replace_all(value, " ");
    collapsed
        .trim_matches(|character: char| character.is_whitespace() || TIDY_EDGE.contains(&character))
        .to_string()
}

/// Drops brackets whose content is only packaging. Scans with a depth counter
/// rather than a regex so a nested "((Official Video))" closes correctly.
fn drop_packaging(value: &str) -> String {
    let closer_for = |character: char| match character {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        _ => None,
    };

    let mut out = String::with_capacity(value.len());
    let mut depth = 0usize;
    let mut start = 0usize;
    let mut opener = '\0';
    let mut closer = '\0';

    for (index, character) in value.char_indices() {
        if depth == 0 {
            if let Some(expected) = closer_for(character) {
                depth = 1;
                start = index;
                opener = character;
                closer = expected;
                continue;
            }
            out.push(character);
            continue;
        }

        if character == opener {
            depth += 1;
        } else if character == closer {
            depth -= 1;
            if depth == 0 {
                let inner = &value[start + opener.len_utf8()..index];
                // Kept verbatim, brackets and all, when it names the recording.
                if PACKAGING.is_match(&fold(inner)) {
                    out.push(' ');
                } else {
                    out.push_str(&value[start..index + character.len_utf8()]);
                }
            }
        }
    }

    // An unclosed bracket means the title was already malformed; keep the text.
    if depth > 0 {
        out.push_str(&value[start..]);
    }
    out
}

/// Splits a credit into its lead and the names that follow a feature marker.
/// The lead is what a search wants: MusicBrainz matches "Feid" where it finds
/// nothing for "Feid, Young Miko".
fn split_features(credit: &str, marker: &Regex) -> (String, Vec<String>) {
    let mut parts: Vec<String> = marker
        .split(credit)
        .map(tidy)
        .filter(|part| !part.is_empty())
        .collect();
    if parts.is_empty() {
        return (String::new(), Vec::new());
    }
    let featured = parts.split_off(1);
    (parts.remove(0), featured)
}

/// Reads a song out of an upload title.
///
/// `fallback_artist` is the artist already on the file — usually the channel
/// name. It is used only when the title carries no credit of its own, because
/// a credit written in the title is the more specific of the two.
pub fn parse_track_name(raw: &str, fallback_artist: Option<&str>) -> ParsedTrackName {
    let fallback = {
        let tidied = tidy(fallback_artist.unwrap_or_default());
        (!tidied.is_empty()).then_some(tidied)
    };

    let mut working = strip_pictographs(raw);

    // "Artist - Song | Series" — the tail after the first bar is the uploader's
    // own labelling. Taking the first segment loses a title that genuinely uses
    // a bar as its divider, which these fields stay editable for.
    if let Some(bar) = working.find('|') {
        // JavaScript counts the head in UTF-16 units, so the threshold is
        // measured the same way rather than in bytes.
        if bar > 0 && tidy(&working[..bar]).encode_utf16().count() >= 3 {
            working = working[..bar].to_string();
        }
    }

    let dropped = tidy(&drop_packaging(&working));
    working = tidy(&TRAILING_QUALITY.replace(&dropped, ""));

    if working.is_empty() {
        return ParsedTrackName {
            title: tidy(raw),
            artist: fallback,
            featured: Vec::new(),
        };
    }

    if let Some(divider) = DIVIDER.find(&working) {
        let credit = tidy(&working[..divider.start()]);
        let song = tidy(&working[divider.end()..]);

        if !credit.is_empty() && !song.is_empty() {
            let (credit_lead, mut featured) = split_features(&credit, &FEATURE_CREDIT);
            let (song_lead, song_featured) = split_features(&song, &FEATURE_TITLE);
            featured.extend(song_featured);
            return ParsedTrackName {
                title: song_lead,
                artist: (!credit_lead.is_empty())
                    .then_some(credit_lead)
                    .or(fallback),
                featured,
            };
        }
    }

    let (title, featured) = split_features(&working, &FEATURE_TITLE);
    ParsedTrackName {
        title,
        artist: fallback,
        featured,
    }
}

/// True when a genre tag only repeats the platform's own category.
pub fn is_platform_category(genre: Option<&str>) -> bool {
    let Some(genre) = genre.filter(|value| !value.is_empty()) else {
        return false;
    };
    CATEGORIES.contains(fold(genre).as_str())
}
