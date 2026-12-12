//! Port of `src/lib/gallery.ts`, pinned by `tests/fixtures/media/cases.json`.
//!
//! gallery-dl reads galleries: it enumerates every item in a post, carousels
//! included, and hands video items to yt-dlp itself. yt-dlp alone cannot see
//! an image-only post at all, which is why both binaries exist.
//!
//! Where the TypeScript reads the environment at import time — the binary's
//! path, the browser to take cookies from — this takes the value as an
//! argument. The decision pinned by the fixture is the same one; how each side
//! reaches it differs on purpose, because freezing a value at load time is a
//! JavaScript module's habit and mutating a running process's environment is
//! unsound where this one runs a thread pool.

use serde::Serialize;
use serde_json::Value;
use std::time::Duration;

use crate::js::{js_round, slice_utf16};
use crate::spawn::{self, Outcome};
use crate::validate::Source;

/// Used when nothing names a path, matching `PULLBOX_GALLERYDL ?? "gallery-dl"`.
pub const DEFAULT_BIN: &str = "gallery-dl";

/// A post with many items is a few hundred requests inside gallery-dl.
const LIST_TIMEOUT: Duration = Duration::from_secs(45);

/// How much of an error message is kept. Counted in UTF-16 units, because
/// that is what the JavaScript counts.
const MESSAGE_LIMIT: usize = 300;

const GALLERY_SOURCES: [Source; 3] = [Source::Pinterest, Source::Instagram, Source::X];

const COOKIE_BROWSERS: [&str; 8] = [
    "brave", "chrome", "chromium", "edge", "firefox", "opera", "safari", "vivaldi",
];

const VIDEO_EXTENSIONS: [&str; 6] = ["mp4", "webm", "mov", "m4v", "mkv", "avi"];

/// The path the environment named, or the bare name.
///
/// Deliberately not trimmed and not checked, unlike `tools::resolve_tool_in`:
/// the TypeScript takes the variable as it stands, and a port that started
/// rejecting a blank one would answer a question this never asked.
pub fn gallery_bin(override_path: Option<&str>) -> String {
    override_path.unwrap_or(DEFAULT_BIN).to_string()
}

pub fn uses_gallery(source: Source) -> bool {
    GALLERY_SOURCES.contains(&source)
}

/// The browser to take cookies from, or nothing.
///
/// Matched against a fixed list so the value can never inject extra flags:
/// this is the only thing standing between an environment variable and
/// gallery-dl's command line.
pub fn cookie_browser(raw: Option<&str>) -> Option<String> {
    let value = raw?.trim().to_lowercase();
    if value.is_empty() {
        return None;
    }
    COOKIE_BROWSERS.contains(&value.as_str()).then_some(value)
}

/// Instagram answers an anonymous request with a redirect to its login page,
/// so without this a carousel there enumerates as zero items. Pinterest and X
/// work without it.
fn auth_args(cookies: Option<&str>) -> Vec<String> {
    match cookie_browser(cookies) {
        Some(browser) => vec!["--cookies-from-browser".to_string(), browser],
        None => Vec::new(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    Image,
    Video,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PostItem {
    /// 1-based position in the post. This is what `--range` selects on.
    pub num: i64,
    pub kind: ItemKind,
    pub extension: String,
    pub width: Option<i64>,
    pub height: Option<i64>,
    /// The media URL, used only to show a thumbnail in the picker. Video items
    /// on some sites carry a `ytdl:` handle rather than a real image, so this
    /// is `None` whenever it would not render.
    pub preview: Option<String>,
}

/// `typeof value === "number" && Number.isFinite(value) && value > 0 ?
/// Math.round(value) : null`, quirk included.
///
/// The guard tests the value *before* it rounds, so 0.4 passes `> 0` and then
/// rounds to 0. Pinned as it behaves rather than as it reads: `num` then ends
/// up at 0, which `--range` cannot select, and a port that quietly fixed it
/// would be a different program.
fn number_or_null(value: Option<&Value>) -> Option<i64> {
    // `as_f64` is None for a string, which is the point of the `typeof` test;
    // JSON cannot carry a NaN or an infinity, so `Number.isFinite` has nothing
    // left to reject.
    let number = value?.as_f64()?;
    (number > 0.0).then(|| js_round(number) as i64)
}

/// Every item a post contains, in order. An empty list means the post carries
/// nothing this tool can fetch, which is different from the request failing.
pub fn list_items(bin: &str, url: &str, cookies: Option<&str>) -> Result<Vec<PostItem>, String> {
    let mut args = vec!["--dump-json".to_string(), "--no-download".to_string()];
    args.extend(auth_args(cookies));
    // Everything after `--` is a URL, so one that starts with a dash is not
    // read as a flag.
    args.push("--".to_string());
    args.push(url.to_string());

    let raw = run(bin, &args)?;

    let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
        return Err("Could not read that post.".to_string());
    };
    let Some(rows) = parsed.as_array() else {
        return Ok(Vec::new());
    };

    let mut items: Vec<PostItem> = Vec::new();
    for row in rows {
        // Rows are [kind, url, metadata]; anything without metadata is a
        // heading, and a -1 row is gallery-dl reporting an error rather than
        // an item.
        let Some(row) = row.as_array() else { continue };
        if row.len() < 3 {
            continue;
        }
        if row[0].as_f64() == Some(-1.0) {
            let message = row[1].get("message").and_then(Value::as_str);
            return Err(match message {
                Some(text) => slice_utf16(text, MESSAGE_LIMIT),
                None => "Could not read that post.".to_string(),
            });
        }

        // A JSON array is `typeof "object"` and would pass the TypeScript's
        // guard, then fall out one line below for having no extension. Both
        // sides skip it; only the line it is skipped on differs.
        let Some(meta) = row[2].as_object() else {
            continue;
        };
        // An empty extension is falsy in the TypeScript, so it is no
        // extension at all: there would be nothing to name the file with.
        let Some(extension) = meta
            .get("extension")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
        else {
            continue;
        };

        let media_url = row[1].as_str();
        let kind = if VIDEO_EXTENSIONS.contains(&extension.to_lowercase().as_str()) {
            ItemKind::Video
        } else {
            ItemKind::Image
        };

        // A video item's own url is the video, which no <img> can render.
        // Sites that carry a poster frame expose it as display_url, so a video
        // carousel gets real thumbnails instead of a grid of placeholders.
        let poster = meta.get("display_url").and_then(Value::as_str);
        let still = match kind {
            ItemKind::Image => media_url.or(poster),
            ItemKind::Video => poster,
        };

        items.push(PostItem {
            // `?? items.length + 1` only falls back on null, so a num that
            // rounded to 0 keeps the 0.
            num: number_or_null(meta.get("num")).unwrap_or(items.len() as i64 + 1),
            kind,
            extension: extension.to_string(),
            width: number_or_null(meta.get("width")),
            height: number_or_null(meta.get("height")),
            preview: still
                .filter(|value| value.starts_with("http"))
                .map(str::to_string),
        });
    }

    Ok(items)
}

/// Downloads one item into `dir`. gallery-dl serves originals for these sites
/// by default (X is already asked for `name=orig`), so there is no quality
/// knob to turn: what comes back is the best the post holds.
pub fn download_args(url: &str, nums: &[i64], dir: &str, cookies: Option<&str>) -> Vec<String> {
    let range = nums
        .iter()
        .map(i64::to_string)
        .collect::<Vec<String>>()
        .join(",");

    let mut args = vec![
        // gallery-dl takes a comma separated list, so one run fetches the
        // whole selection instead of a process per item.
        "--range".to_string(),
        range,
        // --directory, not --dest: --dest is a base that gallery-dl then nests
        // its own site/user folders under, which puts the file where the job
        // cannot find it. --directory is the exact location.
        "--directory".to_string(),
        dir.to_string(),
        "--filename".to_string(),
        "{filename}.{extension}".to_string(),
    ];
    args.extend(auth_args(cookies));
    args.push("--".to_string());
    args.push(url.to_string());
    args
}

fn run(bin: &str, args: &[String]) -> Result<String, String> {
    match spawn::run(bin, args, LIST_TIMEOUT) {
        Outcome::Done {
            ok: true, stdout, ..
        } => Ok(stdout),
        Outcome::Done { stderr, .. } => {
            Err(first_useful_line(&stderr).unwrap_or_else(|| "gallery-dl failed.".to_string()))
        }
        Outcome::Missing => Err("gallery-dl is not installed or not on PATH.".to_string()),
        Outcome::Failed(error) => Err(error.to_string()),
        Outcome::TimedOut => Err("The request timed out.".to_string()),
    }
}

/// The first line that names an error, trimmed and cut.
///
/// First and not last, and only lines mentioning an error, so the warning
/// above it is skipped and a second error is never reached. Both spellings are
/// tested literally, which means a line shouting ERROR does not match — that
/// is what the TypeScript does.
fn first_useful_line(stderr: &str) -> Option<String> {
    stderr
        .split('\n')
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .find(|line| line.contains("error") || line.contains("Error"))
        .map(|line| slice_utf16(line, MESSAGE_LIMIT))
}
