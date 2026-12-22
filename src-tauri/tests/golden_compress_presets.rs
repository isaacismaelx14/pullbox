//! `src/lib/compress-presets.ts` against `src-tauri/src/compress_presets.rs`.

mod golden_support;

use golden_support::{check, number, text};
use pullbox_lib::compress_presets as c;
use serde_json::{Value, json};

#[test]
fn matches_the_typescript_goldens() {
    check(
        include_str!("../../tests/golden/expected/compress-presets.json"),
        |name, args| {
            let first = args.first().cloned().unwrap_or(Value::Null);
            let codec = text(&first).unwrap_or_default();
            match name {
                "codecFamily" => serde_json::to_value(c::codec_family(codec)).unwrap(),
                "presetsFor" => serde_json::to_value(c::presets_for(codec)).unwrap(),
                "defaultPercent" => json!(c::default_percent(codec)),
                "sourceCaveat" => json!(c::source_caveat(codec)),
                "isHeightCap" => json!(c::is_height_cap(number(&first))),
                "isPercent" => json!(c::is_percent(number(&first))),
                "estimateBytes" => {
                    let analysis: c::Analysis =
                        serde_json::from_value(first).expect("golden carries an analysis");
                    let percent = args.get(1).and_then(number).unwrap_or_default();
                    let seconds = args.get(2).and_then(number).unwrap_or_default();
                    json!(c::estimate_bytes(&analysis, percent, seconds))
                }
                other => panic!("golden names {other}, which the port does not implement"),
            }
        },
    );
}
