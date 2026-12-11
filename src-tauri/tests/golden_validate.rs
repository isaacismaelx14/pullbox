//! Runs `tests/golden/expected/validate.json` — the same file the TypeScript
//! suite checks itself against — through the Rust port. One artifact pins both
//! languages, so a port that merely looks right cannot pass.

use pullbox_lib::validate as v;
use serde_json::{Value, json};

const GOLDEN: &str = include_str!("../../tests/golden/expected/validate.json");

/// JSON cannot hold `undefined`, and a 4097-character argument does not belong
/// in a case file. These are the two markers `tests/golden/cases.json`
/// documents.
fn decode(raw: &Value) -> Value {
    if let Some(object) = raw.as_object() {
        if object.get("__undefined") == Some(&Value::Bool(true)) {
            return Value::Null;
        }
        if let Some(repeat) = object.get("__repeat") {
            let unit = repeat.get("s").and_then(Value::as_str).unwrap_or_default();
            let times = repeat.get("n").and_then(Value::as_u64).unwrap_or_default();
            return Value::String(unit.repeat(times as usize));
        }
    }
    raw.clone()
}

/// A non-string argument has to reach the port as "not a string", because that
/// is the distinction every `typeof raw !== "string"` guard is making.
fn text(value: &Value) -> Option<&str> {
    value.as_str()
}

fn number(value: &Value) -> Option<f64> {
    value.as_f64()
}

fn call(name: &str, args: &[Value]) -> Value {
    let first = args.first().cloned().unwrap_or(Value::Null);
    match name {
        "isAudioFormat" => json!(v::is_audio_format(text(&first).unwrap_or_default())),
        "parseHeight" => json!(v::parse_height(text(&first).unwrap_or_default())),
        "heightLabel" => json!(v::height_label(number(&first).unwrap_or_default() as i64)),
        "classifyPaste" => serde_json::to_value(v::classify_paste(text(&first))).unwrap(),
        "parseSourceUrl" => serde_json::to_value(v::parse_source_url(text(&first))).unwrap(),
        "maskTimecode" => json!(v::mask_timecode(text(&first).unwrap_or_default())),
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
}

#[test]
fn matches_the_typescript_goldens() {
    let golden: Value = serde_json::from_str(GOLDEN).expect("golden is valid JSON");
    let cases = golden["cases"].as_array().expect("golden has cases");
    assert!(!cases.is_empty(), "golden file is empty");

    let mut failures = Vec::new();

    for case in cases {
        let name = case["fn"].as_str().expect("case names a function");
        let raw = case["args"].as_array().expect("case carries args");
        let args: Vec<Value> = raw.iter().map(decode).collect();

        if case.get("threw").is_some() {
            // No case throws today. If one ever does, the port has to be told
            // how to express that before this file can speak for it.
            failures.push(format!("{name}: golden records a throw, unsupported here"));
            continue;
        }

        let expected = case.get("ok").cloned().unwrap_or(Value::Null);
        let actual = call(name, &args);
        if actual != expected {
            failures.push(format!(
                "{name}({}) -> {actual}, golden says {expected}",
                serde_json::to_string(raw).unwrap_or_default(),
            ));
        }
    }

    assert!(
        failures.is_empty(),
        "{} of {} cases disagree with the TypeScript:\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n"),
    );
}
