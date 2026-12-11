//! `parseLrc` from `src/lib/lyrics.ts` against `src-tauri/src/lyrics.rs`.

mod golden_support;

use golden_support::{check, text};
use pullbox_lib::lyrics as l;
use serde_json::Value;

#[test]
fn matches_the_typescript_goldens() {
    check(
        include_str!("../../tests/golden/expected/lyrics.json"),
        |name, args| {
            let first = args.first().cloned().unwrap_or(Value::Null);
            match name {
                "parseLrc" => {
                    serde_json::to_value(l::parse_lrc(text(&first).unwrap_or_default())).unwrap()
                }
                other => panic!("golden names {other}, which the port does not implement"),
            }
        },
    );
}
