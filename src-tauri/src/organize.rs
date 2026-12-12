//! Filing finished downloads into folders by what they actually are.
//!
//! Four things arrive as arguments that the TypeScript reaches for directly:
//! the output root, the ffprobe binary, the finished downloads, and the
//! recorder that writes where a file ended up. The first two are frozen from
//! the environment at import over there, and the last two come from `jobs` —
//! a module this one needs exactly four things from, none of which is worth
//! waiting for the rest of it. The plan's order is also decided here rather
//! than inherited from however the list arrived, so it is this module's
//! promise and not a side effect.
//!
//! Synchronous, like the modules it sits beside: the probe runner is
//! synchronous, and the work is one file after another by design. A command
//! layer that wants to keep a UI responsive wraps the call, rather than this
//! module spreading an async signature over work that has nothing to overlap.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::js::js_round;
use crate::spawn::{self, Outcome};
use crate::validate::format_duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OrganizeKind {
    Music,
    Movie,
    Video,
    Image,
    Archive,
    Other,
}

pub const ORGANIZE_KINDS: [OrganizeKind; 6] = [
    OrganizeKind::Music,
    OrganizeKind::Movie,
    OrganizeKind::Video,
    OrganizeKind::Image,
    OrganizeKind::Archive,
    OrganizeKind::Other,
];

/// The spelling the browser sends, which has to agree with the serde rename.
pub fn organize_kind(value: &str) -> Option<OrganizeKind> {
    ORGANIZE_KINDS
        .into_iter()
        .find(|kind| kind.as_str() == value)
}

impl OrganizeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            OrganizeKind::Music => "music",
            OrganizeKind::Movie => "movie",
            OrganizeKind::Video => "video",
            OrganizeKind::Image => "image",
            OrganizeKind::Archive => "archive",
            OrganizeKind::Other => "other",
        }
    }

    /// The folder this kind files into.
    pub fn folder(self) -> &'static str {
        match self {
            OrganizeKind::Music => "Music",
            OrganizeKind::Movie => "Movies",
            OrganizeKind::Video => "Video",
            OrganizeKind::Image => "Images",
            OrganizeKind::Archive => "Archives",
            OrganizeKind::Other => "Other",
        }
    }
}

/// Everything organized lands two levels down, under one container folder, and
/// that nesting is load-bearing rather than cosmetic. The registry walks the
/// top level of the output root and turns any folder holding a file into a job
/// of its own — so a bare `Music/` beside the job folders would come back after
/// a restart as one bogus job whose "delete" would take the whole category
/// with it. `Organized/` holds only directories, which that scan skips, and the
/// category folders are never seen by it at all.
pub const ORGANIZED_DIR_NAME: &str = "Organized";

/// Where the line between a movie and a clip falls is a judgement, not a fact,
/// so duration only proposes an answer and the user gets the last word on every
/// single file.
const MOVIE_MIN_SECONDS: f64 = 35.0 * 60.0;

const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

const ARCHIVE_EXTENSIONS: [&str; 8] = [".zip", ".rar", ".7z", ".tar", ".gz", ".tgz", ".bz2", ".xz"];

/// Codecs that carry one still frame rather than moving pictures.
const STILL_CODECS: [&str; 8] = [
    "mjpeg", "png", "webp", "bmp", "tiff", "gif", "apng", "jpeg2000",
];

/* -------------------------------------------------------------------------- */
/* Shape                                                                      */
/* -------------------------------------------------------------------------- */

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Classification {
    pub kind: OrganizeKind,
    /// What the classification was read from, in the user's words.
    pub evidence: String,
    pub duration_seconds: Option<f64>,
}

/// What this module needs to know about a download, and nothing else.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub id: String,
    pub title: String,
    pub file_size: Option<i64>,
    /// Whether the download reached the end. The pair of this and a recorded
    /// file looks redundant and is not: they are the registry's two separate
    /// conditions, and what they mean together is this module's to decide.
    pub done: bool,
    pub file_path: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanEntry {
    pub id: String,
    pub title: String,
    pub file_size: Option<i64>,
    pub kind: OrganizeKind,
    /// Whether `kind` came from the file itself or from the user overriding it.
    pub overridden: bool,
    pub evidence: String,
    /// Paths relative to the output root: nothing absolute reaches the browser.
    pub from: String,
    pub to: String,
    /// True when the file already sits where this kind would put it.
    pub settled: bool,
    /// True when the file has already been organized once. Such a file is never
    /// picked by default: its folder is where the user put it, and a fresh read
    /// of the file would otherwise keep proposing to undo an override they made.
    pub filed: bool,
    /// Why this file cannot be moved at all, or None when it can.
    pub blocked: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MoveResult {
    pub id: String,
    pub title: String,
    pub from: String,
    pub to: String,
    pub ok: bool,
    pub error: Option<String>,
}

/* -------------------------------------------------------------------------- */
/* Paths                                                                      */
/* -------------------------------------------------------------------------- */

/// Node's `path.resolve`: absolute, with `.` and `..` folded out, and without
/// asking the filesystem anything. Resolving for real would follow symlinks,
/// which is a different question and a slower one.
fn resolve(target: &Path) -> PathBuf {
    let absolute = if target.is_absolute() {
        target.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(target)
    };

    let mut out = PathBuf::new();
    for part in absolute.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// The resolved path when it sits under `root`, or None.
///
/// Compared against the root plus a separator, not the root alone: a folder
/// named `library-old` beside `library` starts with the same letters and is a
/// different place entirely.
fn inside_root(file_path: &Path, root: &Path) -> Option<PathBuf> {
    let resolved = resolve(file_path);
    let mut prefix = resolve(root).into_os_string();
    prefix.push(std::path::MAIN_SEPARATOR_STR);
    resolved
        .as_os_str()
        .as_encoded_bytes()
        .starts_with(prefix.as_os_str().as_encoded_bytes())
        .then_some(resolved)
}

fn organized_root(root: &Path) -> PathBuf {
    root.join(ORGANIZED_DIR_NAME)
}

/// Spelled relative to the root, falling back to the path itself when it is not
/// under the root — which every caller here has already ruled out.
fn relative(root: &Path, absolute: &Path) -> String {
    let resolved_root = resolve(root);
    match absolute.strip_prefix(&resolved_root) {
        Ok(rest) if rest.as_os_str().is_empty() => absolute.to_string_lossy().into_owned(),
        Ok(rest) => rest.to_string_lossy().into_owned(),
        Err(_) => absolute.to_string_lossy().into_owned(),
    }
}

fn is_file(target: &Path) -> bool {
    std::fs::metadata(target).is_ok_and(|found| found.is_file())
}

/// A name nothing is using yet, inside `dir`. `reserved` carries the names this
/// same plan has already handed out, so two files called `track.mp3` from two
/// different jobs do not both plan for the one free slot.
fn free_name(
    dir: &Path,
    file_name: &str,
    reserved: &mut HashSet<String>,
) -> Result<String, String> {
    let as_path = Path::new(file_name);
    let extension = as_path
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy()))
        .unwrap_or_default();
    let stem = as_path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();

    for attempt in 1..1000 {
        let candidate = if attempt == 1 {
            file_name.to_string()
        } else {
            format!("{stem} ({attempt}){extension}")
        };
        let key = candidate.to_lowercase();
        if !reserved.contains(&key) && !dir.join(&candidate).exists() {
            reserved.insert(key);
            return Ok(candidate);
        }
    }

    // 999 files of one name is not a real library; refusing beats guessing.
    Err(format!("Too many files already named like {file_name}."))
}

/* -------------------------------------------------------------------------- */
/* Classification                                                             */
/* -------------------------------------------------------------------------- */

/// A number, or a string spelling one. ffprobe writes both, and writes "N/A"
/// when it has nothing.
///
/// JavaScript's `Number` would also take a hex literal or a signed infinity
/// here. ffprobe emits plain decimals, and those are what this reads.
fn number_or_null(raw: Option<&Value>) -> Option<f64> {
    match raw? {
        Value::Number(number) => number.as_f64().filter(|value| value.is_finite()),
        Value::String(text) => {
            if text.is_empty() || text == "N/A" {
                return None;
            }
            text.trim()
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())
        }
        _ => None,
    }
}

fn string_or_null(raw: Option<&Value>) -> Option<String> {
    raw?.as_str()
        .filter(|text| !text.is_empty())
        .map(str::to_lowercase)
}

/// Metadata only. ffprobe never writes, and the path goes after `--`.
fn probe_json(ffprobe: &str, file_path: &Path) -> Option<String> {
    let args = [
        "-v".to_string(),
        "error".to_string(),
        "-print_format".to_string(),
        "json".to_string(),
        "-show_format".to_string(),
        "-show_streams".to_string(),
        "--".to_string(),
        file_path.to_string_lossy().into_owned(),
    ];
    match spawn::run(ffprobe, &args, PROBE_TIMEOUT) {
        Outcome::Done {
            ok: true, stdout, ..
        } => Some(stdout),
        // A refusal, a missing ffprobe and a file that took too long are one
        // answer here: nothing was read, so the name is all that is left.
        _ => None,
    }
}

fn extension_of(file_path: &Path) -> String {
    file_path
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy()).to_lowercase())
        .unwrap_or_default()
}

/// Nothing ffprobe recognises, so the name is all that is left to go on.
fn classify_by_name(file_path: &Path) -> Classification {
    let extension = extension_of(file_path);
    let spelled = if extension.is_empty() {
        "no extension"
    } else {
        &extension
    };

    if ARCHIVE_EXTENSIONS.contains(&extension.as_str()) {
        return Classification {
            kind: OrganizeKind::Archive,
            evidence: format!("Archive · {spelled}"),
            duration_seconds: None,
        };
    }
    Classification {
        kind: OrganizeKind::Other,
        evidence: format!("Not readable as media · {spelled}"),
        duration_seconds: None,
    }
}

fn joined(parts: &[Option<String>]) -> String {
    parts
        .iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .cloned()
        .collect::<Vec<_>>()
        .join(" · ")
}

/// Reads the container and the streams rather than trusting the extension: a
/// `.mp4` holding nothing but an AAC track is music, and a `.webm` of one frame
/// is a picture. The extension is consulted only when ffprobe refuses the file.
pub fn classify(ffprobe: &str, file_path: &Path) -> Classification {
    let Some(parsed) =
        probe_json(ffprobe, file_path).and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
    else {
        return classify_by_name(file_path);
    };

    let streams = parsed
        .get("streams")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if streams.is_empty() {
        return classify_by_name(file_path);
    }

    let format = parsed.get("format");
    let format_name = string_or_null(format.and_then(|f| f.get("format_name"))).unwrap_or_default();

    let kind_of = |stream: &Value| string_or_null(stream.get("codec_type"));
    let audio: Vec<&Value> = streams
        .iter()
        .filter(|stream| kind_of(stream).as_deref() == Some("audio"))
        .collect();

    // Cover art rides along in an audio file as a one-frame video stream, so a
    // tagged MP3 looks exactly like a video until the attachment is set aside.
    // Compared as a number, the way JavaScript compares it: a disposition of
    // 1.0 is the same 1.
    let video: Vec<&Value> = streams
        .iter()
        .filter(|stream| {
            kind_of(stream).as_deref() == Some("video")
                && stream
                    .get("disposition")
                    .and_then(|d| d.get("attached_pic"))
                    .and_then(Value::as_f64)
                    != Some(1.0)
        })
        .collect();

    let duration = number_or_null(format.and_then(|f| f.get("duration"))).or_else(|| {
        streams.iter().fold(None, |longest: Option<f64>, stream| {
            // Not `?`: inside a closure that answers with an Option, a stream
            // with no duration of its own would return None as the new
            // longest and throw away everything found before it.
            let Some(value) = number_or_null(stream.get("duration")) else {
                return longest;
            };
            match longest {
                Some(found) if found >= value => Some(found),
                _ => Some(value),
            }
        })
    });

    let spelled = |seconds: Option<f64>| seconds.map(|value| format_duration(Some(value)));

    if video.is_empty() && !audio.is_empty() {
        let codec = string_or_null(audio[0].get("codec_name")).unwrap_or("audio".to_string());
        let length = spelled(duration)
            .map(|text| format!(" · {text}"))
            .unwrap_or_default();
        return Classification {
            kind: OrganizeKind::Music,
            evidence: format!("Audio only · {codec}{length}"),
            duration_seconds: duration,
        };
    }

    if let Some(first) = video.first() {
        let codec = string_or_null(first.get("codec_name")).unwrap_or("video".to_string());
        let width = number_or_null(first.get("width"));
        let height = number_or_null(first.get("height"));
        // A dimension of zero is no dimension, because that is what a falsy
        // check says over there and ffprobe does report zeroes.
        let size = match (width, height) {
            (Some(w), Some(h)) if w != 0.0 && h != 0.0 => {
                Some(format!("{}×{}", js_round(w) as i64, js_round(h) as i64))
            }
            _ => None,
        };

        let frames = number_or_null(first.get("nb_frames"));
        let still = format_name.contains("image2")
            || format_name.contains("_pipe")
            || STILL_CODECS.contains(&codec.as_str())
            || (duration.is_none() && frames.is_none_or(|count| count <= 1.0));

        if still {
            return Classification {
                kind: OrganizeKind::Image,
                evidence: joined(&[Some("Still image".to_string()), Some(codec), size]),
                duration_seconds: None,
            };
        }

        let movie = duration.is_some_and(|value| value >= MOVIE_MIN_SECONDS);
        return Classification {
            kind: if movie {
                OrganizeKind::Movie
            } else {
                OrganizeKind::Video
            },
            evidence: joined(&[
                Some(if movie { "Feature length" } else { "Video" }.to_string()),
                Some(codec),
                size,
                spelled(duration),
            ]),
            duration_seconds: duration,
        };
    }

    classify_by_name(file_path)
}

/* -------------------------------------------------------------------------- */
/* Planning                                                                   */
/* -------------------------------------------------------------------------- */

/// Jobs that finished and still have a file, newest first.
fn organizable(jobs: &[Candidate]) -> Vec<&Candidate> {
    let mut found: Vec<&Candidate> = jobs
        .iter()
        .filter(|job| job.done && job.file_path.is_some())
        .collect();
    found.sort_by_key(|job| std::cmp::Reverse(job.created_at));
    found
}

fn plan_one(
    root: &Path,
    ffprobe: &str,
    job: &Candidate,
    overrides: &HashMap<String, OrganizeKind>,
    reserved: &mut HashMap<PathBuf, HashSet<String>>,
) -> PlanEntry {
    let file_path = job
        .file_path
        .as_deref()
        .expect("only jobs with a file are planned");

    let blocked = |kind, evidence: &str, from: String, why: &str| PlanEntry {
        id: job.id.clone(),
        title: job.title.clone(),
        file_size: job.file_size,
        kind,
        overridden: false,
        evidence: evidence.to_string(),
        from,
        to: String::new(),
        settled: false,
        filed: false,
        blocked: Some(why.to_string()),
    };

    let Some(source) = inside_root(Path::new(file_path), root) else {
        return blocked(
            OrganizeKind::Other,
            "Outside the output folder",
            file_path.to_string(),
            "This file sits outside the output folder, so it stays put.",
        );
    };

    if !is_file(&source) {
        return blocked(
            OrganizeKind::Other,
            "Missing",
            relative(root, &source),
            "This file is not on disk any more.",
        );
    }

    let override_kind = overrides.get(&job.id).copied();
    let read = classify(ffprobe, &source);
    let kind = override_kind.unwrap_or(read.kind);

    let destination_dir = organized_root(root).join(kind.folder());
    let settled = source.parent() == Some(resolve(&destination_dir).as_path());
    let filed = inside_root(&source, &organized_root(root)).is_some();

    let file_name = source
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();

    // A file already in its folder keeps its own name; asking for a free one
    // would answer "name (2)" and read as a pointless rename in the preview.
    let names = reserved.entry(destination_dir.clone()).or_default();
    let chosen = if settled {
        file_name.clone()
    } else {
        match free_name(&destination_dir, &file_name, names) {
            Ok(free) => free,
            Err(why) => {
                return blocked(kind, &read.evidence, relative(root, &source), &why);
            }
        }
    };

    let target = destination_dir.join(&chosen);

    PlanEntry {
        id: job.id.clone(),
        title: job.title.clone(),
        file_size: job.file_size,
        kind,
        overridden: override_kind.is_some_and(|chosen| chosen != read.kind),
        evidence: read.evidence,
        from: relative(root, &source),
        to: relative(root, &target),
        settled,
        filed,
        blocked: None,
    }
}

pub fn plan_organize(
    root: &Path,
    ffprobe: &str,
    jobs: &[Candidate],
    overrides: &HashMap<String, OrganizeKind>,
) -> Vec<PlanEntry> {
    let mut reserved: HashMap<PathBuf, HashSet<String>> = HashMap::new();

    // One at a time on purpose: `free_name` hands out names from shared state,
    // and each entry has to see what the previous one took.
    organizable(jobs)
        .into_iter()
        .map(|job| plan_one(root, ffprobe, job, overrides, &mut reserved))
        .collect()
}

/* -------------------------------------------------------------------------- */
/* Moving                                                                     */
/* -------------------------------------------------------------------------- */

/// Moves a file without ever replacing one. A rename on its own happily
/// overwrites whatever is already at the destination, so the name is first
/// claimed with an exclusive create: the kernel either hands back a new empty
/// file or refuses, which also closes the gap between checking a name is free
/// and using it. The rename then lands on a placeholder this call owns.
fn move_no_clobber(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)
        .map_err(|error| error.to_string())?;

    match std::fs::rename(from, to) {
        Ok(()) => return Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {}
        Err(error) => {
            // Only ever the empty placeholder opened above, never a real file.
            let _ = std::fs::remove_file(to);
            return Err(error.to_string());
        }
    }

    // Different filesystem, so the move has to be a copy. The source is dropped
    // only once the copy exists and measures the same, because a half-written
    // copy plus a deleted source is how files disappear for good.
    let copied = std::fs::copy(from, to).map_err(|error| error.to_string());
    let checked = copied.and_then(|_| {
        let source = std::fs::metadata(from).map_err(|error| error.to_string())?;
        let target = std::fs::metadata(to).map_err(|error| error.to_string())?;
        if source.len() != target.len() {
            return Err("The copy came out a different size.".to_string());
        }
        Ok(())
    });
    if let Err(why) = checked {
        let _ = std::fs::remove_file(to);
        return Err(why);
    }

    std::fs::remove_file(from).map_err(|error| error.to_string())
}

/// One file, moved and recorded. These two have to agree: the index holds the
/// absolute path that the history, the in-app player and "Show in Finder" all
/// read, so a file moved without the index rewritten is a file the app can no
/// longer find. The record is therefore written straight after the move, and if
/// that write fails the file goes back where it came from rather than being left
/// somewhere only the filesystem knows about.
fn move_one(
    root: &Path,
    jobs: &[Candidate],
    id: &str,
    kind: OrganizeKind,
    record: &dyn Fn(&str, &Path) -> bool,
) -> MoveResult {
    let found = jobs.iter().find(|job| job.id == id);
    let Some(job) = found.filter(|job| job.done && job.file_path.is_some()) else {
        return MoveResult {
            id: id.to_string(),
            title: found.map_or("Unknown".to_string(), |job| job.title.clone()),
            from: String::new(),
            to: String::new(),
            ok: false,
            error: Some("That download has no finished file.".to_string()),
        };
    };
    let file_path = job.file_path.as_deref().expect("filtered just above");

    let failed = |from: String, to: String, why: &str| MoveResult {
        id: id.to_string(),
        title: job.title.clone(),
        from,
        to,
        ok: false,
        error: Some(why.to_string()),
    };

    let Some(source) = inside_root(Path::new(file_path), root) else {
        return failed(
            file_path.to_string(),
            String::new(),
            "That file sits outside the output folder.",
        );
    };
    if !is_file(&source) {
        return failed(
            relative(root, &source),
            String::new(),
            "That file is not on disk any more.",
        );
    }

    let destination_dir = organized_root(root).join(kind.folder());
    if source.parent() == Some(resolve(&destination_dir).as_path()) {
        return MoveResult {
            id: id.to_string(),
            title: job.title.clone(),
            from: relative(root, &source),
            to: relative(root, &source),
            ok: true,
            error: None,
        };
    }

    let file_name = source
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let prepared = std::fs::create_dir_all(&destination_dir)
        .map_err(|error| error.to_string())
        .and_then(|()| free_name(&destination_dir, &file_name, &mut HashSet::new()));
    let target = match prepared {
        Ok(free) => destination_dir.join(free),
        Err(why) => return failed(relative(root, &source), String::new(), &why),
    };

    // Belt and braces: the destination is built from the root, but it is checked
    // against the root anyway, so no future change to the folder names can walk
    // out of it.
    if inside_root(&target, root).is_none() {
        return failed(
            relative(root, &source),
            relative(root, &target),
            "That destination is outside the output folder.",
        );
    }

    if let Err(why) = move_no_clobber(&source, &target) {
        return failed(relative(root, &source), relative(root, &target), &why);
    }

    if record(id, &target) {
        return MoveResult {
            id: id.to_string(),
            title: job.title.clone(),
            from: relative(root, &source),
            to: relative(root, &target),
            ok: true,
            error: None,
        };
    }

    match move_no_clobber(&target, &source) {
        Ok(()) => failed(
            relative(root, &source),
            relative(root, &target),
            "Could not update the download history, so the file was put back.",
        ),
        Err(_) => failed(
            relative(root, &source),
            relative(root, &target),
            &format!(
                "Could not update the download history, and the file could not be put back. It is now at {}.",
                relative(root, &target)
            ),
        ),
    }
}

/// Nothing here is implicit: the caller names every file and the folder it goes
/// to, and only job ids cross the wire, so no path from the browser is ever
/// resolved. One failure does not stop the rest, and every outcome is reported.
pub fn apply_organize(
    root: &Path,
    jobs: &[Candidate],
    requests: &[(String, OrganizeKind)],
    record: &dyn Fn(&str, &Path) -> bool,
) -> Vec<MoveResult> {
    let mut results = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();

    for (id, kind) in requests {
        if !seen.insert(id.as_str()) {
            continue;
        }
        results.push(move_one(root, jobs, id, *kind, record));
    }

    results
}
