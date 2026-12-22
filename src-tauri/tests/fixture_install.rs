//! The scenarios in tests/fixtures/install/cases.json against
//! src-tauri/src/tool_install.rs.
//!
//! The same file the TypeScript side runs, answered by a server of this
//! harness's own. It is hand-rolled over a TCP socket rather than built on the
//! crate's axum, for one reason: a scenario needs a response that withholds
//! its length, and every framework worth using sets Content-Length for you.
//! Writing the status line by hand is the only way to be sure which headers a
//! scenario actually sends.
//!
//! The tools directory arrives as an argument here, where the TypeScript
//! freezes it from the environment at import and needs a process per
//! scenario. The install's shared-run slot is process-wide in both, and is
//! cleared when a run ends, so scenarios do not inherit each other's.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use pullbox_lib::tool_install::{self, InstallProgress};
use pullbox_lib::tool_sources::{Checksum, Download, Member, Tool, platform_key};
use regex::Regex;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

fn blobs() -> &'static Value {
    static BLOBS: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    BLOBS.get_or_init(|| {
        serde_json::from_str::<Value>(include_str!("../../tests/fixtures/install/blobs.json"))
            .expect("the blobs are valid JSON")["blobs"]
            .clone()
    })
}

fn blob_bytes(name: &str) -> Vec<u8> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
        .decode(
            blobs()[name]["base64"]
                .as_str()
                .expect("every blob carries base64"),
        )
        .expect("the base64 decodes")
}

fn tool_named(name: &str) -> Tool {
    match name {
        "yt-dlp" => Tool::YtDlp,
        "ffmpeg" => Tool::Ffmpeg,
        "ffprobe" => Tool::Ffprobe,
        other => panic!("the fixture names a tool this harness does not know: {other}"),
    }
}

/* -------------------------------------------------------------------------- */
/* The server                                                                 */
/* -------------------------------------------------------------------------- */

type Hits = Arc<Mutex<BTreeMap<String, u64>>>;

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        302 => "Found",
        404 => "Not Found",
        503 => "Service Unavailable",
        _ => "Status",
    }
}

async fn answer(socket: &mut TcpStream, head: String, body: &[u8]) {
    let _ = socket.write_all(head.as_bytes()).await;
    let _ = socket.write_all(body).await;
    let _ = socket.flush().await;
}

async fn handle(mut socket: TcpStream, routes: Value, hits: Hits) {
    let mut request = Vec::new();
    let mut buffer = [0u8; 1024];
    // Enough to see the request line and its headers; these requests carry no
    // body of their own.
    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
        match socket.read(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(read) => request.extend_from_slice(&buffer[..read]),
        }
    }
    let text = String::from_utf8_lossy(&request);
    let Some(path) = text.split_whitespace().nth(1) else {
        return;
    };

    *hits
        .lock()
        .expect("the hit counter")
        .entry(path.to_string())
        .or_insert(0) += 1;

    let route = &routes[path];
    if route.is_null() {
        let body = b"no such route\n";
        answer(
            &mut socket,
            format!(
                "HTTP/1.1 404 Not Found\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            ),
            body,
        )
        .await;
        return;
    }

    if let Some(target) = route.get("redirect").and_then(Value::as_str) {
        answer(
            &mut socket,
            format!(
                "HTTP/1.1 302 Found\r\nLocation: {target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            ),
            b"",
        )
        .await;
        return;
    }

    let status = route.get("status").and_then(Value::as_u64).unwrap_or(200) as u16;
    if status >= 400 {
        let body = b"refused\n";
        answer(
            &mut socket,
            format!(
                "HTTP/1.1 {status} {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                reason(status),
                body.len()
            ),
            body,
        )
        .await;
        return;
    }

    let body = match route.get("blob").and_then(Value::as_str) {
        Some(name) => blob_bytes(name),
        None => route
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .as_bytes()
            .to_vec(),
    };

    // A response with neither Content-Length nor chunked framing ends when the
    // connection does, which is HTTP/1.1's own way of withholding the length —
    // and is what makes a download report a total of zero.
    let head = if route.get("chunked").and_then(Value::as_bool) == Some(true) {
        format!("HTTP/1.1 {status} OK\r\nConnection: close\r\n\r\n")
    } else {
        format!(
            "HTTP/1.1 {status} OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
    };
    answer(&mut socket, head, &body).await;
}

/// Bound before the routes are known, because they are not: a route's text
/// carries the server's own address, so the port has to be taken first.
async fn bind() -> (TcpListener, SocketAddr) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a loopback port");
    let address = listener.local_addr().expect("the bound address");
    (listener, address)
}

fn serve(listener: TcpListener, routes: Value) -> (Hits, tokio::task::JoinHandle<()>) {
    let hits: Hits = Arc::new(Mutex::new(BTreeMap::new()));
    let serving = {
        let hits = hits.clone();
        tokio::spawn(async move {
            loop {
                let Ok((socket, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(handle(socket, routes.clone(), hits.clone()));
            }
        })
    };
    (hits, serving)
}

/* -------------------------------------------------------------------------- */
/* The scenario                                                               */
/* -------------------------------------------------------------------------- */

/// `{{base}}` and a blob's hash or length, in any string the fixture holds.
///
/// A whole string that is one byte count becomes a number, because that is
/// what the report holds.
fn fill(value: &Value, base: &str) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(|item| fill(item, base)).collect()),
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, inner)| (key.clone(), fill(inner, base)))
                .collect(),
        ),
        Value::String(text) => {
            if let Some(name) = text
                .strip_prefix("{{bytes:")
                .and_then(|rest| rest.strip_suffix("}}"))
            {
                return json!(blobs()[name]["bytes"].as_u64().expect("a byte count"));
            }
            let mut filled = text.replace("{{base}}", base);
            filled = filled.replace("{{platformKey}}", &platform_key());
            for (name, blob) in blobs().as_object().expect("the blobs are a map") {
                let hash = blob["sha256"].as_str().expect("a hash");
                filled = filled.replace(&format!("{{{{sha256:{name}}}}}"), hash);
                filled = filled.replace(
                    &format!("{{{{sha256Upper:{name}}}}}"),
                    &hash.to_ascii_uppercase(),
                );
                filled =
                    filled.replace(&format!("{{{{bytes:{name}}}}}"), &blob["bytes"].to_string());
            }
            Value::String(filled)
        }
        other => other.clone(),
    }
}

fn downloads_from(spec: &Value, base: &str) -> Option<Vec<Download>> {
    let listed = spec.as_array()?;
    Some(
        listed
            .iter()
            .map(|download| Download {
                url: fill(&download["url"], base)
                    .as_str()
                    .expect("a url")
                    .to_string(),
                approx_mb: download["approxMb"].as_u64().expect("an estimate") as u32,
                checksum: if download["checksum"]["kind"] == "sums" {
                    Checksum::Sums {
                        url: fill(&download["checksum"]["url"], base)
                            .as_str()
                            .expect("a sums url")
                            .to_string(),
                        entry: download["checksum"]["entry"]
                            .as_str()
                            .expect("an entry")
                            .to_string(),
                    }
                } else {
                    Checksum::Sibling
                },
                members: download["members"]
                    .as_array()
                    .expect("a member list")
                    .iter()
                    .map(|member| Member {
                        tool: tool_named(member["tool"].as_str().expect("a tool")),
                        path: member["path"]
                            .as_str()
                            .map(|pattern| Regex::new(pattern).expect("the pattern compiles")),
                    })
                    .collect(),
            })
            .collect(),
    )
}

fn phases_of(reports: &[InstallProgress]) -> Value {
    let mut collapsed: Vec<Value> = Vec::new();
    for report in reports {
        let phase = json!([
            report.label,
            serde_json::to_value(report.phase).expect("the phase serialises"),
            report.step,
            report.steps
        ]);
        if collapsed.last() != Some(&phase) {
            collapsed.push(phase);
        }
    }
    Value::Array(collapsed)
}

fn answer_of(result: Result<tool_install::InstallResult, String>) -> Value {
    match result {
        Ok(value) => json!({ "ok": serde_json::to_value(value).expect("it serialises") }),
        Err(error) => json!({ "threw": error }),
    }
}

/// What is on disk afterwards: a hash per file, the modes where the platform
/// has them, and whether the staging directory was left behind.
fn on_disk(tools_dir: &Path) -> (Value, Value, bool) {
    let mut files = serde_json::Map::new();
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut modes = serde_json::Map::new();
    let mut staging = false;

    let mut names: Vec<PathBuf> = std::fs::read_dir(tools_dir)
        .map(|listing| listing.flatten().map(|found| found.path()).collect())
        .unwrap_or_default();
    names.sort();

    for path in names {
        let name = path
            .file_name()
            .expect("a directory entry has a name")
            .to_string_lossy()
            .into_owned();
        if name == ".staging" {
            staging = true;
            continue;
        }
        files.insert(
            name.clone(),
            json!(pullbox_lib::zip::sha256_file(&path).expect("the placed file can be read")),
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path)
                .expect("the placed file")
                .permissions()
                .mode()
                & 0o777;
            modes.insert(name, json!(format!("{mode:o}")));
        }
    }
    (Value::Object(files), Value::Object(modes), staging)
}

#[tokio::test(flavor = "multi_thread")]
async fn matches_the_typescript_fixtures() {
    let cases: Value =
        serde_json::from_str(include_str!("../../tests/fixtures/install/cases.json"))
            .expect("the fixtures are valid JSON");

    let root = std::env::temp_dir().join(format!("pullbox-install-rs-{}", std::process::id()));
    let mut failures: Vec<String> = Vec::new();
    let mut covered = 0usize;

    for spec in cases["scenarios"].as_array().expect("scenarios") {
        let id = spec["id"].as_str().expect("every scenario has an id");
        let tools_dir = root.join(id);
        std::fs::create_dir_all(&tools_dir).expect("a scenario directory");

        let (listener, address) = bind().await;
        let base = format!("http://{address}");
        // The routes are filled too, not only the expectations: a checksum
        // route serves the hash of a blob, written as the same placeholder.
        let (hits, serving) = serve(listener, fill(&spec["routes"], &base));
        let downloads = downloads_from(&spec["downloads"], &base);

        let reports: Arc<Mutex<Vec<InstallProgress>>> = Arc::new(Mutex::new(Vec::new()));
        let report = {
            let reports = reports.clone();
            move |progress: InstallProgress| {
                reports.lock().expect("the report list").push(progress);
            }
        };

        let outcome = match spec["ask"].as_str().expect("every scenario asks something") {
            "installTools" => answer_of(
                tool_install::install_tools_in(&tools_dir, downloads.clone(), &report).await,
            ),
            // Both started before either is awaited, which is the only way to
            // ask whether the second caller joins the first run. `join!` polls
            // in order, so the first argument is the one that runs.
            "installTwice" => {
                let (first, second) = tokio::join!(
                    tool_install::install_tools_in(&tools_dir, downloads.clone(), &report),
                    tool_install::install_tools_in(&tools_dir, downloads.clone(), &report),
                );
                json!({ "ok": [answer_of(first), answer_of(second)] })
            }
            other => panic!("{id}: the harness does not know how to ask \"{other}\""),
        };
        serving.abort();

        let reports = reports.lock().expect("the report list").clone();
        let downloading: Vec<&InstallProgress> = reports
            .iter()
            .filter(|report| report.phase == tool_install::InstallPhase::Download)
            .collect();
        let (files, modes, staging) = on_disk(&tools_dir);

        let mut got = serde_json::Map::new();
        for (key, value) in outcome.as_object().expect("an outcome") {
            got.insert(key.clone(), value.clone());
        }
        got.insert("phases".into(), phases_of(&reports));
        if let (Some(first), Some(last)) = (downloading.first(), downloading.last()) {
            got.insert(
                "totals".into(),
                json!({
                    "first": first.total,
                    "lastReceived": last.received,
                    "lastTotal": last.total,
                }),
            );
        }
        got.insert("files".into(), files);
        if cfg!(unix) {
            got.insert("modes".into(), modes);
        }
        got.insert("staging".into(), json!(staging));
        got.insert(
            "inProgress".into(),
            json!(tool_install::install_in_progress()),
        );
        got.insert("hits".into(), json!(*hits.lock().expect("the hit counter")));

        let mut want = fill(&spec["expect"], &base);
        if !cfg!(unix) {
            want.as_object_mut()
                .expect("an expectation")
                .remove("modes");
        }
        // The fixture names each program as macOS and Linux do.
        if cfg!(windows)
            && let Some(files) = want["files"].as_object_mut()
        {
            *files = std::mem::take(files)
                .into_iter()
                .map(|(name, hash)| (format!("{name}.exe"), hash))
                .collect();
        }
        let got = Value::Object(got);
        if got != want {
            failures.push(format!("{id}:\n  got  {got}\n  want {want}"));
        }
        covered += 1;
    }

    std::fs::remove_dir_all(&root).ok();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    // A harness that silently asked nothing would otherwise pass.
    assert_eq!(
        covered,
        cases["scenarios"].as_array().expect("scenarios").len(),
        "every scenario in the fixture has to be asked"
    );
}
