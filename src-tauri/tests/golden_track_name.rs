//! `src/lib/track-name.ts` against `src-tauri/src/track_name.rs`.

mod golden_support;

use golden_support::{check, text};
use pullbox_lib::track_name as t;
use serde_json::{Value, json};

#[test]
fn matches_the_typescript_goldens() {
    check(
        include_str!("../../tests/golden/expected/track-name.json"),
        |name, args| {
            let first = args.first().cloned().unwrap_or(Value::Null);
            match name {
                "parseTrackName" => {
                    let fallback = args.get(1).cloned().unwrap_or(Value::Null);
                    serde_json::to_value(t::parse_track_name(
                        text(&first).unwrap_or_default(),
                        text(&fallback),
                    ))
                    .unwrap()
                }
                "isPlatformCategory" => json!(t::is_platform_category(text(&first))),
                other => panic!("golden names {other}, which the port does not implement"),
            }
        },
    );
}
