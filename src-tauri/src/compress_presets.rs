//! Port of `src/lib/compress-presets.ts`.
//!
//! The ladders are measured numbers, not taste: an H.264 source at 3524 kbps
//! re-encoded with hevc_videotoolbox came out 46% smaller at a 50% target, 61%
//! smaller at 35%, and 67% smaller at 25%. The other two ladders are those
//! rungs scaled by how much less headroom the source leaves.

use crate::js::js_round;
use serde::{Deserialize, Serialize};

/// What ffprobe says about the source. Every field mirrors a TypeScript
/// `number`, so they are all `f64` even where a count would do.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Analysis {
    pub codec: String,
    pub width: f64,
    pub height: f64,
    /// Seconds. Zero when the container refuses to say.
    pub duration: f64,
    pub bitrate: f64,
    pub size_bytes: f64,
    pub audio_codec: Option<String>,
    pub audio_bitrate: Option<f64>,
}

/// How much bitrate the source already needs for the quality it holds. H.265
/// carries the same picture in roughly half the bits of H.264, and AV1 beats
/// even H.265, so re-encoding recovers less as the source gets more efficient.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CodecFamily {
    Baseline,
    Efficient,
    Av1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PresetId {
    Same,
    Smaller,
    Smallest,
}

#[derive(Debug, Clone, Serialize)]
pub struct Preset {
    pub id: PresetId,
    pub label: &'static str,
    /// Percentage of the source bitrate this preset targets.
    pub percent: u32,
    /// What the choice costs, said plainly.
    pub note: &'static str,
}

const ORDER: [PresetId; 3] = [PresetId::Same, PresetId::Smaller, PresetId::Smallest];

pub fn codec_family(codec: &str) -> CodecFamily {
    let name = codec.to_lowercase();
    if name.contains("av1") || name.contains("av01") {
        return CodecFamily::Av1;
    }
    if name.contains("hevc")
        || name.contains("h265")
        || name.contains("hvc1")
        || name.contains("vp9")
        || name.contains("vp09")
    {
        return CodecFamily::Efficient;
    }
    // h264, avc1, mpeg4 and anything unrecognised. Treating an unknown codec
    // as a baseline one is the safe direction: it only means the default
    // target is more conservative than it had to be.
    CodecFamily::Baseline
}

/// Looked up by id rather than by position, so the order of `ORDER` can never
/// silently decide which rung is the default.
fn rung(family: CodecFamily, id: PresetId) -> u32 {
    let [same, smaller, smallest] = match family {
        CodecFamily::Baseline => [50, 35, 25],
        CodecFamily::Efficient => [80, 56, 40],
        CodecFamily::Av1 => [90, 63, 45],
    };
    match id {
        PresetId::Same => same,
        PresetId::Smaller => smaller,
        PresetId::Smallest => smallest,
    }
}

fn note(family: CodecFamily, id: PresetId) -> &'static str {
    let [same, smaller, smallest] = match family {
        CodecFamily::Baseline => [
            "Visually identical for almost any footage.",
            "A little softer on fine detail.",
            "Visible loss on detailed footage.",
        ],
        CodecFamily::Efficient => [
            "About as close as H.265 can stay to an already efficient source.",
            "Noticeably softer, because there is less slack to reclaim.",
            "Clear loss. This source was not carrying spare bitrate.",
        ],
        CodecFamily::Av1 => [
            "Barely any saving. AV1 already beats H.265 at this bitrate.",
            "Some saving, paid for with quality this source did not need to lose.",
            "Real loss for a modest saving. Rarely worth it on AV1.",
        ],
    };
    match id {
        PresetId::Same => same,
        PresetId::Smaller => smaller,
        PresetId::Smallest => smallest,
    }
}

fn label(id: PresetId) -> &'static str {
    match id {
        PresetId::Same => "Same quality",
        PresetId::Smaller => "Smaller",
        PresetId::Smallest => "Smallest",
    }
}

pub fn presets_for(codec: &str) -> Vec<Preset> {
    let family = codec_family(codec);
    ORDER
        .iter()
        .map(|&id| Preset {
            id,
            label: label(id),
            percent: rung(family, id),
            note: note(family, id),
        })
        .collect()
}

/// The preset a fresh analysis opens on.
pub fn default_percent(codec: &str) -> u32 {
    rung(codec_family(codec), PresetId::Same)
}

/// The warning that belongs above the controls, or `None` when the source is
/// an ordinary H.264 file with room to give.
pub fn source_caveat(codec: &str) -> Option<&'static str> {
    match codec_family(codec) {
        CodecFamily::Av1 => Some(
            "This file is already AV1, which is more efficient than H.265. \
             Compressing it will likely gain little or nothing.",
        ),
        CodecFamily::Efficient => {
            Some("This file is already efficiently encoded, so the savings will be modest.")
        }
        CodecFamily::Baseline => None,
    }
}

/// The only heights a cap may take. Anything else is refused server-side.
pub const HEIGHT_CAPS: [i64; 5] = [2160, 1440, 1080, 720, 480];

/// `None` stands for a value that was not a number at all, which is what the
/// TypeScript guard is really deciding about.
pub fn is_height_cap(value: Option<f64>) -> bool {
    match value {
        Some(number) => HEIGHT_CAPS.iter().any(|&cap| cap as f64 == number),
        None => false,
    }
}

pub fn is_percent(value: Option<f64>) -> bool {
    match value {
        Some(number) => {
            number.is_finite() && number.fract() == 0.0 && (10.0..=100.0).contains(&number)
        }
        None => false,
    }
}

/// Estimated output bytes. It is only ever an estimate: the encoder aims at
/// the target bitrate rather than hitting it exactly, and a resolution cap
/// makes the real file smaller still than this says.
pub fn estimate_bytes(analysis: &Analysis, percent: f64, seconds: f64) -> Option<i64> {
    if analysis.bitrate <= 0.0 || seconds <= 0.0 {
        return None;
    }
    let video = analysis.bitrate * (percent / 100.0);
    // JavaScript tests the codec name for truthiness, so an empty string
    // counts as no audio track there and has to count as none here too.
    let has_audio = analysis
        .audio_codec
        .as_deref()
        .is_some_and(|codec| !codec.is_empty());
    let audio = if has_audio { 128_000.0 } else { 0.0 };
    // A byte count, and `js_round` has already made it whole. Returning it as
    // a float would also serialise as `46920000.0`, which serde_json does not
    // consider equal to the golden's `46920000`.
    Some(js_round((video + audio) * seconds / 8.0) as i64)
}
