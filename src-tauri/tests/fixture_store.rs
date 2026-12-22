//! The scenarios in tests/fixtures/store/cases.json against the Rust ports of
//! preferences, lookup-cache and version-pairs.
//!
//! The same file the TypeScript suite reads, so one artefact holds both sides
//! to the same expiry, the same eviction order and the same handling of a
//! file that cannot be trusted.
//!
//! Where the TypeScript needs a process per scenario — its DOWNLOAD_ROOT and
//! FILE constants freeze at import, and two of the three modules cache their
//! map in a module variable — the ports take the root and the clock as
//! arguments, so one process runs them all.

use indexmap::IndexMap;
use pullbox_lib::lookup_cache::{self as lc, Suggestion};
use pullbox_lib::preferences::{self as prefs, Focus, Preferences};
use pullbox_lib::version_pairs::{self as vp, Version};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};

/// A generated row, in whichever of the two shapes the store holds. Mirrors
/// the harness that cut the fixtures.
fn row(shape: &str, index: usize, at: i64) -> Value {
    if shape == "entry" {
        return json!({
            "at": at,
            "suggestions": [{ "id": format!("mbid-{index}"), "title": format!("Track {index}") }],
        });
    }
    json!({
        "kind": "song",
        "counterpart": {
            "kind": "video",
            "videoId": format!("c{index:010}"),
            "url": "https://www.youtube.com/watch?v=x",
            "title": format!("Clip {index}"),
            "duration": 100,
        },
        "at": at,
    })
}

/// Resolves the `__at` and `__fill` markers against this run's clock.
fn expand(value: &Value, now: i64) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(|x| expand(x, now)).collect()),
        Value::Object(fields) => {
            if let Some(offset) = fields.get("__at").and_then(Value::as_i64) {
                return json!(now + offset);
            }
            if let Some(fill) = fields.get("__fill") {
                let shape = fill["shape"].as_str().unwrap_or("entry");
                let count = fill["count"].as_u64().unwrap_or(0) as usize;
                let prefix = fill["prefix"].as_str().unwrap_or("k");
                let offset = fill["atOffsetMs"].as_i64().unwrap_or(0);
                let step = fill["atStepMs"].as_i64().unwrap_or(0);
                let mut filled = serde_json::Map::new();
                for index in 0..count {
                    filled.insert(
                        format!("{prefix}{index}"),
                        row(shape, index, now + offset + index as i64 * step),
                    );
                }
                return Value::Object(filled);
            }
            Value::Object(
                fields
                    .iter()
                    .map(|(key, item)| (key.clone(), expand(item, now)))
                    .collect(),
            )
        }
        other => other.clone(),
    }
}

/// The seed file's text, with its keys in generation order.
///
/// `expand` cannot be used for this: `serde_json::Map` is a sorted map, so a
/// seed built through it comes out alphabetical, and the eviction cases exist
/// precisely to tell file order apart from anything else. Writing k0..k499
/// sorted happens to agree with insertion order at the front and disagree at
/// the back, which is how this was caught — a break reported k99 where the
/// TypeScript side reports k499.
fn seed_text(body: &Value, now: i64) -> String {
    if let Some(fill) = body.get("__fill") {
        let shape = fill["shape"].as_str().unwrap_or("entry");
        let count = fill["count"].as_u64().unwrap_or(0) as usize;
        let prefix = fill["prefix"].as_str().unwrap_or("k");
        let offset = fill["atOffsetMs"].as_i64().unwrap_or(0);
        let step = fill["atStepMs"].as_i64().unwrap_or(0);
        let filled: IndexMap<String, Value> = (0..count)
            .map(|index| {
                (
                    format!("{prefix}{index}"),
                    row(shape, index, now + offset + index as i64 * step),
                )
            })
            .collect();
        return serde_json::to_string(&filled).expect("the seed serialises");
    }
    expand(body, now).to_string()
}

/// JavaScript has one number type, so a golden's `12` and a port's `12.0` are
/// the same value; `serde_json` keeps them apart. Same reasoning as
/// golden_support::same, repeated here because this suite does not share that
/// harness.
fn same(actual: &Value, expected: &Value) -> bool {
    match (actual, expected) {
        (Value::Number(left), Value::Number(right)) => match (left.as_f64(), right.as_f64()) {
            (Some(x), Some(y)) => x == y,
            _ => left == right,
        },
        (Value::Array(left), Value::Array(right)) => {
            left.len() == right.len() && left.iter().zip(right).all(|(x, y)| same(x, y))
        }
        (Value::Object(left), Value::Object(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .all(|(key, value)| right.get(key).is_some_and(|other| same(value, other)))
        }
        _ => actual == expected,
    }
}

fn note(failures: &mut Vec<String>, id: &str, what: &str, got: String, expected: String) {
    failures.push(format!(
        "{id} ({what}): got {got}, the fixture says {expected}"
    ));
}

struct Seen {
    answer: Value,
    file: Value,
    keys: Option<Vec<String>>,
    text: Option<String>,
    stray: Vec<String>,
}

fn suggestions_from(value: &Value) -> Vec<Suggestion> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| serde_json::from_value(item.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

fn version_from(value: &Value) -> Version {
    serde_json::from_value(value.clone()).expect("the scenario's version decodes")
}

fn drive(root: &Path, ask: &str, args: &Value, now: i64) -> (Value, &'static str) {
    match ask {
        "readPreferences" => (
            serde_json::to_value(prefs::read_preferences_in(root)).unwrap(),
            "preferences.json",
        ),
        "writePreferences" => {
            let focus = args
                .get("focus")
                .and_then(Value::as_str)
                .and_then(Focus::parse);
            prefs::write_preferences_in(root, &Preferences { focus }).expect("written");
            (Value::Null, "preferences.json")
        }
        "readCached" => (
            serde_json::to_value(lc::read_cached_in(
                root,
                args["key"].as_str().unwrap_or_default(),
                now,
            ))
            .unwrap(),
            "lookup-cache.json",
        ),
        "writeCached" => {
            lc::write_cached_in(
                root,
                args["key"].as_str().unwrap_or_default(),
                suggestions_from(&args["suggestions"]),
                now,
            )
            .expect("written");
            (Value::Null, "lookup-cache.json")
        }
        "recall" => (
            serde_json::to_value(vp::recall_in(
                root,
                args["videoId"].as_str().unwrap_or_default(),
                now,
            ))
            .unwrap(),
            "version-pairs.json",
        ),
        "remember" => {
            let self_version = version_from(&args["self"]);
            let counterpart = args
                .get("counterpart")
                .filter(|value| !value.is_null())
                .map(version_from);
            vp::remember_in(root, &self_version, counterpart.as_ref(), now).expect("written");
            (Value::Null, "version-pairs.json")
        }
        other => panic!("the fixture asks {other}, which this suite does not drive"),
    }
}

fn observe(root: &Path, ask: &str, args: &Value, now: i64) -> Seen {
    let (answer, name) = drive(root, ask, args, now);
    let file = root.join(name);

    let text = fs::read_to_string(&file).ok();
    let parsed = text
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok());
    // Read through an ordered map because the eviction order of lookup-cache
    // is the file's own key order, which a sorted one would hide.
    let keys = text
        .as_deref()
        .and_then(|raw| serde_json::from_str::<IndexMap<String, Value>>(raw).ok())
        .map(|map| map.keys().cloned().collect());

    let mut stray: Vec<String> = fs::read_dir(root)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| name.ends_with(".tmp"))
                .collect()
        })
        .unwrap_or_default();
    stray.sort();

    Seen {
        answer,
        file: parsed.unwrap_or(Value::Null),
        keys,
        text,
        stray,
    }
}

#[test]
fn matches_the_typescript_fixtures() {
    let cases: Value = serde_json::from_str(include_str!("../../tests/fixtures/store/cases.json"))
        .expect("the fixtures are valid JSON");
    let scratch = std::env::temp_dir().join(format!("pullbox-store-rs-{}", std::process::id()));
    let mut failures: Vec<String> = Vec::new();
    let scenarios = cases["scenarios"].as_array().expect("scenarios");
    assert!(!scenarios.is_empty(), "the fixture file is empty");

    for (index, scenario) in scenarios.iter().enumerate() {
        let id = scenario["id"].as_str().expect("every scenario has an id");
        let root: PathBuf = scratch.join(format!("{index}")).join("downloads");
        let now = 1_770_000_000_000i64;

        if !scenario["noRoot"].as_bool().unwrap_or(false) {
            fs::create_dir_all(&root).expect("a scratch directory");
            if let Some(seed) = scenario["seed"].as_object() {
                for (name, body) in seed {
                    fs::write(root.join(name), seed_text(body, now)).expect("the seed written");
                }
            }
            if let Some(seed) = scenario["seedText"].as_object() {
                for (name, text) in seed {
                    fs::write(root.join(name), text.as_str().unwrap_or_default())
                        .expect("the seed written");
                }
            }
        }

        let args = expand(scenario.get("args").unwrap_or(&Value::Null), now);
        let seen = observe(&root, scenario["ask"].as_str().expect("an ask"), &args, now);
        let want = &scenario["expect"];
        if let Some(expected) = want.get("answer") {
            let expected = expand(expected, now);
            if !same(&seen.answer, &expected) {
                note(
                    &mut failures,
                    id,
                    "answer",
                    seen.answer.to_string(),
                    expected.to_string(),
                );
            }
        }
        if want["answerNotNull"].as_bool().unwrap_or(false) && seen.answer.is_null() {
            note(
                &mut failures,
                id,
                "answer",
                "null".into(),
                "something".into(),
            );
        }
        if let Some(expected) = want.get("text").and_then(Value::as_str)
            && seen.text.as_deref() != Some(expected)
        {
            note(
                &mut failures,
                id,
                "text",
                format!("{:?}", seen.text),
                format!("{expected:?}"),
            );
        }
        if let Some(expected) = want.get("file") {
            let mut expected = expand(expected, now);
            let mut got = seen.file.clone();
            // A scenario that writes cannot predict the timestamp the module
            // stamps on the row, so only the shape is compared and the clock
            // is checked for being recent.
            if scenario["atTolerance"].as_bool().unwrap_or(false) {
                for (key, row) in got.as_object_mut().into_iter().flatten() {
                    let stamped = row["at"].as_i64().unwrap_or_default();
                    let wanted = expected[key.as_str()]["at"].as_i64().unwrap_or_default();
                    if (stamped - wanted).abs() >= 60_000 {
                        failures.push(format!(
                            "{id} ({key}): stamped {stamped}, nowhere near {wanted}"
                        ));
                    }
                    expected[key.as_str()]["at"] = json!(stamped);
                }
            }
            if !same(&got, &expected) {
                note(
                    &mut failures,
                    id,
                    "file",
                    got.to_string(),
                    expected.to_string(),
                );
            }
        }
        if let Some(expected) = want.get("keys").and_then(Value::as_array) {
            let expected: Vec<String> = expected
                .iter()
                .map(|key| key.as_str().unwrap_or_default().to_string())
                .collect();
            if seen.keys.as_deref() != Some(expected.as_slice()) {
                note(
                    &mut failures,
                    id,
                    "keys",
                    format!("{:?}", seen.keys),
                    format!("{expected:?}"),
                );
            }
        }
        for (what, wanted, got) in [
            (
                "firstKey",
                want.get("firstKey"),
                seen.keys.as_ref().and_then(|k| k.first()),
            ),
            (
                "lastKey",
                want.get("lastKey"),
                seen.keys.as_ref().and_then(|k| k.last()),
            ),
        ] {
            if let Some(expected) = wanted.and_then(Value::as_str)
                && got.map(String::as_str) != Some(expected)
            {
                note(
                    &mut failures,
                    id,
                    what,
                    format!("{got:?}"),
                    format!("{expected:?}"),
                );
            }
        }
        for (what, wanted, from_start) in [
            ("keysStart", want.get("keysStart"), true),
            ("keysEnd", want.get("keysEnd"), false),
        ] {
            let Some(expected) = wanted.and_then(Value::as_array) else {
                continue;
            };
            let expected: Vec<&str> = expected
                .iter()
                .map(|key| key.as_str().unwrap_or_default())
                .collect();
            let keys = seen.keys.clone().unwrap_or_default();
            let slice: Vec<&str> = if from_start {
                keys.iter()
                    .take(expected.len())
                    .map(String::as_str)
                    .collect()
            } else {
                keys.iter()
                    .skip(keys.len().saturating_sub(expected.len()))
                    .map(String::as_str)
                    .collect()
            };
            if slice != expected {
                note(
                    &mut failures,
                    id,
                    what,
                    format!("{slice:?}"),
                    format!("{expected:?}"),
                );
            }
        }
        if let Some(expected) = want.get("keyCount").and_then(Value::as_u64) {
            let got = seen.keys.as_ref().map_or(0, Vec::len);
            if got != expected as usize {
                note(
                    &mut failures,
                    id,
                    "keyCount",
                    got.to_string(),
                    expected.to_string(),
                );
            }
        }
        if let Some(expected) = want.get("stray").and_then(Value::as_array) {
            // Compared rather than merely tested for being empty: a condition
            // that fires whenever either side has an entry would call two
            // identical lists a disagreement, and passed only because every
            // expectation here is the empty one.
            let expected: Vec<&str> = expected
                .iter()
                .map(|name| name.as_str().unwrap_or_default())
                .collect();
            let got: Vec<&str> = seen.stray.iter().map(String::as_str).collect();
            if got != expected {
                note(
                    &mut failures,
                    id,
                    "stray",
                    format!("{:?}", seen.stray),
                    format!("{expected:?}"),
                );
            }
        }
        for key in want["presentKeys"].as_array().into_iter().flatten() {
            let key = key.as_str().unwrap_or_default();
            if !seen.keys.iter().flatten().any(|have| have == key) {
                failures.push(format!("{id}: {key} should be in the file"));
            }
        }
        for key in want["absentKeys"].as_array().into_iter().flatten() {
            let key = key.as_str().unwrap_or_default();
            if seen.keys.iter().flatten().any(|have| have == key) {
                failures.push(format!("{id}: {key} should have been evicted"));
            }
        }
    }

    let _ = fs::remove_dir_all(&scratch);

    assert!(
        failures.is_empty(),
        "{} disagreement(s) with the TypeScript fixtures:\n{}",
        failures.len(),
        failures.join("\n"),
    );
}
