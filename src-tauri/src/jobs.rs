//! The job registry: what was asked for, what is running, and what was written.
//!
//! Ported from `src/lib/jobs.ts`, which reads its tool name, its output folder
//! and its cookie browser from the environment as it is imported and parks the
//! registry on `globalThis`. Both of those shapes exist because a dev server
//! re-evaluates a module on every reload: a second registry would orphan a
//! download in flight, and a value frozen at import is a value the reload
//! cannot disagree about. Nothing re-evaluates a Rust module, so the frozen
//! values arrive as arguments and the registry is something a caller holds.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::gallery;
use crate::js::{js_round, slice_utf16};
use crate::playback::inside_root;
use crate::spawn::{self, Ended, Outcome};
use crate::torrent_files::reveal_on_disk;
use crate::validate::{Source, is_audio_format, parse_height, safe_filename};
use crate::zip::write_stored_zip;

/// The tool, when the environment did not name one.
pub const DEFAULT_BIN: &str = "yt-dlp";

/// Everything the registry knows lives here, so a restart can pick it back up.
pub const INDEX_NAME: &str = "index.json";

/// The built-in folder, used when nobody named one.
pub const SCRATCH_DIR: &str = ".downloads";

const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
/// Longer than any reasonable transfer; past it the tool is hung, not slow.
const JOB_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const JOB_RETENTION_MS: i64 = 6 * 60 * 60 * 1000;

/// How many characters of a tool's complaint reach the user.
const MESSAGE_LIMIT: usize = 300;

/// How far into a list one probe will read. A channel's uploads are a playlist
/// like any other, so without a bound this would enumerate everything a person
/// ever posted to answer a question about the first screenful.
const MAX_PLAYLIST_ITEMS: i64 = 500;

/// YouTube intermittently answers "Please sign in" to unauthenticated clients.
/// Pointing this at a local browser profile is yt-dlp's documented remedy, and
/// it also unlocks age-restricted items.
///
/// Deliberately not `gallery::COOKIE_BROWSERS`: that list is gallery-dl's and
/// is one shorter. Sharing them would silently drop a browser yt-dlp accepts,
/// and the difference is invisible from either file alone.
const COOKIE_BROWSERS: [&str; 9] = [
    "brave", "chrome", "chromium", "edge", "firefox", "opera", "safari", "vivaldi", "whale",
];

/// Progress is machine-parsed instead of scraped from the human progress bar,
/// which changes shape between yt-dlp versions and download strategies.
const PROGRESS_TEMPLATE: &str = "pbx|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(progress.speed)s|%(progress.eta)s";

/// The same credits yt-dlp embeds into the file, printed once the file is in
/// place so the registry can show them without reading every file back.
///
/// `j` emits one line of JSON, which is why a comma in an artist list cannot
/// be mistaken for a field break. `--print` implies both `--simulate` and
/// `--quiet`, and either one silently breaks a real download, so both are
/// turned back off at the call site.
const MUSIC_TEMPLATE: &str = "after_move:pbxmeta|%(.{track,artist,album,release_year,genre})j";

/// yt-dlp's default sort ranks codec above bitrate and prefers AV1. Since AV1
/// is the most efficient codec, at any one resolution that always lands on the
/// smallest rendition, so "best" quietly meant "lightest": 1080p AV1 at
/// 1.3 Mbps over the 1080p AVC1 at 5 Mbps sitting right next to it.
const VIDEO_SORT: [&str; 2] = ["-S", "res,br"];

/// TikTok serves the same clip twice over: an H.264 rendition and an HEVC one
/// at the same resolution, a few kbit/s apart. `res,br` picks the HEVC, which
/// is the rendition QuickTime refuses, for a difference nobody can see.
/// Elsewhere the codec marks a real quality tier, so this stays local.
const TIKTOK_SORT: [&str; 2] = ["-S", "res,vcodec:h264,br"];

/// Drops the watermarked rendition. It reports neither resolution nor bitrate
/// today, so the sort already buries it; the filter is there for the day
/// TikTok starts reporting them.
const TIKTOK_EXCLUDE_WATERMARK: &str = "[format_id!=download]";

/// A list, not a single container: yt-dlp takes the first one that can hold
/// the streams. H.264 and AAC still land in mp4, while VP9 and Opus, which
/// every rung above 1080p uses, go to mkv where they belong. Forcing mp4 on
/// them was valid but dishonest packaging.
const MERGE_CONTAINERS: &str = "mp4/mkv";

/// Writes the track credits and the cover into the file. Only for containers
/// that have somewhere to put them: WAV has no standard tag or picture block.
const EMBED_TAGS: [&str; 2] = ["--embed-metadata", "--embed-thumbnail"];

/* -------------------------------------------------------------------------- */
/* What the environment decided                                               */
/* -------------------------------------------------------------------------- */

/// The path the environment named, or the bare name. Deliberately not trimmed
/// and not checked: the TypeScript takes the variable as it stands.
pub fn ytdlp_bin(override_path: Option<&str>) -> String {
    override_path.unwrap_or(DEFAULT_BIN).to_string()
}

/// Where downloads go, and whether anything there is allowed to expire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Roots {
    pub root: PathBuf,
    pub retention: bool,
}

/// The built-in `.downloads` folder is scratch space, so it is safe to expire.
/// A folder the user named is their own library, and deleting files out of it
/// on a timer would be destructive, so retention is off the moment they choose
/// one. The two travel together because they are one decision.
pub fn roots(configured: Option<&str>, cwd: &Path) -> Roots {
    let named = configured.map(str::trim).filter(|value| !value.is_empty());
    match named {
        Some(value) => Roots {
            root: PathBuf::from(value),
            retention: false,
        },
        None => Roots {
            root: cwd.join(SCRATCH_DIR),
            retention: true,
        },
    }
}

/// The browser to take cookies from, or nothing. Matched against a fixed list
/// so the value can never inject extra flags: this is the only thing standing
/// between an environment variable and yt-dlp's command line.
pub fn cookie_browser(raw: Option<&str>) -> Option<String> {
    let value = raw?.trim().to_lowercase();
    if value.is_empty() {
        return None;
    }
    COOKIE_BROWSERS.contains(&value.as_str()).then_some(value)
}

pub fn auth_args(cookies: Option<&str>) -> Vec<String> {
    match cookie_browser(cookies) {
        Some(browser) => vec!["--cookies-from-browser".to_string(), browser],
        None => Vec::new(),
    }
}

/// What the app is running with, for the diagnostics panel.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Environment {
    pub bin: String,
    pub output_dir: String,
    pub platform: String,
    pub retention: bool,
}

pub fn describe_environment(bin: &str, roots: &Roots, platform: &str) -> Environment {
    Environment {
        bin: bin.to_string(),
        output_dir: roots.root.to_string_lossy().into_owned(),
        platform: platform.to_string(),
        retention: roots.retention,
    }
}

/* -------------------------------------------------------------------------- */
/* The record                                                                 */
/* -------------------------------------------------------------------------- */

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobStatus {
    Queued,
    Downloading,
    Processing,
    Done,
    Error,
    Canceled,
}

/// What the source said the recording is, as opposed to what the video is
/// called. yt-dlp reports these for music videos and official audio uploads,
/// and they are the only credits available before anyone looks the track up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicTags {
    pub track: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub release_year: Option<i64>,
    pub genre: Option<String>,
}

/// Which items of a multi-item post to fetch, and where a clip starts and ends.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub start: f64,
    pub end: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    pub url: String,
    /// Null for folders adopted from disk, where the origin is unknowable.
    pub source: Option<Source>,
    pub quality: Option<String>,
    /// More than one item arrives as a single zip; null means the whole link
    /// goes to yt-dlp, which is the only one of the two that trims.
    pub item_nums: Option<Vec<i64>>,
    pub clip: Option<Clip>,
    pub title: String,
    pub thumbnail: Option<String>,
    pub status: JobStatus,
    pub percent: Option<f64>,
    pub speed: Option<f64>,
    pub eta: Option<f64>,
    pub downloaded_bytes: Option<f64>,
    pub total_bytes: Option<f64>,
    pub error: Option<String>,
    pub file_path: Option<String>,
    pub file_name: Option<String>,
    pub file_size: Option<f64>,
    /// Null until an audio download reports it, and null forever for video.
    /// The tags are also written into the file itself, which stays the source
    /// of truth; this copy is what the list can show without reading files.
    pub music: Option<MusicTags>,
    pub created_at: i64,
}

/// The record without the absolute path.
///
/// Its own struct rather than a skipped field, because the stored index needs
/// the path and nothing a caller is handed may carry it. One type cannot be
/// both, and here the type is what enforces it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobView {
    pub id: String,
    pub url: String,
    pub source: Option<Source>,
    pub quality: Option<String>,
    pub item_nums: Option<Vec<i64>>,
    pub clip: Option<Clip>,
    pub title: String,
    pub thumbnail: Option<String>,
    pub status: JobStatus,
    pub percent: Option<f64>,
    pub speed: Option<f64>,
    pub eta: Option<f64>,
    pub downloaded_bytes: Option<f64>,
    pub total_bytes: Option<f64>,
    pub error: Option<String>,
    pub file_name: Option<String>,
    pub file_size: Option<f64>,
    pub music: Option<MusicTags>,
    pub created_at: i64,
}

pub fn to_view(job: &Job) -> JobView {
    JobView {
        id: job.id.clone(),
        url: job.url.clone(),
        source: job.source,
        quality: job.quality.clone(),
        item_nums: job.item_nums.clone(),
        clip: job.clip,
        title: job.title.clone(),
        thumbnail: job.thumbnail.clone(),
        status: job.status,
        percent: job.percent,
        speed: job.speed,
        eta: job.eta,
        downloaded_bytes: job.downloaded_bytes,
        total_bytes: job.total_bytes,
        error: job.error.clone(),
        file_name: job.file_name.clone(),
        file_size: job.file_size,
        music: job.music.clone(),
        created_at: job.created_at,
    }
}

/// The registry. The TypeScript parks this on `globalThis` so a hot reload
/// cannot orphan a download in flight; nothing re-evaluates a Rust module, so
/// here it is a value somebody holds.
#[derive(Debug, Default)]
pub struct Jobs {
    held: Mutex<BTreeMap<String, Job>>,
    /// Two downloads run at once and each writes the index as it goes. Without
    /// this they would share one temporary file, and the slower of the two
    /// could put an older snapshot back over a newer one.
    saving: Mutex<()>,
}

impl Jobs {
    pub fn new() -> Self {
        Self::default()
    }

    fn locked(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Job>> {
        self.held
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn get(&self, id: &str) -> Option<Job> {
        self.locked().get(id).cloned()
    }

    pub fn put(&self, job: Job) {
        self.locked().insert(job.id.clone(), job);
    }

    pub fn remove(&self, id: &str) -> bool {
        self.locked().remove(id).is_some()
    }

    /// Takes a queued job for a worker, or answers false when it is not waiting
    /// any more. One step, so a job deleted while its turn came up cannot be
    /// started on the way out.
    pub fn claim(&self, id: &str) -> bool {
        match self.locked().get_mut(id) {
            Some(job) if job.status == JobStatus::Queued => {
                job.status = JobStatus::Downloading;
                true
            }
            _ => false,
        }
    }

    /// Removes a job nothing is working on, for the same reason in one step.
    fn remove_idle(&self, id: &str) -> bool {
        let mut held = self.locked();
        match held.get(id) {
            Some(job) if !matches!(job.status, JobStatus::Downloading | JobStatus::Processing) => {
                held.remove(id);
                true
            }
            _ => false,
        }
    }

    pub fn has(&self, id: &str) -> bool {
        self.locked().contains_key(id)
    }

    /// Newest first, which is the order the list is read in.
    pub fn list(&self) -> Vec<JobView> {
        let mut all: Vec<Job> = self.locked().values().cloned().collect();
        all.sort_by_key(|job| std::cmp::Reverse(job.created_at));
        all.iter().map(to_view).collect()
    }
}

fn job_dir(root: &Path, id: &str) -> PathBuf {
    root.join(id)
}

/* -------------------------------------------------------------------------- */
/* Persistence                                                                */
/* -------------------------------------------------------------------------- */

/// Reports whether the index actually reached disk. Most callers do not care —
/// losing the index costs bookkeeping, never a file — but a caller that has
/// just moved a file needs to know, because for it an unwritten index is a
/// broken record rather than a stale one.
pub fn persist(jobs: &Jobs, root: &Path) -> bool {
    let _saving = jobs
        .saving
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let all: Vec<Job> = jobs.locked().values().cloned().collect();
    let Ok(body) = serde_json::to_string_pretty(&serde_json::json!({
        "version": 1,
        "jobs": all,
    })) else {
        return false;
    };

    if std::fs::create_dir_all(root).is_err() {
        return false;
    }
    let target = root.join(INDEX_NAME);
    let temp = root.join(format!("{INDEX_NAME}.tmp"));
    // Written aside then renamed, so a crash mid-write cannot leave a
    // half-parsed index behind.
    if std::fs::write(&temp, body).is_err() {
        return false;
    }
    std::fs::rename(&temp, &target).is_ok()
}

/// Points a job at a file that has just been moved. The index holds absolute
/// paths, so a move that is not recorded here leaves the history, the player
/// and "Show in Finder" pointing at nothing. Returns false — with the record
/// left exactly as it was — when the index could not be written, so the caller
/// can put the file back and leave disk and index agreeing with each other.
pub fn relocate_job_file(jobs: &Jobs, root: &Path, id: &str, next: &Path) -> bool {
    let Some(mut job) = jobs.get(id) else {
        return false;
    };

    let previous_path = job.file_path.clone();
    let previous_name = job.file_name.clone();

    job.file_path = Some(next.to_string_lossy().into_owned());
    job.file_name = next
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    jobs.put(job.clone());

    if persist(jobs, root) {
        return true;
    }

    job.file_path = previous_path;
    job.file_name = previous_name;
    jobs.put(job);
    false
}

/// Reads the index, recovers what the process that wrote it was doing, adopts
/// whatever folders are lying about, and expires what is too old to keep.
pub fn load(jobs: &Jobs, roots: &Roots, now: i64) {
    let root = roots.root.as_path();
    let _ = std::fs::create_dir_all(root);

    let stored: Vec<Value> = std::fs::read_to_string(root.join(INDEX_NAME))
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|parsed| parsed.get("jobs").cloned())
        .and_then(|rows| rows.as_array().cloned())
        // No index yet, or an unreadable one. Disk is the fallback truth.
        .unwrap_or_default();

    for row in stored {
        // The index is parsed, not trusted: a row with no id is not a job.
        // Here the deserializer would refuse it anyway, where the TypeScript
        // casts the row and this check is the only thing looking.
        if !row.get("id").is_some_and(Value::is_string) {
            continue;
        }
        let Ok(mut job) = serde_json::from_value::<Job>(row) else {
            continue;
        };

        // Nothing survives the process that was running it, so a job caught
        // mid flight comes back as a failure rather than a download stuck at
        // 40%. The percent is left alone: it is the last true thing known
        // about the transfer, while the speed and the time remaining describe
        // a process that no longer exists.
        if matches!(
            job.status,
            JobStatus::Queued | JobStatus::Downloading | JobStatus::Processing
        ) {
            job.status = JobStatus::Error;
            job.error = Some("Interrupted by a restart.".to_string());
            job.speed = None;
            job.eta = None;
        }

        // A finished job whose file is gone is just noise in the list.
        if job.status == JobStatus::Done {
            let there = job
                .file_path
                .as_deref()
                .is_some_and(|path| is_file(Path::new(path)));
            if !there {
                continue;
            }
        }

        jobs.put(job);
    }

    adopt_orphan_folders(jobs, root, now);
    sweep_old_jobs(jobs, roots, now);
    persist(jobs, root);
}

/// Folders written by an earlier process are real downloads the user asked
/// for, so they are taken into the list rather than deleted. Before the index
/// existed every restart stranded a folder here permanently.
fn adopt_orphan_folders(jobs: &Jobs, root: &Path, now: i64) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };

    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if jobs.has(&name) {
            continue;
        }

        let dir = entry.path();

        // Adopting is a read. A folder with nothing usable, or one that cannot
        // be read at all, is skipped and left exactly where it is. An earlier
        // version deleted it here, and since a failed read looked identical to
        // an empty folder, that removed real downloads. Deleting is now only
        // ever something the user asks for.
        let Ok(found) = largest_file_in(&dir) else {
            continue;
        };
        let Some((produced, size)) = found else {
            continue;
        };

        let created_at = std::fs::metadata(&dir)
            .ok()
            .and_then(|meta| meta.modified().ok())
            .and_then(|when| when.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|since| since.as_millis() as i64)
            .unwrap_or(now);

        jobs.put(Job {
            id: name,
            url: String::new(),
            source: None,
            quality: None,
            item_nums: None,
            clip: None,
            title: produced
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default(),
            thumbnail: None,
            status: JobStatus::Done,
            percent: Some(100.0),
            speed: None,
            eta: None,
            downloaded_bytes: None,
            total_bytes: None,
            error: None,
            file_path: Some(produced.to_string_lossy().into_owned()),
            file_name: produced
                .file_name()
                .map(|file| file.to_string_lossy().into_owned()),
            file_size: Some(size as f64),
            // An adopted file carries whatever is already inside it; the Music
            // tool reads that off disk rather than guessing here.
            music: None,
            created_at,
        });
    }
}

/// Keeps the scratch folder from growing without bound. Because every folder
/// is now tracked, this sees the ones a previous process left behind too. It
/// does nothing at all once the user has named their own output folder.
fn sweep_old_jobs(jobs: &Jobs, roots: &Roots, now: i64) {
    if !roots.retention {
        return;
    }

    let cutoff = now - JOB_RETENTION_MS;
    let expired: Vec<String> = jobs
        .locked()
        .values()
        .filter(|job| job.created_at <= cutoff)
        .filter(|job| !matches!(job.status, JobStatus::Downloading | JobStatus::Processing))
        .map(|job| job.id.clone())
        .collect();

    for id in expired {
        jobs.remove(&id);
        let _ = std::fs::remove_dir_all(job_dir(&roots.root, &id));
    }
}

fn is_file(target: &Path) -> bool {
    std::fs::metadata(target).is_ok_and(|meta| meta.is_file())
}

/// Nothing usable in the folder is `Ok(None)`. A folder that cannot be read is
/// an error instead, because collapsing those two into one value is what let a
/// cleanup step delete real downloads it had simply failed to look at.
fn largest_file_in(dir: &Path) -> std::io::Result<Option<(PathBuf, u64)>> {
    let mut best: Option<(PathBuf, u64)> = None;
    for entry in std::fs::read_dir(dir)? {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".part") || name.ends_with(".ytdl") {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        if best.as_ref().is_none_or(|(_, size)| meta.len() > *size) {
            best = Some((entry.path(), meta.len()));
        }
    }
    Ok(best)
}

/* -------------------------------------------------------------------------- */
/* The command line                                                           */
/* -------------------------------------------------------------------------- */

fn music_args(quality: &str) -> Vec<String> {
    if !is_audio_format(quality) {
        return Vec::new();
    }
    vec![
        "--no-simulate".to_string(),
        "--no-quiet".to_string(),
        "--print".to_string(),
        MUSIC_TEMPLATE.to_string(),
    ]
}

/// The single answer to "does this source rank H.264 ahead of bitrate?". Both
/// the download and the probe that labels it read it from here, because when
/// those two drifted apart the app warned that a file would not open in
/// QuickTime while downloading one that opens fine.
fn prefers_h264(source: Option<Source>) -> bool {
    source == Some(Source::Tiktok)
}

pub fn format_selector(quality: &str, source: Option<Source>) -> Vec<String> {
    let embed = EMBED_TAGS.iter().map(|flag| flag.to_string());

    // Audio modes pull an audio-only stream, so no video is ever transferred.
    match quality {
        "mp3" => {
            let mut args = vec![
                "-f".to_string(),
                "ba/b".to_string(),
                "-x".to_string(),
                "--audio-format".to_string(),
                "mp3".to_string(),
                "--audio-quality".to_string(),
                "0".to_string(),
            ];
            args.extend(embed);
            return args;
        }
        // WAV has no standard tag or picture block, and asking yt-dlp to embed
        // into one produces warnings and no tags, so this branch stays bare
        // and the Music tool says why.
        "wav" => {
            return vec![
                "-f".to_string(),
                "ba/b".to_string(),
                "-x".to_string(),
                "--audio-format".to_string(),
                "wav".to_string(),
            ];
        }
        // "best" tells yt-dlp to leave the stream as delivered. The source is
        // already lossy, so re-encoding it would only add a second generation.
        "source" => {
            let mut args = vec![
                "-f".to_string(),
                "ba/b".to_string(),
                "-x".to_string(),
                "--audio-format".to_string(),
                "best".to_string(),
            ];
            args.extend(embed);
            return args;
        }
        _ => {}
    }

    // Whatever is left is a video quality: either "best" or a height cap. The
    // height is a validated integer, so it can go straight into the filter.
    let cap = match parse_height(quality) {
        Some(height) => format!("[height<={height}]"),
        None => String::new(),
    };
    let extra = if prefers_h264(source) {
        TIKTOK_EXCLUDE_WATERMARK
    } else {
        ""
    };
    let filter = format!("{cap}{extra}");

    let selector = if filter.is_empty() {
        "bv*+ba/b".to_string()
    } else {
        // The fallback drops the height but keeps the watermark exclusion,
        // because the watermarked rendition is never what was wanted at any
        // resolution.
        format!("bv*{filter}+ba/b{filter}/bv*{extra}+ba/b{extra}")
    };

    let sort = if prefers_h264(source) {
        TIKTOK_SORT
    } else {
        VIDEO_SORT
    };

    let mut args = vec!["-f".to_string(), selector];
    args.extend(sort.iter().map(|flag| flag.to_string()));
    args.push("--merge-output-format".to_string());
    args.push(MERGE_CONTAINERS.to_string());
    args
}

/// Everything yt-dlp is handed for a download, in order.
pub fn download_args(job: &Job, dir: &Path, cookies: Option<&str>) -> Vec<String> {
    let quality = job.quality.clone().unwrap_or_else(|| "best".to_string());
    let mut args = vec![
        "--no-playlist".to_string(),
        "--no-warnings".to_string(),
        "--newline".to_string(),
        "--progress".to_string(),
        "--progress-template".to_string(),
        PROGRESS_TEMPLATE.to_string(),
        "--no-part".to_string(),
    ];
    args.extend(auth_args(cookies));
    args.push("-o".to_string());
    args.push(
        dir.join("%(title).100B [%(id)s].%(ext)s")
            .to_string_lossy()
            .into_owned(),
    );
    args.extend(format_selector(&quality, job.source));
    args.extend(music_args(&quality));

    if let Some(clip) = job.clip {
        args.push("--download-sections".to_string());
        args.push(format!(
            "*{}-{}",
            number_text(clip.start),
            number_text(clip.end)
        ));
        args.push("--force-keyframes-at-cuts".to_string());
    }

    args.push("--".to_string());
    args.push(job.url.clone());
    args
}

/// How JavaScript spells a number inside a template string, which is where
/// these two end up: a whole number carries no decimal point.
fn number_text(value: f64) -> String {
    if value.fract() == 0.0 && value.is_finite() {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

/* -------------------------------------------------------------------------- */
/* Reading a link                                                             */
/* -------------------------------------------------------------------------- */

/// One recording named by a list, before anything has been asked about it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PlaylistItem {
    pub url: String,
    pub title: String,
    pub duration: Option<f64>,
    pub thumbnail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Playlist {
    pub title: String,
    /// What the source says the whole list holds. It can exceed the items
    /// read, because a channel is a list too and some run to five figures.
    pub count: i64,
    pub items: Vec<PlaylistItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeResult {
    pub title: String,
    pub thumbnail: Option<String>,
    pub duration: Option<f64>,
    pub uploader: Option<String>,
    pub extractor: Option<String>,
    pub heights: Vec<i64>,
    /// Heights that will arrive as H.264, so macOS plays them without help.
    pub apple_native: Vec<i64>,
    /// What the source calls the recording, when it calls it anything.
    pub music: Option<MusicTags>,
    /// YouTube's own category, so music-only work can skip everything else.
    pub is_music: bool,
    /// Set when the link names a list rather than a recording. Nothing
    /// downloads a list: the caller turns it into one job per item, or
    /// declines.
    pub playlist: Option<Playlist>,
}

fn text_field(item: &Value, key: &str) -> Option<String> {
    item.get(key)
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

fn number_field(item: &Value, key: &str) -> Option<f64> {
    item.get(key).and_then(Value::as_f64)
}

fn string_or_null(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(slice_utf16(trimmed, MESSAGE_LIMIT))
    }
}

/// Reads the music credits out of anything shaped like a yt-dlp info record:
/// the full `-J` dump when probing, and the one-line JSON the download prints
/// when it finishes. `creator` is yt-dlp's older name for the same field.
pub fn read_music_tags(item: &Value) -> Option<MusicTags> {
    let year = item
        .get("release_year")
        .and_then(Value::as_f64)
        .filter(|found| found.fract() == 0.0)
        .map(|found| found as i64);

    let tags = MusicTags {
        track: string_or_null(item.get("track")),
        artist: string_or_null(item.get("artist")).or_else(|| string_or_null(item.get("creator"))),
        album: string_or_null(item.get("album")),
        release_year: year.filter(|&found| (1000..=2999).contains(&found)),
        genre: string_or_null(item.get("genre")),
    };

    // A record with nothing in it is noise, not metadata.
    let empty = tags.track.is_none()
        && tags.artist.is_none()
        && tags.album.is_none()
        && tags.release_year.is_none()
        && tags.genre.is_none();
    if empty { None } else { Some(tags) }
}

/// The smallest thumbnail on offer, because a list of five hundred of these is
/// a wall of postage stamps and the biggest file would be wasted on it.
fn smallest_thumbnail(raw: Option<&Value>) -> Option<String> {
    let entries = raw?.as_array()?;
    let mut best: Option<(String, f64)> = None;
    for entry in entries {
        let Some(url) = entry.get("url").and_then(Value::as_str) else {
            continue;
        };
        let width = number_field(entry, "width").unwrap_or(0.0);
        let height = number_field(entry, "height").unwrap_or(0.0);
        let area = width * height;
        // An unsized thumbnail is better than none, so it only loses to a
        // sized one.
        let takes = match &best {
            None => true,
            Some((_, found)) => area > 0.0 && (*found == 0.0 || area < *found),
        };
        if takes {
            best = Some((url.to_string(), area));
        }
    }
    best.map(|(url, _)| url)
}

/// QuickTime plays H.264 and little else of what YouTube serves.
fn is_apple_native_codec(vcodec: &str) -> bool {
    let codec = vcodec.to_lowercase();
    codec.starts_with("avc1") || codec.starts_with("h264")
}

/// The distinct heights this video carries, tallest first, plus the subset
/// that will actually arrive as H.264.
///
/// The second list is derived rather than assumed: whichever rendition the
/// download would pick at a given height, its codec is what the file will
/// really contain. YouTube stops offering H.264 above 1080p, which is why a 4K
/// download is VP9 or AV1 and QuickTime refuses it. TikTok is the other way
/// round — it offers both at one resolution, so `prefer_h264` decides.
fn video_heights(raw: Option<&Value>, prefer_h264: bool) -> (Vec<i64>, Vec<i64>) {
    let Some(entries) = raw.and_then(Value::as_array) else {
        return (Vec::new(), Vec::new());
    };

    /// Mirrors the sort `format_selector` will use for this source. If the two
    /// disagree, the badge describes a rendition the app is not going to fetch.
    fn wins(candidate: (f64, &str), current: (f64, &str), prefer_h264: bool) -> bool {
        if prefer_h264 {
            let candidate_native = is_apple_native_codec(candidate.1);
            if candidate_native != is_apple_native_codec(current.1) {
                return candidate_native;
            }
        }
        candidate.0 > current.0
    }

    // The rendition that would win at each height, and the codec it carries.
    let mut best: BTreeMap<i64, (f64, String)> = BTreeMap::new();

    for entry in entries {
        if !entry.is_object() {
            continue;
        }
        let vcodec = entry
            .get("vcodec")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if vcodec.is_empty() || vcodec == "none" {
            continue;
        }

        let Some(height) = number_field(entry, "height") else {
            continue;
        };
        if !height.is_finite() || height <= 0.0 {
            continue;
        }

        let rate = number_field(entry, "vbr")
            .or_else(|| number_field(entry, "tbr"))
            .unwrap_or(0.0);

        let key = js_round(height) as i64;
        let takes = match best.get(&key) {
            None => true,
            Some((found, codec)) => wins((rate, vcodec), (*found, codec.as_str()), prefer_h264),
        };
        if takes {
            best.insert(key, (rate, vcodec.to_string()));
        }
    }

    let mut heights: Vec<i64> = best.keys().copied().collect();
    heights.sort_by(|a, b| b.cmp(a));
    let apple_native = heights
        .iter()
        .copied()
        .filter(|height| {
            best.get(height)
                .is_some_and(|(_, codec)| is_apple_native_codec(codec))
        })
        .collect();

    (heights, apple_native)
}

fn describe_item(item: &Value, source: Option<Source>) -> ProbeResult {
    let (heights, apple_native) = video_heights(item.get("formats"), prefers_h264(source));
    ProbeResult {
        title: text_field(item, "title").unwrap_or_else(|| "Untitled".to_string()),
        thumbnail: text_field(item, "thumbnail")
            .or_else(|| smallest_thumbnail(item.get("thumbnails"))),
        duration: number_field(item, "duration"),
        uploader: text_field(item, "uploader").or_else(|| text_field(item, "channel")),
        extractor: text_field(item, "extractor_key"),
        music: read_music_tags(item),
        is_music: item
            .get("categories")
            .and_then(Value::as_array)
            .is_some_and(|names| {
                names.iter().any(|name| {
                    name.as_str()
                        .is_some_and(|text| text.to_lowercase() == "music")
                })
            }),
        heights,
        apple_native,
        playlist: None,
    }
}

fn first_useful_line(stderr: &str) -> Option<String> {
    // Not `gallery::first_useful_line`: that one takes any line mentioning an
    // error, where yt-dlp labels its own and the label is then stripped.
    let line = stderr
        .split('\n')
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .find(|line| line.starts_with("ERROR:") || line.starts_with("yt-dlp:"))?;
    let stripped = line
        .strip_prefix("ERROR:")
        .map(|rest| rest.trim_start())
        .unwrap_or(line);
    Some(slice_utf16(stripped, MESSAGE_LIMIT))
}

/// Runs yt-dlp in metadata-only mode. Never writes to disk.
fn probe_json(
    bin: &str,
    url: &str,
    extra: &[&str],
    cookies: Option<&str>,
) -> Result<Value, String> {
    let mut args = vec![
        "-J".to_string(),
        "--no-playlist".to_string(),
        "--no-warnings".to_string(),
    ];
    args.extend(extra.iter().map(ToString::to_string));
    args.extend(auth_args(cookies));
    args.push("--".to_string());
    args.push(url.to_string());

    let raw = match spawn::run(bin, &args, PROBE_TIMEOUT) {
        Outcome::Done {
            ok: true, stdout, ..
        } => stdout,
        Outcome::Done { stderr, .. } => {
            return Err(first_useful_line(&stderr).unwrap_or_else(|| "yt-dlp failed.".to_string()));
        }
        Outcome::Missing => return Err("yt-dlp is not installed or not on PATH.".to_string()),
        Outcome::Failed(error) => return Err(error.to_string()),
        Outcome::TimedOut => return Err("The request timed out.".to_string()),
    };

    match serde_json::from_str::<Value>(&raw) {
        Ok(value) if value.is_object() => Ok(value),
        _ => Err("Could not read that link.".to_string()),
    }
}

/// Reads a link without downloading anything, and says plainly whether it
/// names one recording or a list of them.
///
/// `--flat-playlist` is what makes the question cheap. It costs a single video
/// nothing — yt-dlp still answers with the full format ladder — while a list
/// comes back as titles and ids instead of several hundred extractions. The
/// total it reports is the list's real length even when `--playlist-end` cut
/// the reading short.
pub fn probe(
    bin: &str,
    url: &str,
    source: Option<Source>,
    cookies: Option<&str>,
) -> Result<ProbeResult, String> {
    let limit = MAX_PLAYLIST_ITEMS.to_string();
    let data = probe_json(
        bin,
        url,
        &["--flat-playlist", "--playlist-end", &limit],
        cookies,
    )?;

    let entries: Vec<&Value> = data
        .get("entries")
        .and_then(Value::as_array)
        .map(|rows| rows.iter().filter(|row| row.is_object()).collect())
        .unwrap_or_default();

    if entries.is_empty() {
        return Ok(describe_item(&data, source));
    }

    // A container holding exactly one entry is not a list in any sense a
    // person would recognise: several sources wrap a lone video that way. That
    // one is read again without the flattening, so its formats are the real
    // ones.
    if entries.len() == 1 {
        let only = entries[0];
        let full = match only.get("url").and_then(Value::as_str) {
            Some(inner) => probe_json(bin, inner, &[], cookies)?,
            None => only.clone(),
        };
        return Ok(describe_item(&full, source));
    }

    let mut items = Vec::new();
    for entry in &entries {
        let Some(url) = entry.get("url").and_then(Value::as_str) else {
            continue;
        };
        items.push(PlaylistItem {
            url: url.to_string(),
            title: text_field(entry, "title").unwrap_or_else(|| "Untitled".to_string()),
            duration: number_field(entry, "duration"),
            thumbnail: text_field(entry, "thumbnail")
                .or_else(|| smallest_thumbnail(entry.get("thumbnails"))),
        });
    }

    let count = number_field(&data, "playlist_count")
        .filter(|found| *found > 0.0)
        .map(|found| found as i64)
        .unwrap_or(items.len() as i64);

    let mut result = describe_item(&data, source);
    result.playlist = Some(Playlist {
        title: text_field(&data, "title").unwrap_or_else(|| "Untitled list".to_string()),
        count,
        items,
    });
    Ok(result)
}

/* -------------------------------------------------------------------------- */
/* Running a download                                                         */
/* -------------------------------------------------------------------------- */

/// What a line of yt-dlp's output asks the caller to do about it. The
/// TypeScript calls `emit` and `scheduleSave` from inside the reader; here the
/// reader says what happened and the caller, which holds both, acts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settle {
    /// Tell whoever is watching. Progress ticks are not worth persisting.
    Tell,
    /// Tell them, and write the index: this changed something worth keeping.
    TellAndSave,
}

fn number_or_null(raw: Option<&str>) -> Option<f64> {
    let raw = raw?;
    if raw.is_empty() || raw == "NA" || raw == "None" {
        return None;
    }
    // `Number()`, as in compress's own reader: a blank is zero, and anything
    // else that is not a number is NaN, which the finite check then refuses.
    let trimmed = raw.trim();
    let value = if trimmed.is_empty() {
        0.0
    } else {
        trimmed.parse::<f64>().unwrap_or(f64::NAN)
    };
    value.is_finite().then_some(value)
}

/// Reads one line of yt-dlp's output into the job.
pub fn handle_line(job: &mut Job, line: &str) -> Option<Settle> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(rest) = trimmed.strip_prefix("pbx|") {
        let fields: Vec<&str> = rest.split('|').collect();
        let downloaded = number_or_null(fields.first().copied());
        let total = number_or_null(fields.get(1).copied())
            .or_else(|| number_or_null(fields.get(2).copied()));

        job.downloaded_bytes = downloaded;
        job.total_bytes = total;
        job.speed = number_or_null(fields.get(3).copied());
        job.eta = number_or_null(fields.get(4).copied());
        job.percent = match (downloaded, total) {
            (Some(done), Some(whole)) if whole > 0.0 => Some((done / whole * 100.0).min(100.0)),
            _ => None,
        };
        if job.status == JobStatus::Queued {
            job.status = JobStatus::Downloading;
        }
        return Some(Settle::Tell);
    }

    if let Some(payload) = trimmed.strip_prefix("pbxmeta|") {
        // Split once: everything after the first bar is the JSON payload, so a
        // bar inside a title cannot shift the fields.
        match serde_json::from_str::<Value>(payload) {
            Ok(parsed) if parsed.is_object() => {
                job.music = read_music_tags(&parsed);
                return Some(Settle::TellAndSave);
            }
            // Unreadable credits are a missing nicety, never a failed download.
            _ => return None,
        }
    }

    // Muxing, audio extraction and clip cutting all happen after the transfer,
    // so a speed and a time remaining from the transfer would be stale numbers
    // left on screen.
    if is_post_transfer_stage(trimmed) {
        job.status = JobStatus::Processing;
        job.speed = None;
        job.eta = None;
        return Some(Settle::Tell);
    }

    None
}

/// `/^\[(Merger|ExtractAudio|VideoConvertor|Fixup\w*)\]/`. The fixup's name
/// carries a suffix that changes with the fixup, so the shape of the label is
/// what is matched rather than a fixed list.
fn is_post_transfer_stage(line: &str) -> bool {
    let Some(rest) = line.strip_prefix('[') else {
        return false;
    };
    let Some(label) = rest.split(']').next() else {
        return false;
    };
    if rest.len() == label.len() {
        return false;
    }
    if matches!(label, "Merger" | "ExtractAudio" | "VideoConvertor") {
        return true;
    }
    label
        .strip_prefix("Fixup")
        .is_some_and(|tail| tail.chars().all(|ch| ch.is_alphanumeric() || ch == '_'))
}

/// The programs a download runs, and the browser whose cookies they may read.
pub struct Tools<'a> {
    pub ytdlp: &'a str,
    pub gallery: &'a str,
    pub cookies: Option<&'a str>,
}

/// Runs the download and reports every change as it happens.
///
/// An item picked out of a post goes through gallery-dl, the only one of the
/// two that can address a carousel by position and the only one that sees
/// images at all. Everything else stays on the yt-dlp path, which is what
/// carries the resolution ladder and clip trimming.
pub fn execute(
    jobs: &Jobs,
    roots: &Roots,
    tools: &Tools<'_>,
    id: &str,
    on_change: &dyn Fn(&JobView),
) {
    let root = roots.root.as_path();
    let Some(mut job) = jobs.get(id) else { return };
    let dir = job_dir(root, id);

    let settle = |job: &Job, save: bool| {
        jobs.put(job.clone());
        on_change(&to_view(job));
        if save {
            persist(jobs, root);
        }
    };
    let fail = |job: &mut Job, why: String| {
        job.status = JobStatus::Error;
        job.error = Some(why);
        settle(job, true);
    };

    if std::fs::create_dir_all(&dir).is_err() {
        fail(&mut job, "Could not create the output folder.".to_string());
        return;
    }

    let selection = job.item_nums.clone().unwrap_or_default();
    let via_gallery = !selection.is_empty();
    let bundling = selection.len() > 1;
    // A bundle lands in a subfolder so the finished zip ends up as the only
    // file at the job's top level, which is the one the download route serves.
    let items_dir = dir.join("items");

    let (bin, name, args) = if via_gallery {
        let into = if bundling { &items_dir } else { &dir };
        let _ = std::fs::create_dir_all(into);
        let args =
            gallery::download_args(&job.url, &selection, &into.to_string_lossy(), tools.cookies);
        (tools.gallery, "gallery-dl", args)
    } else {
        let args = download_args(&job, &dir, tools.cookies);
        (tools.ytdlp, "yt-dlp", args)
    };

    job.status = JobStatus::Downloading;
    settle(&job, true);

    let ended = spawn::stream(bin, &args, JOB_TIMEOUT, &mut |line| {
        if let Some(what) = handle_line(&mut job, line) {
            settle(&job, what == Settle::TellAndSave);
        }
    });

    let failure = match ended {
        Ended::Exited { ok: true, .. } => None,
        Ended::Exited { stderr, .. } => {
            Some(first_useful_line(&stderr).unwrap_or_else(|| "The download failed.".to_string()))
        }
        Ended::Missing => Some(format!("{name} is not installed or not on PATH.")),
        Ended::Failed(error) => Some(error.to_string()),
        // Left as it was recorded, which the next launch reads back as an
        // interrupted download.
        Ended::Stopped => return,
    };
    if let Some(why) = failure {
        fail(&mut job, why);
        return;
    }

    if bundling {
        job.status = JobStatus::Processing;
        settle(&job, false);
        let target = dir.join(format!("{}.zip", safe_filename(&job.title, "items")));
        if bundle(&items_dir, &target).is_err() {
            let _ = std::fs::remove_file(&target);
            fail(
                &mut job,
                "The items downloaded but could not be bundled into a zip.".to_string(),
            );
            return;
        }
    }

    let produced = largest_file_in(&dir).ok().flatten();
    let Some((path, size)) = produced else {
        fail(&mut job, format!("{name} finished but produced no file."));
        return;
    };

    job.file_path = Some(path.to_string_lossy().into_owned());
    job.file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    job.file_size = Some(size as f64);
    job.percent = Some(100.0);
    job.speed = None;
    job.eta = None;
    job.status = JobStatus::Done;
    settle(&job, true);
}

/// Packs a folder of items into one archive, as a plain list of files rather
/// than a nest of folders no one asked for.
fn bundle(from: &Path, target: &Path) -> std::io::Result<()> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(from)?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| is_file(path))
        .collect();
    if files.is_empty() {
        return Err(std::io::Error::other("there was nothing to bundle"));
    }
    files.sort();
    write_stored_zip(target, &files)
}

/// What a new job starts as.
#[derive(Debug, Clone)]
pub struct Asked {
    pub url: String,
    pub source: Source,
    pub quality: String,
    pub item_nums: Option<Vec<i64>>,
    pub clip: Option<Clip>,
    pub title: String,
    pub thumbnail: Option<String>,
    /// Optional because the download form does not have to know about
    /// credits: an audio job reports its own as it finishes, which is also the
    /// only moment the values are known to match the file that was written.
    pub music: Option<MusicTags>,
}

/// Takes a job into the registry, queued. Running it is the caller's, where
/// the TypeScript pumps a two-at-a-time queue of its own inside one process.
pub fn create_job(jobs: &Jobs, roots: &Roots, asked: Asked, now: i64) -> Job {
    let job = Job {
        id: Uuid::new_v4().to_string(),
        url: asked.url,
        source: Some(asked.source),
        quality: Some(asked.quality),
        item_nums: asked.item_nums,
        clip: asked.clip,
        title: asked.title,
        thumbnail: asked.thumbnail,
        status: JobStatus::Queued,
        percent: None,
        speed: None,
        eta: None,
        downloaded_bytes: None,
        total_bytes: None,
        error: None,
        file_path: None,
        file_name: None,
        file_size: None,
        music: asked.music,
        created_at: now,
    };

    jobs.put(job.clone());
    persist(jobs, &roots.root);
    sweep_old_jobs(jobs, roots, now);
    job
}

/// Removes the job and everything it wrote.
pub fn delete_job(jobs: &Jobs, root: &Path, id: &str) -> bool {
    if !jobs.remove_idle(id) {
        return false;
    }
    let _ = std::fs::remove_dir_all(job_dir(root, id));
    persist(jobs, root);
    true
}

/// Opens the folder a finished file sits in, with the file selected. The path
/// comes from the registry rather than the request, and is still checked.
pub fn reveal_job(jobs: &Jobs, root: &Path, platform: &str, id: &str) -> bool {
    jobs.get(id)
        .and_then(|job| job.file_path)
        .and_then(|path| inside_root(Path::new(&path), root))
        .filter(|path| is_file(path))
        .is_some_and(|path| reveal_on_disk(platform, &path))
}
