//! Runs tests/fixtures/music/cases.json against the Rust port.
//!
//! The same two stub shell scripts the TypeScript harness uses stand in for
//! ffprobe and ffmpeg, and the same `<root>` and `<outside>` tokens stand for
//! the folders each scenario is given. What the TypeScript reads from the
//! environment as it is imported arrives here as arguments instead.

use std::path::{Path, PathBuf};

use pullbox_lib::jobs::{self, Jobs, Roots};
use pullbox_lib::music::{self, AudioTags, CoverChange, FactsCache, WriteRequest};
use serde_json::{Value, json};

mod common;
use common::whole_numbers;

/// Scenarios needing a shell stub cannot run where there is no shell.
#[cfg(windows)]
const POSIX: bool = false;
#[cfg(not(windows))]
const POSIX: bool = true;

/// The reading of the clock every scenario shares, so an age is a fixed age.
const NOW: i64 = 1_765_000_000_000;

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/music")
}

fn spell(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "\\\\")
}

fn resolve(value: &Value, root: &Path, outside: &Path) -> Value {
    let text = serde_json::to_string(value).expect("a scenario is JSON");
    let text = text
        .replace("<outside>", &spell(outside))
        .replace("<root>", &spell(root));
    serde_json::from_str(&text).expect("still JSON")
}

/// The two folders, then the uuid the writer invents for its temporaries.
fn mask(value: Value, root: &Path, outside: &Path) -> Value {
    let mut text = serde_json::to_string(&value).expect("an answer is JSON");
    text = text.replace(&spell(outside), "<outside>");
    text = text.replace(&spell(root), "<root>");
    text = mask_stamps(&text);
    serde_json::from_str(&text).expect("still JSON")
}

/// Replaces every 8-4-4-4-12 run of hex with `<stamp>`, which is what the
/// TypeScript harness does with a regular expression.
fn mask_stamps(text: &str) -> String {
    const SHAPE: [usize; 5] = [8, 4, 4, 4, 12];
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut at = 0usize;
    'outer: while at < bytes.len() {
        let mut cursor = at;
        for (group, width) in SHAPE.iter().enumerate() {
            if group > 0 {
                if bytes.get(cursor) != Some(&b'-') {
                    out.push(bytes[at] as char);
                    at += 1;
                    continue 'outer;
                }
                cursor += 1;
            }
            let end = cursor + width;
            if end > bytes.len() || !bytes[cursor..end].iter().all(u8::is_ascii_hexdigit) {
                out.push(bytes[at] as char);
                at += 1;
                continue 'outer;
            }
            cursor = end;
        }
        out.push_str("<stamp>");
        at = cursor;
    }
    out
}

fn install_stubs(root: &Path, spec: &Value, absent: bool) -> (String, String) {
    for (key, value) in spec.as_object().into_iter().flatten() {
        let spelled = match value {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        unsafe { std::env::set_var(format!("STUB_{}", key.to_uppercase()), spelled) };
    }
    unsafe { std::env::set_var("STUB_ARGV_FILE", root.join("argv.txt")) };

    let mut installed = Vec::new();
    for bin in ["ffprobe", "ffmpeg"] {
        // A path inside a folder that was never made, for the scenario about a
        // tool that is not installed. The basename is still the tool's.
        if absent {
            installed.push(root.join("absent").join(bin).to_string_lossy().into_owned());
            continue;
        }
        let target = root.join(bin);
        std::fs::copy(fixture_dir().join(format!("stub-{bin}.sh")), &target)
            .expect("the stub is copyable");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755))
                .expect("the stub is executable");
        }
        installed.push(target.to_string_lossy().into_owned());
    }
    (installed[0].clone(), installed[1].clone())
}

fn clear_stub_env() {
    for key in [
        "STUB_ARGV_FILE",
        "STUB_PROBE",
        "STUB_PROBE2",
        "STUB_PROBE_EXIT",
        "STUB_PROBE_EXIT2",
        "STUB_PROBE_STDERR",
        "STUB_COVER",
        "STUB_COVER_EXIT",
        "STUB_COVER_STDERR",
        "STUB_COVER_MEGABYTES",
        "STUB_WRITTEN_BYTES",
        "STUB_WRITE_EXIT",
        "STUB_WRITE_STDERR",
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

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn from_hex(text: &str) -> Vec<u8> {
    text.as_bytes()
        .chunks(2)
        .filter_map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect()
}

fn tags_of(value: &Value) -> AudioTags {
    let field = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .map(ToString::to_string)
    };
    AudioTags {
        title: field("title"),
        artist: field("artist"),
        album: field("album"),
        year: field("year"),
        genre: field("genre"),
    }
}

fn cover_of(value: Option<&Value>) -> CoverChange {
    match value
        .and_then(|found| found.get("kind"))
        .and_then(Value::as_str)
    {
        Some("remove") => CoverChange::Remove,
        Some("replace") => CoverChange::Replace(from_hex(
            value
                .and_then(|found| found.get("hex"))
                .and_then(Value::as_str)
                .unwrap_or_default(),
        )),
        _ => CoverChange::Keep,
    }
}

fn patch_answer(result: Result<AudioTags, String>) -> Value {
    match result {
        Ok(tags) => json!({ "patch": { "tags": tags } }),
        Err(why) => json!({ "patch": { "error": why } }),
    }
}

fn walk(spec: &Value, roots: &Roots, ffprobe: &str, ffmpeg: &str) -> Value {
    let root = roots.root.as_path();
    let relative = spec["file"].as_str().unwrap_or("a/track.mp3");
    let file = root.join(relative);
    let name = spec["fileName"].as_str();

    match spec["ask"].as_str().expect("an ask") {
        "capability" => json!({
            "container": music::tag_capability(name),
            "track": music::track_capability(name, spec["hasCover"] == json!(true)),
            "extension": music::audio_extension(name),
            "isAudio": music::is_audio_file(name),
        }),

        "patch" => patch_answer(music::parse_tag_patch(&spec["body"])),

        "facts" => match music::read_audio_facts(ffprobe, &file) {
            Ok(facts) => json!({ "facts": facts }),
            Err(why) => json!({ "failed": why }),
        },

        "cover" => match music::read_cover(ffprobe, ffmpeg, &file) {
            Some(found) => json!({
                "cover": { "bytes": hex(&found.bytes), "contentType": found.content_type },
            }),
            None => json!({ "cover": Value::Null }),
        },

        "sniff" => json!({
            "sniffed": music::sniff_image_type(&from_hex(
                spec["hex"].as_str().unwrap_or_default(),
            )),
        }),

        "write" => {
            let tags = tags_of(&spec["tags"]);
            let request = WriteRequest {
                file_path: &file,
                file_name: name.unwrap_or_else(|| relative.rsplit('/').next().unwrap_or(relative)),
                tags: &tags,
                cover: cover_of(spec.get("cover")),
            };
            match music::write_audio_tags(ffprobe, ffmpeg, request) {
                Ok(()) => json!({ "wrote": true }),
                Err(why) => json!({ "failed": why }),
            }
        }

        "tracks" => {
            let jobs = Jobs::new();
            jobs::load(&jobs, roots, NOW);
            let cache = FactsCache::new();
            json!({ "tracks": music::list_tracks(&jobs, root, ffprobe, &cache) })
        }

        "describe" => {
            let jobs = Jobs::new();
            jobs::load(&jobs, roots, NOW);
            let cache = FactsCache::new();
            let id = spec["job"].as_str().unwrap_or_default();
            json!({ "track": music::describe_track(&jobs, root, ffprobe, &cache, id) })
        }

        "cached" => {
            let jobs = Jobs::new();
            jobs::load(&jobs, roots, NOW);
            let cache = FactsCache::new();
            let id = spec["job"].as_str().unwrap_or_default();
            let first = music::describe_track(&jobs, root, ffprobe, &cache, id);
            if spec["forget"] == json!(true) {
                cache.forget(&file);
            }
            if let Some(bytes) = spec["rewrite"].as_u64() {
                std::fs::write(&file, vec![0u8; bytes as usize]).expect("the rewrite");
            }
            let second = music::describe_track(&jobs, root, ffprobe, &cache, id);
            json!({
                "first": first.map(|track| track.tags),
                "second": second.map(|track| track.tags),
            })
        }

        other => panic!("the harness does not know how to ask \"{other}\""),
    }
}

/// What is left beside the file, so a scenario can say nothing was stranded.
fn beside(file: &Path) -> Value {
    match file.parent().map(std::fs::read_dir) {
        Some(Ok(entries)) => {
            let mut names: Vec<String> = entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            json!(names)
        }
        _ => Value::Null,
    }
}

#[test]
fn matches_the_typescript_fixtures() {
    let cases: Value = serde_json::from_str(
        &std::fs::read_to_string(fixture_dir().join("cases.json")).expect("the cases file"),
    )
    .expect("the cases file is JSON");

    let temp = std::env::temp_dir().join(format!("pullbox-music-rs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp);

    let mut failures = Vec::new();
    let (mut covered, mut skipped) = (0usize, 0usize);

    for spec in cases["scenarios"].as_array().expect("scenarios") {
        let id = spec["id"].as_str().unwrap_or("<unnamed>");
        if spec.get("stub").is_some() && !POSIX {
            skipped += 1;
            continue;
        }

        let root = temp.join(id);
        let outside = temp.join(format!("{id}-outside"));
        std::fs::create_dir_all(&root).expect("the scenario's root");
        let roots = jobs::roots(Some(&root.to_string_lossy()), &root);

        let asked = resolve(spec, &root, &outside);

        if let Some(stored) = asked.get("stored") {
            std::fs::write(
                root.join(jobs::INDEX_NAME),
                serde_json::to_string(&json!({ "version": 1, "jobs": stored }))
                    .expect("the seed is JSON"),
            )
            .expect("the seeded index");
        }
        for (holder, base) in [(&asked["files"], &root), (&asked["outside"], &outside)] {
            for (relative, bytes) in holder.as_object().into_iter().flatten() {
                let target = base.join(relative);
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent).expect("the file's folder");
                }
                std::fs::write(&target, vec![0u8; bytes.as_u64().unwrap_or(0) as usize])
                    .expect("the seeded file");
            }
        }

        clear_stub_env();
        let (ffprobe, ffmpeg) =
            install_stubs(&root, &spec["stub"], spec["absentTools"] == json!(true));

        let mut got = whole_numbers(&mask(
            walk(&asked, &roots, &ffprobe, &ffmpeg),
            &root,
            &outside,
        ));

        // A scenario that is not about the command line says so, because a
        // handful of them pin it in full and the rest would only repeat it.
        if spec["argv"] != json!(false)
            && let Some(blocks) = argv_blocks(&root)
        {
            got["argv"] = whole_numbers(&mask(blocks, &root, &outside));
        }

        // The one message neither language writes itself: see the note in
        // probe.mjs. The wording belongs to the runtime, so it is not pinned.
        if spec["failedIsFromTheFilesystem"] == json!(true) && got.get("failed").is_some() {
            got["failed"] = json!("<from the filesystem>");
        }

        if spec["ask"] == json!("write") {
            let file = root.join(spec["file"].as_str().unwrap_or("a/track.mp3"));
            got["remaining"] = mask(beside(&file), &root, &outside);
            got["fileSize"] = match std::fs::metadata(&file) {
                Ok(found) => json!(found.len()),
                Err(_) => Value::Null,
            };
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
    }

    clear_stub_env();
    let _ = std::fs::remove_dir_all(&temp);

    assert!(
        failures.is_empty(),
        "{} of {covered} scenarios disagree:\n{}",
        failures.len(),
        failures.join("\n"),
    );
    assert_eq!(
        covered + skipped,
        cases["scenarios"].as_array().map(Vec::len).unwrap_or(0),
        "every scenario is either covered or skipped",
    );
}
