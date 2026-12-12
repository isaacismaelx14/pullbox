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

use pullbox_lib::hls::Sessions;
use pullbox_lib::playback::{self, Asked, Body, ByteRange};
use serde_json::{Value, json};

mod common;
use common::{whole_numbers, write_ffmpeg_stub, write_stub};

fn tidy(root: &Path, spelled: &str) -> PathBuf {
    PathBuf::from(spelled.replace("{{root}}", &root.to_string_lossy()))
}

/// An answer as the TypeScript's own route reports it: the status, the headers
/// it set, and the bytes that actually came out.
fn rendered(answer: &playback::Answer, file: &Path) -> Value {
    let body = match &answer.body {
        Body::Bytes(bytes) => String::from_utf8(bytes.clone()).expect("the fixture writes text"),
        Body::Text(text) => text.clone(),
        Body::Whole => String::from_utf8(std::fs::read(file).expect("the file is readable"))
            .expect("the fixture writes text"),
        Body::Slice { start, end } => {
            let whole = std::fs::read(file).expect("the file is readable");
            // Inclusive at both ends, and an end before the start is an empty
            // body rather than a panic.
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
            "transcode" => {
                let file = tidy(&root, spec["file"].as_str().expect("a file"));
                let encoder = root.join("ffmpeg");
                write_ffmpeg_stub(&encoder, spec.get("ffmpeg"));
                let runs = root.join("runs");
                std::fs::create_dir_all(&runs).expect("the run folder");
                // The module asks the environment where to put its session
                // folders, and this is the one honest way to answer per
                // scenario. The stub claims its run number under STUB_RUNS,
                // which nothing here counts.
                unsafe {
                    std::env::set_var("TMPDIR", &root);
                    std::env::set_var("STUB_RUNS", &runs);
                }

                let sessions = Sessions::new();
                let asked = Asked {
                    range: header,
                    segment: spec["segment"].as_str(),
                    stream_path: "/stream",
                };
                // Through the entry point, as the TypeScript goes: the plan and
                // the dispatch on it are part of what is being pinned.
                let answer = playback::answer(
                    &sessions,
                    &ffprobe,
                    &encoder.to_string_lossy(),
                    &file,
                    &asked,
                    &|| 1_700_000_000_000,
                );
                let rendered = rendered(&answer, &file);
                sessions.destroy_all();
                rendered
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
                rendered(&playback::direct(&file, header), &file)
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
