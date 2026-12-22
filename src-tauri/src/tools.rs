//! The external programs Pullbox drives, and how it gets hold of them.
//!
//! yt-dlp and ffmpeg are not part of this repository and never will be.
//! Telling people to install them by hand is the single worst moment in using
//! this app, so the app fetches them itself, into a directory it owns, and uses
//! those copies in preference to anything on the PATH.
//!
//! Fetching rather than bundling is deliberate, for two reasons that pull the
//! same way. yt-dlp goes stale fast, and a copy frozen inside an installer
//! stops working weeks after release, which looks to the user like the app
//! broke itself. And the prebuilt ffmpeg everyone uses is a GPL build, so
//! shipping it inside an MIT installer would drag that licence's obligations
//! along with it, while a copy the user's own machine fetches from upstream is
//! simply not ours to redistribute.
//!
//! Two deliberate departures from the TypeScript this replaces. The directory
//! is read when asked for rather than frozen when the module loads, which the
//! TypeScript could not do and which its own comment about stale module
//! constants argues for. And nothing here mutates the process environment:
//! `std::env::set_var` is unsafe under edition 2024 because another thread
//! reading the environment at the same time is a data race, and this process
//! runs a tokio runtime. `path_with_tools_dir` computes the value instead, for
//! a caller to hand to each command it spawns.

use crate::tool_sources::{self, Tool};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

pub const TOOLS: [Tool; 3] = [Tool::YtDlp, Tool::Ffmpeg, Tool::Ffprobe];

/// How long to wait for a program to identify itself before calling it absent.
const TIMEOUT: Duration = Duration::from_secs(5);

/// Where a tool is being read from, which is what the setup screen reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolSource {
    Managed,
    System,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ToolState {
    pub tool: Tool,
    pub source: ToolSource,
    /// What would actually be spawned: an absolute path, or a bare name.
    pub command: String,
    /// Only known for a tool that answered; the version line it printed.
    pub version: Option<String>,
}

/// Per tool, because they disagree. ffmpeg and ffprobe take a single dash and
/// exit 8 on `--version`; yt-dlp takes two and exits 2 on `-version`. Using one
/// flag for all three reports whichever half is installed as missing.
fn version_flag(tool: Tool) -> &'static str {
    match tool {
        Tool::YtDlp => "--version",
        Tool::Ffmpeg | Tool::Ffprobe => "-version",
    }
}

fn override_variable(tool: Tool) -> &'static str {
    match tool {
        Tool::YtDlp => "PULLBOX_YTDLP",
        Tool::Ffmpeg => "PULLBOX_FFMPEG",
        Tool::Ffprobe => "PULLBOX_FFPROBE",
    }
}

/// Per-user application data, which is where a program's own copies of things
/// belong on each platform. Not the download folder: that one is the user's
/// library, and binaries have no business in it.
///
/// The platform is a parameter so every branch can be checked on one machine.
/// It is spelled the way Node spells it, which is also how
/// [`tool_sources`] keys its catalog.
pub fn default_tools_dir_for(
    platform: &str,
    home: Option<&Path>,
    local_app_data: Option<&str>,
    xdg_data_home: Option<&str>,
) -> PathBuf {
    let home = home.unwrap_or(Path::new(""));
    match platform {
        "darwin" => home
            .join("Library")
            .join("Application Support")
            .join("Pullbox")
            .join("tools"),
        "win32" => {
            let base = local_app_data
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join("AppData").join("Local"));
            base.join("Pullbox").join("tools")
        }
        _ => {
            let base = xdg_data_home
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".local").join("share"));
            base.join("pullbox").join("tools")
        }
    }
}

pub fn node_platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    }
}

fn read(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

pub fn default_tools_dir() -> PathBuf {
    default_tools_dir_for(
        node_platform(),
        std::env::home_dir().as_deref(),
        read("LOCALAPPDATA").as_deref(),
        read("XDG_DATA_HOME").as_deref(),
    )
}

/// An explicit directory from the environment wins, blank or whitespace aside.
pub fn tools_dir_from(explicit: Option<&str>, fallback: PathBuf) -> PathBuf {
    match explicit.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => PathBuf::from(value),
        None => fallback,
    }
}

pub fn tools_dir() -> PathBuf {
    tools_dir_from(read("PULLBOX_TOOLS_DIR").as_deref(), default_tools_dir())
}

/// Windows will not execute a file without the extension, so it keeps one.
pub fn managed_path_in(tools_dir: &Path, platform: &str, tool: Tool) -> PathBuf {
    let name = tool.as_str();
    if platform == "win32" {
        tools_dir.join(format!("{name}.exe"))
    } else {
        tools_dir.join(name)
    }
}

pub fn managed_path(tool: Tool) -> PathBuf {
    managed_path_in(&tools_dir(), node_platform(), tool)
}

/// The PATH a spawned command should see, with the managed directory in front.
///
/// Prepending a directory that does not exist yet is harmless, so this answers
/// whether or not anything has been installed. A directory already on the
/// PATH is left where it is rather than added again.
pub fn path_with_tools_dir(current: &str, tools_dir: &Path) -> String {
    let separator = if cfg!(windows) { ';' } else { ':' };
    let mine = tools_dir.to_string_lossy();
    if current.split(separator).any(|part| part == mine) {
        return current.to_string();
    }
    if current.is_empty() {
        return mine.into_owned();
    }
    format!("{mine}{separator}{current}")
}

#[cfg(unix)]
fn is_executable(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(file)
        .map(|data| data.is_file() && data.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

/// Windows has no execute bit; the extension is the whole story there.
#[cfg(not(unix))]
fn is_executable(file: &Path) -> bool {
    std::fs::metadata(file)
        .map(|data| data.is_file())
        .unwrap_or(false)
}

/// Resolved on every call rather than cached, because the answer changes the
/// moment a download finishes and the next job must see it.
///
/// An explicit path from the environment is returned as given, without being
/// checked: someone who names a path means that one, and silently falling back
/// would hide their mistake rather than report it.
pub fn resolve_tool_in(
    tools_dir: &Path,
    platform: &str,
    tool: Tool,
    override_path: Option<&str>,
) -> String {
    if let Some(explicit) = override_path
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return explicit.to_string();
    }
    let managed = managed_path_in(tools_dir, platform, tool);
    if is_executable(&managed) {
        return managed.to_string_lossy().into_owned();
    }
    // Nothing of ours: fall back to the PATH, which is right for anyone who
    // installed these through Homebrew, winget or their distribution.
    tool.as_str().to_string()
}

pub fn resolve_tool(tool: Tool) -> String {
    resolve_tool_in(
        &tools_dir(),
        node_platform(),
        tool,
        read(override_variable(tool)).as_deref(),
    )
}

/// Asks the program to identify itself. This doubles as the existence check: a
/// bare name that is not on the PATH fails to spawn, which is exactly the
/// question being asked, and no amount of path guessing answers it as honestly
/// as trying.
///
/// The output is read after the program exits. A `--version` answer is a few
/// kilobytes at most, well inside the pipe, so there is nothing here to
/// deadlock against.
fn probe_version(command: &str, flag: &str) -> Option<String> {
    let mut child = crate::spawn::command(command)
        .arg(flag)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    let deadline = Instant::now() + TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            Ok(None) => {
                let _ = child.kill();
                return None;
            }
            Err(_) => return None,
        }
    };
    if !status.success() {
        return None;
    }

    let mut out = String::new();
    use std::io::Read;
    child.stdout.as_mut()?.read_to_string(&mut out).ok()?;
    out.lines().next().map(str::trim).map(str::to_string)
}

pub fn tool_state_of(tool: Tool, command: String) -> ToolState {
    let version = probe_version(&command, version_flag(tool));
    let source = if version.is_none() {
        ToolSource::Missing
    } else if Path::new(&command).is_absolute() {
        ToolSource::Managed
    } else {
        ToolSource::System
    };
    ToolState {
        tool,
        source,
        command,
        version,
    }
}

pub fn tool_state(tool: Tool) -> ToolState {
    tool_state_of(tool, resolve_tool(tool))
}

pub fn tool_states() -> Vec<ToolState> {
    // Asked at once: each answer costs a process starting up, and yt-dlp's
    // alone is most of a second. The first screen waits on all three.
    std::thread::scope(|scope| {
        let asking: Vec<_> = TOOLS
            .into_iter()
            .map(|tool| scope.spawn(move || tool_state(tool)))
            .collect();
        asking
            .into_iter()
            .map(|asked| {
                asked
                    .join()
                    .expect("asking a tool its version does not panic")
            })
            .collect()
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolReport {
    pub platform: String,
    /// False where no upstream publishes builds, so the UI must not offer a
    /// button that cannot possibly work.
    pub supported: bool,
    pub tools: Vec<ToolState>,
    pub ready: bool,
}

/// One answer shared by every caller, so two of them can never disagree about
/// whether this machine is ready.
pub fn tool_report() -> ToolReport {
    let platform = tool_sources::platform_key();
    let tools = tool_states();
    ToolReport {
        supported: tool_sources::downloads_for(&platform).is_some(),
        ready: tools
            .iter()
            .all(|state| state.source != ToolSource::Missing),
        platform,
        tools,
    }
}
