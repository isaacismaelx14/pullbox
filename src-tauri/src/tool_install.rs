//! Port of `src/lib/tool-install.ts`, pinned by `tests/fixtures/install/cases.json`.
//!
//! Every download is checked against a checksum its upstream publishes before
//! anything is moved into place. These are executables the app will run for
//! the rest of its life; a truncated transfer or a tampered mirror is not
//! something to discover later, and the cost of being sure is one hash.
//!
//! Two shapes of difference from the TypeScript, both deliberate. The tools
//! directory arrives as an argument rather than from the environment, as in
//! the other ported modules. And the work that is slow and synchronous — the
//! hash of a two-hundred-megabyte file, inflating an archive — runs on a
//! blocking thread rather than on the task that is awaiting it, because
//! Node's `fs/promises` has a thread pool under it and Rust's `std::fs` does
//! not: the obvious transliteration would stall every other task on the
//! runtime for the duration.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tokio::sync::{broadcast, watch};

use crate::tool_sources::{Checksum, Download, Tool, downloads_for, platform_key};
use crate::tools::{managed_path_in, node_platform, tools_dir};
use crate::video_encoder::reset_video_encoder;
use crate::zip::{extract_zip_entry, list_zip, sha256_file};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum InstallPhase {
    Download,
    Verify,
    Extract,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallProgress {
    /// What is being fetched, in the user's words.
    pub label: String,
    pub phase: InstallPhase,
    /// Bytes so far and expected; total is 0 while the server withholds it.
    pub received: u64,
    pub total: u64,
    pub step: usize,
    pub steps: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstallResult {
    pub installed: Vec<Tool>,
}

/// Partial files live here so a failed run never leaves half a binary where
/// the resolver would find it and try to execute it.
fn staging_in(tools_dir: &Path) -> PathBuf {
    tools_dir.join(".staging")
}

fn label(download: &Download) -> String {
    let names: Vec<&str> = download
        .members
        .iter()
        .map(|member| member.tool.as_str())
        .collect();
    match names.split_last() {
        // A download with no members cannot be published and is not reachable
        // from the catalog; the TypeScript would read an undefined here.
        None => String::new(),
        Some((last, [])) => (*last).to_string(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

/// One client for the whole process, as the global `fetch` the TypeScript
/// calls is backed by one agent. Building a client loads the system's root
/// certificates, which is not work to repeat per request.
fn client() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    // Redirects are followed by the default policy, which is what makes a
    // response's own URL worth reading: it is where the sibling checksum
    // lives.
    CLIENT.get_or_init(reqwest::Client::new)
}

fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// `line.trim().split(/\s+/)` as the hash and the rest of the line.
///
/// No `trim` here: `split_whitespace` already skips what it would remove,
/// where the JavaScript needs one because splitting " a b" on `/\s+/` yields
/// an empty first field. An empty line yields an empty hash and an empty
/// name, which is what the JavaScript's `[""]` comes to, and neither can
/// match anything.
fn hash_and_name(line: &str) -> (&str, String) {
    let mut parts = line.split_whitespace();
    let hash = parts.next().unwrap_or("");
    let name = parts.collect::<Vec<&str>>().join(" ");
    let name = name.strip_prefix('*').unwrap_or(&name).to_string();
    (hash, name)
}

/// Reads one hash out of whatever shape the upstream publishes.
///
/// `Sibling` resolves against the URL the download actually ended at, not the
/// one asked for: these "latest" links are redirects to a versioned path, and
/// the checksum sits beside the real file rather than beside the alias.
async fn expected_hash(checksum: &Checksum, resolved_url: &str) -> Result<String, String> {
    let url = match checksum {
        Checksum::Sibling => format!("{resolved_url}.sha256"),
        Checksum::Sums { url, .. } => url.clone(),
    };
    let response = client()
        .get(&url)
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if !response.status().is_success() {
        return Err(format!(
            "could not read the checksum ({})",
            response.status().as_u16()
        ));
    }
    let text = response.text().await.map_err(|error| error.to_string())?;

    let Checksum::Sums { entry, .. } = checksum else {
        let hash = text.split_whitespace().next().unwrap_or("");
        if !is_sha256(hash) {
            return Err("the checksum file was not a sha256".to_string());
        }
        return Ok(hash.to_ascii_lowercase());
    };

    // A sums file: "<hash>  <name>" per line. Matched on the exact name so a
    // substring like "...-gpl.zip" cannot pick up "...-gpl-shared.zip".
    for line in text.split('\n') {
        let (hash, name) = hash_and_name(line);
        if name == *entry && is_sha256(hash) {
            return Ok(hash.to_ascii_lowercase());
        }
    }
    Err(format!("no checksum listed for {entry}"))
}

/// Downloads to `destination`, answering with the URL the response came from.
async fn fetch_to_file(
    url: &str,
    destination: &Path,
    on_progress: &(dyn Fn(u64, u64) + Send + Sync),
) -> Result<String, String> {
    use std::io::Write;

    let mut response = client()
        .get(url)
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if !response.status().is_success() {
        return Err(format!("download failed ({})", response.status().as_u16()));
    }
    let total = response.content_length().unwrap_or(0);
    let resolved = response.url().to_string();

    let mut file = std::fs::File::create(destination).map_err(|error| error.to_string())?;
    let mut received = 0u64;
    while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
        received += chunk.len() as u64;
        on_progress(received, total);
        file.write_all(&chunk).map_err(|error| error.to_string())?;
    }
    Ok(resolved)
}

/// Executable for the owner only: nothing else on the machine needs to run a
/// copy this app fetched for itself.
fn place(source: &Path, tools_dir: &Path, tool: Tool) -> Result<(), String> {
    let target = managed_path_in(tools_dir, node_platform(), tool);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(source, std::fs::Permissions::from_mode(0o755));
    }
    std::fs::rename(source, &target).map_err(|error| error.to_string())
}

/// The suffix that keeps two runs' archives apart, as `Date.now()` does.
fn millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_millis())
        .unwrap_or(0)
}

async fn install_one(
    download: &Download,
    step: usize,
    steps: usize,
    tools_dir: &Path,
    report: &(dyn Fn(InstallProgress) + Send + Sync),
) -> Result<Vec<Tool>, String> {
    let name = label(download);
    let emit = |phase: InstallPhase, received: u64, total: u64| {
        report(InstallProgress {
            label: name.clone(),
            phase,
            received,
            total,
            step,
            steps,
        });
    };

    // An estimate, so the progress line says something before Content-Length
    // is known — and on a server that withholds it, says something at all.
    emit(
        InstallPhase::Download,
        0,
        u64::from(download.approx_mb) * 1024 * 1024,
    );
    let archive = staging_in(tools_dir).join(format!("{step}-{}", millis()));
    let resolved = fetch_to_file(&download.url, &archive, &|received, total| {
        emit(InstallPhase::Download, received, total)
    })
    .await?;

    emit(InstallPhase::Verify, 0, 0);
    let want = expected_hash(&download.checksum, &resolved).await?;
    let got = {
        let archive = archive.clone();
        tokio::task::spawn_blocking(move || sha256_file(&archive))
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())?
    };
    if got != want {
        let _ = std::fs::remove_file(&archive);
        return Err(format!(
            "{name} did not match its published checksum and was discarded"
        ));
    }

    emit(InstallPhase::Extract, 0, 0);
    let mut installed: Vec<Tool> = Vec::new();

    // A download whose member has no path inside it *is* the program.
    if let Some(single) = download.members.iter().find(|member| member.path.is_none()) {
        place(&archive, tools_dir, single.tool)?;
        installed.push(single.tool);
        emit(InstallPhase::Done, 0, 0);
        return Ok(installed);
    }

    let outcome = unpack(download, &archive, tools_dir, &mut installed);
    let _ = std::fs::remove_file(&archive);
    outcome?;

    emit(InstallPhase::Done, 0, 0);
    Ok(installed)
}

/// Pulls each member out of the archive and puts it in place.
///
/// Members are placed as they are found, so a missing one leaves the ones
/// before it installed. Pinned as it behaves: a partial install is what the
/// next run has to cope with.
fn unpack(
    download: &Download,
    archive: &Path,
    tools_dir: &Path,
    installed: &mut Vec<Tool>,
) -> Result<(), String> {
    let mut file = std::fs::File::open(archive).map_err(|error| error.to_string())?;
    let entries = list_zip(&mut file).map_err(|error| error.to_string())?;

    for member in &download.members {
        let found = member
            .path
            .as_ref()
            .and_then(|pattern| entries.iter().find(|entry| pattern.is_match(&entry.name)));
        let Some(entry) = found else {
            return Err(format!(
                "{} was not inside the archive",
                member.tool.as_str()
            ));
        };
        let extracted = archive.with_file_name(format!(
            "{}-{}",
            archive.file_name().unwrap_or_default().to_string_lossy(),
            member.tool.as_str()
        ));
        extract_zip_entry(&mut file, entry, &extracted).map_err(|error| error.to_string())?;
        place(&extracted, tools_dir, member.tool)?;
        installed.push(member.tool);
    }
    Ok(())
}

/// The in-flight run, shared by every caller: two browser tabs must not each
/// start a two-hundred-megabyte download.
///
/// A `watch` rather than the TypeScript's shared promise, which comes to the
/// same thing — the first caller runs and publishes, the rest read what it
/// published. The channel is created before the lock is released, so there is
/// no window in which a second caller sees no run and starts one.
type Shared = watch::Receiver<Option<Result<InstallResult, String>>>;
static RUNNING: Mutex<Option<Shared>> = Mutex::new(None);

fn running() -> std::sync::MutexGuard<'static, Option<Shared>> {
    RUNNING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn install_in_progress() -> bool {
    running().is_some()
}

/// Progress for anyone watching, as `subscribeInstall` is for.
///
/// Unlike the TypeScript's listener set, which is called synchronously and
/// cannot miss a report, a receiver that falls behind here loses the ones it
/// did not read. That is the right trade for this: a progress line is a hint
/// about the present, and the one report that matters — `done` — is followed
/// by the call's own answer.
fn progress() -> &'static broadcast::Sender<InstallProgress> {
    static PROGRESS: std::sync::OnceLock<broadcast::Sender<InstallProgress>> =
        std::sync::OnceLock::new();
    PROGRESS.get_or_init(|| broadcast::channel(256).0)
}

pub fn subscribe_install() -> broadcast::Receiver<InstallProgress> {
    progress().subscribe()
}

/// `downloads` is a parameter rather than a lookup so the whole pipeline can
/// be exercised against a local server: downloading, checksum parsing,
/// unpacking and placement are the parts that break, and none of them should
/// have to be tested by pulling two hundred megabytes off the internet.
pub async fn install_tools(downloads: Option<Vec<Download>>) -> Result<InstallResult, String> {
    install_tools_in(&tools_dir(), downloads, &|report| {
        let _ = progress().send(report);
    })
    .await
}

pub async fn install_tools_in(
    tools_dir: &Path,
    downloads: Option<Vec<Download>>,
    report: &(dyn Fn(InstallProgress) + Send + Sync),
) -> Result<InstallResult, String> {
    enum Role {
        /// Nobody was running: this call does the work.
        Runner(watch::Sender<Option<Result<InstallResult, String>>>),
        /// Somebody is: this call reads what they publish.
        Joiner(Shared),
    }

    // Decided while the lock is held, and the lock is gone before the first
    // await: holding a blocking mutex across one risks a deadlock with
    // whichever task resumes on this thread.
    let role = {
        let mut guard = running();
        match guard.as_ref() {
            Some(shared) => Role::Joiner(shared.clone()),
            None => {
                let (sender, receiver) = watch::channel(None);
                *guard = Some(receiver);
                Role::Runner(sender)
            }
        }
    };

    let sender = match role {
        Role::Joiner(mut shared) => loop {
            if let Some(answer) = shared.borrow_and_update().clone() {
                return answer;
            }
            if shared.changed().await.is_err() {
                return Err("the install that was already running went away".to_string());
            }
        },
        Role::Runner(sender) => sender,
    };

    let answer = run(tools_dir, downloads, report).await;

    // Published before the slot is cleared, so a caller arriving between the
    // two reads the answer rather than starting a second run.
    let _ = sender.send(Some(answer.clone()));
    *running() = None;
    answer
}

async fn run(
    tools_dir: &Path,
    downloads: Option<Vec<Download>>,
    report: &(dyn Fn(InstallProgress) + Send + Sync),
) -> Result<InstallResult, String> {
    let Some(downloads) = downloads else {
        return Err(format!(
            "no builds are published for {}; install yt-dlp and ffmpeg yourself",
            platform_key()
        ));
    };

    let staging = staging_in(tools_dir);
    std::fs::create_dir_all(&staging).map_err(|error| error.to_string())?;

    let mut installed: Vec<Tool> = Vec::new();
    let mut failure: Option<String> = None;
    for (index, download) in downloads.iter().enumerate() {
        match install_one(download, index + 1, downloads.len(), tools_dir, report).await {
            Ok(tools) => installed.extend(tools),
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }

    // Both of these run whichever way the loop ended. A different ffmpeg may
    // be built with a different set of encoders, so whatever was chosen from
    // the previous one is no longer an answer.
    let _ = std::fs::remove_dir_all(&staging);
    reset_video_encoder();

    match failure {
        Some(error) => Err(error),
        None => Ok(InstallResult { installed }),
    }
}

/// The catalog's own answer for this machine, as the TypeScript's default
/// argument is.
pub fn published_downloads() -> Option<Vec<Download>> {
    downloads_for(&platform_key())
}
