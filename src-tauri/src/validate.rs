//! Port of `src/lib/validate.ts`, pinned by `tests/golden/expected/validate.json`.
//!
//! The TypeScript stays the source of truth until it is deleted: every
//! function here answers what it answered there, quirks included. Where the
//! two languages round or slice differently the JavaScript rule is
//! reimplemented rather than approximated, because a golden that only nearly
//! matches is a golden that will drift.

use serde::Serialize;
use url::Url;

pub const AUDIO_FORMATS: [&str; 3] = ["mp3", "wav", "source"];

const SUPPORTED_LIST: &str = "YouTube, Pinterest, Instagram, TikTok and X";

/// Standard ladder, so an odd 1082px source still reads as 1080p.
const RUNGS: [i64; 9] = [4320, 2160, 1440, 1080, 720, 480, 360, 240, 144];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Youtube,
    Pinterest,
    Instagram,
    Tiktok,
    X,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Paste {
    Source { url: String, source: Source },
    Torrent { url: String },
    Error { error: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum SourceUrl {
    Resolved { url: String, source: Source },
    Rejected { error: String },
}

/* -------------------------------------------------------------------------- */
/* JavaScript semantics                                                       */
/* -------------------------------------------------------------------------- */

/// `Math.round`: ties go toward positive infinity, not away from zero. Rust's
/// own `round` disagrees on negative halves.
fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}

/// `Number.prototype.toFixed`: ties round away from zero, where Rust's
/// `{:.N}` rounds half to even and would print "2" for 2.5.
fn to_fixed(value: f64, digits: usize) -> String {
    let factor = 10f64.powi(digits as i32);
    let scaled = value * factor;
    let rounded = if scaled < 0.0 {
        -(-scaled + 0.5).floor()
    } else {
        (scaled + 0.5).floor()
    };
    format!("{:.*}", digits, rounded / factor)
}

/// `String.prototype.slice` over ASCII, negative indices included.
fn js_slice(text: &str, start: isize, end: Option<isize>) -> &str {
    let len = text.len() as isize;
    let resolve = |index: isize| -> usize {
        if index < 0 {
            (len + index).max(0) as usize
        } else {
            index.min(len) as usize
        }
    };
    let from = resolve(start);
    let to = resolve(end.unwrap_or(len));
    if to <= from { "" } else { &text[from..to] }
}

fn all_ascii_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

/* -------------------------------------------------------------------------- */
/* Quality                                                                    */
/* -------------------------------------------------------------------------- */

pub fn is_audio_format(value: &str) -> bool {
    AUDIO_FORMATS.contains(&value)
}

/// The height a quality caps at, or None when the value is not one. `^h(\d{2,5})$`
/// with the same 16..=10000 window, so the result is always safe to drop into a
/// yt-dlp format filter.
pub fn parse_height(value: &str) -> Option<i64> {
    let digits = value.strip_prefix('h')?;
    if !(2..=5).contains(&digits.len()) || !all_ascii_digits(digits) {
        return None;
    }
    let height: i64 = digits.parse().ok()?;
    (16..=10_000).contains(&height).then_some(height)
}

pub fn height_label(height: i64) -> String {
    let rung = RUNGS
        .iter()
        .copied()
        .find(|step| height >= *step)
        .unwrap_or(height);
    match rung {
        4320 => "8K".to_string(),
        2160 => "4K".to_string(),
        other => format!("{other}p"),
    }
}

pub fn is_quality(value: Option<&str>) -> bool {
    let Some(value) = value else { return false };
    value == "best" || AUDIO_FORMATS.contains(&value) || parse_height(value).is_some()
}

/* -------------------------------------------------------------------------- */
/* Hosts and pasted links                                                     */
/* -------------------------------------------------------------------------- */

/// `^pinterest\.[a-z]{2,}(\.[a-z]{2,})?$`
fn is_pinterest_domain(host: &str) -> bool {
    let Some(rest) = host.strip_prefix("pinterest.") else {
        return false;
    };
    let labels: Vec<&str> = rest.split('.').collect();
    if labels.is_empty() || labels.len() > 2 {
        return false;
    }
    labels
        .iter()
        .all(|label| label.len() >= 2 && label.bytes().all(|b| b.is_ascii_lowercase()))
}

/// `^[a-z]{2,3}\.pinterest\.com$`
fn is_pinterest_regional(host: &str) -> bool {
    let Some(prefix) = host.strip_suffix(".pinterest.com") else {
        return false;
    };
    (2..=3).contains(&prefix.len()) && prefix.bytes().all(|b| b.is_ascii_lowercase())
}

/// Only these hosts are accepted, so the tool cannot be pointed at arbitrary
/// endpoints. `t.co` is deliberately absent: it forwards anywhere, which would
/// turn a closed host list into "any host someone wrapped in a shortener".
fn classify_host(host: &str) -> Option<Source> {
    let lowered = host.to_lowercase();
    let h = lowered.strip_prefix("www.").unwrap_or(&lowered);

    if h == "youtu.be" || h == "youtube.com" || h.ends_with(".youtube.com") {
        return Some(Source::Youtube);
    }
    if h == "pin.it" || is_pinterest_domain(h) || is_pinterest_regional(h) {
        return Some(Source::Pinterest);
    }
    if h == "instagram.com" || h == "instagr.am" || h.ends_with(".instagram.com") {
        return Some(Source::Instagram);
    }
    // vm. and vt. are TikTok's own short domains: unlike t.co they only ever
    // forward within TikTok, so they do not widen the host list.
    if h == "tiktok.com" || h.ends_with(".tiktok.com") {
        return Some(Source::Tiktok);
    }
    if h == "x.com" || h == "twitter.com" || h.ends_with(".x.com") || h.ends_with(".twitter.com") {
        return Some(Source::X);
    }
    None
}

/// `[?&]xt=urn:bt(ih|mh):` case-insensitively.
fn has_magnet_hash(link: &str) -> bool {
    let lowered = link.to_lowercase();
    lowered.match_indices("xt=urn:bt").any(|(index, _)| {
        let preceded = index > 0 && matches!(lowered.as_bytes()[index - 1], b'?' | b'&');
        let rest = &lowered[index + "xt=urn:bt".len()..];
        preceded && (rest.starts_with("ih:") || rest.starts_with("mh:"))
    })
}

/// What a pasted string turns out to be. Order matters: a magnet cannot be
/// confused with anything, but a `.torrent` URL and a YouTube URL are both
/// http(s), so the known hosts are checked first.
pub fn classify_paste(raw: Option<&str>) -> Paste {
    let too_long = Paste::Error {
        error: "That link is too long.".to_string(),
    };
    let Some(raw) = raw else {
        return Paste::Error {
            error: "Paste a link first.".to_string(),
        };
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Paste::Error {
            error: "Paste a link first.".to_string(),
        };
    }
    // The engine's own ceiling, counted in UTF-16 units the way JavaScript
    // counts a string's length.
    if trimmed.encode_utf16().count() > 4096 {
        return too_long;
    }

    if trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case("magnet:") {
        if !has_magnet_hash(trimmed) {
            return Paste::Error {
                error: "That magnet link is missing its info hash.".to_string(),
            };
        }
        return Paste::Torrent {
            url: trimmed.to_string(),
        };
    }

    let Ok(parsed) = Url::parse(trimmed) else {
        return Paste::Error {
            error: "That is not a valid link.".to_string(),
        };
    };

    if parsed.scheme() != "https" && parsed.scheme() != "http" {
        return Paste::Error {
            error: "Only http and https links are supported.".to_string(),
        };
    }

    if let Some(source) = classify_host(parsed.host_str().unwrap_or("")) {
        return Paste::Source {
            url: parsed.to_string(),
            source,
        };
    }

    // Any host may serve a .torrent file, so this is decided by the path
    // rather than by a list of hosts the way video sources are.
    if parsed.path().to_lowercase().ends_with(".torrent") {
        return Paste::Torrent {
            url: parsed.to_string(),
        };
    }

    Paste::Error {
        error: format!("Only {SUPPORTED_LIST} links, magnets and .torrent links are supported."),
    }
}

pub fn parse_source_url(raw: Option<&str>) -> SourceUrl {
    let reject = |message: &str| SourceUrl::Rejected {
        error: message.to_string(),
    };
    let Some(raw) = raw else {
        return reject("Paste a link first.");
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return reject("Paste a link first.");
    }
    if trimmed.encode_utf16().count() > 2048 {
        return reject("That link is too long.");
    }

    let Ok(parsed) = Url::parse(trimmed) else {
        return reject("That is not a valid URL.");
    };
    if parsed.scheme() != "https" && parsed.scheme() != "http" {
        return reject("Only http and https links are supported.");
    }
    match classify_host(parsed.host_str().unwrap_or("")) {
        Some(source) => SourceUrl::Resolved {
            url: parsed.to_string(),
            source,
        },
        None => reject(&format!("Only {SUPPORTED_LIST} links are supported.")),
    }
}

/* -------------------------------------------------------------------------- */
/* Timecodes                                                                  */
/* -------------------------------------------------------------------------- */

/// Formats a timecode while it is being typed: digits only, filling from the
/// right, so "400" reads as 4:00. Masking its own output must return that
/// output unchanged, or the value drifts on every keystroke.
pub fn mask_timecode(raw: &str) -> String {
    let digits: String = raw.chars().filter(char::is_ascii_digit).take(6).collect();
    if digits.is_empty() {
        return String::new();
    }

    // Zero is a real start time, so a typed 0 opens the field at 0:00 and that
    // value masks back to itself. Any other run of zeros is what deleting from
    // 0:00 leaves behind, and that reads as an empty field.
    if digits.bytes().all(|byte| byte == b'0') {
        return if digits == "0" || digits == "000" {
            "0:00".to_string()
        } else {
            String::new()
        };
    }

    let trimmed = digits.trim_start_matches('0');
    let seconds = format!("{:0>2}", js_slice(trimmed, -2, None));
    let minutes = js_slice(trimmed, -4, Some(-2));
    let hours = js_slice(trimmed, 0, Some(-4));

    if !hours.is_empty() {
        return format!("{hours}:{minutes}:{seconds}");
    }
    let minutes = if minutes.is_empty() { "0" } else { minutes };
    format!("{minutes}:{seconds}")
}

/// Accepts 45, 12:25 or 1:02:03 and returns whole seconds. Anything else is
/// rejected, so no free-form text reaches the argument list.
pub fn parse_timecode(raw: Option<&str>) -> Option<i64> {
    let value = raw?.trim();
    let parts: Vec<&str> = value.split(':').collect();
    if parts.len() > 3 {
        return None;
    }
    if !parts
        .iter()
        .all(|part| (1..=2).contains(&part.len()) && all_ascii_digits(part))
    {
        return None;
    }

    let numbers: Vec<i64> = parts.iter().filter_map(|part| part.parse().ok()).collect();
    if numbers.len() != parts.len() {
        return None;
    }
    if numbers.len() > 1 && numbers[1..].iter().any(|value| *value > 59) {
        return None;
    }

    let seconds = numbers.iter().fold(0i64, |total, part| total * 60 + part);
    (seconds <= 24 * 60 * 60).then_some(seconds)
}

/* -------------------------------------------------------------------------- */
/* Display                                                                    */
/* -------------------------------------------------------------------------- */

pub fn format_duration(total_seconds: Option<f64>) -> String {
    let Some(total) = total_seconds.filter(|value| value.is_finite()) else {
        return String::new();
    };
    let seconds = js_round(total).max(0.0) as i64;
    let h = seconds / 3600;
    let m = (seconds % 3600) / 60;
    let s = seconds % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub fn format_bytes(bytes: Option<f64>) -> String {
    let Some(bytes) = bytes.filter(|value| value.is_finite() && *value > 0.0) else {
        return String::new();
    };
    let units = ["B", "KB", "MB", "GB"];
    let mut value = bytes;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < units.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    let digits = if value >= 10.0 || unit == 0 { 0 } else { 1 };
    format!("{} {}", to_fixed(value, digits), units[unit])
}

const ILLEGAL_FILENAME_CHARS: [char; 9] = ['"', '*', '/', ':', '<', '>', '?', '\\', '|'];

/// Strips anything that could escape a directory or break a header.
pub fn safe_filename(name: &str, fallback: &str) -> String {
    let replaced: String = name
        .chars()
        .map(|character| {
            if ILLEGAL_FILENAME_CHARS.contains(&character) {
                ' '
            } else {
                character
            }
        })
        .collect();

    // `\s+` -> one space, then leading dots, then trim, in that order: the
    // TypeScript collapses before it strips, and a different order changes
    // what " ..x" becomes.
    let mut collapsed = String::with_capacity(replaced.len());
    let mut in_space = false;
    for character in replaced.chars() {
        if character.is_whitespace() {
            if !in_space {
                collapsed.push(' ');
                in_space = true;
            }
        } else {
            collapsed.push(character);
            in_space = false;
        }
    }

    let undotted = collapsed.trim_start_matches('.');
    let trimmed = undotted.trim();

    // `slice(0, 120)` counts UTF-16 units, so a title with an em dash keeps
    // the same cut here as it does in the browser.
    let units: Vec<u16> = trimmed.encode_utf16().collect();
    let cleaned = if units.len() <= 120 {
        trimmed.to_string()
    } else {
        String::from_utf16_lossy(&units[..120])
    };

    if cleaned.is_empty() {
        fallback.to_string()
    } else {
        cleaned
    }
}

/// Names the player will accept. A download can also be a zip of images or a
/// bare picture, and offering to play one of those is just a dead end.
const PLAYABLE_EXTENSIONS: [&str; 20] = [
    ".mp4", ".m4v", ".mov", ".mkv", ".webm", ".avi", ".mpg", ".mpeg", ".ts", ".flv", ".wmv",
    ".3gp", ".ogv", ".mp3", ".m4a", ".wav", ".aac", ".flac", ".opus", ".ogg",
];

/// Containers Pullbox treats as music rather than video.
pub const AUDIO_EXTENSIONS: [&str; 10] = [
    ".mp3", ".m4a", ".m4b", ".flac", ".wav", ".opus", ".ogg", ".oga", ".aiff", ".aac",
];

pub fn is_playable_file(file_name: Option<&str>) -> bool {
    let Some(name) = file_name.filter(|value| !value.is_empty()) else {
        return false;
    };
    // `lastIndexOf(".")` with only `=== -1` rejected, so a bare ".mp4" counts
    // here while `is_audio_file_name` below requires a name before the dot.
    match name.rfind('.') {
        None => false,
        Some(dot) => PLAYABLE_EXTENSIONS.contains(&name[dot..].to_lowercase().as_str()),
    }
}

pub fn is_audio_file_name(file_name: Option<&str>) -> bool {
    let Some(name) = file_name.filter(|value| !value.is_empty()) else {
        return false;
    };
    match name.rfind('.') {
        Some(dot) if dot > 0 => AUDIO_EXTENSIONS.contains(&name[dot..].to_lowercase().as_str()),
        _ => false,
    }
}
