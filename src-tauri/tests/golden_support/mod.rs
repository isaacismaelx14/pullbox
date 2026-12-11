//! Drives a `tests/golden/expected/*.json` file through a Rust port.
//!
//! The same file verifies the TypeScript, so one artefact pins both languages
//! and a port that merely looks right cannot pass. Shared by every golden test
//! rather than copied, because two harnesses that decode arguments differently
//! would pass against a harness bug instead of against the implementation.
#![allow(dead_code)]

use serde_json::Value;

/// JSON cannot hold `undefined`, and a 4097-character argument does not belong
/// in a case file. These are the two markers `tests/golden/cases.json`
/// documents.
pub fn decode(raw: &Value) -> Value {
    if let Some(object) = raw.as_object() {
        if object.get("__undefined") == Some(&Value::Bool(true)) {
            return Value::Null;
        }
        if let Some(repeat) = object.get("__repeat") {
            let unit = repeat.get("s").and_then(Value::as_str).unwrap_or_default();
            let times = repeat.get("n").and_then(Value::as_u64).unwrap_or_default();
            return Value::String(unit.repeat(times as usize));
        }
    }
    raw.clone()
}

/// A non-string argument has to reach the port as "not a string", because that
/// is the distinction every `typeof raw !== "string"` guard is making.
pub fn text(value: &Value) -> Option<&str> {
    value.as_str()
}

pub fn number(value: &Value) -> Option<f64> {
    value.as_f64()
}

/// Runs every case and reports all disagreements at once, so one run says how
/// far off the port is rather than stopping at the first difference.
pub fn check(golden_json: &str, call: impl Fn(&str, &[Value]) -> Value) {
    let golden: Value = serde_json::from_str(golden_json).expect("golden is valid JSON");
    let cases = golden["cases"].as_array().expect("golden has cases");
    assert!(!cases.is_empty(), "golden file is empty");

    let mut failures = Vec::new();

    for case in cases {
        let name = case["fn"].as_str().expect("case names a function");
        let raw = case["args"].as_array().expect("case carries args");
        let args: Vec<Value> = raw.iter().map(decode).collect();

        if case.get("threw").is_some() {
            // No case throws today. If one ever does, the port has to be told
            // how to express that before this harness can speak for it.
            failures.push(format!("{name}: golden records a throw, unsupported here"));
            continue;
        }

        let expected = case.get("ok").cloned().unwrap_or(Value::Null);
        let actual = call(name, &args);
        if actual != expected {
            failures.push(format!(
                "{name}({}) -> {actual}, golden says {expected}",
                serde_json::to_string(raw).unwrap_or_default(),
            ));
        }
    }

    assert!(
        failures.is_empty(),
        "{} of {} cases disagree with the TypeScript:\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n"),
    );
}
