//! Deciding how a downloaded file should be played, and answering for the one
//! that can be played as it is.
//!
//! WebKit, which is the webview the desktop build runs in, cannot open a
//! Matroska container at all and cannot decode VP9 or AV1 — exactly what this
//! app writes above 1080p. So a file is either handed over untouched, when the
//! webview can already play it, or re-encoded to H.264 on the way out.
//!
//! What is here is the deciding, the handing over, and the sending of a player
//! to an HLS session for anything the webview cannot play as it is. See `hls`
//! for why a piped fragmented mp4 cannot work: the webview demands a `206` on
//! every media request, and a live encode has no length to range over.
//!
//! The answer to a direct request is described rather than sent: a status, the
//! headers, and which bytes belong in the body. The transport is the caller's,
//! and a module that decided and sent at once could not be asked what it would
//! have decided.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::hls::Sessions;
use crate::spawn::{self, Outcome};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlaybackMode {
    Direct,
    Transcode,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackPlan {
    pub mode: PlaybackMode,
    /// Seconds, or None when the container would not say.
    pub duration: Option<f64>,
    /// What the transcode will aim for, in kbit/s. None on the direct path.
    pub video_bitrate_kbps: Option<i64>,
}

const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

/// Containers WebKit opens. Read from the name, which is the honest answer.
static DIRECT_VIDEO_CONTAINERS: LazyLock<HashSet<&str>> =
    LazyLock::new(|| HashSet::from([".mp4", ".m4v", ".mov"]));
static DIRECT_AUDIO_CONTAINERS: LazyLock<HashSet<&str>> =
    LazyLock::new(|| HashSet::from([".mp3", ".m4a", ".wav"]));
static DIRECT_VIDEO_CODECS: LazyLock<HashSet<&str>> =
    LazyLock::new(|| HashSet::from(["h264", "hevc"]));
static DIRECT_AUDIO_CODECS: LazyLock<HashSet<&str>> =
    LazyLock::new(|| HashSet::from(["aac", "mp3", "alac"]));

fn content_type_for(extension: &str) -> &'static str {
    match extension {
        ".mp4" | ".m4v" => "video/mp4",
        ".mov" => "video/quicktime",
        ".mp3" => "audio/mpeg",
        ".m4a" => "audio/mp4",
        ".wav" => "audio/wav",
        _ => "application/octet-stream",
    }
}

/* -------------------------------------------------------------------------- */
/* Paths                                                                      */
/* -------------------------------------------------------------------------- */

/// What Node's `path.resolve` gives: an absolute path with `.` and `..` folded
/// away textually, and no question asked of the filesystem. A symlink is left
/// pointing wherever it points.
pub(crate) fn resolve(target: &Path) -> PathBuf {
    let absolute = if target.is_absolute() {
        target.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(target)
    };

    let mut folded = PathBuf::new();
    for part in absolute.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                folded.pop();
            }
            other => folded.push(other),
        }
    }
    folded
}

/// Keeps the containment check in one place so no caller can drift from the
/// download and compression `file` routes it was copied from.
///
/// The separator is part of the prefix on purpose. Without it a folder whose
/// name merely begins with the root's — `Downloads-evil` beside `Downloads` —
/// would read as being inside it.
pub fn inside_root(file_path: &Path, root: &Path) -> Option<PathBuf> {
    let resolved = resolve(file_path);
    let mut prefix = resolve(root).into_os_string();
    prefix.push(std::path::MAIN_SEPARATOR_STR);
    resolved
        .as_os_str()
        .as_encoded_bytes()
        .starts_with(prefix.as_os_str().as_encoded_bytes())
        .then_some(resolved)
}

/* -------------------------------------------------------------------------- */
/* Probing                                                                    */
/* -------------------------------------------------------------------------- */

/// A cover embedded in an MP3 or M4A is carried as a video stream of one PNG or
/// JPEG frame. Counting it as video makes an ordinary song look like a video in
/// an audio container, which sends it down the transcode path — so the better
/// the artwork, the worse the playback. ffmpeg marks these with attached_pic.
///
/// Read as a number, not as an integer: JSON holds 1 and 1.0 as the same
/// number, and a reader that asks for an integer gets nothing from 1.0.
fn is_attached_picture(stream: &Value) -> bool {
    stream
        .get("disposition")
        .and_then(|disposition| disposition.get("attached_pic"))
        .and_then(Value::as_f64)
        == Some(1.0)
}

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
        _ => None,
    }
}

fn extension_of(file_path: &Path) -> String {
    file_path
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy()).to_lowercase())
        .unwrap_or_default()
}

/// A 480p clip gets nothing out of a 6000k ceiling, so the target is the lower
/// of what the height warrants and what the source actually carries.
fn target_bitrate_kbps(height: f64, source_bitrate: f64) -> i64 {
    let by_height = if height >= 2000.0 {
        6000
    } else if height >= 1400.0 {
        4500
    } else if height >= 1000.0 {
        3000
    } else if height >= 700.0 {
        1800
    } else {
        1000
    };

    if source_bitrate > 0.0 {
        let source_kbps = (source_bitrate / 1000.0).round() as i64;
        return by_height.min(source_kbps).max(400);
    }
    by_height
}

pub fn plan_playback(ffprobe: &str, file_path: &Path) -> PlaybackPlan {
    let extension = extension_of(file_path);

    let Some(data) =
        probe_json(ffprobe, file_path).and_then(|text| serde_json::from_str::<Value>(&text).ok())
    else {
        // Unreadable metadata is not a reason to refuse: let ffmpeg try.
        return PlaybackPlan {
            mode: PlaybackMode::Transcode,
            duration: None,
            video_bitrate_kbps: Some(6000),
        };
    };

    let empty = Vec::new();
    let streams = data
        .get("streams")
        .and_then(Value::as_array)
        .unwrap_or(&empty);
    let format = data.get("format");

    let video = streams.iter().find(|stream| {
        stream.get("codec_type").and_then(Value::as_str) == Some("video")
            && !is_attached_picture(stream)
    });
    let audio = streams
        .iter()
        .find(|stream| stream.get("codec_type").and_then(Value::as_str) == Some("audio"));

    let duration = number_or_null(video.and_then(|stream| stream.get("duration")))
        .or_else(|| number_or_null(format.and_then(|format| format.get("duration"))));

    let video_codec = string_or_null(video.and_then(|stream| stream.get("codec_name")));
    let audio_codec = string_or_null(audio.and_then(|stream| stream.get("codec_name")));
    let audio_playable = audio_codec
        .as_deref()
        .is_none_or(|codec| DIRECT_AUDIO_CODECS.contains(codec));

    // Audio-only files need no help at all when the container is a plain one.
    let Some(video) = video else {
        let direct = DIRECT_AUDIO_CONTAINERS.contains(extension.as_str());
        return PlaybackPlan {
            mode: if direct {
                PlaybackMode::Direct
            } else {
                PlaybackMode::Transcode
            },
            duration,
            video_bitrate_kbps: if direct { None } else { Some(1000) },
        };
    };

    if DIRECT_VIDEO_CONTAINERS.contains(extension.as_str())
        && video_codec
            .as_deref()
            .is_some_and(|codec| DIRECT_VIDEO_CODECS.contains(codec))
        && audio_playable
    {
        return PlaybackPlan {
            mode: PlaybackMode::Direct,
            duration,
            video_bitrate_kbps: None,
        };
    }

    let height = number_or_null(video.get("height")).unwrap_or(0.0);
    let source_bitrate = number_or_null(video.get("bit_rate"))
        .or_else(|| number_or_null(format.and_then(|format| format.get("bit_rate"))))
        .unwrap_or(0.0);

    PlaybackPlan {
        mode: PlaybackMode::Transcode,
        duration,
        video_bitrate_kbps: Some(target_bitrate_kbps(height, source_bitrate)),
    }
}

/* -------------------------------------------------------------------------- */
/* Direct path                                                                */
/* -------------------------------------------------------------------------- */

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ByteRange {
    /// No range was asked for, or one was asked for in a way this server will
    /// not honour — which RFC 9110 asks be treated as absent.
    Absent,
    Unsatisfiable,
    Span {
        start: i64,
        end: i64,
    },
}

/// The arithmetic is signed because it subtracts: a suffix counts back from
/// the end, and a length longer than the file would take it past the start.
/// Nothing negative escapes — the clamp catches that one, and the empty file,
/// which has no last byte to count back to, is refused before any of it.
static BYTES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^bytes=(\d*)-(\d*)$").expect("BYTES is a valid pattern"));

/// `bytes=start-end`, `bytes=start-` and the suffix form `bytes=-last` are the
/// three a `<video>` element actually sends. Anything else is treated as
/// absent, which is what RFC 9110 asks of a server that will not honour it.
pub fn parse_byte_range(header: Option<&str>, size: i64) -> ByteRange {
    let Some(header) = header.filter(|header| !header.is_empty()) else {
        return ByteRange::Absent;
    };

    let Some(found) = BYTES.captures(header.trim()) else {
        return ByteRange::Absent;
    };

    let raw_start = found.get(1).map_or("", |group| group.as_str());
    let raw_end = found.get(2).map_or("", |group| group.as_str());
    if raw_start.is_empty() && raw_end.is_empty() {
        return ByteRange::Absent;
    }

    // Anything that parsed as digits but does not fit is treated as absent
    // rather than guessed at; JavaScript would carry it as an inexact float.
    if raw_start.is_empty() {
        let Ok(length) = raw_end.parse::<i64>() else {
            return ByteRange::Absent;
        };
        // An empty file has no last byte, so it has no suffix either.
        if length <= 0 || size == 0 {
            return ByteRange::Unsatisfiable;
        }
        return ByteRange::Span {
            start: (size - length).max(0),
            end: size - 1,
        };
    }

    let Ok(start) = raw_start.parse::<i64>() else {
        return ByteRange::Absent;
    };
    if start >= size {
        return ByteRange::Unsatisfiable;
    }

    let end = if raw_end.is_empty() {
        size - 1
    } else {
        match raw_end.parse::<i64>() {
            Ok(asked) => asked.min(size - 1),
            Err(_) => size - 1,
        }
    };
    if end < start {
        return ByteRange::Unsatisfiable;
    }

    ByteRange::Span { start, end }
}

/// What belongs in the body.
///
/// The two file-shaped answers name bytes rather than carrying them: the
/// direct path hands over whole files, and reading one into memory in order to
/// describe it would defeat the point of describing it. The re-encoding path
/// has already read everything it has to give.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Body {
    Whole,
    Slice {
        start: i64,
        end: i64,
    },
    /// Text: a message, or a playlist.
    Text(String),
    /// A segment, already read.
    Bytes(Vec<u8>),
}

/// A described response: the caller owns the transport.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Answer {
    pub status: u16,
    /// Lower-cased names, in the order a reader would want them.
    pub headers: Vec<(String, String)>,
    pub body: Body,
}

fn headers(pairs: &[(&str, String)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(name, value)| ((*name).to_string(), value.clone()))
        .collect()
}

/// The content type of a plain-text answer. The web route gets it from the
/// runtime, which supplies one for a string body; a port with no runtime
/// underneath has to say what it is sending.
const TEXT: &str = "text/plain;charset=UTF-8";

/// What a media request carries, beyond the file it is asking about.
pub struct Asked<'a> {
    /// The `Range` header, if the player sent one.
    pub range: Option<&'a str>,
    /// The `seg` query parameter: a segment is being asked for rather than the
    /// playlist that names them.
    pub segment: Option<&'a str>,
    /// The path the player is reading from, which the playlist's own lines are
    /// rewritten to point back at.
    pub stream_path: &'a str,
}

pub fn direct(file_path: &Path, range_header: Option<&str>) -> Answer {
    let Some(size) = std::fs::metadata(file_path)
        .ok()
        .filter(std::fs::Metadata::is_file)
        .map(|found| found.len() as i64)
    else {
        return Answer {
            status: 410,
            headers: headers(&[("content-type", TEXT.to_string())]),
            body: Body::Text("That file is no longer on disk.".to_string()),
        };
    };

    let content_type = content_type_for(&extension_of(file_path));

    match parse_byte_range(range_header, size) {
        ByteRange::Unsatisfiable => Answer {
            status: 416,
            headers: headers(&[
                ("accept-ranges", "bytes".to_string()),
                ("cache-control", "no-store".to_string()),
                ("content-range", format!("bytes */{size}")),
                ("content-type", TEXT.to_string()),
            ]),
            body: Body::Text("That range is outside the file.".to_string()),
        },
        ByteRange::Span { start, end } => Answer {
            status: 206,
            headers: headers(&[
                ("accept-ranges", "bytes".to_string()),
                ("cache-control", "no-store".to_string()),
                ("content-length", (end - start + 1).to_string()),
                ("content-range", format!("bytes {start}-{end}/{size}")),
                ("content-type", content_type.to_string()),
            ]),
            body: Body::Slice { start, end },
        },
        ByteRange::Absent => Answer {
            status: 200,
            headers: headers(&[
                ("accept-ranges", "bytes".to_string()),
                ("cache-control", "no-store".to_string()),
                ("content-length", size.to_string()),
                ("content-type", content_type.to_string()),
            ]),
            body: Body::Whole,
        },
    }
}

/* -------------------------------------------------------------------------- */
/* Transcode path                                                             */
/* -------------------------------------------------------------------------- */

/// Serves a file the webview cannot play as it is, out of an HLS session.
///
/// The playlist and the segments both come from the same session, which is
/// started on the first request and reused by every one after it — the player
/// re-reads the playlist as it grows, and a session per poll would mean an
/// encoder per poll.
pub fn transcode(
    sessions: &Sessions,
    ffmpeg: &str,
    file_path: &Path,
    plan: &PlaybackPlan,
    asked: &Asked<'_>,
    now: &dyn Fn() -> i64,
) -> Answer {
    // 6000 is the ceiling this app writes at, and the answer when a plan
    // arrived without one. No plan this module makes for the re-encoding path
    // does, which is why nothing can hold that number to anything.
    let kbps = plan.video_bitrate_kbps.unwrap_or(6000);

    let session = match sessions.ensure(ffmpeg, file_path, kbps, now) {
        Ok(session) => session,
        Err(why) => {
            return Answer {
                status: 500,
                headers: headers(&[("content-type", TEXT.to_string())]),
                body: Body::Text(why),
            };
        }
    };

    if let Some(name) = asked.segment {
        let Some(bytes) = session.read_segment(name, now()) else {
            return Answer {
                status: 404,
                headers: headers(&[("content-type", TEXT.to_string())]),
                body: Body::Text("No such segment.".to_string()),
            };
        };
        return Answer {
            status: 200,
            headers: headers(&[
                ("cache-control", "no-store".to_string()),
                ("content-length", bytes.len().to_string()),
                ("content-type", "video/mp2t".to_string()),
            ]),
            body: Body::Bytes(bytes),
        };
    }

    let Some(playlist) = session.read_playlist(asked.stream_path, now()) else {
        return Answer {
            status: 500,
            headers: headers(&[("content-type", TEXT.to_string())]),
            body: Body::Text("Could not convert that file.".to_string()),
        };
    };
    Answer {
        status: 200,
        headers: headers(&[
            // The playlist grows while the encode runs, so a cached copy would
            // freeze playback at whatever length it had on the first request.
            ("cache-control", "no-store".to_string()),
            ("content-type", "application/vnd.apple.mpegurl".to_string()),
        ]),
        body: Body::Text(playlist),
    }
}

/* -------------------------------------------------------------------------- */
/* Entry point                                                                */
/* -------------------------------------------------------------------------- */

/// Plans, then answers the way the plan says to.
pub fn answer(
    sessions: &Sessions,
    ffprobe: &str,
    ffmpeg: &str,
    file_path: &Path,
    asked: &Asked<'_>,
    now: &dyn Fn() -> i64,
) -> Answer {
    let plan = plan_playback(ffprobe, file_path);
    match plan.mode {
        PlaybackMode::Direct => direct(file_path, asked.range),
        PlaybackMode::Transcode => transcode(sessions, ffmpeg, file_path, &plan, asked, now),
    }
}
