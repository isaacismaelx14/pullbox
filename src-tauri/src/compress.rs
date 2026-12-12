//! The compressor: a file handed over by hand, probed, and re-encoded smaller.
//!
//! Nothing here expires. These are files the user put in themselves, so the
//! only thing that removes one is the user asking for it to be removed.
//!
//! What the TypeScript reads from the environment at import — the two tool
//! names and the root the jobs live under — arrives here as arguments, and the
//! registry it parks on `globalThis` is a value somebody holds. That shape is
//! there because a dev-server reload re-evaluates the module and a second
//! registry would orphan an encode in flight; nothing re-evaluates a Rust
//! module.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::compress_presets::{Analysis, is_height_cap, is_percent};
use crate::js::js_round;
use crate::spawn::{self, Outcome};
use crate::validate::safe_filename;
use crate::video_encoder::{Codec, VideoEncoder};

/** A local tool, but an unbounded write is still an unbounded write. */
pub const MAX_UPLOAD_BYTES: u64 = 4 * 1024 * 1024 * 1024;

const PROBE_TIMEOUT: Duration = Duration::from_secs(60);

/// Where the one-frame encoder probe and the encode itself part company: a
/// probe is cheap enough to wait out, an encode is not, so the encode is
/// spawned by hand to read its progress as it goes.
const ENCODE_TIMEOUT: Duration = Duration::from_secs(2 * 60 * 60);

pub const INDEX_NAME: &str = "index.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CompressStatus {
    Uploading,
    Analyzing,
    Ready,
    Encoding,
    Done,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trim {
    pub start: i64,
    pub end: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompressSettings {
    /// Share of the source bitrate to target, 10-100.
    pub percent: u32,
    pub height_cap: Option<i64>,
    pub trim: Option<Trim>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompressJob {
    pub id: String,
    /// The name the file arrived with, cleaned.
    pub file_name: String,
    pub status: CompressStatus,
    pub percent: Option<f64>,
    pub error: Option<String>,
    pub analysis: Option<Analysis>,
    pub settings: Option<CompressSettings>,
    pub input_path: PathBuf,
    pub input_size: i64,
    pub output_path: Option<PathBuf>,
    pub output_name: Option<String>,
    pub output_size: Option<i64>,
    /// The encode finished but the file did not get smaller. That is a result,
    /// not a success, and the UI is required to say so.
    pub not_smaller: bool,
    pub created_at: i64,
}

/// A job without the two paths, which is what reaches a client. Where a file
/// sits on disk is this process's business.
///
/// Its own struct rather than a serde skip, because the stored index needs the
/// paths and the view must not carry them: one type cannot be both.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompressJobView {
    pub id: String,
    pub file_name: String,
    pub status: CompressStatus,
    pub percent: Option<f64>,
    pub error: Option<String>,
    pub analysis: Option<Analysis>,
    pub settings: Option<CompressSettings>,
    pub input_size: i64,
    pub output_name: Option<String>,
    pub output_size: Option<i64>,
    pub not_smaller: bool,
    pub created_at: i64,
}

pub fn to_compress_view(job: &CompressJob) -> CompressJobView {
    CompressJobView {
        id: job.id.clone(),
        file_name: job.file_name.clone(),
        status: job.status,
        percent: job.percent,
        error: job.error.clone(),
        analysis: job.analysis.clone(),
        settings: job.settings,
        input_size: job.input_size,
        output_name: job.output_name.clone(),
        output_size: job.output_size,
        not_smaller: job.not_smaller,
        created_at: job.created_at,
    }
}

/* -------------------------------------------------------------------------- */
/* The registry                                                              */
/* -------------------------------------------------------------------------- */

#[derive(Default)]
pub struct Jobs {
    held: Mutex<HashMap<String, CompressJob>>,
}

impl Jobs {
    pub fn new() -> Self {
        Self::default()
    }

    fn locked(&self) -> std::sync::MutexGuard<'_, HashMap<String, CompressJob>> {
        self.held
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn get(&self, id: &str) -> Option<CompressJob> {
        self.locked().get(id).cloned()
    }

    pub fn put(&self, job: CompressJob) {
        self.locked().insert(job.id.clone(), job);
    }

    /// Newest first, which is the order someone compressing a handful of files
    /// wants them in: the one they just handed over, at the top.
    pub fn list(&self) -> Vec<CompressJobView> {
        let mut held: Vec<CompressJob> = self.locked().values().cloned().collect();
        held.sort_by_key(|job| std::cmp::Reverse(job.created_at));
        held.iter().map(to_compress_view).collect()
    }
}

/* -------------------------------------------------------------------------- */
/* Persistence                                                               */
/* -------------------------------------------------------------------------- */

fn index_file(root: &Path) -> PathBuf {
    root.join(INDEX_NAME)
}

/// Losing the index costs bookkeeping, never a file.
///
/// Written at the same points the TypeScript schedules a write from. Over there
/// the write is debounced by 400ms to coalesce a burst; nothing on the progress
/// path saves at all, in either language, so what the debounce coalesces is a
/// handful of calls rather than a hundred.
pub fn persist(jobs: &Jobs, root: &Path) {
    let held: Vec<CompressJob> = {
        let locked = jobs.locked();
        locked.values().cloned().collect()
    };
    let body = match serde_json::to_string_pretty(&serde_json::json!({
        "version": 1,
        "jobs": held,
    })) {
        Ok(body) => body,
        Err(_) => return,
    };
    let target = index_file(root);
    let tmp = target.with_extension("json.tmp");
    let _ = std::fs::create_dir_all(root);
    if std::fs::write(&tmp, body).is_ok() {
        let _ = std::fs::rename(&tmp, &target);
    }
}

fn is_file(target: &Path) -> bool {
    std::fs::metadata(target).is_ok_and(|meta| meta.is_file())
}

/// Reads the index, repairs what a restart interrupted, and drops what points
/// at nothing. A broken index is an empty one, never an error.
pub fn load(jobs: &Jobs, root: &Path) {
    let _ = std::fs::create_dir_all(root);

    let stored: Vec<Value> = std::fs::read_to_string(index_file(root))
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|parsed| parsed.get("jobs").and_then(Value::as_array).cloned())
        .unwrap_or_default();

    for raw in stored {
        // An index is a file on disk, and a file on disk can be anything.
        if !raw.get("id").is_some_and(Value::is_string) {
            continue;
        }
        let Ok(mut job) = serde_json::from_value::<CompressJob>(raw) else {
            continue;
        };

        // No process survives the one that was running it, so anything caught
        // mid-flight comes back as a failure rather than stuck at forty percent.
        if matches!(
            job.status,
            CompressStatus::Uploading | CompressStatus::Analyzing | CompressStatus::Encoding
        ) {
            job.status = CompressStatus::Error;
            job.error = Some("Interrupted by a restart.".to_string());
            job.percent = None;
        }

        // The input is what everything else hangs off. Without it the row is
        // pointing at nothing. The file itself is never deleted here.
        if !is_file(&job.input_path) {
            continue;
        }

        jobs.put(job);
    }

    persist(jobs, root);
}

/* -------------------------------------------------------------------------- */
/* Probing                                                                   */
/* -------------------------------------------------------------------------- */

fn first_useful_line(stderr: &str) -> Option<String> {
    let line = stderr
        .split('\n')
        .map(str::trim)
        .rfind(|line| !line.is_empty())?;
    Some(line.chars().take(300).collect())
}

/// `numberOrNull`: a finite number, or a string that reads as one.
///
/// The explicit "N/A" the TypeScript rejects is covered by the finite check —
/// `Number("N/A")` is NaN — but it names what ffprobe actually sends, which is
/// worth saying, so it is said here too.
fn number_or_null(raw: Option<&Value>) -> Option<f64> {
    match raw? {
        Value::Number(number) => number.as_f64().filter(|value| value.is_finite()),
        Value::String(text) if !text.is_empty() && text != "N/A" => {
            text.parse::<f64>().ok().filter(|value| value.is_finite())
        }
        _ => None,
    }
}

fn text_of(raw: Option<&Value>) -> Option<String> {
    raw?.as_str().map(ToString::to_string)
}

/// Metadata only. ffprobe never writes.
pub fn analyze(ffprobe: &str, file_path: &Path, size_bytes: i64) -> Result<Analysis, String> {
    let args: Vec<String> = [
        "-v",
        "error",
        "-print_format",
        "json",
        "-show_format",
        "-show_streams",
        // So a file whose name starts with a dash is a file and not an option.
        "--",
    ]
    .iter()
    .map(ToString::to_string)
    .chain(std::iter::once(file_path.to_string_lossy().into_owned()))
    .collect();

    let raw = match spawn::run(ffprobe, &args, PROBE_TIMEOUT) {
        Outcome::Done {
            ok: true, stdout, ..
        } => stdout,
        Outcome::Done { stderr, .. } => {
            return Err(first_useful_line(&stderr).unwrap_or_else(|| format!("{ffprobe} failed.")));
        }
        Outcome::Missing => {
            return Err(format!("{ffprobe} is not installed or not on PATH."));
        }
        Outcome::Failed(error) => return Err(error.to_string()),
        Outcome::TimedOut => return Err("Reading that file timed out.".to_string()),
    };

    let data: Value =
        serde_json::from_str(&raw).map_err(|_| "Could not read that file.".to_string())?;
    let streams = data
        .get("streams")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let format = data.get("format").cloned().unwrap_or(Value::Null);

    let kind = |stream: &&Value, want: &str| {
        stream.get("codec_type").and_then(Value::as_str) == Some(want)
    };
    // The first of each: a file with a cover image carries two video streams,
    // and a film with a commentary track carries two audio ones.
    let video = streams
        .iter()
        .find(|stream| kind(stream, "video"))
        .ok_or_else(|| "That file has no video track.".to_string())?;
    let audio = streams.iter().find(|stream| kind(stream, "audio"));

    let duration = number_or_null(video.get("duration"))
        .or_else(|| number_or_null(format.get("duration")))
        .unwrap_or(0.0);
    let width = number_or_null(video.get("width")).unwrap_or(0.0);
    let height = number_or_null(video.get("height")).unwrap_or(0.0);

    // The video stream's own bitrate is the number the target is a fraction of.
    // Plenty of containers omit it, and the next best truth is the file itself:
    // total bits over its duration. That slightly overstates the video share by
    // counting audio, which errs towards a larger output, not a corrupt one.
    let bitrate = number_or_null(video.get("bit_rate"))
        .or_else(|| number_or_null(format.get("bit_rate")))
        .unwrap_or_else(|| {
            if duration > 0.0 {
                js_round((size_bytes as f64 * 8.0) / duration)
            } else {
                0.0
            }
        });

    Ok(Analysis {
        codec: text_of(video.get("codec_name")).unwrap_or_else(|| "unknown".to_string()),
        width: js_round(width),
        height: js_round(height),
        duration,
        bitrate: js_round(bitrate),
        size_bytes: size_bytes as f64,
        audio_codec: audio.and_then(|stream| text_of(stream.get("codec_name"))),
        audio_bitrate: audio.and_then(|stream| number_or_null(stream.get("bit_rate"))),
    })
}

/* -------------------------------------------------------------------------- */
/* Settings                                                                  */
/* -------------------------------------------------------------------------- */

/// `Number()`, which is what the TypeScript puts a trim's two ends through.
/// Everything here arrives off a request body, where a number and the text of
/// a number look alike until something checks.
///
/// Public because `music` needs the same thing for a duration ffprobe reports
/// as text. That is a shared helper because the two originals are the same
/// `Number()` call on the same kind of loose JSON value, not because the two
/// uses happened to want a number.
pub fn js_number(raw: Option<&Value>) -> f64 {
    match raw {
        // `Number(undefined)` is NaN and `Number(null)` is zero. Conflating
        // them lets a trim with nothing in it through as a trim from zero to
        // zero, which is refused for the wrong reason rather than the right one.
        None => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Number(number)) => number.as_f64().unwrap_or(f64::NAN),
        Some(Value::Bool(flag)) => {
            if *flag {
                1.0
            } else {
                0.0
            }
        }
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                0.0
            } else {
                trimmed.parse::<f64>().unwrap_or(f64::NAN)
            }
        }
        _ => f64::NAN,
    }
}

/// Rejects anything that is not a settings object this encoder can honour.
pub fn parse_settings(raw: &Value, analysis: &Analysis) -> Result<CompressSettings, String> {
    let percent = raw.get("percent").and_then(Value::as_f64);
    if !is_percent(percent) {
        return Err("Pick a compression amount between 10% and 100%.".to_string());
    }
    let percent = percent.expect("is_percent accepted it") as u32;

    let mut height_cap = None;
    let offered = raw.get("heightCap");
    if !matches!(offered, None | Some(Value::Null)) {
        let value = offered.and_then(Value::as_f64);
        if !is_height_cap(value) {
            return Err("That is not a resolution this tool offers.".to_string());
        }
        height_cap = value.map(|value| value as i64);
    }

    let mut trim = None;
    let asked = raw.get("trim");
    if !matches!(asked, None | Some(Value::Null)) {
        let asked = asked.expect("checked above");
        let start = js_round(js_number(asked.get("start")));
        let end = js_round(js_number(asked.get("end")));
        if !start.is_finite() || !end.is_finite() || start < 0.0 || end <= start {
            return Err("The end time has to be after the start time.".to_string());
        }
        // Zero means the container refused to say how long the file is, and
        // refusing every trim on a file like that would be worse than letting
        // ffmpeg answer.
        if analysis.duration > 0.0 && start >= analysis.duration {
            return Err("The start time is past the end of the video.".to_string());
        }
        trim = Some(Trim {
            start: start as i64,
            end: end as i64,
        });
    }

    Ok(CompressSettings {
        percent,
        height_cap,
        trim,
    })
}

/* -------------------------------------------------------------------------- */
/* Encoding                                                                  */
/* -------------------------------------------------------------------------- */

/// Builds the argument array. Never a shell string: the file name, the target
/// bitrate and the timecodes are all values, and values that can be quoted are
/// values that can be escaped out of.
pub fn encode_args(
    input_path: &Path,
    output_path: &Path,
    analysis: &Analysis,
    settings: &CompressSettings,
    encoder: &VideoEncoder,
) -> Vec<String> {
    let mut args: Vec<String> = ["-y", "-v", "error", "-nostats", "-progress", "pipe:1"]
        .iter()
        .map(ToString::to_string)
        .collect();
    let mut push = |value: &str| args.push(value.to_string());

    // Before -i, so ffmpeg seeks the container instead of decoding and throwing
    // away everything ahead of the cut. On a long file that is the difference
    // between instant and a minute of wasted work.
    if let Some(trim) = settings.trim {
        push("-ss");
        push(&trim.start.to_string());
        push("-to");
        push(&trim.end.to_string());
    }

    push("-i");
    push(&input_path.to_string_lossy());

    // Whatever this machine turned out to have. Hardware H.265 where there is
    // any — measured at roughly three times the speed of libx265 for the same
    // output size, which is what makes this usable on a laptop — and software
    // H.265 otherwise.
    push("-c:v");
    push(encoder.name);

    // Required for H.265. Without hvc1 the mp4 declares the generic hev1
    // sample entry and QuickTime simply refuses to play the file it just
    // produced. H.264 needs no such help: its default avc1 tag is right.
    if encoder.codec == Codec::Hevc {
        push("-tag:v");
        push("hvc1");
    }

    // A fraction of what the source already spends, never a fixed quality
    // level. A fixed -q:v on an efficiently encoded AV1 source measured 2.3x
    // LARGER than the input, because a quality target knows nothing about how
    // many bits the source needed.
    let target =
        js_round(analysis.bitrate * (settings.percent as f64 / 100.0)).max(50_000.0) as i64;
    push("-b:v");
    push(&target.to_string());

    // Only ever a cap. Scaling a 720p source up to 1080p would cost bitrate and
    // add nothing. -2 keeps the aspect ratio on an even width, which H.265
    // needs. The height being known is implied by a positive cap being under
    // it, but is said anyway, as it is over there.
    if let Some(cap) = settings.height_cap
        && analysis.height > 0.0
        && (cap as f64) < analysis.height
    {
        push("-vf");
        push(&format!("scale=-2:{cap}"));
    }

    match analysis.audio_codec.as_deref() {
        None => push("-an"),
        // Already at or under what we would re-encode to, so a second
        // generation would cost quality and save nothing.
        Some(codec)
            if codec.to_lowercase() == "aac"
                && analysis.audio_bitrate.is_some_and(|rate| rate <= 128_000.0) =>
        {
            push("-c:a");
            push("copy");
        }
        Some(_) => {
            push("-c:a");
            push("aac");
            push("-b:a");
            push("128k");
        }
    }

    push("-movflags");
    push("+faststart");
    push(&output_path.to_string_lossy());
    args
}

/// `-progress pipe:1` emits a block of key=value lines per update. out_time_us
/// is the position reached in the output, in microseconds, which is the only
/// value here that maps onto a percentage. Older builds only carry out_time_ms,
/// which despite its name is also microseconds.
///
/// Returns the percent to report, if this line changes anything.
fn progress_of(line: &str, span: f64, held: Option<f64>) -> Option<f64> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (key, value) = match trimmed.split_once('=') {
        Some(pair) => pair,
        None => (trimmed, ""),
    };

    if key == "progress" && value == "end" {
        return Some(100.0);
    }
    if key != "out_time_us" && key != "out_time_ms" {
        return None;
    }
    if span <= 0.0 {
        return None;
    }

    let micros = number_or_null(Some(&Value::String(value.to_string())))?;
    let next = ((micros / (span * 1_000_000.0)) * 100.0).clamp(0.0, 99.0);
    // Whole percents only, so a two-hour encode does not push thousands of
    // indistinguishable events down the stream.
    if held.is_some_and(|held| next.floor() == held.floor()) {
        return None;
    }
    Some(next)
}

/// Runs one job's encode to its end, reporting every change as it goes.
///
/// The encoder is chosen by a closure, where the TypeScript calls the picker
/// inside this function: what this machine can actually run is measured, and a
/// measurement is the kind of thing that belongs to the caller here.
pub fn encode(
    jobs: &Jobs,
    root: &Path,
    ffmpeg: &str,
    id: &str,
    pick: &dyn Fn() -> Result<VideoEncoder, String>,
    on_change: &dyn Fn(&CompressJobView),
) {
    let Some(mut job) = jobs.get(id) else { return };

    job.status = CompressStatus::Encoding;
    job.percent = Some(0.0);
    job.error = None;
    job.not_smaller = false;
    job.output_path = None;
    job.output_name = None;
    job.output_size = None;

    let settle = |job: &mut CompressJob, jobs: &Jobs| {
        jobs.put(job.clone());
        on_change(&to_compress_view(job));
        persist(jobs, root);
    };

    settle(&mut job, jobs);

    let (Some(analysis), Some(settings)) = (job.analysis.clone(), job.settings) else {
        job.status = CompressStatus::Error;
        job.error = Some("That file was never analysed.".to_string());
        settle(&mut job, jobs);
        return;
    };

    let encoder = match pick() {
        Ok(encoder) => encoder,
        Err(why) => {
            job.status = CompressStatus::Error;
            job.error = Some(why);
            settle(&mut job, jobs);
            return;
        }
    };

    let dir = root.join(&job.id);
    let base = Path::new(&job.file_name)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let output_name = format!("{} (compressed).mp4", safe_filename(&base, "video"));
    let output_path = dir.join(&output_name);

    let args = encode_args(
        &job.input_path,
        &output_path,
        &analysis,
        &settings,
        &encoder,
    );

    // What the encoder will actually write, which is what progress is measured
    // against. A trimmed encode finishes at the length of the trim.
    let span = match settings.trim {
        Some(trim) => (trim.end - trim.start) as f64,
        None => analysis.duration,
    };

    let spawned = Command::new(ffmpeg)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();

    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => {
            job.status = CompressStatus::Error;
            job.error = Some(if error.kind() == std::io::ErrorKind::NotFound {
                "ffmpeg is not installed or not on PATH.".to_string()
            } else {
                error.to_string()
            });
            job.percent = None;
            settle(&mut job, jobs);
            return;
        }
    };

    let stderr = child.stderr.take().map(|pipe| {
        std::thread::spawn(move || {
            let mut held = String::new();
            let mut reader = BufReader::new(pipe);
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 0 {
                held.push_str(&line);
                line.clear();
            }
            held
        })
    });

    if let Some(stdout) = child.stdout.take() {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some(next) = progress_of(&line, span, job.percent) {
                job.percent = Some(next);
                jobs.put(job.clone());
                on_change(&to_compress_view(&job));
            }
        }
    }

    let deadline = std::time::Instant::now() + ENCODE_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if std::time::Instant::now() >= deadline => {
                let _ = child.kill();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => break None,
        }
    };

    let stderr = stderr
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();

    if !status.is_some_and(|status| status.success()) {
        job.status = CompressStatus::Error;
        job.error = Some(
            first_useful_line(&stderr).unwrap_or_else(|| "The compression failed.".to_string()),
        );
        job.percent = None;
        // A half-written output is not a result. It is also a file this process
        // created moments ago, never anything the user put there.
        let _ = std::fs::remove_file(&output_path);
        settle(&mut job, jobs);
        return;
    }

    // Exit zero is ffmpeg's opinion. The file being there is the fact.
    let Ok(meta) = std::fs::metadata(&output_path) else {
        job.status = CompressStatus::Error;
        job.error = Some("ffmpeg finished but produced no file.".to_string());
        job.percent = None;
        settle(&mut job, jobs);
        return;
    };

    job.output_path = Some(output_path);
    job.output_name = Some(output_name);
    job.output_size = Some(meta.len() as i64);
    // The guardrail. Reported, not hidden, and the file stays on disk either way.
    job.not_smaller = meta.len() as i64 >= job.input_size;
    job.percent = Some(100.0);
    job.status = CompressStatus::Done;
    settle(&mut job, jobs);
}
