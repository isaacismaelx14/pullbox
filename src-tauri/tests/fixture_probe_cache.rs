//! The scenarios in tests/fixtures/probe-cache/cases.json against
//! src-tauri/src/probe_cache.rs.
//!
//! The same file the TypeScript side runs, with the two things it fakes faked
//! the same way: a probe that counts its own calls and answers with a title
//! carrying its number, and a clock that is a function of that count, so it
//! has moved on by the time a probe answers.
//!
//! The TypeScript fakes them by stubbing yt-dlp and overwriting `Date.now` in
//! a throwaway process. Here they are arguments, which is the whole reason
//! this module takes them as arguments. What the cache holds is the title
//! itself rather than the whole of what `probe` returns: the cache is generic
//! over its value and never looks inside it, and the parsing it would be
//! looking inside belongs to `jobs`.

use std::sync::atomic::{AtomicI64, Ordering};

use pullbox_lib::probe_cache::ProbeCache;
use pullbox_lib::validate::Source;
use serde_json::{Value, json};

fn source_named(name: Option<&str>) -> Option<Source> {
    match name? {
        "youtube" => Some(Source::Youtube),
        "pinterest" => Some(Source::Pinterest),
        "instagram" => Some(Source::Instagram),
        "tiktok" => Some(Source::Tiktok),
        "x" => Some(Source::X),
        other => panic!("the fixture names a source this harness does not know: {other}"),
    }
}

/// Stands in for `probe`, and claims a number for each call the way the shell
/// stub claims one by creating a directory.
async fn probed(runs: &AtomicI64, fail_on: Option<i64>) -> Result<String, String> {
    let number = runs.fetch_add(1, Ordering::SeqCst) + 1;

    // A real probe spawns a process, so it yields. Without this an
    // immediately ready future would finish the first caller — cache write
    // included — before the second one ever read the cache, and the scenario
    // asking whether two callers both pay would answer itself.
    tokio::task::yield_now().await;

    if fail_on == Some(number) {
        return Err("this call was told to fail".to_string());
    }
    Ok(format!("probe-{number}"))
}

fn answer(result: Result<String, String>) -> Value {
    match result {
        Ok(title) => json!({ "title": title }),
        // Whose message a failure carries belongs to `jobs`; what the cache
        // owes is that it left nothing behind.
        Err(_) => json!({ "failed": true }),
    }
}

#[tokio::test(flavor = "current_thread")]
async fn matches_the_typescript_fixtures() {
    let cases: Value =
        serde_json::from_str(include_str!("../../tests/fixtures/probe-cache/cases.json"))
            .expect("the fixtures are valid JSON");

    let mut failures: Vec<String> = Vec::new();
    let mut covered = 0usize;

    for spec in cases["scenarios"].as_array().expect("scenarios") {
        let id = spec["id"].as_str().expect("every scenario has an id");
        let base = spec["clock"]["base"].as_i64().expect("a base");
        let probe_ms = spec["clock"]["probeMs"].as_i64().expect("a probe cost");
        let fail_on = spec["stub"]["failOn"].as_i64();

        let cache: ProbeCache<String> = ProbeCache::new();
        let runs = AtomicI64::new(0);
        let waited = AtomicI64::new(0);
        let clock =
            || base + waited.load(Ordering::SeqCst) + probe_ms * runs.load(Ordering::SeqCst);
        let seen = || runs.load(Ordering::SeqCst);

        let mut answers: Vec<Value> = Vec::new();
        for step in spec["steps"].as_array().expect("steps") {
            if let Some(ms) = step["waitMs"].as_i64() {
                waited.fetch_add(ms, Ordering::SeqCst);
                continue;
            }

            if let Some(fill) = step.get("fill") {
                let count = fill["count"].as_i64().expect("a count");
                let prefix = fill["prefix"].as_str().expect("a prefix");
                let source = source_named(fill["source"].as_str());
                for index in 0..count {
                    let url = format!("{prefix}{index}");
                    let _ = cache
                        .cached_probe(&url, source, &clock, |_, _| probed(&runs, fail_on))
                        .await;
                }
                answers.push(json!({ "filled": count, "runs": seen() }));
                continue;
            }

            if let Some(calls) = step["parallel"].as_array() {
                assert_eq!(calls.len(), 2, "{id}: this harness asks two at a time");
                let left = &calls[0];
                let right = &calls[1];
                let (first, second) = tokio::join!(
                    cache.cached_probe(
                        left["url"].as_str().expect("a url"),
                        source_named(left["source"].as_str()),
                        &clock,
                        |_, _| probed(&runs, fail_on),
                    ),
                    cache.cached_probe(
                        right["url"].as_str().expect("a url"),
                        source_named(right["source"].as_str()),
                        &clock,
                        |_, _| probed(&runs, fail_on),
                    ),
                );
                // Sorted by text, as the probe does: which of two concurrent
                // calls claims the first number is not something either
                // language decides the same way.
                let mut settled = vec![answer(first), answer(second)];
                settled.sort_by_key(Value::to_string);
                answers.push(json!({ "parallel": settled, "runs": seen() }));
                continue;
            }

            let result = cache
                .cached_probe(
                    step["url"].as_str().expect("a url"),
                    source_named(step["source"].as_str()),
                    &clock,
                    |_, _| probed(&runs, fail_on),
                )
                .await;
            let mut got = answer(result);
            got["runs"] = json!(seen());
            answers.push(got);
        }

        let got = json!({ "answers": answers });
        if got != spec["expect"] {
            failures.push(format!("{id}:\n  got  {got}\n  want {}", spec["expect"]));
        }
        covered += 1;
    }

    assert!(failures.is_empty(), "{}", failures.join("\n"));
    // A harness that silently asked nothing would otherwise pass.
    assert_eq!(
        covered,
        cases["scenarios"].as_array().expect("scenarios").len(),
        "every scenario in the fixture has to be asked"
    );
}
