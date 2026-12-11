//! `videoIdFrom` and `classify` from `src/lib/youtube-versions.ts` against
//! `src-tauri/src/youtube_versions.rs`.

mod golden_support;

use golden_support::{check, text};
use pullbox_lib::youtube_versions::{self as yv, MusicTags};
use serde_json::Value;

#[test]
fn matches_the_typescript_goldens() {
    check(
        include_str!("../../tests/golden/expected/youtube-versions.json"),
        |name, args| {
            let first = args.first().cloned().unwrap_or(Value::Null);
            match name {
                "videoIdFrom" => {
                    serde_json::to_value(yv::video_id_from(text(&first).unwrap_or_default()))
                        .unwrap()
                }
                "classify" => {
                    let tags: Option<MusicTags> =
                        serde_json::from_value(first).expect("the golden's tags parse");
                    serde_json::to_value(yv::classify(tags.as_ref())).unwrap()
                }
                other => panic!("golden names {other}, which the port does not implement"),
            }
        },
    );
}
