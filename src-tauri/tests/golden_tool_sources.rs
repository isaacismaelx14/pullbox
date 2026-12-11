//! `src/lib/tool-sources.ts` against `src-tauri/src/tool_sources.rs`.

mod golden_support;

use golden_support::{check, text};
use pullbox_lib::tool_sources::{self as t, Download};
use regex::Regex;
use serde_json::{Value, json};

/// JavaScript's `RegExp.prototype.source` escapes a forward slash so the
/// pattern can be pasted straight back into a literal; Rust's `as_str` returns
/// it as written. That is the one difference between the two representations,
/// applied here so everything else still compares byte for byte. The
/// alternative was writing `\\/` in the port, which Rust does accept, but that
/// carries a JavaScript artefact into code meant to outlive it.
fn as_js_source(pattern: &Regex) -> String {
    pattern.as_str().replace('/', r"\/")
}

/// The golden records a RegExp as the marker the generator writes for it, so
/// the comparison lands on the pattern instead of on a shape JSON cannot hold.
/// Built here rather than in a `Serialize` impl, because the marker belongs to
/// the test and not to the data the app passes around.
fn as_golden(download: &Download) -> Value {
    json!({
        "url": download.url,
        "checksum": serde_json::to_value(&download.checksum).unwrap(),
        "approxMb": download.approx_mb,
        "members": download
            .members
            .iter()
            .map(|member| {
                json!({
                    "tool": serde_json::to_value(member.tool).unwrap(),
                    "path": member.path.as_ref().map(|pattern| {
                        json!({ "__regex": as_js_source(pattern), "__flags": "" })
                    }),
                })
            })
            .collect::<Vec<_>>(),
    })
}

#[test]
fn matches_the_typescript_goldens() {
    check(
        include_str!("../../tests/golden/expected/tool-sources.json"),
        |name, args| {
            let first = args.first().cloned().unwrap_or(Value::Null);
            match name {
                "downloadsFor" => match t::downloads_for(text(&first).unwrap_or_default()) {
                    None => Value::Null,
                    Some(downloads) => Value::Array(downloads.iter().map(as_golden).collect()),
                },
                other => panic!("golden names {other}, which the port does not implement"),
            }
        },
    );
}
