//! The scenarios in tests/fixtures/playback/cases.json against
//! src-tauri/src/playback.rs.
//!
//! The same file the TypeScript side runs, with the same ffprobe stub written
//! from the same scenario.
//!
//! The direct answers are where the two sides differ in shape. Over there a
//! route builds a real response and the harness reads its status, headers and
//! body back out; here the module describes the answer and the harness renders
//! it — reading the named bytes off the file, so the range arithmetic is still
//! checked against the file rather than against itself.

use std::path::{Path, PathBuf};

use pullbox_lib::playback::{self, ByteRange, DirectBody};
use serde_json::{Value, json};

mod common;
use common::{whole_numbers, write_stub};

fn tidy(root: &Path, spelled: &str) -> PathBuf {
    PathBuf::from(spelled.replace("{{root}}", &root.to_string_lossy()))
}

fn reported(range: &ByteRange) -> Value {
    match range {
        ByteRange::Absent => Value::Null,
        ByteRange::Unsatisfiable => json!("unsatisfiable"),
        ByteRange::Span { start, end } => json!({ "start": start, "end": end }),
    }
}

#[test]
fn matches_the_typescript_fixtures() {
    let cases: Value =
        serde_json::from_str(include_str!("../../tests/fixtures/playback/cases.json"))
            .expect("the fixtures are valid JSON");

    // The stub is a shell script, as it is on the other side.
    if cfg!(windows) {
        return;
    }

    let base = std::env::temp_dir().join(format!("pullbox-playback-rs-{}", std::process::id()));
    let mut failures: Vec<String> = Vec::new();
    let mut covered = 0usize;

    for spec in cases["scenarios"].as_array().expect("scenarios") {
        let id = spec["id"].as_str().expect("every scenario has an id");
        let root = base.join(id);
        std::fs::create_dir_all(&root).expect("a scenario directory");

        let ffprobe = root.join("ffprobe");
        write_stub(&ffprobe, spec.get("probes"));
        let ffprobe = ffprobe.to_string_lossy().into_owned();

        for spelled in spec["folders"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            std::fs::create_dir_all(tidy(&root, spelled.as_str().expect("a path")))
                .expect("the folder is made");
        }

        if let Some(Value::Object(files)) = spec.get("files") {
            for (spelled, file) in files {
                let target = tidy(&root, spelled);
                std::fs::create_dir_all(target.parent().expect("a file has a parent"))
                    .expect("the folder is made");
                let fill = file["fill"].as_str().unwrap_or("x");
                let bytes = file["bytes"].as_u64().unwrap_or(1) as usize;
                std::fs::write(&target, fill.repeat(bytes)).expect("the file is written");
            }
        }

        let header = spec["header"].as_str();
        let got = match spec["ask"].as_str().expect("every scenario asks something") {
            "range" => {
                let size = spec["size"].as_i64().expect("a size");
                json!({ "range": reported(&playback::parse_byte_range(header, size)) })
            }
            "plan" => {
                let file = tidy(&root, spec["file"].as_str().expect("a file"));
                json!({ "plan": playback::plan_playback(&ffprobe, &file) })
            }
            "direct" => {
                let file = tidy(&root, spec["file"].as_str().expect("a file"));
                // The TypeScript reaches the direct path through its entry
                // point, which plans first and dispatches on the answer. The
                // Rust has no entry point yet — the other half of it is the
                // re-encoding path, which arrives with hls — so the harness
                // performs the dispatch, and refuses to answer directly for a
                // file this module would have sent to be re-encoded. Without
                // that, the containers and codecs would go unread here.
                let plan = playback::plan_playback(&ffprobe, &file);
                assert_eq!(
                    plan.mode,
                    playback::PlaybackMode::Direct,
                    "{id}: asks for the direct answer to a file the plan would re-encode"
                );
                let answer = playback::direct_answer(&file, header);
                let body = match &answer.body {
                    DirectBody::Message(text) => text.clone(),
                    DirectBody::Whole => {
                        String::from_utf8(std::fs::read(&file).expect("the file is readable"))
                            .expect("the fixture writes text")
                    }
                    DirectBody::Slice { start, end } => {
                        let whole = std::fs::read(&file).expect("the file is readable");
                        // Inclusive at both ends, and an end before the start
                        // is an empty body rather than a panic.
                        let from = (*start).max(0) as usize;
                        let upto = ((*end + 1).max(*start) as usize).min(whole.len());
                        String::from_utf8(whole[from.min(upto)..upto].to_vec())
                            .expect("the fixture writes text")
                    }
                };
                json!({
                    "status": answer.status,
                    "headers": answer
                        .headers
                        .iter()
                        .map(|(name, value)| (name.clone(), json!(value)))
                        .collect::<serde_json::Map<String, Value>>(),
                    "body": body,
                })
            }
            other => panic!("{id}: the harness does not know how to ask \"{other}\""),
        };

        let got = whole_numbers(&got);
        let want = whole_numbers(&spec["expect"]);
        if got != want {
            failures.push(format!("{id}:\n  got  {got}\n  want {want}"));
        }
        covered += 1;
    }

    std::fs::remove_dir_all(&base).ok();
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    // A harness that silently asked nothing would otherwise pass.
    assert_eq!(
        covered,
        cases["scenarios"].as_array().expect("scenarios").len(),
        "every scenario in the fixture has to be asked"
    );
}
