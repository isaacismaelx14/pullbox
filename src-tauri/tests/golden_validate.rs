//! `src/lib/validate.ts` against `src-tauri/src/validate.rs`.

mod golden_support;

use golden_support::{check, number, text};
use pullbox_lib::validate as v;
use serde_json::{Value, json};

#[test]
fn matches_the_typescript_goldens() {
    check(
        include_str!("../../tests/golden/expected/validate.json"),
        |name, args| {
            let first = args.first().cloned().unwrap_or(Value::Null);
            match name {
                "isAudioFormat" => {
                    json!(v::is_audio_format(text(&first).unwrap_or_default()))
                }
                "parseHeight" => json!(v::parse_height(text(&first).unwrap_or_default())),
                "heightLabel" => {
                    json!(v::height_label(number(&first).unwrap_or_default() as i64))
                }
                "classifyPaste" => serde_json::to_value(v::classify_paste(text(&first))).unwrap(),
                "parseSourceUrl" => {
                    serde_json::to_value(v::parse_source_url(text(&first))).unwrap()
                }
                "maskTimecode" => {
                    json!(v::mask_timecode(text(&first).unwrap_or_default()))
                }
                "parseTimecode" => json!(v::parse_timecode(text(&first))),
                "isQuality" => json!(v::is_quality(text(&first))),
                "formatDuration" => json!(v::format_duration(number(&first))),
                "formatBytes" => json!(v::format_bytes(number(&first))),
                "safeFilename" => {
                    let fallback = args.get(1).cloned().unwrap_or(Value::Null);
                    json!(v::safe_filename(
                        text(&first).unwrap_or_default(),
                        text(&fallback).unwrap_or_default(),
                    ))
                }
                "isPlayableFile" => json!(v::is_playable_file(text(&first))),
                "isAudioFileName" => json!(v::is_audio_file_name(text(&first))),
                other => panic!("golden names {other}, which the port does not implement"),
            }
        },
    );
}
