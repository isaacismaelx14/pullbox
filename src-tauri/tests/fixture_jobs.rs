//! Runs tests/fixtures/jobs/cases.json against the Rust port.
//!
//! The same stub shell script the TypeScript harness uses stands in for
//! yt-dlp, and the same `<root>` token stands for the folder each scenario is
//! given. What the TypeScript reads from the environment as it is imported
//! arrives here as arguments, so the harness reads the scenario's `env` block
//! itself and hands the values in.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use pullbox_lib::jobs::{self, Asked, Clip, Jobs, MusicTags, Roots};
use pullbox_lib::tools::node_platform;
use pullbox_lib::validate::Source;
use serde_json::{Value, json};

mod common;
use common::whole_numbers;

/// Scenarios needing a shell stub, or a folder with no write permission,
/// cannot run where there is neither.
#[cfg(windows)]
const POSIX: bool = false;
#[cfg(not(windows))]
const POSIX: bool = true;

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/jobs")
}

fn resolve(value: &Value, root: &Path) -> Value {
    let text = serde_json::to_string(value).expect("a scenario is JSON");
    let spelled = root.to_string_lossy().replace('\\', "\\\\");
    serde_json::from_str(&text.replace("<root>", &spelled)).expect("still JSON")
}

/// The root, then whatever a run invented: the job's id and its creation time.
fn mask(value: Value, root: &Path, masks: &[(String, String)]) -> Value {
    let mut text = serde_json::to_string(&value).expect("an answer is JSON");
    let spelled = root.to_string_lossy().replace('\\', "\\\\");
    text = text.replace(&spelled, "<root>");
    for (found, token) in masks {
        text = text.replace(found, token);
    }
    serde_json::from_str(&text).expect("still JSON")
}

fn install_stub(root: &Path, spec: &Value) -> PathBuf {
    let target = root.join("yt-dlp");
    std::fs::copy(fixture_dir().join("stub-yt-dlp.sh"), &target).expect("the stub is copyable");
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
        unsafe { std::env::set_var(format!("STUB_{}", key.to_uppercase()), spelled) };
    }
    unsafe { std::env::set_var("STUB_ARGV_FILE", root.join("argv.txt")) };
    target
}

fn clear_stub_env() {
    for key in [
        "STUB_ARGV_FILE",
        "STUB_JSON",
        "STUB_JSON2",
        "STUB_STDERR",
        "STUB_STDERR2",
        "STUB_EXIT",
        "STUB_EXIT2",
        "STUB_PROGRESS",
        "STUB_OUTPUT_NAME",
        "STUB_OUTPUT_BYTES",
        "STUB_EXTRA_FILES",
    ] {
        unsafe { std::env::remove_var(key) };
    }
}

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

fn source_of(value: &Value) -> Option<Source> {
    match value.as_str()? {
        "youtube" => Some(Source::Youtube),
        "pinterest" => Some(Source::Pinterest),
        "instagram" => Some(Source::Instagram),
        "tiktok" => Some(Source::Tiktok),
        "x" => Some(Source::X),
        other => panic!("the fixture names a source this build does not list: {other}"),
    }
}

fn asked_of(value: &Value) -> Asked {
    Asked {
        url: value["url"].as_str().unwrap_or_default().to_string(),
        source: source_of(&value["source"]).expect("a new job names its source"),
        quality: value["quality"].as_str().unwrap_or("best").to_string(),
        item_nums: value["itemNums"]
            .as_array()
            .map(|nums| nums.iter().filter_map(Value::as_i64).collect::<Vec<i64>>()),
        clip: value["clip"].as_object().map(|clip| Clip {
            start: clip["start"].as_f64().unwrap_or(0.0),
            end: clip["end"].as_f64().unwrap_or(0.0),
        }),
        title: value["title"].as_str().unwrap_or_default().to_string(),
        thumbnail: value["thumbnail"].as_str().map(ToString::to_string),
        music: value
            .get("music")
            .filter(|found| found.is_object())
            .and_then(|found| serde_json::from_value::<MusicTags>(found.clone()).ok()),
    }
}

/// The reading of the clock every scenario shares, so an age is a fixed age.
const NOW: i64 = 1_765_000_000_000;

fn walk(
    spec: &Value,
    roots: &Roots,
    bin: &str,
    cookies: Option<&str>,
) -> (Value, Vec<(String, String)>) {
    let jobs = Jobs::new();
    let root = roots.root.as_path();
    let mut masks = Vec::new();

    let answer = match spec["ask"].as_str().expect("an ask") {
        "probe" => {
            let url = spec["url"].as_str().unwrap_or_default();
            match jobs::probe(bin, url, source_of(&spec["source"]), cookies) {
                Ok(result) => json!({ "probe": result }),
                Err(why) => json!({ "failed": why }),
            }
        }

        "environment" => {
            let described = jobs::describe_environment(bin, roots, node_platform());
            json!({
                "environment": {
                    "bin": described.bin,
                    "outputDir": described.output_dir,
                    "retention": described.retention,
                    "platformIsThisOne": described.platform == node_platform(),
                },
                "auth": jobs::auth_args(cookies),
            })
        }

        "list" => {
            jobs::load(&jobs, roots, NOW);
            json!({ "jobs": jobs.list(), "remaining": on_disk(root) })
        }

        "download" => {
            jobs::load(&jobs, roots, NOW);
            let seen: RefCell<Vec<Value>> = RefCell::new(Vec::new());
            let created = jobs::create_job(&jobs, roots, asked_of(&spec["job"]), NOW);
            let tools = jobs::Tools {
                ytdlp: bin,
                gallery: "gallery-dl",
                cookies,
            };
            jobs::execute(&jobs, roots, &tools, &created.id, &|view| {
                // The rates belong in the stream: clearing them when the
                // transfer ends is a decision a record without them hides.
                seen.borrow_mut().push(json!({
                    "status": view.status,
                    "percent": view.percent,
                    "speed": view.speed,
                    "eta": view.eta,
                }));
            });
            masks.push((created.id.clone(), "<id>".to_string()));
            masks.push((created.created_at.to_string(), "\"<when>\"".to_string()));

            let all = seen.into_inner();
            let changes: Vec<&Value> = all
                .iter()
                .enumerate()
                .filter(|(index, change)| *index == 0 || **change != all[index - 1])
                .map(|(_, change)| change)
                .collect();

            json!({
                "job": jobs.get(&created.id).as_ref().map(jobs::to_view),
                "changes": changes,
                "produced": on_disk(&root.join(&created.id)),
            })
        }

        "relocate" => {
            jobs::load(&jobs, roots, NOW);
            let to = resolve(&spec["to"], root);
            let moved = jobs::relocate_job_file(
                &jobs,
                root,
                spec["job"].as_str().unwrap_or_default(),
                Path::new(to.as_str().unwrap_or_default()),
            );
            json!({ "moved": moved, "jobs": jobs.list() })
        }

        other => panic!("the harness does not know how to ask \"{other}\""),
    };

    (answer, masks)
}

/// What is in a folder, so a scenario can say nothing was deleted.
fn on_disk(dir: &Path) -> Value {
    match std::fs::read_dir(dir) {
        Err(_) => Value::Null,
        Ok(entries) => {
            let mut names: Vec<String> = entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| name != jobs::INDEX_NAME)
                .collect();
            names.sort();
            json!(names)
        }
    }
}

#[test]
fn matches_the_typescript_fixtures() {
    let cases: Value = serde_json::from_str(
        &std::fs::read_to_string(fixture_dir().join("cases.json")).expect("the cases file"),
    )
    .expect("the cases file is JSON");

    let temp = std::env::temp_dir().join(format!("pullbox-jobs-rs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp);

    let mut failures = Vec::new();
    let (mut covered, mut skipped) = (0usize, 0usize);

    for spec in cases["scenarios"].as_array().expect("scenarios") {
        let id = spec["id"].as_str().unwrap_or("<unnamed>");
        let needs_posix = spec.get("stub").is_some() || spec["readOnlyRoot"] == json!(true);
        if needs_posix && !POSIX {
            skipped += 1;
            continue;
        }

        let home = temp.join(id);
        std::fs::create_dir_all(&home).expect("the scenario's folder");

        // Naming an output folder is what turns retention off, so a scenario
        // about retention cannot have one named for it: it gets the built-in
        // folder under a working directory of its own instead.
        let own = spec["ownFolder"] == json!(true);
        let roots = if own {
            jobs::roots(None, &home)
        } else {
            jobs::roots(Some(&home.to_string_lossy()), &home)
        };
        let root = roots.root.clone();
        std::fs::create_dir_all(&root).expect("the scenario's root");

        let env = &spec["env"];
        let bin_override = env["PULLBOX_YTDLP"].as_str();
        let cookies = env["PULLBOX_COOKIES_FROM_BROWSER"].as_str();

        let asked = resolve(spec, &root);

        if let Some(stored) = asked.get("stored") {
            std::fs::write(
                root.join(jobs::INDEX_NAME),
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
        for relative in asked["dirs"].as_array().into_iter().flatten() {
            std::fs::create_dir_all(root.join(relative.as_str().unwrap_or_default()))
                .expect("the seeded folder");
        }
        for (relative, when) in asked["touch"].as_object().into_iter().flatten() {
            let target = root.join(relative);
            std::fs::create_dir_all(&target).expect("the folder to date");
            set_modified(&target, when.as_i64().unwrap_or(0));
        }

        clear_stub_env();
        let bin = match spec.get("stub") {
            Some(stub) => install_stub(&root, stub).to_string_lossy().into_owned(),
            None => jobs::ytdlp_bin(bin_override),
        };

        if asked["readOnlyRoot"] == json!(true) {
            lock(&root);
        }

        let (answer, masks) = walk(&asked, &roots, &bin, cookies);
        let got = whole_numbers(&mask(answer, &root, &masks));

        // A scenario that is not about the command line says so, because
        // twelve of them pin it in full and the rest would only repeat it.
        let mut got = got;
        if spec["argv"] != json!(false)
            && let Some(blocks) = argv_blocks(&root)
        {
            got["argv"] = whole_numbers(&mask(blocks, &root, &masks));
        }

        let want = whole_numbers(&spec["expect"]);
        covered += 1;
        if got != want {
            failures.push(format!(
                "{id}:\n  want {}\n  got  {}",
                serde_json::to_string(&want).unwrap_or_default(),
                serde_json::to_string(&got).unwrap_or_default(),
            ));
        }
        if asked["readOnlyRoot"] == json!(true) {
            unlock(&root);
        }
    }

    clear_stub_env();
    let _ = std::fs::remove_dir_all(&temp);
    assert!(
        failures.is_empty(),
        "{} of {covered} scenarios disagree ({skipped} skipped):\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert_eq!(
        covered + skipped,
        59,
        "the cases file holds a different number of scenarios"
    );
}

/// A folder's modification time, set deliberately: an adopted folder takes its
/// creation time from here rather than from the clock.
fn set_modified(target: &Path, millis: i64) {
    let when = std::time::UNIX_EPOCH + std::time::Duration::from_millis(millis as u64);
    let times = std::fs::FileTimes::new().set_modified(when);
    let mut options = std::fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.read(true).custom_flags(libc_o_directory());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_WRITE_ATTRIBUTES, and FILE_FLAG_BACKUP_SEMANTICS, without which
        // Windows does not open a folder.
        options.access_mode(0x0100).custom_flags(0x0200_0000);
    }
    options
        .open(target)
        .and_then(|folder| folder.set_times(times))
        .expect("the folder dated");
}

#[cfg(unix)]
fn libc_o_directory() -> i32 {
    // O_DIRECTORY, so the open cannot land on something that is not a folder.
    #[cfg(target_os = "macos")]
    return 0x0010_0000;
    #[cfg(not(target_os = "macos"))]
    return 0o200_000;
}

#[cfg(unix)]
fn lock(root: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o500));
}

#[cfg(unix)]
fn unlock(root: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700));
}

#[cfg(not(unix))]
fn lock(_root: &Path) {}

#[cfg(not(unix))]
fn unlock(_root: &Path) {}
