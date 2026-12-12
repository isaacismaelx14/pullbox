//! Runs tests/fixtures/music-lookup/cases.json against the Rust port, so the
//! same file holds both languages to the same answers.
//!
//! The TypeScript replaces the global `fetch`; here the sender is an argument,
//! so the stub is a closure built from the scenario. It records every request
//! for the same reason the other harness does: for these modules the request
//! is most of the behaviour.

use std::cell::RefCell;
use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use pullbox_lib::musicbrainz::{Client, Gate, Query};
use pullbox_lib::net::{Answered, Asking};
use serde_json::{Value, json};

mod common;
use common::whole_numbers;

/// What went out, with the one header that identifies the client.
#[derive(Default)]
struct Wire {
    sent: RefCell<Vec<Value>>,
    rests: RefCell<Vec<i64>>,
    now: RefCell<i64>,
}

const BASE: i64 = 1_700_000_000_000;

fn answer_for(answers: &[Value], url: &str) -> Option<Answered> {
    let answer = answers.iter().find(|candidate| {
        candidate["match"]
            .as_str()
            .is_some_and(|needle| url.contains(needle))
    })?;

    let body = if let Some(fill) = answer.get("fill") {
        // Twelve megabytes of the same byte is a number, not data.
        vec![fill["byte"].as_u64().unwrap_or(0) as u8; fill["count"].as_u64().unwrap_or(0) as usize]
    } else if let Some(bytes) = answer["bytes"].as_str() {
        STANDARD.decode(bytes).expect("the fixture writes base64")
    } else {
        answer["body"].as_str().unwrap_or("").as_bytes().to_vec()
    };

    Some(Answered {
        status: answer["status"].as_u64().unwrap_or(200) as u16,
        headers: answer["headers"]
            .as_object()
            .map(|map| {
                map.iter()
                    .map(|(name, value)| {
                        (
                            name.to_lowercase(),
                            value.as_str().unwrap_or_default().to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default(),
        body,
    })
}

/// A free function rather than a closure, so the borrow it hands back is tied
/// to the value it read and not to the scope it was written in.
fn query(value: &Value) -> Query<'_> {
    Query {
        track: value["track"].as_str(),
        artist: value["artist"].as_str(),
        album: value["album"].as_str(),
    }
}

fn walk(spec: &Value, root: &Path) -> Value {
    let answers: Vec<Value> = spec["answers"].as_array().cloned().unwrap_or_default();
    let wire = Wire {
        now: RefCell::new(BASE),
        ..Wire::default()
    };

    let send = |asking: &Asking<'_>| -> Result<Answered, String> {
        wire.sent.borrow_mut().push(json!({
            "url": asking.url,
            "agent": asking.user_agent,
            "accept": asking.accept,
        }));
        // Not a 404: nothing asked for this, and a scenario that reaches an
        // endpoint it never described is a scenario with a hole in it.
        if let Some(answer) = answer_for(&answers, asking.url) {
            let refused = answers.iter().any(|candidate| {
                candidate["refuse"] == true
                    && candidate["match"]
                        .as_str()
                        .is_some_and(|needle| asking.url.contains(needle))
            });
            if refused {
                return Err("fetch failed".to_string());
            }
            Ok(answer)
        } else {
            // A refusal rather than a panic, so one scenario reaching an
            // endpoint it never described fails that scenario and lets the
            // rest still report. The TypeScript stub throws for the same
            // reason, and both spellings read the same in a diff.
            Err(format!("nothing stubbed for {}", asking.url))
        }
    };

    let now = || *wire.now.borrow();
    let rest = |by: i64| {
        wire.rests.borrow_mut().push(by);
        *wire.now.borrow_mut() += by;
    };
    let gate = Gate::new();
    let client = Client {
        send: &send,
        gate: &gate,
        now: &now,
        rest: &rest,
        contact: spec["contact"].as_str(),
    };

    let requests = || json!(*wire.sent.borrow());
    let rests = || json!(*wire.rests.borrow());

    match spec["ask"].as_str().expect("an ask") {
        "deezer" => {
            let asked = query(&spec["query"]);
            match pullbox_lib::deezer::search_recordings(&send, asked.track, asked.artist) {
                Ok(suggestions) => {
                    json!({ "suggestions": suggestions, "requests": requests() })
                }
                Err(why) => json!({ "failed": why, "requests": requests() }),
            }
        }
        "musicbrainz" => {
            let many = spec["queries"].as_array();
            let asked: Vec<Value> = many.cloned().unwrap_or_else(|| vec![spec["query"].clone()]);
            let mut answers = Vec::new();
            for value in &asked {
                match pullbox_lib::musicbrainz::lookup_recordings(&client, &query(value)) {
                    Ok(suggestions) => answers.push(json!(suggestions)),
                    Err(why) => {
                        return json!({
                            "failed": why,
                            "requests": requests(),
                            "rests": rests(),
                        });
                    }
                }
            }
            json!({
                "suggestions": if many.is_some() { json!(answers) } else { answers[0].clone() },
                "requests": requests(),
                "rests": rests(),
            })
        }
        "cover" => {
            let link = spec["link"].as_str().expect("a link");
            match pullbox_lib::musicbrainz::fetch_cover(&client, link) {
                Ok(cover) => json!({
                    "cover": { "bytes": cover.bytes.len(), "contentType": cover.content_type },
                    "requests": requests(),
                }),
                Err(why) => json!({ "failed": why, "requests": requests() }),
            }
        }
        "lookup" => {
            match pullbox_lib::music_metadata::lookup_recordings(
                &client,
                root,
                &query(&spec["query"]),
            ) {
                Ok(suggestions) => {
                    let memo = std::fs::read_to_string(root.join("lookup-cache.json"))
                        .ok()
                        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                        .and_then(|value| {
                            let mut keys: Vec<String> =
                                value.as_object()?.keys().map(ToString::to_string).collect();
                            keys.sort();
                            Some(json!(keys))
                        })
                        .unwrap_or(Value::Null);
                    json!({
                        "suggestions": suggestions,
                        "requests": requests(),
                        "memo": memo,
                    })
                }
                Err(why) => json!({ "failed": why }),
            }
        }
        other => panic!("the harness does not know how to ask \"{other}\""),
    }
}

#[test]
fn matches_the_typescript_fixtures() {
    let cases: Value = serde_json::from_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/music-lookup/cases.json"),
        )
        .expect("the cases file is readable"),
    )
    .expect("the cases file is JSON");

    let temp = std::env::temp_dir().join(format!("pullbox-lookup-{}", uuid::Uuid::new_v4()));
    let mut failures = Vec::new();
    let mut covered = 0;

    for spec in cases["scenarios"]
        .as_array()
        .expect("an array of scenarios")
    {
        let id = spec["id"].as_str().expect("an id");
        let root = temp.join(id);
        std::fs::create_dir_all(&root).expect("the scenario folder");

        if let Some(cached) = spec.get("cached") {
            std::fs::write(
                root.join("lookup-cache.json"),
                serde_json::to_string(cached).expect("the seed is JSON"),
            )
            .expect("the seeded memo");
        }

        let got = whole_numbers(&walk(spec, &root));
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
    assert_eq!(
        covered, 46,
        "the cases file holds a different number of scenarios"
    );
}
