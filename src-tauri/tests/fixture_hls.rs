//! The scenarios in tests/fixtures/hls/cases.json against src-tauri/src/hls.rs.
//!
//! The same file the TypeScript side runs, with the same ffmpeg stub written
//! from the same scenario, so both languages talk to the same encoder.
//!
//! What the TypeScript patches, this hands in. The clock is an argument, so
//! the sixty-second wait for a first segment is reached by moving it rather
//! than by waiting; and the idle sweep is a method, so a scenario says when it
//! runs. Each scenario gets its own `Sessions`, which is the whole reason the
//! registry is a value here and not a global: these run in threads of one
//! process, and a global would make every scenario everybody else's problem.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use pullbox_lib::hls::{self, Sessions};
use serde_json::{Value, json};

mod common;
use common::whole_numbers;

const BASE: i64 = 1_700_000_000_000;

/// Seconds a single scenario may take before it is given up on.
const SCENARIO_LIMIT: u64 = 30;

/// The clock the module is handed: a base, however far a scenario has moved it,
/// and an armed jump that lands after so many readings — which is how a wait
/// that takes a minute is reached without taking one.
#[derive(Default)]
struct Clock {
    moved: AtomicI64,
    calls_left: AtomicI64,
    jump_by: AtomicI64,
}

impl Clock {
    fn new() -> Self {
        Self {
            moved: AtomicI64::new(0),
            calls_left: AtomicI64::new(-1),
            jump_by: AtomicI64::new(0),
        }
    }

    fn arm(&self, after_calls: i64, by_ms: i64) {
        self.calls_left.store(after_calls, Ordering::Relaxed);
        self.jump_by.store(by_ms, Ordering::Relaxed);
    }

    fn advance(&self, by_ms: i64) {
        self.moved.fetch_add(by_ms, Ordering::Relaxed);
    }

    fn now(&self) -> i64 {
        let left = self.calls_left.load(Ordering::Relaxed);
        if left == 0 {
            self.calls_left.store(-1, Ordering::Relaxed);
            self.advance(self.jump_by.load(Ordering::Relaxed));
        } else if left > 0 {
            self.calls_left.store(left - 1, Ordering::Relaxed);
        }
        BASE + self.moved.load(Ordering::Relaxed)
    }
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

/// The same ffmpeg stub the TypeScript harness writes, from the same JSON: a
/// playlist instead of an encode, with the behaviour inside the script.
fn write_stub(path: &Path, behaviour: Option<&Value>) {
    let nothing = json!({});
    let behaviour = behaviour.unwrap_or(&nothing);
    let text = |key: &str| behaviour.get(key).and_then(Value::as_str);
    let number = |key: &str| behaviour.get(key).and_then(Value::as_f64);

    let mut script = String::from("#!/bin/sh\n");
    script.push_str("# Stands in for ffmpeg. The playlist path is the last argument.\n");
    script.push_str("for last in \"$@\"; do :; done\n");
    script.push_str("dir=$(dirname \"$last\")\n");
    script.push_str("n=1\n");
    script.push_str("while ! mkdir \"$STUB_RUNS/$n\" 2>/dev/null; do n=$((n + 1)); done\n");
    script.push_str("printf '%s\\n' \"$@\" > \"$STUB_RUNS/$n/argv\"\n");

    if let Some(header) = text("header") {
        script.push_str(&format!(
            "printf '%s' {} > \"$last\"\n",
            shell_quote(header)
        ));
        script.push_str(&format!(
            "sleep {}\n",
            number("segmentAfter").unwrap_or(0.3)
        ));
    }
    if let Some(write) = text("write") {
        let bytes = number("segmentBytes").unwrap_or(8.0) as usize;
        script.push_str(&format!(
            "printf '%s' {} > \"$dir/seg00000.ts\"\n",
            shell_quote(&"x".repeat(bytes))
        ));
        script.push_str(&format!("printf '%s' {} > \"$last\"\n", shell_quote(write)));
    }
    if let Some(after) = number("exitAfter") {
        script.push_str(&format!("sleep {after}\n"));
    }
    if let Some(code) = number("exit") {
        script.push_str(&format!("exit {}\n", code as i64));
    }
    script.push_str("sleep 120\n");

    std::fs::write(path, script).expect("the stub is written");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
            .expect("the stub is made runnable");
    }
}

/// Polls, so a scenario reads what happened rather than how fast it happened.
fn gone_within(target: &Path, ms: u64) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(ms);
    loop {
        if !target.exists() {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

fn tidy(root: &Path, text: &str) -> String {
    let uuid = regex::Regex::new(r"pullbox-hls/[0-9a-f-]{36}").expect("a valid pattern");
    let swapped = text.replace(&root.to_string_lossy().to_string(), "{{root}}");
    uuid.replace_all(&swapped, "pullbox-hls/{{id}}")
        .into_owned()
}

fn walk(spec: &Value, root: &Path, ffmpeg: &str, runs: &Path) -> Vec<Value> {
    let clock = Clock::new();
    let sessions = Sessions::new();
    let mut answers: Vec<Value> = Vec::new();
    let mut session: Option<Arc<hls::Session>> = None;

    for step in spec["steps"].as_array().expect("steps") {
        if let Some(args) = step.get("args") {
            let built = hls::hls_args(
                Path::new(args["file"].as_str().expect("a file")),
                args["kbps"].as_i64().expect("a bitrate"),
                Path::new(args["dir"].as_str().expect("a folder")),
            );
            answers.push(json!(
                built
                    .iter()
                    .map(|part| tidy(root, part))
                    .collect::<Vec<_>>()
            ));
        } else if let Some(arm) = step.get("arm") {
            clock.arm(
                arm["afterCalls"].as_i64().expect("a count"),
                arm["byMs"].as_i64().expect("a jump"),
            );
        } else if let Some(by) = step.get("advance").and_then(Value::as_i64) {
            clock.advance(by);
        } else if let Some(ensure) = step.get("ensure") {
            let file = root.join(ensure["file"].as_str().expect("a file"));
            match sessions.ensure(
                ffmpeg,
                &file,
                ensure["kbps"].as_i64().expect("a bitrate"),
                &|| clock.now(),
            ) {
                Ok(found) => {
                    let playlist = std::fs::read_to_string(found.dir.join(hls::PLAYLIST_NAME))
                        .unwrap_or_default();
                    answers.push(json!({
                        "started": true,
                        "playlistNamesSegment": playlist.contains(".ts"),
                    }));
                    session = Some(found);
                }
                Err(why) => answers.push(json!({ "started": false, "error": why })),
            }
        } else if let Some(text) = step.get("write").and_then(Value::as_str) {
            let held = session.as_ref().expect("a session to write into");
            std::fs::write(held.dir.join(hls::PLAYLIST_NAME), text).expect("the playlist");
            answers.push(json!({ "written": true }));
        } else if let Some(segment) = step.get("writeSegment") {
            let held = session.as_ref().expect("a session to write into");
            std::fs::write(
                held.dir.join(segment["name"].as_str().expect("a name")),
                segment["bytes"].as_str().expect("the bytes"),
            )
            .expect("the segment");
            answers.push(json!({ "written": true }));
        } else if let Some(read) = step.get("readPlaylist") {
            let held = session.as_ref().expect("a session to read");
            // Moved by a millisecond first, so that "was it counted as use"
            // can be answered by the timestamp changing. Both languages do
            // this, and the same millisecond lands in both.
            clock.advance(1);
            let before = held.last_access();
            let text = held
                .read_playlist(read["streamPath"].as_str().expect("a path"), clock.now())
                .expect("the playlist is readable");
            answers.push(json!({ "text": text, "touched": held.last_access() != before }));
        } else if let Some(read) = step.get("readSegment") {
            let held = session.as_ref().expect("a session to read");
            clock.advance(1);
            let before = held.last_access();
            let bytes = held.read_segment(read["name"].as_str().expect("a name"), clock.now());
            answers.push(json!({
                "bytes": bytes.as_ref().map(|found| String::from_utf8_lossy(found)),
                "length": bytes.as_ref().map(Vec::len),
                "touched": held.last_access() != before,
            }));
        } else if step.get("sweep").is_some() {
            sessions.sweep(clock.now());
            answers.push(json!({ "swept": true }));
        } else if step.get("untilEncoderStops").is_some() {
            let held = session.as_ref().expect("a session to watch");
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
            while !held.finished() && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            answers.push(json!({ "stopped": held.finished(), "failed": held.failed() }));
        } else if step.get("sessions").is_some() {
            answers.push(json!({ "live": sessions.len() }));
        } else if step.get("dirGone").is_some() {
            let held = session.as_ref().expect("a session to look for");
            answers.push(json!({ "gone": gone_within(&held.dir, 2000) }));
        } else if step.get("runs").is_some() {
            answers.push(json!({
                "runs": std::fs::read_dir(runs).expect("the run folder").count()
            }));
        } else if let Some(argv) = step.get("argv") {
            let text = std::fs::read_to_string(
                runs.join(argv["run"].as_i64().expect("a run").to_string())
                    .join("argv"),
            )
            .expect("that run's argv");
            answers.push(json!(
                text.lines()
                    .filter(|line| !line.is_empty())
                    .map(|line| tidy(root, line))
                    .collect::<Vec<_>>()
            ));
        } else {
            panic!("the harness does not know the step {step}");
        }
    }

    // Nothing is waiting on the lingering stubs, and the folders go with them.
    sessions.destroy_all();
    answers
}

#[test]
fn matches_the_typescript_fixtures() {
    let cases: Value = serde_json::from_str(include_str!("../../tests/fixtures/hls/cases.json"))
        .expect("the fixtures are valid JSON");

    // The stub is a shell script, as it is on the other side.
    if cfg!(windows) {
        return;
    }

    let base = std::env::temp_dir().join(format!("pullbox-hls-rs-{}", std::process::id()));
    let mut failures: Vec<String> = Vec::new();
    let mut covered = 0usize;

    for spec in cases["scenarios"].as_array().expect("scenarios") {
        let id = spec["id"].as_str().expect("every scenario has an id");
        let root = base.join(id);
        let runs = root.join("runs");
        std::fs::create_dir_all(&runs).expect("a scenario directory");

        let ffmpeg = root.join("ffmpeg");
        write_stub(&ffmpeg, spec.get("ffmpeg"));

        // The session folders go under this scenario's own root. The module
        // asks the environment for the machine's temporary directory, and this
        // is the one honest way to answer differently per scenario — which
        // means these scenarios cannot share a process any more than the
        // TypeScript's can.
        unsafe {
            std::env::set_var("TMPDIR", &root);
            std::env::set_var("STUB_RUNS", &runs);
        }

        // Every wait in this module is reached by moving the clock rather
        // than by elapsing, so a scenario still going after this long is one
        // that will never finish. It is run on a thread of its own and given
        // up on, because a test that hangs says far less than one that fails.
        // A given-up thread keeps its stubs, which linger and then leave.
        let (sender, receiver) = std::sync::mpsc::channel();
        let carried = (
            spec.clone(),
            root.clone(),
            ffmpeg.to_string_lossy().into_owned(),
            runs.clone(),
        );
        std::thread::spawn(move || {
            let (spec, root, ffmpeg, runs) = carried;
            let _ = sender.send(walk(&spec, &root, &ffmpeg, &runs));
        });
        let answers = match receiver.recv_timeout(std::time::Duration::from_secs(SCENARIO_LIMIT)) {
            Ok(answers) => answers,
            // Told apart on purpose: one of these is a scenario that will
            // never finish, and the other is one that already fell over and
            // printed why.
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                failures.push(format!("{id}: still running after {SCENARIO_LIMIT}s"));
                covered += 1;
                continue;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                failures.push(format!("{id}: the scenario panicked; see above"));
                covered += 1;
                continue;
            }
        };

        let got = whole_numbers(&json!(answers));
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
