//! `src/lib/music.ts`: the tag editor's reader, its writer, and the library it
//! lists.
//!
//! Everything the TypeScript freezes as it is imported — the two tool paths,
//! the output folder, the job registry, and the cache of what each file last
//! said — arrives here as an argument instead. The TypeScript needs no seam
//! because a test can replace `spawn` and `Date.now` on `globalThis` before
//! importing the module; nothing re-evaluates a Rust module, so the same
//! values have to be things somebody holds.

use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::compress::js_number;
use crate::jobs::{Job, JobStatus, Jobs, MusicTags};
use crate::validate::AUDIO_EXTENSIONS;

const FFPROBE_TIMEOUT: Duration = Duration::from_millis(20_000);
const FFMPEG_TIMEOUT: Duration = Duration::from_millis(120_000);

/// A cover is a picture, not a payload. Anything larger is a mistake.
pub const MAX_COVER_BYTES: usize = 12 * 1024 * 1024;

const MAX_TAG_LENGTH: usize = 300;

/// Far more than any local library, and still a fixed ceiling on memory.
const MAX_CACHED_FILES: usize = 2000;

/// How much of a tool's complaint is kept. The tail, because the useful line
/// of an ffmpeg failure is the last one.
const MAX_STDERR_BYTES: usize = 4000;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioTags {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    /// Kept as text because a tag can legitimately read "1998" and nothing more.
    pub year: Option<String>,
    pub genre: Option<String>,
}

/// What a container can actually hold. This is the honest answer to "will my
/// edit survive", and the UI is expected to show it rather than let someone
/// save five fields into a file that keeps none of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TagCapability {
    pub tags: bool,
    pub cover: bool,
    /// Set whenever the container is worse than it looks.
    pub note: Option<String>,
}

impl TagCapability {
    fn new(tags: bool, cover: bool, note: Option<&str>) -> Self {
        Self {
            tags,
            cover,
            note: note.map(str::to_string),
        }
    }
}

/// WAV predates tagging. ffmpeg can write a RIFF INFO chunk, which is real but
/// widely ignored, and there is nowhere at all to put a picture. Saying so is
/// the point: the alternative is handing back a file that looks tagged and is
/// not.
const WAV_NOTE: &str = "WAV stores text tags in a chunk many players ignore, \
and it cannot hold cover art at all. Download as MP3 or M4A for tags that \
travel.";

const VORBIS_NOTE: &str = "This container keeps text tags, but embedding a \
cover into it is not something ffmpeg can do by copying streams.";

const AAC_NOTE: &str = "A raw AAC stream has no tag container. Convert it to M4A first.";

const UNKNOWN_NOTE: &str = "Pullbox does not know how to tag this container.";

/// Which container holds what.
///
/// The `.mp4` row cannot be reached: the extension is looked up in
/// `AUDIO_EXTENSIONS` first, and that set has no `.mp4` in it. It stays
/// because the TypeScript has it, and it is spelled out here because the dead
/// row is invisible from either file on its own.
fn capability_of(extension: &str) -> Option<TagCapability> {
    match extension {
        ".mp3" | ".m4a" | ".m4b" | ".mp4" | ".flac" => Some(TagCapability::new(true, true, None)),
        ".wav" => Some(TagCapability::new(true, false, Some(WAV_NOTE))),
        ".opus" | ".ogg" | ".oga" | ".aiff" => {
            Some(TagCapability::new(true, false, Some(VORBIS_NOTE)))
        }
        ".aac" => Some(TagCapability::new(false, false, Some(AAC_NOTE))),
        _ => None,
    }
}

pub fn audio_extension(file_name: Option<&str>) -> Option<String> {
    let name = file_name?;
    let extension = extname(name).to_lowercase();
    if AUDIO_EXTENSIONS.contains(&extension.as_str()) {
        Some(extension)
    } else {
        None
    }
}

pub fn is_audio_file(file_name: Option<&str>) -> bool {
    audio_extension(file_name).is_some()
}

/// `path.extname`, which calls a leading dot a hidden file rather than an
/// extension and so answers with nothing at all for ".mp3".
fn extname(name: &str) -> String {
    let base = name.rsplit('/').next().unwrap_or(name);
    match base.rfind('.') {
        Some(dot) if dot > 0 => base[dot..].to_string(),
        _ => String::new(),
    }
}

pub fn tag_capability(file_name: Option<&str>) -> TagCapability {
    match audio_extension(file_name) {
        None => TagCapability::new(false, false, None),
        Some(extension) => capability_of(&extension)
            .unwrap_or_else(|| TagCapability::new(false, false, Some(UNKNOWN_NOTE))),
    }
}

/// The per-file answer, which the per-container one cannot give. An Ogg or
/// Opus file can carry a cover that yt-dlp put there as a Vorbis picture
/// comment, and ffmpeg cannot copy that through a remux: it would come out the
/// other side as a correctly tagged file with the artwork gone. Rather than
/// lose it quietly, the editor is closed for that one case and says why.
pub fn track_capability(file_name: Option<&str>, has_cover: bool) -> TagCapability {
    let base = tag_capability(file_name);
    if !base.tags || base.cover || !has_cover {
        return base;
    }

    let kind = {
        let shouted = extname(file_name.unwrap_or(""))
            .replace('.', "")
            .to_uppercase();
        if shouted.is_empty() {
            "file".to_string()
        } else {
            shouted
        }
    };
    TagCapability::new(
        false,
        false,
        Some(&format!(
            "This {kind} already carries a cover that cannot survive a \
re-tag, so Pullbox will not rewrite it. Download the track as MP3 or M4A to \
edit its credits."
        )),
    )
}

/* -------------------------------------------------------------------------- */
/* Validation                                                                 */
/* -------------------------------------------------------------------------- */

/// Tag values end up as single argv entries, never in a shell, so the real
/// risk is not injection but junk: a newline or a control byte written into a
/// file no editor can show straight again.
fn clean_text(raw: &str) -> Option<String> {
    let spaced: String = raw
        .chars()
        .map(|ch| if is_control(ch) { ' ' } else { ch })
        .collect();

    let mut collapsed = String::new();
    let mut in_space = false;
    for ch in spaced.chars() {
        if is_js_space(ch) {
            if !in_space {
                collapsed.push(' ');
            }
            in_space = true;
        } else {
            collapsed.push(ch);
            in_space = false;
        }
    }

    // Sliced by UTF-16 units, because that is what `String.prototype.slice`
    // counts and a tag may hold anything a person can type.
    let mut cut = String::new();
    let mut units = 0usize;
    for ch in collapsed.trim().chars() {
        let width = ch.len_utf16();
        if units + width > MAX_TAG_LENGTH {
            break;
        }
        units += width;
        cut.push(ch);
    }

    if cut.is_empty() { None } else { Some(cut) }
}

fn is_control(ch: char) -> bool {
    matches!(ch, '\u{0}'..='\u{1f}' | '\u{7f}')
}

/// What JavaScript's `\s` matches, which is `char::is_whitespace` plus the
/// byte-order mark.
fn is_js_space(ch: char) -> bool {
    ch.is_whitespace() || ch == '\u{feff}'
}

fn clean_tag_value(raw: Option<&Value>) -> Option<String> {
    match raw {
        Some(Value::String(text)) => clean_text(text),
        _ => None,
    }
}

/// Turns a request body into tags, or into the one sentence that says what is
/// wrong with it. A field left out is cleared, which is what an empty input in
/// the editor means.
pub fn parse_tag_patch(raw: &Value) -> Result<AudioTags, String> {
    let body = match raw {
        Value::Object(map) => map,
        _ => return Err("Malformed request.".to_string()),
    };

    let year = clean_tag_value(body.get("year"));
    if let Some(found) = year.as_deref()
        && !(found.len() == 4 && found.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return Err("Use a four-digit year, or leave it empty.".to_string());
    }

    Ok(AudioTags {
        title: clean_tag_value(body.get("title")),
        artist: clean_tag_value(body.get("artist")),
        album: clean_tag_value(body.get("album")),
        year,
        genre: clean_tag_value(body.get("genre")),
    })
}

/* -------------------------------------------------------------------------- */
/* Reading                                                                    */
/* -------------------------------------------------------------------------- */

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioFacts {
    pub tags: AudioTags,
    pub has_cover: bool,
    pub duration_seconds: Option<f64>,
}

/// Tag keys differ per container; the value we want does not.
fn pick(tags: &HashMap<String, String>, keys: &[&str]) -> Option<String> {
    for key in keys {
        let value = tags
            .get(*key)
            .map(|text| Value::String(text.clone()))
            .as_ref()
            .and_then(|value| clean_tag_value(Some(value)));
        if value.is_some() {
            return value;
        }
    }
    None
}

pub fn probe_args(file_path: &Path) -> Vec<String> {
    vec![
        "-v".into(),
        "error".into(),
        "-show_entries".into(),
        // Stream tags matter as much as format tags: Ogg and Opus keep their
        // Vorbis comments on the audio stream, so a reader that only looks at
        // the container reports a fully tagged opus as having no tags at all.
        "format=duration:format_tags:stream_tags:stream=codec_type,codec_name,disposition".into(),
        "-of".into(),
        "json".into(),
        "--".into(),
        file_path.to_string_lossy().into_owned(),
    ]
}

/// What ffprobe said, read out of its answer.
pub fn facts_from_probe(raw: &[u8]) -> Result<AudioFacts, String> {
    let parsed: Value =
        serde_json::from_slice(raw).map_err(|_| "Could not read that file.".to_string())?;

    let empty = Vec::new();
    let streams = parsed
        .get("streams")
        .and_then(Value::as_array)
        .unwrap_or(&empty);
    let audio = streams
        .iter()
        .find(|stream| stream.get("codec_type") == Some(&Value::String("audio".into())));

    // Containers disagree on case: FLAC writes ARTIST, MP4 writes artist. They
    // also disagree on where: the audio stream is read first and the container
    // overrides it, which is the order of specificity in every format here.
    let mut lower: HashMap<String, String> = HashMap::new();
    let sources = [
        audio.and_then(|stream| stream.get("tags")),
        parsed.get("format").and_then(|format| format.get("tags")),
    ];
    for source in sources {
        if let Some(Value::Object(map)) = source {
            for (key, value) in map {
                if let Value::String(text) = value {
                    lower.insert(key.to_lowercase(), text.clone());
                }
            }
        }
    }

    // Deliberately not `creation_time`: that is when the file was muxed, which
    // for anything re-tagged would read back as this year's release.
    let date = pick(&lower, &["date", "year", "tyer", "originalyear"]);

    let has_cover = streams.iter().any(|stream| {
        let attached = stream
            .get("disposition")
            .and_then(|disposition| disposition.get("attached_pic"))
            .and_then(Value::as_f64)
            == Some(1.0);
        let still = stream.get("codec_type") == Some(&Value::String("video".into()))
            && is_cover_codec(stream.get("codec_name"));
        attached || still
    });

    let duration = js_number(
        parsed
            .get("format")
            .and_then(|format| format.get("duration")),
    );

    Ok(AudioFacts {
        tags: AudioTags {
            title: pick(&lower, &["title", "inam"]),
            artist: pick(&lower, &["artist", "album_artist", "iart"]),
            album: pick(&lower, &["album", "iprd"]),
            // A tag often holds a full date; the editor only ever shows the year.
            year: date.as_deref().and_then(first_four_digits),
            genre: pick(&lower, &["genre", "ignr"]),
        },
        has_cover,
        duration_seconds: if duration.is_finite() && duration > 0.0 {
            Some(duration)
        } else {
            None
        },
    })
}

/// The first run of four digits anywhere in the text, which is what the
/// TypeScript's own expression finds.
fn first_four_digits(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    bytes
        .windows(4)
        .find(|window| window.iter().all(u8::is_ascii_digit))
        .map(|window| String::from_utf8_lossy(window).into_owned())
}

fn is_cover_codec(codec: Option<&Value>) -> bool {
    matches!(
        codec.and_then(Value::as_str),
        Some("mjpeg") | Some("png") | Some("bmp")
    )
}

pub fn read_audio_facts(ffprobe: &str, file_path: &Path) -> Result<AudioFacts, String> {
    let raw = run(ffprobe, &probe_args(file_path), FFPROBE_TIMEOUT)?;
    facts_from_probe(&raw)
}

pub struct CoverImage {
    pub bytes: Vec<u8>,
    pub content_type: &'static str,
}

pub fn cover_args(file_path: &Path) -> Vec<String> {
    vec![
        "-nostdin".into(),
        "-v".into(),
        "error".into(),
        "-i".into(),
        file_path.to_string_lossy().into_owned(),
        "-map".into(),
        "0:v:0".into(),
        "-frames:v".into(),
        "1".into(),
        "-c".into(),
        "copy".into(),
        "-f".into(),
        "image2pipe".into(),
        "-".into(),
    ]
}

/// Pulls the attached picture out without touching the file. None simply means
/// there is no cover in there, which is the common case for anything Pullbox
/// downloaded before tags were kept.
pub fn read_cover(ffprobe: &str, ffmpeg: &str, file_path: &Path) -> Option<CoverImage> {
    let facts = read_audio_facts(ffprobe, file_path).ok()?;
    if !facts.has_cover {
        return None;
    }

    let bytes = run(ffmpeg, &cover_args(file_path), FFMPEG_TIMEOUT).ok()?;
    if bytes.is_empty() {
        return None;
    }

    // The declared type is the fallback rather than the answer, because this
    // one came out of the file rather than off a request.
    let content_type = sniff_image_type(&bytes).unwrap_or("image/jpeg");
    Some(CoverImage {
        bytes,
        content_type,
    })
}

/// What the bytes actually are, whatever the server called them.
///
/// Twelve bytes is the floor for both signatures checked here, so anything
/// shorter is refused before it is read into.
pub fn sniff_image_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() < 12 {
        return None;
    }
    if bytes[0..3] == [0xff, 0xd8, 0xff] {
        return Some("image/jpeg");
    }
    if bytes[0..4] == [0x89, 0x50, 0x4e, 0x47] {
        return Some("image/png");
    }
    None
}

/* -------------------------------------------------------------------------- */
/* Writing                                                                    */
/* -------------------------------------------------------------------------- */

/// Which of ffmpeg's global keys each field maps to, in the order the
/// TypeScript's own object walks them.
const TAG_KEYS: [(&str, &str); 5] = [
    ("title", "title"),
    ("artist", "artist"),
    ("album", "album"),
    ("year", "date"),
    ("genre", "genre"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoverChange {
    Keep,
    Remove,
    Replace(Vec<u8>),
}

pub struct WriteRequest<'a> {
    pub file_path: &'a Path,
    pub file_name: &'a str,
    pub tags: &'a AudioTags,
    pub cover: CoverChange,
}

fn tag_field(tags: &AudioTags, field: &str) -> Option<String> {
    match field {
        "title" => tags.title.clone(),
        "artist" => tags.artist.clone(),
        "album" => tags.album.clone(),
        "year" => tags.year.clone(),
        "genre" => tags.genre.clone(),
        _ => None,
    }
}

pub fn write_args(
    file_path: &Path,
    target: &Path,
    cover_path: Option<&Path>,
    keep_cover: bool,
    extension: &str,
    tags: &AudioTags,
) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-nostdin".into(),
        "-v".into(),
        "error".into(),
        "-y".into(),
        "-i".into(),
        file_path.to_string_lossy().into_owned(),
    ];
    if let Some(cover) = cover_path {
        args.push("-i".into());
        args.push(cover.to_string_lossy().into_owned());
    }

    args.push("-map".into());
    args.push("0:a:0".into());
    if cover_path.is_some() {
        args.push("-map".into());
        args.push("1:v:0".into());
    } else if keep_cover {
        args.push("-map".into());
        args.push("0:v:0".into());
    }

    args.push("-c".into());
    args.push("copy".into());
    if cover_path.is_some() || keep_cover {
        args.push("-disposition:v:0".into());
        args.push("attached_pic".into());
    }
    // Without this the cover lands in an ID3v2.4 frame that Finder and the
    // Music app both decline to read.
    if extension == ".mp3" {
        args.push("-id3v2_version".into());
        args.push("3".into());
    }

    for (field, key) in TAG_KEYS {
        // An empty assignment is how ffmpeg deletes a tag, so clearing a field
        // in the editor clears it in the file.
        let value = tag_field(tags, field).unwrap_or_default();
        args.push("-metadata".into());
        args.push(format!("{key}={value}"));
    }

    args.push("--".into());
    args.push(target.to_string_lossy().into_owned());
    args
}

/// Tags are not editable in place: every one of these containers needs the
/// stream rewritten around the new header. So the whole file is remuxed beside
/// itself — stream copy, no re-encode, so the audio is bit-identical — and the
/// original is only replaced once ffmpeg has exited 0 and left something real
/// behind. A failure anywhere in here leaves the file on disk untouched.
pub fn write_audio_tags(ffprobe: &str, ffmpeg: &str, request: WriteRequest) -> Result<(), String> {
    let capability = tag_capability(Some(request.file_name));
    if !capability.tags {
        return Err(capability
            .note
            .unwrap_or_else(|| "This file cannot hold tags.".to_string()));
    }
    if matches!(request.cover, CoverChange::Replace(_)) && !capability.cover {
        return Err(capability
            .note
            .unwrap_or_else(|| "This file cannot hold cover art.".to_string()));
    }

    let extension = extname(&request.file_path.to_string_lossy()).to_lowercase();
    let directory = request
        .file_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let stamp = uuid::Uuid::new_v4().to_string();

    // Temporaries sit beside the original so the final step is a rename within
    // one filesystem, which is atomic: there is no instant where the user's
    // file is half-written or missing.
    let target = directory.join(format!(".pullbox-tag-{stamp}{extension}"));
    let cover_path = match &request.cover {
        CoverChange::Replace(_) => Some(directory.join(format!(".pullbox-cover-{stamp}"))),
        _ => None,
    };

    let existing = read_audio_facts(ffprobe, request.file_path).ok();
    let keep_cover = request.cover == CoverChange::Keep
        && existing.map(|facts| facts.has_cover).unwrap_or(false);

    // The same rule the UI shows, enforced here as well: a picture this
    // container holds but ffmpeg cannot copy is never dropped on the quiet.
    if keep_cover && !capability.cover {
        return Err(track_capability(Some(request.file_name), true)
            .note
            .unwrap_or_else(|| "This file has a cover that cannot survive a re-tag.".to_string()));
    }

    let outcome = remux(
        ffmpeg,
        &request,
        &target,
        cover_path.as_deref(),
        keep_cover,
        &extension,
    );

    // Only ever removes the temporaries this function created. The original is
    // never a candidate for deletion, on any path through here.
    if outcome.is_err() {
        let _ = std::fs::remove_file(&target);
    }
    if let Some(cover) = cover_path.as_deref() {
        let _ = std::fs::remove_file(cover);
    }

    outcome.map_err(|error| {
        first_useful_line(&error).unwrap_or_else(|| "Could not save those tags.".to_string())
    })
}

fn remux(
    ffmpeg: &str,
    request: &WriteRequest,
    target: &Path,
    cover_path: Option<&Path>,
    keep_cover: bool,
    extension: &str,
) -> Result<(), String> {
    if let (Some(cover), CoverChange::Replace(bytes)) = (cover_path, &request.cover) {
        std::fs::write(cover, bytes).map_err(|error| error.to_string())?;
    }

    let args = write_args(
        request.file_path,
        target,
        cover_path,
        keep_cover,
        extension,
        request.tags,
    );
    run(ffmpeg, &args, FFMPEG_TIMEOUT)?;

    let written = std::fs::metadata(target).map_err(|error| error.to_string())?;
    if !written.is_file() || written.len() == 0 {
        return Err("Writing the tags produced an empty file.".to_string());
    }

    std::fs::rename(target, request.file_path).map_err(|error| error.to_string())
}

/// ffmpeg talks in paragraphs; a form field needs one line.
///
/// Deliberately not `jobs::first_useful_line` or `gallery`'s: this one takes
/// the LAST useful line, because ffmpeg's closing line is the one that says
/// what went wrong, where yt-dlp labels its own and gallery-dl buries it. The
/// three look alike and are three different readers.
fn first_useful_line(message: &str) -> Option<String> {
    let line = message
        .split('\n')
        .map(str::trim)
        .rfind(|entry| !entry.is_empty())?;
    Some(line.chars().take(300).collect())
}

/* -------------------------------------------------------------------------- */
/* The library                                                                */
/* -------------------------------------------------------------------------- */

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicTrack {
    pub id: String,
    /// What the download was called, which is not what the recording is called.
    pub job_title: String,
    pub file_name: String,
    pub file_size: Option<f64>,
    pub duration_seconds: Option<f64>,
    /// Read out of the file itself, so it reflects every edit immediately.
    pub tags: AudioTags,
    /// What the source said at download time, offered as a one-click fill.
    pub source_tags: Option<MusicTags>,
    pub has_cover: bool,
    pub capability: TagCapability,
    pub created_at: i64,
}

/// A job whose file is really there and really a track.
///
/// The file name is carried out of here rather than read off the job again,
/// because resolving already refused a job whose name is not an audio name:
/// both readers in the TypeScript end theirs with `?? path.basename(...)` and
/// neither fallback can run. Saying it in the type costs nothing and makes the
/// dead branch impossible to write.
pub struct Resolved {
    pub job: Job,
    pub file_path: PathBuf,
    pub file_name: String,
}

/// Resolving an id always goes through the registry and then re-checks that the
/// path is inside the output folder, exactly as the file route does. Nothing a
/// request sends is ever joined into a path.
pub fn resolve_track(jobs: &Jobs, root: &Path, id: &str) -> Option<Resolved> {
    let job = jobs.get(id)?;
    let file_path = job.file_path.clone()?;
    if job.status != JobStatus::Done {
        return None;
    }
    let file_name = audio_extension(job.file_name.as_deref()).and(job.file_name.clone())?;

    let resolved = lexical_resolve(Path::new(&file_path));
    let root = lexical_resolve(root);

    // Spelled as a string prefix with the separator, which is what is being
    // ported: `Path::starts_with` compares whole components and would also
    // accept the output folder itself, where this refuses it.
    let mut prefix = root.to_string_lossy().into_owned();
    prefix.push(std::path::MAIN_SEPARATOR);
    if !resolved.to_string_lossy().starts_with(&prefix) {
        return None;
    }

    if !std::fs::metadata(&resolved)
        .map(|found| found.is_file())
        .unwrap_or(false)
    {
        return None;
    }

    Some(Resolved {
        job,
        file_path: resolved,
        file_name,
    })
}

/// `path.resolve`, which normalises `.` and `..` by reading the text and never
/// touches the disk. Not `canonicalize`, which follows symlinks and fails on a
/// path that is not there.
fn lexical_resolve(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[derive(Debug, Clone)]
struct CacheEntry {
    key: String,
    facts: AudioFacts,
}

/// One ffprobe per file is cheap, but the library re-reads on every poll and
/// after every save. Keying on size and mtime means an edit invalidates its own
/// entry without anything having to remember to.
///
/// In the TypeScript this map is parked on `globalThis` so it survives a
/// dev-server reload. Nothing re-evaluates a Rust module, so it is a value
/// somebody holds instead.
#[derive(Default)]
pub struct FactsCache {
    held: Mutex<(HashMap<String, CacheEntry>, VecDeque<String>)>,
}

impl FactsCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn read(&self, ffprobe: &str, file_path: &Path) -> Result<AudioFacts, String> {
        // Without a stat there is nothing to key on, so just read it.
        let key = std::fs::metadata(file_path)
            .ok()
            .and_then(|found| {
                let modified = found
                    .modified()
                    .ok()?
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()?;
                Some(format!("{}:{}", found.len(), modified.as_millis()))
            })
            .unwrap_or_default();
        let name = file_path.to_string_lossy().into_owned();

        if !key.is_empty() {
            let held = self.held.lock().expect("the facts cache is not poisoned");
            if let Some(hit) = held.0.get(&name)
                && hit.key == key
            {
                return Ok(hit.facts.clone());
            }
        }

        let facts = read_audio_facts(ffprobe, file_path)?;
        if !key.is_empty() {
            let mut held = self.held.lock().expect("the facts cache is not poisoned");
            let (entries, order) = &mut *held;
            if entries.contains_key(&name) {
                // A re-read keeps the place it already had, which is what
                // setting an existing key in a Map does.
                entries.insert(
                    name.clone(),
                    CacheEntry {
                        key,
                        facts: facts.clone(),
                    },
                );
            } else {
                // Bounded, because this map outlives every reload. The order
                // is insertion order, so the front is the one touched longest
                // ago.
                if entries.len() >= MAX_CACHED_FILES
                    && let Some(oldest) = order.pop_front()
                {
                    entries.remove(&oldest);
                }
                order.push_back(name.clone());
                entries.insert(
                    name,
                    CacheEntry {
                        key,
                        facts: facts.clone(),
                    },
                );
            }
        }
        Ok(facts)
    }

    pub fn forget(&self, file_path: &Path) {
        let name = file_path.to_string_lossy().into_owned();
        let mut held = self.held.lock().expect("the facts cache is not poisoned");
        let (entries, order) = &mut *held;
        entries.remove(&name);
        order.retain(|held| held != &name);
    }
}

fn track_of(resolved: &Resolved, facts: Option<&AudioFacts>, id: &str) -> MusicTrack {
    let has_cover = facts.map(|facts| facts.has_cover).unwrap_or(false);
    MusicTrack {
        id: id.to_string(),
        job_title: resolved.job.title.clone(),
        file_name: resolved.file_name.clone(),
        file_size: resolved.job.file_size,
        duration_seconds: facts.and_then(|facts| facts.duration_seconds),
        tags: facts.map(|facts| facts.tags.clone()).unwrap_or_default(),
        source_tags: resolved.job.music.clone(),
        has_cover,
        capability: track_capability(Some(&resolved.file_name), has_cover),
        created_at: resolved.job.created_at,
    }
}

/// Every finished download whose file is audio. A video download is not a
/// track and never appears here, which is why this filters on the produced
/// file rather than on the quality that was asked for.
pub fn list_tracks(jobs: &Jobs, root: &Path, ffprobe: &str, cache: &FactsCache) -> Vec<MusicTrack> {
    jobs.list()
        .into_iter()
        .filter(|view| view.status == JobStatus::Done && is_audio_file(view.file_name.as_deref()))
        .filter_map(|view| {
            let resolved = resolve_track(jobs, root, &view.id)?;
            // A file that cannot be probed still belongs in the list; it just
            // shows up with nothing filled in rather than taking the whole
            // view down.
            let facts = cache.read(ffprobe, &resolved.file_path).ok();
            Some(track_of(&resolved, facts.as_ref(), &view.id))
        })
        .collect()
}

pub fn describe_track(
    jobs: &Jobs,
    root: &Path,
    ffprobe: &str,
    cache: &FactsCache,
    id: &str,
) -> Option<MusicTrack> {
    let resolved = resolve_track(jobs, root, id)?;
    let facts = cache.read(ffprobe, &resolved.file_path).ok();
    Some(track_of(&resolved, facts.as_ref(), id))
}

/* -------------------------------------------------------------------------- */
/* Process plumbing                                                          */
/* -------------------------------------------------------------------------- */

/// Always an argument array, never a command string, and every call here puts
/// the file path last so a name starting with a dash cannot read as a flag.
fn run(bin: &str, args: &[String], timeout: Duration) -> Result<Vec<u8>, String> {
    use std::process::{Command, Stdio};

    let spawned = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();

    let mut child = match spawned {
        Ok(child) => child,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!(
                "{} is not installed or not on PATH.",
                basename(bin)
            ));
        }
        Err(error) => return Err(error.to_string()),
    };

    // A cover stream is bounded; a corrupt file claiming otherwise is not
    // allowed to fill memory, so the read stops and the child is killed.
    let overflowed = Arc::new(AtomicBool::new(false));
    let counted = Arc::new(AtomicUsize::new(0));
    let stdout = child.stdout.take().map(|mut pipe| {
        let overflowed = Arc::clone(&overflowed);
        let counted = Arc::clone(&counted);
        std::thread::spawn(move || {
            let mut held: Vec<u8> = Vec::new();
            let mut buffer = [0u8; 65536];
            loop {
                match pipe.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        if counted.fetch_add(read, Ordering::SeqCst) + read > MAX_COVER_BYTES {
                            overflowed.store(true, Ordering::SeqCst);
                            break;
                        }
                        held.extend_from_slice(&buffer[..read]);
                    }
                }
            }
            held
        })
    });

    let stderr = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut held = String::new();
            let mut buffer = [0u8; 8192];
            while let Ok(read) = pipe.read(&mut buffer) {
                if read == 0 {
                    break;
                }
                held.push_str(&String::from_utf8_lossy(&buffer[..read]));
                if held.len() > MAX_STDERR_BYTES {
                    let cut = held.len() - MAX_STDERR_BYTES;
                    held = held
                        .char_indices()
                        .find(|(at, _)| *at >= cut)
                        .map(|(at, _)| held[at..].to_string())
                        .unwrap_or_default();
                }
            }
            held
        })
    });

    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let status = loop {
        if overflowed.load(Ordering::SeqCst) {
            let _ = child.kill();
        }
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                timed_out = true;
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(_) => break None,
        }
    };

    let out = stdout
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    let complaint = stderr
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();

    if timed_out {
        return Err("That took too long and was stopped.".to_string());
    }
    if status.map(|status| status.success()).unwrap_or(false) && !overflowed.load(Ordering::SeqCst)
    {
        return Ok(out);
    }
    Err(if complaint.is_empty() {
        format!("{} failed.", basename(bin))
    } else {
        complaint
    })
}

fn basename(bin: &str) -> String {
    Path::new(bin)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| bin.to_string())
}
