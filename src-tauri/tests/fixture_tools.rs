//! The scenarios in tests/fixtures/tools/cases.json against
//! src-tauri/src/tools.rs.
//!
//! The TypeScript reaches these decisions through the environment, one process
//! per scenario, because its module constants freeze at import. Rust has no
//! such freezing, and mutating a running process's environment is unsound
//! where this one runs a thread pool, so the same decisions are reached by
//! passing values in. The fixture is what both sides agree on; how each gets
//! there differs on purpose.
//!
//! Because the platform is a parameter, the Linux and Windows directory
//! branches are checked here on whatever machine runs the suite, which is more
//! than the TypeScript side manages: there they are skipped until CI.

use pullbox_lib::tool_sources::Tool;
use pullbox_lib::tools as t;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

const LIST_SEPARATOR: char = if cfg!(windows) { ';' } else { ':' };

struct Places {
    dir: PathBuf,
    home: PathBuf,
    stub: PathBuf,
    flags: PathBuf,
}

fn fill(text: &str, places: &Places) -> String {
    text.replace("{{dir}}", &places.dir.to_string_lossy())
        .replace("{{home}}", &places.home.to_string_lossy())
        .replace("{{stub}}", &places.stub.to_string_lossy())
        .replace("{{flags}}", &places.flags.to_string_lossy())
}

/// What a managed install looks like: yt-dlp executable and printing two
/// lines, ffmpeg present but not executable.
fn make_stub(dir: &Path) {
    let script = "#!/bin/sh\necho \"fixture 1.2.3\"\necho \"a second line, which is dropped\"\n";
    for (name, executable) in [("yt-dlp", true), ("ffmpeg", false)] {
        let file = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        fs::write(&file, script).expect("the stub written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = if executable { 0o755 } else { 0o644 };
            fs::set_permissions(&file, fs::Permissions::from_mode(mode))
                .expect("the stub's mode set");
        }
        #[cfg(not(unix))]
        let _ = executable;
    }
}

/// A stub that answers with the flag it was handed, so the per-tool choice of
/// `-version` against `--version` is pinned rather than assumed. A break test
/// is what put this here: handing all three tools one flag passed every other
/// scenario on both sides, while reporting half the installed tools as missing.
fn make_flag_stub(dir: &Path) {
    let script = "#!/bin/sh\necho \"asked $1\"\n";
    for tool in ["yt-dlp", "ffmpeg", "ffprobe"] {
        let file = dir.join(tool);
        fs::write(&file, script).expect("the stub written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&file, fs::Permissions::from_mode(0o755))
                .expect("the stub's mode set");
        }
    }
}

/// Filled after parsing: a Windows path holds backslashes, which are escapes
/// inside JSON text.
fn expect_state(spec: &Value, places: &Places) -> Value {
    let mut want = spec["expect"].clone();
    for value in want.as_object_mut().expect("a state").values_mut() {
        if let Value::String(text) = value {
            *text = fill(text, places);
        }
    }
    want
}

fn expect_text(spec: &Value, places: &Places) -> String {
    fill(
        spec["expect"].as_str().expect("a string expectation"),
        places,
    )
}

fn expect_join(spec: &Value, places: &Places, platform: &str) -> PathBuf {
    let mut parts: Vec<String> = spec["expectJoin"]
        .as_array()
        .expect("expectJoin is a list")
        .iter()
        .map(|part| fill(part.as_str().expect("a segment"), places))
        .collect();
    if platform == "win32"
        && let Some(suffix) = spec.get("windowsSuffix").and_then(Value::as_str)
    {
        let last = parts.len() - 1;
        parts[last].push_str(suffix);
    }
    parts.iter().collect()
}

fn native() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    }
}

#[test]
fn matches_the_typescript_fixtures() {
    let cases: Value = serde_json::from_str(include_str!("../../tests/fixtures/tools/cases.json"))
        .expect("the fixtures are valid JSON");
    let root = std::env::temp_dir().join(format!("pullbox-tools-rs-{}", std::process::id()));
    let places = Places {
        dir: root.join("empty"),
        home: root.join("home"),
        stub: root.join("stub"),
        flags: root.join("flags"),
    };
    for place in [&places.dir, &places.home, &places.stub, &places.flags] {
        fs::create_dir_all(place).expect("a scratch directory");
    }
    make_stub(&places.stub);
    make_flag_stub(&places.flags);

    let mut failures: Vec<String> = Vec::new();
    let mut covered = 0usize;
    let mut uncovered: Vec<String> = Vec::new();
    let here = native();

    for spec in cases["scenarios"].as_array().expect("scenarios") {
        let id = spec["id"].as_str().expect("every scenario has an id");
        let mut check = |what: String, got: String, want: String| {
            if got != want {
                failures.push(format!(
                    "{id} ({what}): got {got:?}, the fixture says {want:?}"
                ));
            }
        };

        match id {
            "toolsList" => {
                let got = serde_json::to_value(t::TOOLS).expect("the list serialises");
                if got != spec["expect"] {
                    failures.push(format!(
                        "{id}: got {got}, the fixture says {}",
                        spec["expect"]
                    ));
                }
            }
            "explicitDirWins" => check(
                "tools_dir_from".into(),
                t::tools_dir_from(Some(&places.dir.to_string_lossy()), places.home.clone())
                    .to_string_lossy()
                    .into_owned(),
                expect_text(spec, &places),
            ),
            "blankDirIgnored" => check(
                "blank falls through".into(),
                t::tools_dir_from(Some("   "), places.home.clone())
                    .to_string_lossy()
                    .into_owned(),
                places.home.to_string_lossy().into_owned(),
            ),
            "defaultDirDarwin"
            | "defaultDirLinuxXdg"
            | "defaultDirLinuxShare"
            | "defaultDirWindows" => {
                let platform = spec["platforms"][0].as_str().expect("one platform");
                let xdg = spec["env"].get("XDG_DATA_HOME").and_then(Value::as_str);
                let local = spec["env"].get("LOCALAPPDATA").and_then(Value::as_str);
                let got = t::default_tools_dir_for(
                    platform,
                    Some(&places.home),
                    local.map(|value| fill(value, &places)).as_deref(),
                    xdg.map(|value| fill(value, &places)).as_deref(),
                );
                check(
                    format!("default dir for {platform}"),
                    // Rebuilt from its parts, so both sides use one separator.
                    got.components()
                        .collect::<PathBuf>()
                        .to_string_lossy()
                        .into_owned(),
                    expect_join(spec, &places, platform)
                        .to_string_lossy()
                        .into_owned(),
                );
            }
            "managedPathExtension" => {
                for platform in ["darwin", "linux", "win32"] {
                    let got = t::managed_path_in(&places.dir, platform, Tool::Ffmpeg);
                    check(
                        format!("managed path on {platform}"),
                        got.to_string_lossy().into_owned(),
                        expect_join(spec, &places, platform)
                            .to_string_lossy()
                            .into_owned(),
                    );
                }
            }
            "overrideUnchecked" => check(
                "override returned as given".into(),
                t::resolve_tool_in(&places.dir, here, Tool::YtDlp, Some("/nowhere/of-my-own")),
                expect_text(spec, &places),
            ),
            "fallsBackToBareName" => check(
                "nothing installed".into(),
                t::resolve_tool_in(&places.dir, here, Tool::Ffmpeg, None),
                expect_text(spec, &places),
            ),
            "managedPreferred" => check(
                "managed copy wins".into(),
                t::resolve_tool_in(&places.stub, here, Tool::YtDlp, None),
                expect_join(spec, &places, here)
                    .to_string_lossy()
                    .into_owned(),
            ),
            "notExecutable" if cfg!(unix) => check(
                "no execute bit".into(),
                t::resolve_tool_in(&places.stub, here, Tool::Ffmpeg, None),
                expect_text(spec, &places),
            ),
            "pathPrepended" => {
                let current = format!("/first{LIST_SEPARATOR}/second");
                check(
                    "prepended".into(),
                    t::path_with_tools_dir(&current, &places.dir),
                    format!("{}{LIST_SEPARATOR}{current}", places.dir.to_string_lossy()),
                );
            }
            "pathNotDuplicated" => {
                let current = format!("/first{LIST_SEPARATOR}{}", places.dir.to_string_lossy());
                check(
                    "left alone".into(),
                    t::path_with_tools_dir(&current, &places.dir),
                    current.clone(),
                );
            }
            "stateMissing" => {
                let command = fill("{{dir}}/not-here", &places);
                let got = serde_json::to_value(t::tool_state_of(Tool::YtDlp, command))
                    .expect("the state serialises");
                let want = expect_state(spec, &places);
                if got != want {
                    failures.push(format!("{id}: got {got}, the fixture says {want}"));
                }
            }
            "stateManaged" if cfg!(unix) => {
                let command = places.stub.join("yt-dlp").to_string_lossy().into_owned();
                let got = serde_json::to_value(t::tool_state_of(Tool::YtDlp, command))
                    .expect("the state serialises");
                let want = expect_state(spec, &places);
                if got != want {
                    failures.push(format!("{id}: got {got}, the fixture says {want}"));
                }
            }
            "flagYtdlp" | "flagFfmpeg" | "flagFfprobe" if cfg!(unix) => {
                let tool = match spec["expect"]["tool"].as_str().expect("a tool name") {
                    "yt-dlp" => Tool::YtDlp,
                    "ffmpeg" => Tool::Ffmpeg,
                    _ => Tool::Ffprobe,
                };
                let command = t::resolve_tool_in(&places.flags, here, tool, None);
                let got = serde_json::to_value(t::tool_state_of(tool, command))
                    .expect("the state serialises");
                let want = expect_state(spec, &places);
                if got != want {
                    failures.push(format!("{id}: got {got}, the fixture says {want}"));
                }
            }
            other => {
                uncovered.push(other.to_string());
                continue;
            }
        }
        covered += 1;
    }

    let _ = fs::remove_dir_all(&root);

    println!(
        "{covered} scenarios checked, {} not applicable here",
        uncovered.len()
    );
    for name in &uncovered {
        println!("  skipped: {name}");
    }

    assert!(
        failures.is_empty(),
        "{} disagreement(s) with the TypeScript fixtures:\n{}",
        failures.len(),
        failures.join("\n"),
    );
}
