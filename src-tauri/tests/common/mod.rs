//! Shared by the fixture harnesses in this folder. Not a test of its own:
//! cargo compiles a `common` module rather than a test binary for it.

#![allow(dead_code)]

use std::path::Path;

use serde_json::{Value, json};

/// Spells a whole number as one, whatever it arrived as.
///
/// serde_json holds 180 and 180.0 as different kinds of number and calls them
/// unequal; JSON.stringify writes both as 180. The two languages agree on the
/// number, so the comparison is made on the number and not on its spelling.
/// A duration like 2099.9 is not whole and is left exactly as it is.
pub fn whole_numbers(value: &Value) -> Value {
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

pub fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

/// An ffprobe that answers from the scenario rather than from the file, with
/// the answers written into the script: one stub is one scenario, and there is
/// nothing to get stale.
pub fn write_stub(path: &Path, probes: Option<&Value>) {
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

/// The ffmpeg stub the TypeScript harness writes, from the same JSON: a
/// playlist instead of an encode, with the behaviour inside the script.
pub fn write_ffmpeg_stub(path: &Path, behaviour: Option<&Value>) {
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
