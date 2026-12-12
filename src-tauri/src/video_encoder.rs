//! Port of `src/lib/video-encoder.ts`, pinned by `tests/fixtures/media/cases.json`.
//!
//! This used to be the single line `-c:v hevc_videotoolbox`, which is Apple's
//! hardware H.265 and does not exist anywhere else: on Windows and Linux every
//! compress job died with "Unknown encoder". The encoder has to be chosen from
//! what the running machine can do, not from what the machine it was written
//! on could do.
//!
//! Being listed is not the same as working. A build can advertise hevc_nvenc
//! on a laptop with no NVIDIA card, or hevc_qsv with no usable driver, and the
//! failure only shows up once a real job is half an hour in. So each candidate
//! is made to encode a single frame before it is trusted.

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use regex::Regex;
use serde::Serialize;

use crate::spawn::{self, Outcome};
use crate::tool_sources::Tool;
use crate::tools::resolve_tool;

/// What it produces, which is what decides the mp4 sample-entry tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Codec {
    Hevc,
    H264,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct VideoEncoder {
    /// What goes after -c:v.
    pub name: &'static str,
    pub codec: Codec,
    /// Whether the GPU does the work, which is the difference between a laptop
    /// finishing a film and a laptop getting hot for an hour.
    pub hardware: bool,
}

/// Best first.
///
/// H.265 before H.264 throughout, **including software H.265 before hardware
/// H.264**: the point of this tool is a smaller file, and HEVC wins that by
/// enough to be worth the wait. That rung is the one a port loses by sorting
/// on `hardware` first, so the fixture pins it on its own. Within H.265,
/// hardware before software for the opposite reason — roughly three times the
/// speed of libx265 for the same output size, which is what makes this usable.
pub const CANDIDATES: [VideoEncoder; 8] = [
    // Apple silicon and recent Intel Macs.
    VideoEncoder {
        name: "hevc_videotoolbox",
        codec: Codec::Hevc,
        hardware: true,
    },
    // NVIDIA, then Intel Quick Sync, then AMD.
    VideoEncoder {
        name: "hevc_nvenc",
        codec: Codec::Hevc,
        hardware: true,
    },
    VideoEncoder {
        name: "hevc_qsv",
        codec: Codec::Hevc,
        hardware: true,
    },
    VideoEncoder {
        name: "hevc_amf",
        codec: Codec::Hevc,
        hardware: true,
    },
    // Software H.265: slow, but present in every GPL build and never refuses.
    VideoEncoder {
        name: "libx265",
        codec: Codec::Hevc,
        hardware: false,
    },
    // Only reached on an LGPL build with no libx265, where a bigger file beats
    // no file at all.
    VideoEncoder {
        name: "h264_videotoolbox",
        codec: Codec::H264,
        hardware: true,
    },
    VideoEncoder {
        name: "h264_nvenc",
        codec: Codec::H264,
        hardware: true,
    },
    VideoEncoder {
        name: "libx264",
        codec: Codec::H264,
        hardware: false,
    },
];

/// Long enough for a cold GPU driver to wake up, short enough that a hanging
/// probe does not hold a job for ever.
const PROBE_TIMEOUT: Duration = Duration::from_secs(20);

const NO_ENCODER: &str = "This copy of ffmpeg has no usable H.265 or H.264 encoder, so nothing can be compressed with it.";

/// " V....D hevc_videotoolbox    VideoToolbox H.265 Encoder"
fn listing_row() -> &'static Regex {
    static ROW: OnceLock<Regex> = OnceLock::new();
    ROW.get_or_init(|| Regex::new(r"^\s*[A-Z.]{6}\s+(\S+)").expect("the row pattern compiles"))
}

/// The names this build was compiled with. Cheap: one process, no encoding.
///
/// A listing that could not be read is an empty set rather than an error,
/// which then matches nothing in the ladder and reports no usable encoder.
fn listed(ffmpeg: &str) -> HashSet<String> {
    let args = ["-hide_banner".to_string(), "-encoders".to_string()];
    let (stdout, stderr) = match spawn::run(ffmpeg, &args, PROBE_TIMEOUT) {
        Outcome::Done {
            ok: true,
            stdout,
            stderr,
        } => (stdout, stderr),
        _ => return HashSet::new(),
    };

    // Both streams, because the TypeScript collects them into one buffer.
    let mut names = HashSet::new();
    for line in stdout.split('\n').chain(stderr.split('\n')) {
        if let Some(found) = listing_row().captures(line) {
            names.insert(found[1].to_string());
        }
    }
    names
}

/// One frame of black, encoded and thrown away. `-f null` means nothing is
/// written anywhere, so this is only as expensive as waking the encoder up.
fn works(ffmpeg: &str, encoder: &VideoEncoder) -> bool {
    let args: Vec<String> = [
        "-hide_banner",
        "-v",
        "error",
        "-f",
        "lavfi",
        "-i",
        "color=black:s=320x240:r=1",
        "-frames:v",
        "1",
        "-pix_fmt",
        "yuv420p",
        "-c:v",
        encoder.name,
        "-f",
        "null",
        "-",
    ]
    .iter()
    .map(|part| (*part).to_string())
    .collect();

    // A probe that hangs is a probe that failed, which is what the
    // TypeScript's timer resolves to as well.
    matches!(
        spawn::run(ffmpeg, &args, PROBE_TIMEOUT),
        Outcome::Done { ok: true, .. }
    )
}

/// Walks the ladder against one ffmpeg: the listing first, so a probe costs
/// nothing when the build has no such encoder, then a single frame through
/// each candidate the listing claims.
pub fn choose_encoder(ffmpeg: &str) -> Result<VideoEncoder, String> {
    let available = listed(ffmpeg);
    for candidate in &CANDIDATES {
        if !available.contains(candidate.name) {
            continue;
        }
        if works(ffmpeg, candidate) {
            return Ok(*candidate);
        }
    }
    Err(NO_ENCODER.to_string())
}

/// Settled once per process. The probe costs a couple of short spawns, which
/// is nothing against an encode, but it should not be paid per job.
///
/// A `Mutex<Option<_>>` rather than a `OnceLock`, because this has to be
/// forgettable: installing a tool replaces ffmpeg with a build that may carry
/// a different set of encoders, and [`reset_video_encoder`] is how that is
/// said. A `OnceLock` can only be set, which made the first version of this
/// module unable to express what the TypeScript does.
///
/// Two callers racing may both probe, where the TypeScript's shared promise
/// has the second one wait for the first — that costs a spawn, not an answer,
/// so the lock is held only around the memo and never across the probe.
static CHOSEN: Mutex<Option<VideoEncoder>> = Mutex::new(None);

fn memo() -> std::sync::MutexGuard<'static, Option<VideoEncoder>> {
    CHOSEN
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Forgets the chosen encoder, so the next job probes again.
///
/// Called after a tool install: a different ffmpeg may be built with a
/// different set of encoders, so whatever was chosen from the previous one is
/// no longer an answer.
pub fn reset_video_encoder() {
    *memo() = None;
}

pub fn pick_video_encoder() -> Result<VideoEncoder, String> {
    pick_video_encoder_in(&resolve_tool(Tool::Ffmpeg))
}

/// The same answer against a named ffmpeg, which is how the fixture reaches
/// the memo: the TypeScript varies the binary through the environment and one
/// process per scenario, where here the path is an argument.
pub fn pick_video_encoder_in(ffmpeg: &str) -> Result<VideoEncoder, String> {
    if let Some(found) = *memo() {
        return Ok(found);
    }
    // Probed with the lock released: it is two spawns and up to forty seconds
    // of waiting, and nothing else here needs to be serialised against it.
    let chosen = choose_encoder(ffmpeg)?;
    // A failed probe is deliberately not remembered: the next attempt may come
    // after the user installed a build that works. Only this line records,
    // and it is only reached by a success.
    *memo() = Some(chosen);
    Ok(chosen)
}
