//! Runs tests/fixtures/compress/cases.json against the Rust port.
//!
//! The scenarios that need a stub run the same shell scripts the TypeScript
//! harness runs, named by argument instead of by environment variable, which is
//! the one difference between the two sides here.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use pullbox_lib::compress::{self, CompressJob, Jobs};
use pullbox_lib::compress_presets::Analysis;
use pullbox_lib::video_encoder::{self, VideoEncoder};
use serde_json::{Value, json};

mod common;
use common::whole_numbers;

/// Scenarios needing a shell stub cannot run where there is no shell.
#[cfg(windows)]
const SPAWNS: bool = false;
#[cfg(not(windows))]
const SPAWNS: bool = true;

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/compress")
}

/// `<root>` stands for the directory this scenario was given, on the way in and
/// on the way out, so a stored path can be written down in the cases file
/// without naming a directory that exists for one run.
fn resolve(value: &Value, root: &Path) -> Value {
    let text = serde_json::to_string(value).expect("a scenario is JSON");
    let spelled = root.to_string_lossy().replace('\\', "\\\\");
    serde_json::from_str(&text.replace("<root>", &spelled)).expect("still JSON")
}

fn mask(value: Value, root: &Path) -> Value {
    let text = serde_json::to_string(&value).expect("an answer is JSON");
    let spelled = root.to_string_lossy().replace('\\', "\\\\");
    serde_json::from_str(&text.replace(&spelled, "<root>")).expect("still JSON")
}

/// Copies a stub next to the scenario's root and points the environment the
/// stub itself reads at what the scenario asked for.
fn install_stub(root: &Path, bin: &str, spec: &Value) -> PathBuf {
    let target = root.join(bin);
    std::fs::copy(fixture_dir().join(format!("stub-{bin}.sh")), &target)
        .expect("the stub is copyable");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755))
            .expect("the stub is executable");
    }
    for (key, value) in spec.as_object().into_iter().flatten() {
        let spelled = match value {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        // The stub reads its answers from the environment, same as it does
        // under the TypeScript harness.
        unsafe { std::env::set_var(format!("STUB_{}", key.to_uppercase()), spelled) };
    }
    unsafe { std::env::set_var("STUB_ARGV_FILE", root.join("argv.txt")) };
    target
}

fn clear_stub_env() {
    for key in [
        "STUB_ARGV_FILE",
        "STUB_STDOUT",
        "STUB_STDERR",
        "STUB_EXIT",
        "STUB_ENCODERS",
        "STUB_WORKS",
        "STUB_PROGRESS",
        "STUB_OUTPUT_BYTES",
    ] {
        unsafe { std::env::remove_var(key) };
    }
}

/// What the stub was handed, one argv per block.
fn argv_blocks(root: &Path) -> Option<Value> {
    let raw = std::fs::read_to_string(root.join("argv.txt")).ok()?;
    let blocks: Vec<Vec<String>> = raw
        .split("---\n")
        .map(|block| {
            block
                .lines()
                .filter(|line| !line.is_empty())
                .map(ToString::to_string)
                .collect::<Vec<String>>()
        })
        .filter(|block| !block.is_empty())
        .collect();
    (!blocks.is_empty()).then(|| json!(blocks))
}

fn analysis_of(value: &Value) -> Analysis {
    serde_json::from_value(value.clone()).expect("a scenario's analysis")
}

fn encoder_of(value: &Value) -> VideoEncoder {
    let name = value["name"].as_str().expect("an encoder name");
    *video_encoder::CANDIDATES
        .iter()
        .find(|candidate| candidate.name == name)
        .unwrap_or_else(|| panic!("the fixture names an encoder this build does not list: {name}"))
}

fn walk(spec: &Value, root: &Path) -> Value {
    let jobs = Jobs::new();

    match spec["ask"].as_str().expect("an ask") {
        "args" => {
            let input = spec["inputPath"].as_str().unwrap_or("/in/clip.mp4");
            let output = spec["outputPath"]
                .as_str()
                .unwrap_or("/out/clip (compressed).mp4");
            json!({
                "args": compress::encode_args(
                    Path::new(input),
                    Path::new(output),
                    &analysis_of(&spec["analysis"]),
                    &serde_json::from_value(spec["settings"].clone()).expect("settings"),
                    &encoder_of(&spec["encoder"]),
                ),
            })
        }
        "settings" => {
            let answer = compress::parse_settings(&spec["raw"], &analysis_of(&spec["analysis"]));
            json!({
                "settings": match answer {
                    Ok(settings) => json!(settings),
                    // The TypeScript hands the message back as a value rather
                    // than throwing it, so the shape is `{ error }` either way.
                    Err(why) => json!({ "error": why }),
                },
            })
        }
        "analyze" => {
            let size = spec["sizeBytes"].as_i64().unwrap_or(0);
            let file = root.join("input.mp4");
            std::fs::create_dir_all(root).expect("the root");
            std::fs::write(&file, vec![0u8; size.max(0) as usize % 64]).expect("the input");
            let ffprobe = install_stub(root, "ffprobe", &spec["stub"]["ffprobe"]);
            let answer = compress::analyze(&ffprobe.to_string_lossy(), &file, size);
            let mut out = match answer {
                Ok(analysis) => json!({ "analysis": analysis }),
                Err(why) => json!({ "failed": why }),
            };
            if let Some(argv) = argv_blocks(root) {
                out["argv"] = argv;
            }
            out
        }
        "list" => {
            compress::load(&jobs, root);
            json!({ "jobs": jobs.list() })
        }
        "encode" => {
            compress::load(&jobs, root);
            let ffmpeg = install_stub(root, "ffmpeg", &spec["stub"]["ffmpeg"]);
            let spelled = ffmpeg.to_string_lossy().into_owned();

            let seen = RefCell::new(Vec::new());
            let id = spec["job"].as_str().expect("a job id");

            // The settings the encode is started with, which the TypeScript's
            // startCompress writes onto the job before queueing it.
            if let Some(mut job) = jobs.get(id) {
                job.settings =
                    Some(serde_json::from_value(spec["settings"].clone()).expect("settings"));
                jobs.put(job);
            }

            compress::encode(
                &jobs,
                root,
                &spelled,
                id,
                &|| video_encoder::choose_encoder(&spelled),
                &|view| seen.borrow_mut().push(json!(view.percent)),
            );

            let view = jobs
                .get(id)
                .map(|job| json!(compress::to_compress_view(&job)));
            let mut left: Option<Vec<String>> =
                std::fs::read_dir(root.join(id)).ok().map(|entries| {
                    entries
                        .filter_map(Result::ok)
                        .map(|entry| entry.file_name().to_string_lossy().into_owned())
                        .collect()
                });
            if let Some(names) = left.as_mut() {
                names.sort();
            }

            let mut out = json!({
                "job": view,
                "percents": *seen.borrow(),
                "leftBehind": left,
            });
            if let Some(argv) = argv_blocks(root) {
                out["argv"] = argv;
            }
            out
        }
        other => panic!("the harness does not know how to ask \"{other}\""),
    }
}

#[test]
fn matches_the_typescript_fixtures() {
    let cases: Value = serde_json::from_str(
        &std::fs::read_to_string(fixture_dir().join("cases.json"))
            .expect("the cases file is readable"),
    )
    .expect("the cases file is JSON");

    let temp = std::env::temp_dir().join(format!("pullbox-compress-{}", uuid::Uuid::new_v4()));
    let mut failures = Vec::new();
    let mut covered = 0;
    let mut skipped = 0;

    for spec in cases["scenarios"]
        .as_array()
        .expect("an array of scenarios")
    {
        let id = spec["id"].as_str().expect("an id");
        if spec.get("stub").is_some() && !SPAWNS {
            skipped += 1;
            continue;
        }

        let root = temp.join(id);
        std::fs::create_dir_all(&root).expect("the scenario folder");
        // Only what is seeded and handed in is resolved; the expectation keeps
        // its `<root>` token, which is what the answer is masked back to.
        let asked = resolve(spec, &root);

        if let Some(stored) = asked.get("stored") {
            std::fs::write(
                root.join(compress::INDEX_NAME),
                serde_json::to_string(&json!({ "version": 1, "jobs": stored }))
                    .expect("the seed is JSON"),
            )
            .expect("the seeded index");
        }
        for (relative, bytes) in asked["files"].as_object().into_iter().flatten() {
            let target = root.join(relative);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).expect("the file's folder");
            }
            std::fs::write(&target, vec![0u8; bytes.as_u64().unwrap_or(0) as usize])
                .expect("the seeded file");
        }

        clear_stub_env();
        let got = whole_numbers(&mask(walk(&asked, &root), &root));
        let want = whole_numbers(&spec["expect"]);
        covered += 1;
        if got != want {
            failures.push(format!(
                "{id}:\n  want {}\n  got  {}",
                serde_json::to_string(&want).unwrap_or_default(),
                serde_json::to_string(&got).unwrap_or_default(),
            ));
        }
    }

    let _ = std::fs::remove_dir_all(&temp);
    assert!(
        failures.is_empty(),
        "{} of {covered} scenarios disagree ({skipped} skipped):\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert_eq!(
        covered + skipped,
        72,
        "the cases file holds a different number of scenarios"
    );
    let _: Option<CompressJob> = None;
}
