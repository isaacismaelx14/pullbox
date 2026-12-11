//! Port of `src/lib/tool-sources.ts`: where each external program is fetched
//! from, per platform.
//!
//! Kept apart from the rest of the install machinery because this is the part
//! that rots: upstreams move, naming schemes change, and a build host stops
//! publishing. Every URL points at a "latest" rather than a pinned version, so
//! a fresh install gets a current yt-dlp without this file being edited, which
//! is the whole point, since a stale yt-dlp is a broken one.

use regex::Regex;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Tool {
    YtDlp,
    Ffmpeg,
    Ffprobe,
}

impl Tool {
    /// The name upstream uses in a URL or an archive, which is also what the
    /// TypeScript spells in its member list.
    pub fn as_str(self) -> &'static str {
        match self {
            Tool::YtDlp => "yt-dlp",
            Tool::Ffmpeg => "ffmpeg",
            Tool::Ffprobe => "ffprobe",
        }
    }
}

/// How the integrity of a download is confirmed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Checksum {
    /// A `<file>.sha256` sitting next to the file, after redirects.
    Sibling,
    /// A combined sums file, as yt-dlp and BtbN both publish.
    Sums { url: String, entry: String },
}

/// Which tool a download yields, and where it sits inside it.
#[derive(Debug, Clone)]
pub struct Member {
    pub tool: Tool,
    /// `None` when the download is the tool's own binary, with nothing to
    /// find inside it.
    pub path: Option<Regex>,
}

#[derive(Debug, Clone)]
pub struct Download {
    pub url: String,
    pub checksum: Checksum,
    /// Roughly, for the progress line before Content-Length is known.
    pub approx_mb: u32,
    pub members: Vec<Member>,
}

const YTDLP: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";

/// Martin Riedl's build server: the only one publishing current static macOS
/// arm64 builds of both ffmpeg and ffprobe, with a checksum each.
const RIEDL: &str = "https://ffmpeg.martin-riedl.de/redirect/latest";

/// BtbN covers Windows, where Riedl does not build. One archive, both tools.
const BTBN: &str = "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest";

fn ytdlp(asset: &str) -> Download {
    Download {
        url: format!("{YTDLP}/{asset}"),
        checksum: Checksum::Sums {
            url: format!("{YTDLP}/SHA2-256SUMS"),
            entry: asset.to_string(),
        },
        approx_mb: 30,
        members: vec![Member {
            tool: Tool::YtDlp,
            path: None,
        }],
    }
}

/// Separate archives, so ffprobe is a second download rather than a second
/// member. "snapshot" and not "release": the release channel is not built for
/// every platform here, and upstream recommends the snapshot anyway.
fn riedl(platform: &str) -> Vec<Download> {
    [Tool::Ffmpeg, Tool::Ffprobe]
        .into_iter()
        .map(|tool| {
            let name = tool.as_str();
            Download {
                url: format!("{RIEDL}/{platform}/snapshot/{name}.zip"),
                checksum: Checksum::Sibling,
                approx_mb: 27,
                members: vec![Member {
                    tool,
                    // The tool names carry no regex metacharacters, so the
                    // pattern cannot fail to compile.
                    path: Some(
                        Regex::new(&format!("(^|/){name}$")).expect("a valid member pattern"),
                    ),
                }],
            }
        })
        .collect()
}

fn windows_ffmpeg() -> Download {
    let archive = "ffmpeg-master-latest-win64-gpl.zip";
    Download {
        url: format!("{BTBN}/{archive}"),
        checksum: Checksum::Sums {
            url: format!("{BTBN}/checksums.sha256"),
            entry: archive.to_string(),
        },
        approx_mb: 196,
        members: [Tool::Ffmpeg, Tool::Ffprobe]
            .into_iter()
            .map(|tool| Member {
                tool,
                path: Some(
                    Regex::new(&format!(r"(^|/)bin/{}\.exe$", tool.as_str()))
                        .expect("a valid member pattern"),
                ),
            })
            .collect(),
    }
}

fn ytdlp_then_riedl(asset: &str, platform: &str) -> Vec<Download> {
    let mut all = vec![ytdlp(asset)];
    all.extend(riedl(platform));
    all
}

/// Node's own platform and architecture strings, which is the vocabulary the
/// catalog is keyed by. Rust spells the same machines `macos` and `aarch64`,
/// so this translates rather than reporting what `std::env::consts` says. The
/// keys can be respelled once nothing on the JavaScript side reads them, but
/// not while both sides have to agree.
///
/// No golden covers this: its answer depends on the machine, and a case for it
/// would fail on the Windows runner.
pub fn platform_key() -> String {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        other => other,
    };
    format!("{os}-{arch}")
}

/// `None` on a platform nothing is published for, which the UI must say out
/// loud rather than offering a button that cannot work. Windows on ARM is the
/// live example.
pub fn downloads_for(key: &str) -> Option<Vec<Download>> {
    match key {
        // One macOS yt-dlp build serves both architectures.
        "darwin-arm64" => Some(ytdlp_then_riedl("yt-dlp_macos", "macos/arm64")),
        "darwin-x64" => Some(ytdlp_then_riedl("yt-dlp_macos", "macos/amd64")),
        "linux-x64" => Some(ytdlp_then_riedl("yt-dlp_linux", "linux/amd64")),
        "linux-arm64" => Some(ytdlp_then_riedl("yt-dlp_linux_aarch64", "linux/arm64")),
        "win32-x64" => Some(vec![ytdlp("yt-dlp.exe"), windows_ffmpeg()]),
        _ => None,
    }
}
