//! The scenarios in tests/fixtures/organize/cases.json against
//! src-tauri/src/organize.rs.
//!
//! The same file the TypeScript side runs, with the same ffprobe stub written
//! from the same scenario, so neither language can drift from what the other
//! was told the files are.
//!
//! Where the two differ is what stands in for the registry. The TypeScript
//! seeds it by writing the index on disk and letting jobs.ts load it; here the
//! finished downloads and the recorder are arguments, so the harness holds
//! them in a map and answers from it. An index that cannot be written is
//! therefore a directory where a file belongs over there, and a recorder that
//! says no here.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use pullbox_lib::organize::{self, Candidate, OrganizeKind};
use serde_json::{Value, json};

fn kind_named(name: &str) -> OrganizeKind {
    organize::organize_kind(name)
        .unwrap_or_else(|| panic!("the fixture names a kind this harness does not know: {name}"))
}

/// Where a scenario's three roots live. They are siblings on purpose: one of
/// them has a name beginning with the output root's.
struct Roots {
    root: PathBuf,
    outside: PathBuf,
    sibling: PathBuf,
}

impl Roots {
    fn absolute(&self, spelled: &str) -> PathBuf {
        PathBuf::from(
            spelled
                .replace("{{sibling}}", &self.sibling.to_string_lossy())
                .replace("{{root}}", &self.root.to_string_lossy())
                .replace("{{outside}}", &self.outside.to_string_lossy()),
        )
    }

    /// The reverse, for anything being reported: the real paths are temporary
    /// directories and nothing about them is the same twice. The sibling goes
    /// first, because the root would otherwise eat the front of it.
    fn tidy(&self, value: &Value) -> Value {
        match value {
            Value::Array(items) => Value::Array(items.iter().map(|it| self.tidy(it)).collect()),
            Value::Object(fields) => Value::Object(
                fields
                    .iter()
                    .map(|(key, inner)| (key.clone(), self.tidy(inner)))
                    .collect(),
            ),
            Value::String(text) => Value::String(
                text.replace(&self.sibling.to_string_lossy().to_string(), "{{sibling}}")
                    .replace(&self.root.to_string_lossy().to_string(), "{{root}}")
                    .replace(&self.outside.to_string_lossy().to_string(), "{{outside}}"),
            ),
            other => other.clone(),
        }
    }
}

/// Spells a whole number as one, whatever it arrived as.
///
/// serde_json holds 180 and 180.0 as different kinds of number and calls them
/// unequal; JSON.stringify writes both as 180. The two languages agree on the
/// number, so the comparison is made on the number and not on its spelling.
/// A duration like 2099.9 is not whole and is left exactly as it is.
fn whole_numbers(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(whole_numbers).collect()),
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, inner)| (key.clone(), whole_numbers(inner)))
                .collect(),
        ),
        Value::Number(number) => match number.as_f64() {
            Some(found) if found.fract() == 0.0 && found.abs() < 9.007e15 => {
                json!(found as i64)
            }
            _ => value.clone(),
        },
        other => other.clone(),
    }
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

/// An ffprobe that answers from the scenario rather than from the file, with
/// the answers written into the script: one stub is one scenario, and there is
/// nothing to get stale.
fn write_stub(path: &Path, probes: Option<&Value>) {
    let mut script = String::from("#!/bin/sh\n");
    script.push_str("# Stands in for ffprobe. The path is the last argument, after the --.\n");
    script.push_str("for last in \"$@\"; do :; done\n");
    script.push_str("case \"${last##*/}\" in\n");
    if let Some(Value::Object(answers)) = probes {
        for (name, answer) in answers {
            script.push_str(&format!(
                "  {}) printf '%s' {} ;;\n",
                shell_quote(name),
                shell_quote(&answer.to_string())
            ));
        }
    }
    script.push_str("  *) exit 1 ;;\nesac\n");

    std::fs::write(path, script).expect("the stub is written");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
            .expect("the stub is made runnable");
    }
}

/// Every file under the root, relative and sorted. The registry's own files are
/// left out: only one of the two languages keeps a registry on disk at all.
fn layout(root: &Path) -> Vec<String> {
    fn walk(dir: &Path, prefix: &str, found: &mut Vec<String>) {
        let Ok(listing) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in listing.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let next = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            if entry.path().is_dir() {
                walk(&entry.path(), &next, found);
            } else if !next.starts_with("index.json") {
                found.push(next);
            }
        }
    }
    let mut found = Vec::new();
    walk(root, "", &mut found);
    found.sort();
    found
}

fn candidates(spec: &Value, roots: &Roots) -> Vec<Candidate> {
    spec["jobs"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|job| Candidate {
            id: job["id"].as_str().expect("an id").to_string(),
            title: job["title"].as_str().expect("a title").to_string(),
            file_size: job["fileSize"].as_i64(),
            done: job["status"].as_str() == Some("done"),
            file_path: job["filePath"]
                .as_str()
                .map(|spelled| roots.absolute(spelled).to_string_lossy().into_owned()),
            created_at: job["createdAt"].as_i64().expect("a creation time"),
        })
        .collect()
}

#[test]
fn matches_the_typescript_fixtures() {
    let cases: Value =
        serde_json::from_str(include_str!("../../tests/fixtures/organize/cases.json"))
            .expect("the fixtures are valid JSON");

    // The stub is a shell script, as it is on the other side.
    if cfg!(windows) {
        return;
    }

    let base = std::env::temp_dir().join(format!("pullbox-organize-rs-{}", std::process::id()));
    let mut failures: Vec<String> = Vec::new();
    let mut covered = 0usize;

    for spec in cases["scenarios"].as_array().expect("scenarios") {
        let id = spec["id"].as_str().expect("every scenario has an id");
        let here = base.join(id);
        let roots = Roots {
            root: here.join("root"),
            outside: here.join("outside"),
            sibling: here.join("root-evil"),
        };
        for dir in [&roots.root, &roots.outside, &roots.sibling] {
            std::fs::create_dir_all(dir).expect("a scenario directory");
        }

        let ffprobe = here.join("ffprobe");
        write_stub(&ffprobe, spec.get("probes"));
        let ffprobe = ffprobe.to_string_lossy().into_owned();

        if let Some(Value::Object(files)) = spec.get("files") {
            for (spelled, file) in files {
                let target = roots.absolute(spelled);
                std::fs::create_dir_all(target.parent().expect("a file has a parent"))
                    .expect("the folder is made");
                let bytes = file["bytes"].as_u64().unwrap_or(1) as usize;
                std::fs::write(&target, "x".repeat(bytes)).expect("the file is written");
            }
        }

        let jobs = candidates(spec, &roots);

        // The registry, as far as this module is concerned: where each
        // download's file is recorded to be.
        let store: Mutex<HashMap<String, PathBuf>> = Mutex::new(
            jobs.iter()
                .filter_map(|job| Some((job.id.clone(), PathBuf::from(job.file_path.as_deref()?))))
                .collect(),
        );

        for spelled in spec["deleteAfterLoad"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            let target = roots.absolute(spelled.as_str().expect("a path"));
            std::fs::remove_file(target).expect("the file is removed");
        }

        let refuses = spec["breakTheIndex"].as_bool() == Some(true);
        let record = |id: &str, target: &Path| {
            if refuses {
                return false;
            }
            store
                .lock()
                .expect("the store")
                .insert(id.to_string(), target.to_path_buf());
            true
        };

        let got = match spec["ask"].as_str().expect("every scenario asks something") {
            "classify" => {
                let file = roots.absolute(spec["file"].as_str().expect("a file"));
                json!({ "classification": organize::classify(&ffprobe, &file) })
            }
            "plan" => {
                let overrides: HashMap<String, OrganizeKind> = spec["overrides"]
                    .as_object()
                    .map(|given| {
                        given
                            .iter()
                            .map(|(key, kind)| {
                                (key.clone(), kind_named(kind.as_str().expect("a kind")))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                json!({
                    "plan": organize::plan_organize(&roots.root, &ffprobe, &jobs, &overrides)
                })
            }
            "apply" => {
                let requests: Vec<(String, OrganizeKind)> = spec["apply"]
                    .as_array()
                    .expect("a request list")
                    .iter()
                    .map(|request| {
                        (
                            request["id"].as_str().expect("an id").to_string(),
                            kind_named(request["kind"].as_str().expect("a kind")),
                        )
                    })
                    .collect();
                let results = organize::apply_organize(&roots.root, &jobs, &requests, &record);
                let stored: serde_json::Map<String, Value> = jobs
                    .iter()
                    .map(|job| {
                        let held = store.lock().expect("the store").get(&job.id).cloned();
                        (
                            job.id.clone(),
                            held.map_or(Value::Null, |path| json!(path.to_string_lossy())),
                        )
                    })
                    .collect();
                json!({
                    "results": results,
                    "stored": stored,
                    "layout": layout(&roots.root),
                })
            }
            other => panic!("{id}: the harness does not know how to ask \"{other}\""),
        };

        let got = whole_numbers(&roots.tidy(&got));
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
