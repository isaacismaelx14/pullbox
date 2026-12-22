//! The scenarios in tests/fixtures/media/cases.json against
//! src-tauri/src/gallery.rs and src-tauri/src/video_encoder.rs.
//!
//! The same file the TypeScript side runs, and the same two shell stubs: this
//! harness writes a wrapper per scenario that exports that scenario's
//! STUB_* variables and then execs the shared stub, so neither side gets a
//! stub of its own to drift against.
//!
//! The wrapper exists because the stubs are configured through the
//! environment. The TypeScript harness can hand each child its own
//! environment, where here the library spawns the child itself and `cargo
//! test` runs every scenario in threads of one process, so setting the
//! process's environment per scenario would have scenarios reading each
//! other's values.
//!
//! What the Rust side does not reach: the binary's path and the cookie
//! browser arrive as arguments rather than from the environment, and
//! `pick_video_encoder`'s memo is not exercised — a `OnceLock` set once per
//! process cannot be re-probed, and the ladder it would have cached is
//! checked directly through `choose_encoder`.

use pullbox_lib::gallery;
use pullbox_lib::validate::Source;
use pullbox_lib::video_encoder;
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/media")
}

fn source_named(name: &str) -> Source {
    match name {
        "youtube" => Source::Youtube,
        "pinterest" => Source::Pinterest,
        "instagram" => Source::Instagram,
        "tiktok" => Source::Tiktok,
        "x" => Source::X,
        other => panic!("the fixture names a source this harness does not know: {other}"),
    }
}

/// A value the shell will hand back unchanged, newlines and quotes included.
fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

/// Writes the wrapper and answers with the path to pass as the binary.
///
/// `__absent__` names a path that was never created, which is how the ENOENT
/// branch is reached: there is nothing to stub about a binary that is missing.
fn make_stub(dir: &Path, stub: &Value, argv_file: &Path) -> PathBuf {
    let bin = stub["bin"].as_str().expect("every stub names a binary");
    if bin == "__absent__" {
        return dir.join("nothing-here");
    }

    let shared = fixtures_dir().join(if bin == "ffmpeg" {
        "stub-ffmpeg.sh"
    } else {
        "stub-gallery-dl.sh"
    });

    let mut script = String::from("#!/bin/sh\n");
    for (variable, field) in [
        ("STUB_STDOUT", "stdout"),
        ("STUB_STDERR", "stderr"),
        ("STUB_ENCODERS", "encoders"),
        ("STUB_WORKS", "works"),
    ] {
        if let Some(value) = stub.get(field).and_then(Value::as_str) {
            script += &format!("export {variable}={}\n", shell_quote(value));
        }
    }
    if let Some(code) = stub.get("exit") {
        script += &format!("export STUB_EXIT={}\n", shell_quote(&code.to_string()));
    }
    if stub.get("listFails").is_some() {
        script += "export STUB_LIST_FAILS=1\n";
    }
    script += &format!(
        "export STUB_ARGV_FILE={}\nexec {} \"$@\"\n",
        shell_quote(&argv_file.to_string_lossy()),
        shell_quote(&shared.to_string_lossy())
    );

    let wrapper = dir.join(format!("{bin}-wrapper"));
    fs::write(&wrapper, script).expect("the wrapper written");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755))
            .expect("the wrapper's mode set");
    }
    wrapper
}

fn answer<T: serde::Serialize>(result: Result<T, String>) -> Value {
    match result {
        Ok(value) => json!({ "ok": serde_json::to_value(value).expect("the answer serialises") }),
        Err(error) => json!({ "threw": error }),
    }
}

#[test]
fn matches_the_typescript_fixtures() {
    let cases: Value = serde_json::from_str(include_str!("../../tests/fixtures/media/cases.json"))
        .expect("the fixtures are valid JSON");

    let root = std::env::temp_dir().join(format!("pullbox-media-rs-{}", std::process::id()));
    fs::create_dir_all(&root).expect("a scratch directory");

    let mut failures: Vec<String> = Vec::new();
    let mut covered = 0usize;
    let mut skipped: Vec<String> = Vec::new();

    for spec in cases["scenarios"].as_array().expect("scenarios") {
        let id = spec["id"].as_str().expect("every scenario has an id");
        let stub = spec.get("stub");

        // The stubs are shell scripts, so these scenarios do not run on
        // Windows — the same exclusion the TypeScript harness makes.
        if stub.is_some() && cfg!(windows) {
            skipped.push(id.to_string());
            continue;
        }

        let dir = root.join(id);
        fs::create_dir_all(&dir).expect("a scenario directory");
        let argv_file = dir.join("argv");
        let bin = stub.map(|stub| make_stub(&dir, stub, &argv_file));
        let bin = bin.as_ref().map(|path| path.to_string_lossy().into_owned());

        let env = spec.get("env");
        let variable = |name: &str| env.and_then(|env| env.get(name)).and_then(Value::as_str);
        let cookies = variable("PULLBOX_COOKIES_FROM_BROWSER");
        let payload = &spec["payload"];

        let got = match spec["ask"].as_str().expect("every scenario asks something") {
            "usesGallery" => json!({
                "ok": gallery::uses_gallery(source_named(
                    payload["source"].as_str().expect("a source"),
                )),
            }),
            "galleryBin" => json!({ "ok": gallery::gallery_bin(variable("PULLBOX_GALLERYDL")) }),
            "downloadArgs" => {
                let nums: Vec<i64> = payload["nums"]
                    .as_array()
                    .expect("a list of items")
                    .iter()
                    .map(|num| num.as_i64().expect("an item number"))
                    .collect();
                json!({
                    "ok": gallery::download_args(
                        payload["url"].as_str().expect("a url"),
                        &nums,
                        payload["dir"].as_str().expect("a directory"),
                        cookies,
                    ),
                })
            }
            "listItems" => answer(gallery::list_items(
                bin.as_deref().expect("a listing scenario stubs its binary"),
                payload["url"].as_str().expect("a url"),
                cookies,
            )),
            "pickVideoEncoder" => answer(video_encoder::choose_encoder(
                bin.as_deref()
                    .expect("an encoder scenario stubs its binary"),
            )),
            // The memo is process-global where the TypeScript gets a fresh
            // process per scenario, so it is cleared here first. A reset that
            // did nothing would leave the previous scenario's answer in place
            // and record no probe at all, which fails rather than passes.
            ask @ ("pickTwice" | "pickResetPick") => {
                let ffmpeg = bin
                    .as_deref()
                    .expect("an encoder scenario stubs its binary");
                video_encoder::reset_video_encoder();
                let first = video_encoder::pick_video_encoder_in(ffmpeg);
                if ask == "pickResetPick" {
                    video_encoder::reset_video_encoder();
                }
                let second = video_encoder::pick_video_encoder_in(ffmpeg);
                json!({ "ok": [answer(first), answer(second)] })
            }
            other => panic!("{id}: the harness does not know how to ask \"{other}\""),
        };
        covered += 1;

        if got != spec["expect"] {
            failures.push(format!(
                "{id}: got {got}, the fixture says {}",
                spec["expect"]
            ));
        }

        if let Some(want) = spec.get("argv").and_then(Value::as_array) {
            let recorded = fs::read_to_string(&argv_file).unwrap_or_default();
            let seen: Vec<&str> = recorded.lines().filter(|line| !line.is_empty()).collect();
            let want: Vec<&str> = want
                .iter()
                .map(|part| part.as_str().expect("an argument"))
                .collect();
            if seen != want {
                failures.push(format!(
                    "{id} (argv): got {seen:?}, the fixture says {want:?}"
                ));
            }
        }
    }

    fs::remove_dir_all(&root).ok();

    assert!(failures.is_empty(), "{}", failures.join("\n"));
    if !skipped.is_empty() {
        println!(
            "skipped on this platform (shell stubs): {}",
            skipped.join(", ")
        );
    }
    let total = cases["scenarios"].as_array().expect("scenarios").len();
    assert_eq!(
        covered + skipped.len(),
        total,
        "every scenario in the fixture has to be asked"
    );
}
