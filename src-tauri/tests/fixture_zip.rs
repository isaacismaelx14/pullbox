//! The hand-built archives in tests/fixtures/zip/cases.json against
//! src-tauri/src/zip.rs.
//!
//! Reads the same file the TypeScript suite does, so one artefact holds both
//! languages to the same answers, refusals included.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use pullbox_lib::zip as z;
use serde_json::Value;
use std::fs::{self, File};
use std::path::{Path, PathBuf};

fn scratch() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pullbox-zip-rs-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("a scratch directory");
    dir
}

fn write_archive(root: &Path, name: &str, base64: &str) -> PathBuf {
    let path = root.join(format!("{name}.zip"));
    fs::write(&path, STANDARD.decode(base64).expect("valid base64")).expect("the archive written");
    path
}

fn text(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_string)
}

#[test]
fn matches_the_typescript_fixtures() {
    let cases: Value = serde_json::from_str(include_str!("../../tests/fixtures/zip/cases.json"))
        .expect("the fixtures are valid JSON");
    let root = scratch();
    let mut failures: Vec<String> = Vec::new();

    let archives = cases["archives"]
        .as_object()
        .expect("archives is an object");
    assert!(!archives.is_empty(), "the fixture file is empty");

    for (name, spec) in archives {
        let path = write_archive(&root, name, spec["base64"].as_str().expect("base64 bytes"));
        let mut file = File::open(&path).expect("the archive opens");

        let listed = match (z::list_zip(&mut file), text(spec, "listThrows")) {
            (Ok(entries), None) => Some(entries),
            (Ok(_), Some(expected)) => {
                failures.push(format!(
                    "{name}: listZip returned entries, expected {expected:?}"
                ));
                None
            }
            (Err(error), Some(expected)) => {
                if error.to_string() != expected {
                    failures.push(format!(
                        "{name}: listZip refused with {:?}, the fixture says {expected:?}",
                        error.to_string()
                    ));
                }
                None
            }
            (Err(error), None) => {
                failures.push(format!("{name}: listZip failed with {error}"));
                None
            }
        };

        let Some(entries) = listed else { continue };

        let actual = serde_json::to_value(&entries).expect("entries serialise");
        if actual != spec["entries"] {
            failures.push(format!(
                "{name}: listZip gave {actual}, the fixture says {}",
                spec["entries"]
            ));
            continue;
        }

        for key in ["extract", "extractThrows", "extractThrowsPrefix"] {
            let Some(wanted) = spec.get(key).and_then(Value::as_object) else {
                continue;
            };
            for (entry_name, expected) in wanted {
                let Some(entry) = entries.iter().find(|one| &one.name == entry_name) else {
                    failures.push(format!("{name}: {entry_name} is not in the directory"));
                    continue;
                };
                let destination = root.join(format!("{name}.out"));
                let outcome = z::extract_zip_entry(&mut file, entry, &destination);
                let expected = expected.as_str().unwrap_or_default();

                match (key, outcome) {
                    ("extract", Ok(())) => {
                        let got = fs::read_to_string(&destination).unwrap_or_default();
                        if got != expected {
                            failures.push(format!(
                                "{name}/{entry_name}: yielded {got:?}, the fixture says {expected:?}"
                            ));
                        }
                    }
                    ("extractThrows", Err(error)) => {
                        if error.to_string() != expected {
                            failures.push(format!(
                                "{name}/{entry_name}: refused with {:?}, the fixture says {expected:?}",
                                error.to_string()
                            ));
                        }
                    }
                    ("extractThrowsPrefix", Err(error)) => {
                        if !error.to_string().starts_with(expected) {
                            failures.push(format!(
                                "{name}/{entry_name}: refused with {:?}, which does not start {expected:?}",
                                error.to_string()
                            ));
                        }
                    }
                    (_, Ok(())) => failures.push(format!(
                        "{name}/{entry_name}: extracted, the fixture expects {expected:?}"
                    )),
                    (_, Err(error)) => failures.push(format!(
                        "{name}/{entry_name}: failed with {error}, the fixture expects bytes"
                    )),
                }
            }
        }
    }

    for (index, item) in cases["sha256"]
        .as_array()
        .expect("sha256 cases")
        .iter()
        .enumerate()
    {
        let content = item["content"].as_str().expect("content");
        let path = root.join(format!("sha-{index}"));
        fs::write(&path, content).expect("the input written");
        let digest = z::sha256_file(&path).expect("the file hashes");
        let expected = item["digest"].as_str().expect("digest");
        if digest != expected {
            failures.push(format!(
                "sha256File case {index}: {digest} against {expected}"
            ));
        }
    }

    let _ = fs::remove_dir_all(&root);

    assert!(
        failures.is_empty(),
        "{} disagreement(s) with the TypeScript fixtures:\n{}",
        failures.len(),
        failures.join("\n"),
    );
}
