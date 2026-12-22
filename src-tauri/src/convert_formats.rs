//! What converting a video would do to it, decided before anything runs.
//!
//! Most of what people call converting is not re-encoding at all: an MKV and an
//! MP4 usually carry the very same H.264, so the honest conversion is to lift
//! the tracks out of one container and put them, bit for bit, into the other.
//! Every tool that re-encodes there is throwing quality away for nothing.
//!
//! So the rule is: copy whatever the target can carry, re-encode only what it
//! cannot, and say which happened. The page is sent these plans as they are and
//! ffmpeg is handed the same ones, so what was promised is what runs.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::compress::number_or_null;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Target {
    Mp4,
    Mov,
    Mkv,
    Webm,
}

/// In the order they are offered.
pub const TARGETS: [Target; 4] = [Target::Mp4, Target::Mov, Target::Mkv, Target::Webm];

impl Target {
    pub fn extension(self) -> &'static str {
        match self {
            Target::Mp4 => "mp4",
            Target::Mov => "mov",
            Target::Mkv => "mkv",
            Target::Webm => "webm",
        }
    }

    /// Only MP4 and MOV carry the expectation of opening anywhere. Someone
    /// asking for an MKV or a WebM is asking for that container, not for
    /// QuickTime.
    fn expects_portable(self) -> bool {
        matches!(self, Target::Mp4 | Target::Mov)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    /// The stream's own index in the file, which is what `-map` takes.
    pub index: i64,
    /// As ffprobe names it: h264, hevc, vp9, aac, subrip.
    pub codec: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub track: Track,
    pub width: i64,
    pub height: i64,
    pub pixel_format: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sound {
    pub track: Track,
    pub channels: i64,
}

/// Things a file can carry that no conversion here takes along.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Extras {
    pub pictures: usize,
    pub covers: usize,
    pub attachments: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    /// Read from the file, not from its name. None when it is none of ours.
    pub container: Option<Target>,
    /// Lower case, without the dot.
    pub extension: String,
    pub picture: Picture,
    pub sounds: Vec<Sound>,
    pub captions: Vec<Track>,
    pub extras: Extras,
    /// Seconds. Zero when the container refuses to say.
    pub duration: f64,
    pub size_bytes: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum How {
    /// The same bits in a new container.
    Copy,
    /// Re-encoded, into a codec that throws nothing away.
    Lossless,
    /// Captions rewritten in the dialect the target reads.
    Text,
    /// Re-encoded, which costs something however little it shows.
    Encode,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Step {
    #[serde(skip)]
    pub index: i64,
    pub from: String,
    pub to: String,
    pub how: How,
}

impl Step {
    fn new(track: &Track, to: &str, how: How) -> Self {
        Step {
            index: track.index,
            from: track.codec.clone(),
            to: to.to_string(),
            how,
        }
    }

    fn copy(track: &Track) -> Self {
        Step::new(track, &track.codec, How::Copy)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Plan {
    pub picture: Step,
    pub sounds: Vec<Step>,
    pub captions: Vec<Step>,
    /// What stays behind, said the way a person would say it.
    pub dropped: Vec<String>,
    /// Nothing in the picture or the sound is lost.
    pub exact: bool,
    /// Opens in the players people actually have, not only in VLC.
    pub portable: bool,
    /// The file already is what was asked for.
    pub redundant: bool,
}

/* -------------------------------------------------------------------------- */
/* What fits where                                                            */
/* -------------------------------------------------------------------------- */

/// Measured rather than recalled: each codec was stream-copied into each
/// container with ffmpeg 9 and read back. A few pairs that mux but that nothing
/// outside ffmpeg opens (FFV1 or PNG in an MP4, Flash video in a MOV) are left
/// out, because a file nobody can play is not a conversion.
///
/// MKV is the exception and has no list: it takes everything but the codecs
/// only QuickTime's own container describes.
fn holds_picture(target: Target, codec: &str) -> bool {
    match target {
        Target::Mkv => !matches!(codec, "qtrle" | "rpza" | "smc" | "svq1" | "svq3"),
        Target::Mp4 => matches!(
            codec,
            "h264" | "hevc" | "av1" | "vp9" | "mpeg4" | "mpeg2video" | "mpeg1video" | "mjpeg"
        ),
        // No VP9 or AV1: ffmpeg refuses both here, and QuickTime would too.
        Target::Mov => matches!(
            codec,
            "h264"
                | "hevc"
                | "prores"
                | "dnxhd"
                | "mjpeg"
                | "mpeg4"
                | "mpeg2video"
                | "mpeg1video"
                | "qtrle"
                | "png"
        ),
        Target::Webm => matches!(codec, "vp8" | "vp9" | "av1"),
    }
}

fn holds_sound(target: Target, codec: &str) -> bool {
    let common = matches!(
        codec,
        "aac" | "mp3" | "mp2" | "ac3" | "eac3" | "alac" | "dts"
    );
    match target {
        Target::Mkv => true,
        Target::Mp4 => common || matches!(codec, "flac" | "opus"),
        // A MOV is where raw PCM belongs. An MP4 can technically carry it, but
        // almost nothing reads it back.
        Target::Mov => common || codec.starts_with("pcm_"),
        Target::Webm => matches!(codec, "opus" | "vorbis"),
    }
}

fn is_text_caption(codec: &str) -> bool {
    matches!(
        codec,
        "subrip" | "ass" | "ssa" | "webvtt" | "mov_text" | "text"
    )
}

fn is_image_caption(codec: &str) -> bool {
    matches!(codec, "hdmv_pgs_subtitle" | "dvd_subtitle" | "dvb_subtitle")
}

/// None when the target has nowhere to put it.
fn caption_step(target: Target, track: &Track) -> Option<Step> {
    let codec = track.codec.as_str();
    let to = match target {
        Target::Mkv if matches!(codec, "mov_text" | "text") => "subrip",
        Target::Mkv if is_text_caption(codec) || is_image_caption(codec) => codec,
        Target::Webm if is_text_caption(codec) => "webvtt",
        Target::Mp4 | Target::Mov if is_text_caption(codec) => "mov_text",
        _ => return None,
    };
    let how = if to == codec { How::Copy } else { How::Text };
    Some(Step::new(track, to, how))
}

/* -------------------------------------------------------------------------- */
/* What plays where                                                           */
/* -------------------------------------------------------------------------- */

/// ffmpeg spells depth into the format: yuv420p10le, p010le, gray12le.
fn is_deep(pixel_format: &str) -> bool {
    pixel_format
        .strip_suffix("le")
        .or_else(|| pixel_format.strip_suffix("be"))
        .is_some_and(|stem| {
            ["9", "10", "12", "14", "16"]
                .iter()
                .any(|depth| stem.ends_with(depth))
        })
}

fn is_portable_picture(target: Target, codec: &str, pixel_format: &str) -> bool {
    let is_420 = ["yuv420p", "yuvj420p", "nv12", "p010", "p012", "p016"]
        .iter()
        .any(|family| pixel_format.starts_with(family));
    match codec {
        "h264" => is_420 && !is_deep(pixel_format),
        "hevc" => is_420,
        "prores" => target == Target::Mov,
        _ => false,
    }
}

fn is_portable_sound(target: Target, codec: &str) -> bool {
    matches!(codec, "aac" | "mp3" | "ac3" | "eac3" | "alac")
        || (target == Target::Mov && codec.starts_with("pcm_"))
}

/* -------------------------------------------------------------------------- */
/* The plan                                                                   */
/* -------------------------------------------------------------------------- */

/// The step, and whether what comes out of it plays everywhere.
fn picture_step(picture: &Picture, target: Target, portable: bool) -> (Step, bool) {
    let codec = picture.track.codec.as_str();
    let pixel_format = picture.pixel_format.as_str();
    let plays = is_portable_picture(target, codec, pixel_format);
    let wanted = plays || !(portable && target.expects_portable());

    if holds_picture(target, codec) && wanted {
        return (Step::copy(&picture.track), plays);
    }

    // H.264 for the reach, except where it would cost the source its depth:
    // ten-bit H.264 exists and almost nothing decodes it, ten-bit H.265 is what
    // every phone records.
    let to = match target {
        Target::Webm => "vp9",
        _ if is_deep(pixel_format) => "hevc",
        _ => "h264",
    };
    (
        Step::new(&picture.track, to, How::Encode),
        portable || is_portable_picture(target, to, pixel_format),
    )
}

fn sound_step(track: &Track, target: Target, portable: bool) -> (Step, bool) {
    let plays = is_portable_sound(target, &track.codec);
    let forced = portable && target.expects_portable() && !plays;

    if holds_sound(target, &track.codec) && !forced {
        return (Step::copy(track), plays);
    }
    if target == Target::Webm {
        return (Step::new(track, "opus", How::Encode), false);
    }
    // ALAC costs space rather than quality, which is the trade this tool is
    // for. It gives way to AAC only when playing everywhere was asked for
    // outright.
    let step = if forced {
        Step::new(track, "aac", How::Encode)
    } else {
        Step::new(track, "alac", How::Lossless)
    };
    (step, true)
}

fn count(amount: usize, one: &str) -> Option<String> {
    match amount {
        0 => None,
        1 => Some(format!("1 {one}")),
        _ => Some(format!("{amount} {one}s")),
    }
}

pub fn plan_conversion(source: &Source, target: Target, portable: bool) -> Plan {
    let (picture, picture_plays) = picture_step(&source.picture, target, portable);
    let (sounds, sounds_play): (Vec<Step>, Vec<bool>) = source
        .sounds
        .iter()
        .map(|sound| sound_step(&sound.track, target, portable))
        .unzip();

    let captions: Vec<Step> = source
        .captions
        .iter()
        .filter_map(|track| caption_step(target, track))
        .collect();
    let (images, unreadable): (Vec<&Track>, Vec<&Track>) = source
        .captions
        .iter()
        .filter(|track| caption_step(target, track).is_none())
        .partition(|track| is_image_caption(&track.codec));

    let every = |test: fn(How) -> bool| {
        std::iter::once(&picture)
            .chain(&sounds)
            .all(|step| test(step.how))
    };
    let extras = source.extras;
    Plan {
        dropped: [
            count(images.len(), "image-based subtitle track"),
            count(unreadable.len(), "caption track"),
            count(extras.pictures, "extra video track"),
            count(extras.covers, "cover image"),
            count(extras.attachments, "attached file"),
        ]
        .into_iter()
        .flatten()
        .collect(),
        exact: every(|how| how != How::Encode),
        portable: picture_plays && sounds_play.iter().all(|plays| *plays),
        redundant: source.container == Some(target)
            && source.extension == target.extension()
            && every(|how| how == How::Copy),
        picture,
        sounds,
        captions,
    }
}

/// One format the page can offer, with what choosing it would do.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Offer {
    pub target: Target,
    pub plan: Plan,
    /// The same with every track made to play everywhere. Only there when that
    /// is worth offering: the format promises it and the plain plan does not
    /// deliver it.
    pub portable: Option<Plan>,
}

pub fn offers(source: &Source) -> Vec<Offer> {
    TARGETS
        .into_iter()
        .map(|target| {
            let plan = plan_conversion(source, target, false);
            let portable = (target.expects_portable() && !plan.portable)
                .then(|| plan_conversion(source, target, true));
            Offer {
                target,
                plan,
                portable,
            }
        })
        .collect()
}

/* -------------------------------------------------------------------------- */
/* Reading ffprobe                                                            */
/* -------------------------------------------------------------------------- */

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_lowercase()
}

fn number(value: &Value) -> f64 {
    number_or_null(Some(value)).unwrap_or(0.0)
}

/// ffprobe names a family, not a container: every MP4 and MOV reads as
/// "mov,mp4,m4a,3gp,3g2,mj2" and every MKV and WebM as "matroska,webm". The
/// brand settles the first pair. Nothing it prints settles the second, so there
/// the extension gets the last word.
fn container_of(format: &Value, extension: &str) -> Option<Target> {
    let names = text(&format["format_name"]);
    let is = |name: &str| names.split(',').any(|held| held == name);
    if is("mp4") {
        let quicktime = text(&format["tags"]["major_brand"]).starts_with("qt");
        Some(if quicktime { Target::Mov } else { Target::Mp4 })
    } else if is("matroska") {
        Some(if extension == "webm" {
            Target::Webm
        } else {
            Target::Mkv
        })
    } else {
        None
    }
}

/// Turns ffprobe's JSON into what the plan is made from. `extension` comes
/// without its dot.
pub fn source_from_probe(data: &Value, extension: &str, size_bytes: i64) -> Result<Source, String> {
    let format = &data["format"];
    let streams: &[Value] = data["streams"].as_array().map_or(&[], Vec::as_slice);

    let track = |stream: &Value| Track {
        index: number(&stream["index"]) as i64,
        codec: match text(&stream["codec_name"]) {
            unnamed if unnamed.is_empty() => "unknown".to_string(),
            codec => codec,
        },
    };
    let of_type = |kind: &str| -> Vec<&Value> {
        streams
            .iter()
            .filter(|stream| stream["codec_type"] == kind)
            .collect()
    };

    // A cover is carried as a one-frame video stream. Taken for the picture, it
    // would turn a film into a still.
    let (covers, pictures): (Vec<&Value>, Vec<&Value>) = of_type("video")
        .into_iter()
        .partition(|stream| stream["disposition"]["attached_pic"] == 1);
    let picture = *pictures
        .first()
        .ok_or_else(|| "That file has no video track.".to_string())?;

    let extension = extension.to_lowercase();
    let duration = match number(&format["duration"]) {
        0.0 => number(&picture["duration"]),
        known => known,
    };
    Ok(Source {
        container: container_of(format, &extension),
        extension,
        picture: Picture {
            track: track(picture),
            width: number(&picture["width"]) as i64,
            height: number(&picture["height"]) as i64,
            pixel_format: text(&picture["pix_fmt"]),
        },
        sounds: of_type("audio")
            .into_iter()
            .map(|stream| Sound {
                track: track(stream),
                channels: match number(&stream["channels"]) as i64 {
                    0 => 2,
                    known => known,
                },
            })
            .collect(),
        captions: of_type("subtitle").into_iter().map(track).collect(),
        extras: Extras {
            pictures: pictures.len() - 1,
            covers: covers.len(),
            attachments: of_type("attachment").len(),
        },
        duration,
        size_bytes,
    })
}

/* -------------------------------------------------------------------------- */
/* Arguments                                                                  */
/* -------------------------------------------------------------------------- */

/// Software encoders on purpose. Compress reaches for the GPU because its goal
/// is a smaller file soon; here the goal is a picture nobody can tell from the
/// original, and hardware encoders spend that quality to buy their speed.
///
/// Measured at 1080p on detailed footage with film grain added, the worst case:
/// VMAF 97.7 for H.264, 97.5 for H.265 and 98.3 for VP9.
fn picture_args(codec: &str) -> &'static [&'static str] {
    match codec {
        "vp9" => &[
            "libvpx-vp9",
            "-crf",
            "15",
            "-b:v",
            "0",
            "-row-mt",
            "1",
            "-deadline",
            "good",
            "-cpu-used",
            "4",
        ],
        "hevc" => &[
            "libx265",
            "-preset",
            "fast",
            "-crf",
            "14",
            "-x265-params",
            "log-level=error",
        ],
        _ => &["libx264", "-preset", "medium", "-crf", "14"],
    }
}

/// Opus refuses the "side" flavours of surround that AC-3 and DTS decode to.
/// Listing what it does accept lets ffmpeg pick the nearest one, and leaves a
/// stereo track stereo.
const OPUS_LAYOUTS: &str = "aformat=channel_layouts=7.1|6.1|5.1|5.0|quad|3.0|stereo|mono";

fn sound_args(step: &Step, position: usize, channels: i64) -> Vec<String> {
    let codec = format!("-c:a:{position}");
    let bitrate = format!("-b:a:{position}");
    match (step.how, step.to.as_str()) {
        (How::Copy, _) => vec![codec, "copy".into()],
        (_, "alac") => vec![codec, "alac".into()],
        (_, "opus") => vec![
            codec,
            "libopus".into(),
            bitrate,
            format!("{}k", 128 * channels),
            format!("-filter:a:{position}"),
            OPUS_LAYOUTS.into(),
        ],
        _ => vec![codec, "aac".into(), bitrate, format!("{}k", 160 * channels)],
    }
}

/// Builds the argument array. Never a shell string, and every track is mapped
/// by index: left to choose, ffmpeg takes one of each kind and silently drops
/// the second language.
pub fn convert_args(
    input_path: &Path,
    output_path: &Path,
    source: &Source,
    target: Target,
    portable: bool,
) -> Vec<String> {
    let Plan {
        picture,
        sounds,
        captions,
        ..
    } = plan_conversion(source, target, portable);

    let mut args: Vec<String> = [
        "-y",
        "-v",
        "error",
        "-nostats",
        "-progress",
        "pipe:1",
        // An AVI stores no timestamps, and the other containers will not do
        // without.
        "-fflags",
        "+genpts",
        "-i",
    ]
    .map(String::from)
    .to_vec();
    args.push(input_path.to_string_lossy().into_owned());

    for step in std::iter::once(&picture).chain(&sounds).chain(&captions) {
        args.extend(["-map".into(), format!("0:{}", step.index)]);
    }

    args.push("-c:v:0".into());
    if picture.how == How::Copy {
        args.push("copy".into());
    } else {
        args.extend(picture_args(&picture.to).iter().map(ToString::to_string));
        // Otherwise left alone, so ffmpeg keeps the source's own chroma and
        // depth.
        if portable && target.expects_portable() {
            let format = if picture.to == "hevc" {
                "yuv420p10le"
            } else {
                "yuv420p"
            };
            args.extend(["-pix_fmt".into(), format.into()]);
        }
    }

    if target.expects_portable() {
        // Without hvc1 the file declares the generic hev1 entry, and QuickTime
        // refuses to play it.
        if picture.to == "hevc" {
            args.extend(["-tag:v:0".into(), "hvc1".into()]);
        }
        args.extend(["-movflags".into(), "+faststart".into()]);
    }

    for (position, (step, sound)) in sounds.iter().zip(&source.sounds).enumerate() {
        args.extend(sound_args(step, position, sound.channels));
    }
    for (position, step) in captions.iter().enumerate() {
        let to = if step.how == How::Copy {
            "copy"
        } else {
            &step.to
        };
        args.extend([format!("-c:s:{position}"), to.into()]);
    }

    // Dolby Vision's own box counts as unofficial, and without this it is left
    // out of an otherwise untouched copy.
    args.extend(["-strict".into(), "unofficial".into()]);
    args.push(output_path.to_string_lossy().into_owned());
    args
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn video(codec: &str, pixel_format: &str) -> Value {
        json!({ "codec_type": "video", "codec_name": codec, "pix_fmt": pixel_format,
                "width": 1920, "height": 1080 })
    }

    fn audio(codec: &str, channels: i64) -> Value {
        json!({ "codec_type": "audio", "codec_name": codec, "channels": channels })
    }

    fn subtitle(codec: &str) -> Value {
        json!({ "codec_type": "subtitle", "codec_name": codec })
    }

    fn read(format: Value, extension: &str, streams: Vec<Value>) -> Result<Source, String> {
        let streams: Vec<Value> = streams
            .into_iter()
            .enumerate()
            .map(|(index, mut stream)| {
                stream["index"] = json!(index);
                stream
            })
            .collect();
        source_from_probe(
            &json!({ "format": format, "streams": streams }),
            extension,
            1000,
        )
    }

    fn mkv(streams: Vec<Value>) -> Source {
        let format = json!({ "format_name": "matroska,webm", "duration": "10" });
        read(format, "mkv", streams).unwrap()
    }

    /// "h264>h264:copy" reads better in a failure than a struct does.
    fn say(step: &Step) -> String {
        format!("{}>{}:{}", step.from, step.to, json!(step.how)).replace('"', "")
    }

    fn picture(codec: &str, pixel_format: &str, target: Target) -> String {
        let source = mkv(vec![video(codec, pixel_format)]);
        say(&plan_conversion(&source, target, false).picture)
    }

    fn sounds(plan: &Plan) -> Vec<String> {
        plan.sounds.iter().map(say).collect()
    }

    fn captions(plan: &Plan) -> Vec<String> {
        plan.captions.iter().map(say).collect()
    }

    #[test]
    fn an_ordinary_mkv_becomes_an_mp4_without_re_encoding() {
        let source = mkv(vec![video("h264", "yuv420p"), audio("aac", 2)]);
        let plan = plan_conversion(&source, Target::Mp4, false);
        assert_eq!(say(&plan.picture), "h264>h264:copy");
        assert_eq!(sounds(&plan), ["aac>aac:copy"]);
        assert!(plan.exact && plan.portable && !plan.redundant);
    }

    #[test]
    fn asking_for_a_portable_file_re_encodes_only_what_needs_it() {
        let source = mkv(vec![video("vp9", "yuv420p"), audio("aac", 2)]);
        // Copying is not blocked by a codec few players open, but it is said.
        let plain = plan_conversion(&source, Target::Mp4, false);
        assert_eq!(say(&plain.picture), "vp9>vp9:copy");
        assert!(plain.exact && !plain.portable);

        let asked = plan_conversion(&source, Target::Mp4, true);
        assert_eq!(say(&asked.picture), "vp9>h264:encode");
        assert_eq!(sounds(&asked), ["aac>aac:copy"]);
        assert!(!asked.exact && asked.portable);

        let opus = mkv(vec![video("h264", "yuv420p"), audio("opus", 2)]);
        let asked = plan_conversion(&opus, Target::Mp4, true);
        assert_eq!(say(&asked.picture), "h264>h264:copy");
        assert_eq!(sounds(&asked), ["opus>aac:encode"]);
    }

    #[test]
    fn portability_is_offered_only_where_it_changes_something() {
        let offered = |streams| -> Vec<bool> {
            offers(&mkv(streams))
                .iter()
                .map(|offer| offer.portable.is_some())
                .collect()
        };
        assert_eq!(
            offered(vec![video("h264", "yuv420p")]),
            [false, false, false, false]
        );
        // A MOV cannot take VP9 at all, so there it is re-encoded either way.
        assert_eq!(
            offered(vec![video("vp9", "yuv420p")]),
            [true, false, false, false]
        );
    }

    #[test]
    fn each_container_takes_its_own_codecs() {
        assert_eq!(picture("vp9", "yuv420p", Target::Mov), "vp9>h264:encode");
        assert_eq!(picture("av1", "yuv420p", Target::Mov), "av1>h264:encode");
        assert_eq!(picture("av1", "yuv420p", Target::Mp4), "av1>av1:copy");
        for codec in ["h264", "prores", "wmv3", "ffv1", "vp9"] {
            assert_eq!(
                picture(codec, "yuv420p", Target::Mkv),
                format!("{codec}>{codec}:copy")
            );
        }
        assert_eq!(picture("qtrle", "rgb24", Target::Mkv), "qtrle>h264:encode");

        let source = mkv(vec![video("h264", "yuv420p"), audio("aac", 2)]);
        let webm = plan_conversion(&source, Target::Webm, false);
        assert_eq!(say(&webm.picture), "h264>vp9:encode");
        assert_eq!(sounds(&webm), ["aac>opus:encode"]);
        assert!(!webm.exact);
    }

    #[test]
    fn sound_that_does_not_fit_an_mp4_is_kept_losslessly() {
        let source = mkv(vec![
            video("h264", "yuv420p"),
            audio("pcm_s16le", 2),
            audio("vorbis", 2),
        ]);
        let mp4 = plan_conversion(&source, Target::Mp4, false);
        assert_eq!(
            sounds(&mp4),
            ["pcm_s16le>alac:lossless", "vorbis>alac:lossless"]
        );
        assert!(mp4.exact);
        let mov = plan_conversion(&source, Target::Mov, false);
        assert_eq!(sounds(&mov)[0], "pcm_s16le>pcm_s16le:copy");
    }

    #[test]
    fn a_ten_bit_source_stays_ten_bit() {
        assert_eq!(
            picture("vp9", "yuv420p10le", Target::Mov),
            "vp9>hevc:encode"
        );
        // MSB-aligned formats spell the depth differently.
        assert_eq!(picture("vp9", "p010le", Target::Mov), "vp9>hevc:encode");
    }

    #[test]
    fn h264_outside_the_common_profile_is_not_portable() {
        let plays = |codec, pixel_format, target| {
            plan_conversion(&mkv(vec![video(codec, pixel_format)]), target, false).portable
        };
        assert!(!plays("h264", "yuv444p", Target::Mp4));
        assert!(!plays("h264", "yuv420p10le", Target::Mp4));
        assert!(plays("hevc", "yuv420p10le", Target::Mp4));
        assert!(plays("prores", "yuv422p10le", Target::Mov));
    }

    #[test]
    fn text_captions_change_dialect_and_bitmap_ones_are_reported() {
        let source = mkv(vec![
            video("h264", "yuv420p"),
            subtitle("subrip"),
            subtitle("hdmv_pgs_subtitle"),
            subtitle("mov_text"),
        ]);
        let mp4 = plan_conversion(&source, Target::Mp4, false);
        assert_eq!(
            captions(&mp4),
            ["subrip>mov_text:text", "mov_text>mov_text:copy"]
        );
        assert_eq!(mp4.dropped, ["1 image-based subtitle track"]);

        let mkv = plan_conversion(&source, Target::Mkv, false);
        assert_eq!(
            captions(&mkv),
            [
                "subrip>subrip:copy",
                "hdmv_pgs_subtitle>hdmv_pgs_subtitle:copy",
                "mov_text>subrip:text",
            ]
        );
        assert!(mkv.dropped.is_empty());
    }

    #[test]
    fn a_cover_image_is_not_mistaken_for_the_picture() {
        let mut cover = video("mjpeg", "yuvj420p");
        cover["disposition"] = json!({ "attached_pic": 1 });
        let source = mkv(vec![cover, video("h264", "yuv420p"), audio("aac", 2)]);
        assert_eq!(source.picture.track.codec, "h264");
        assert_eq!(source.picture.track.index, 1);
        assert_eq!(
            plan_conversion(&source, Target::Mp4, false).dropped,
            ["1 cover image"]
        );
    }

    #[test]
    fn a_file_with_no_picture_is_refused() {
        assert!(read(json!({}), "mp3", vec![audio("mp3", 2)]).is_err());
        assert!(source_from_probe(&Value::Null, "mp4", 1).is_err());
    }

    #[test]
    fn the_container_is_read_from_the_file_not_from_its_name() {
        let redundant = |extension: &str, brand: &str, codec: &str, portable: bool| {
            let format = json!({ "format_name": "mov,mp4,m4a,3gp,3g2,mj2",
                                 "tags": { "major_brand": brand } });
            let source = read(format, extension, vec![video(codec, "yuv420p")]).unwrap();
            plan_conversion(&source, Target::Mp4, portable).redundant
        };
        assert!(redundant("mp4", "isom", "h264", false));
        assert!(redundant("MP4", "isom", "h264", false));
        // A QuickTime file someone renamed is still worth converting.
        assert!(!redundant("mp4", "qt  ", "h264", false));
        assert!(!redundant("m4v", "M4V ", "h264", false));
        // There is real work to do once portability is asked for.
        assert!(redundant("mp4", "isom", "vp9", false));
        assert!(!redundant("mp4", "isom", "vp9", true));
    }

    fn line(streams: Vec<Value>, target: Target, portable: bool) -> String {
        convert_args(
            Path::new("/in/-rf.mkv"),
            Path::new("/out/a.out"),
            &mkv(streams),
            target,
            portable,
        )
        .join(" ")
    }

    #[test]
    fn every_track_is_mapped_by_its_index_and_h265_is_tagged() {
        let line = line(
            vec![audio("aac", 2), video("hevc", "yuv420p"), subtitle("ass")],
            Target::Mp4,
            false,
        );
        assert!(line.contains("-i /in/-rf.mkv -map 0:1 -map 0:0 -map 0:2 "));
        assert!(line.contains("-c:v:0 copy -tag:v:0 hvc1 -movflags +faststart"));
        assert!(line.contains("-c:a:0 copy -c:s:0 mov_text"));
        assert!(line.ends_with("-strict unofficial /out/a.out"));
    }

    #[test]
    fn a_copied_picture_is_never_handed_an_encoder_setting() {
        let line = line(
            vec![video("h264", "yuv420p"), audio("aac", 2)],
            Target::Mkv,
            false,
        );
        for setting in ["-crf", "-pix_fmt", "-vf", "-b:v", "hvc1", "movflags"] {
            assert!(!line.contains(setting), "{setting} in {line}");
        }
    }

    #[test]
    fn surround_bound_for_opus_is_given_a_layout_it_accepts() {
        let line = line(
            vec![video("vp9", "yuv420p"), audio("ac3", 6)],
            Target::Webm,
            false,
        );
        assert!(line.contains("-c:a:0 libopus -b:a:0 768k -filter:a:0 aformat=channel_layouts="));
    }
}
