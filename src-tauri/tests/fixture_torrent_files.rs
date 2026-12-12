//! Runs tests/fixtures/torrent-files/cases.json against the Rust port, so the
//! same file holds both languages to the same answers.
//!
//! Two things the TypeScript harness gets from spawning a process per scenario
//! have to be arranged by hand here, because cargo runs every scenario in one:
//! the platform is passed to the call rather than patched into a module, and
//! PATH is set per scenario before the file manager is reached.
//!
//! The engine has nothing to stub. Over there it is a sidecar answering HTTP;
//! here it is the same process, so the claims arrive as an argument and what
//! is pinned is the deciding.

use std::path::{Path, PathBuf};

use pullbox_lib::torrent_files::{self as files, TorrentClaim};
use serde_json::{Value, json};

mod common;
use common::whole_numbers;

/// A file manager that opens nothing. It writes its own name and then one
/// argument per line, so an argument holding a space cannot be mistaken for
/// two. The same script the TypeScript harness writes.
fn manager_stub(name: &str, exit: i64) -> String {
    format!(
        "#!/bin/sh\n{{\n  echo {name}\n  for arg in \"$@\"; do echo \"$arg\"; done\n}} > \"$STUB_ARGV\"\nexit {exit}\n"
    )
}

/// Whether this filesystem will hold two names differing only in case. A
/// scenario about which of them sorts first has nothing to ask where it will
/// not.
fn distinct_case(under: &Path) -> bool {
    let probe = under.join("case-probe");
    if std::fs::create_dir_all(&probe).is_err() {
        return false;
    }
    let _ = std::fs::write(probe.join("A"), "x");
    let _ = std::fs::write(probe.join("a"), "x");
    let both = std::fs::read_dir(&probe)
        .map(|entries| entries.count() == 2)
        .unwrap_or(false);
    let _ = std::fs::remove_dir_all(&probe);
    both
}

/// `{{root}}` spelled out, and `/` turned into whatever this platform writes.
fn tidy(root: &Path, spelled: &str) -> PathBuf {
    let filled = spelled.replace("{{root}}", &root.to_string_lossy());
    PathBuf::from(filled.replace('/', std::path::MAIN_SEPARATOR_STR))
}

/// A path only means something next to the folder it sits in, and which
/// spelling of that folder depends on how the call that produced it got there.
fn relative(path: Option<&Path>, against: &Path) -> Value {
    match path {
        None => Value::Null,
        Some(path) => json!(
            path.strip_prefix(against)
                .unwrap_or(path)
                .to_string_lossy()
                .replace(std::path::MAIN_SEPARATOR_STR, "/")
        ),
    }
}

fn build(spec: &Value, root: &Path) {
    for spelled in spec["folders"].as_array().into_iter().flatten() {
        std::fs::create_dir_all(tidy(root, spelled.as_str().unwrap())).expect("a folder");
    }
    if let Some(map) = spec["files"].as_object() {
        for (spelled, file) in map {
            let target = tidy(root, spelled);
            std::fs::create_dir_all(target.parent().expect("a parent")).expect("the folders");
            let bytes = file["bytes"].as_u64().unwrap_or(1) as usize;
            std::fs::write(&target, "x".repeat(bytes)).expect("a file");
        }
    }
    if let Some(map) = spec["symlinks"].as_object() {
        for (spelled, target) in map {
            let link = tidy(root, spelled);
            std::fs::create_dir_all(link.parent().expect("a parent")).expect("the folders");
            #[cfg(unix)]
            std::os::unix::fs::symlink(tidy(root, target.as_str().unwrap()), &link)
                .expect("a symlink");
        }
    }
}

fn answer(spec: &Value, root: &Path, recorded: &Path) -> Value {
    // The folder the engine named is resolved lexically; a path a token named
    // is resolved for real. The same two folders have two spellings, so an
    // answer is reported against the one its own call used.
    let real_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());

    match spec["ask"].as_str().expect("an ask") {
        "encode" => json!({
            "token": files::encode_token(spec["relative"].as_str().expect("a path")),
        }),
        "list" => json!({
            "files": files::list_media_files(&tidy(root, spec["dir"].as_str().unwrap())),
        }),
        "count" => json!({
            "count": files::list_media_files(&tidy(root, spec["dir"].as_str().unwrap())).len(),
        }),
        "resolve" => {
            let token = match spec["token"].as_str() {
                Some(token) => token.to_string(),
                None => files::encode_token(spec["relative"].as_str().expect("a path")),
            };
            let found =
                files::resolve_media_file(&tidy(root, spec["dir"].as_str().unwrap()), &token);
            json!({ "path": relative(found.as_deref(), &real_root) })
        }
        "folder" => {
            let engine = &spec["engine"];
            let dirs: Vec<(String, PathBuf)> = engine["torrents"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
                .map(|(index, torrent)| {
                    (
                        torrent["name"]
                            .as_str()
                            .unwrap_or(&format!("torrent {index}"))
                            .to_string(),
                        tidy(root, torrent["outputDir"].as_str().unwrap()),
                    )
                })
                .collect();
            let hashes: Vec<String> = engine["torrents"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|torrent| torrent["infoHash"].as_str().unwrap().to_string())
                .collect();
            let claims: Vec<TorrentClaim<'_>> = hashes
                .iter()
                .zip(&dirs)
                .map(|(hash, (_, dir))| TorrentClaim {
                    info_hash: hash,
                    output_dir: dir,
                })
                .collect();

            let engine_root = tidy(root, engine["outputDir"].as_str().unwrap());
            let found = files::folder_for(&claims, &engine_root, spec["hash"].as_str().unwrap());
            match found {
                None => json!({ "folder": Value::Null }),
                Some((claim, dir)) => {
                    let name = hashes
                        .iter()
                        .position(|hash| hash == claim.info_hash)
                        .map(|index| dirs[index].0.clone())
                        .expect("the claim came from this list");
                    json!({
                        "folder": {
                            "name": name,
                            "dir": relative(Some(&dir), &pullbox_lib::playback::resolve(root)),
                        }
                    })
                }
            }
        }
        "reveal" => {
            let target = tidy(root, spec["target"].as_str().unwrap());
            let ok = files::reveal_on_disk(spec["platform"].as_str().unwrap(), &target);
            let written = std::fs::read_to_string(recorded).unwrap_or_default();
            let lines: Vec<&str> = written.lines().filter(|line| !line.is_empty()).collect();
            // What the stub was handed, or nothing at all when no file manager
            // was reached: that difference is half of what these ask.
            let spawned = if lines.is_empty() {
                Value::Null
            } else {
                let unroot = |value: &str| {
                    value
                        .replace(&real_root.to_string_lossy().to_string(), "{{root}}")
                        .replace(&root.to_string_lossy().to_string(), "{{root}}")
                };
                json!({
                    "bin": lines[0],
                    "args": lines[1..].iter().map(|arg| unroot(arg)).collect::<Vec<_>>(),
                })
            };
            json!({ "ok": ok, "spawned": spawned })
        }
        other => panic!("the harness does not know how to ask \"{other}\""),
    }
}

#[test]
fn matches_the_typescript_fixtures() {
    // The stubs are shell scripts, so these scenarios do not run on Windows.
    if cfg!(windows) {
        return;
    }

    let cases: Value = serde_json::from_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../tests/fixtures/torrent-files/cases.json"),
        )
        .expect("the cases file is readable"),
    )
    .expect("the cases file is JSON");

    let temp = std::env::temp_dir().join(format!("pullbox-torf-{}", uuid::Uuid::new_v4()));
    let mut failures = Vec::new();
    let mut covered = 0;

    let cased = distinct_case(&temp);

    for spec in cases["scenarios"]
        .as_array()
        .expect("an array of scenarios")
    {
        let id = spec["id"].as_str().expect("an id");
        if spec["needs"] == "distinctCase" && !cased {
            continue;
        }
        let root = temp.join(id);
        let bin = root.join("bin");
        let recorded = root.join("argv");
        std::fs::create_dir_all(&bin).expect("the scenario folder");

        for name in spec["managers"].as_array().into_iter().flatten() {
            let name = name.as_str().expect("a manager name");
            let stub = bin.join(name);
            std::fs::write(
                &stub,
                manager_stub(name, spec["managerExit"].as_i64().unwrap_or(0)),
            )
            .expect("the stub");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755))
                    .expect("the stub is executable");
            }
        }

        build(spec, &root);

        unsafe {
            std::env::set_var("STUB_ARGV", &recorded);
            // The stubs come first, so a scenario that names one reaches it
            // rather than the real thing. A scenario that names none leaves
            // the call reaching for a binary that is not there, which is its
            // own answer.
            std::env::set_var(
                "PATH",
                if spec["managers"].is_array() {
                    bin.clone()
                } else {
                    PathBuf::new()
                },
            );
        }

        let got = whole_numbers(&answer(spec, &root, &recorded));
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
        "{} of {covered} scenarios disagree:\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert!(covered > 40, "only {covered} scenarios ran");
}
