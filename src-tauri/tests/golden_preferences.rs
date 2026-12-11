//! `isFocus` from `src/lib/preferences.ts` against
//! `src-tauri/src/preferences.rs`.

mod golden_support;

use golden_support::check;
use pullbox_lib::preferences::Focus;
use serde_json::Value;

#[test]
fn matches_the_typescript_goldens() {
    check(
        include_str!("../../tests/golden/expected/preferences.json"),
        |name, args| {
            let first = args.first().cloned().unwrap_or(Value::Null);
            match name {
                // TypeScript narrows an `unknown`, so its guard answers false
                // for a number, a boolean, an array and an object as well as
                // for a wrong string. Rust's parameter refuses those at the
                // type, so the refusal happens here instead: anything that is
                // not a JSON string never reaches the port, which is the same
                // decision taken one step earlier.
                "isFocus" => Value::Bool(match first.as_str() {
                    Some(text) => Focus::parse(text).is_some(),
                    None => false,
                }),
                other => panic!("golden names {other}, which the port does not implement"),
            }
        },
    );
}
