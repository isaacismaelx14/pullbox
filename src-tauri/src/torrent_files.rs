//! What a finished torrent left on disk.
//!
//! The honest source for "what can I watch now" is the folder itself, read
//! here, with the engine consulted only for where that folder is. What the
//! engine knows is which files a torrent *declares*, which is a different
//! question and sometimes a different answer.
//!
//! Everything here degrades to "nothing there" rather than failing: a torrent
//! that is still checking, was deleted from disk, or holds no media is an
//! ordinary state of the world, not a failure to report.

use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::playback::{inside_root, resolve};
use crate::validate::{is_audio_file_name, is_playable_file};

/// Deeper than this inside a torrent is not a media layout any more.
const MAX_DEPTH: u32 = 5;

/// A list this long is already unusable; it is for choosing, not auditing.
const MAX_FILES: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TorrentMediaKind {
    Video,
    Audio,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TorrentMediaFile {
    /// The file's id in a URL: its path inside the torrent's folder, in
    /// base64url. A position in the list would be shorter and wrong — the list
    /// is rebuilt from disk on every request, so an index starts pointing at a
    /// different file the moment one more file lands or is deleted.
    pub token: String,
    /// Path relative to the torrent's folder. Always `/` separated.
    pub path: String,
    pub name: String,
    pub bytes: u64,
    pub kind: TorrentMediaKind,
}

/* -------------------------------------------------------------------------- */
/* Tokens                                                                     */
/* -------------------------------------------------------------------------- */

pub fn encode_token(relative: &str) -> String {
    URL_SAFE_NO_PAD.encode(relative.as_bytes())
}

fn decode_token(token: &str) -> Option<String> {
    // Length and alphabet, before anything is decoded. Neither refuses
    // anything the round-trip below would let through; both are here so a
    // token that was never one is turned away cheaply.
    if token.is_empty() || token.len() > 2048 {
        return None;
    }
    if !token
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    {
        return None;
    }

    let decoded = URL_SAFE_NO_PAD.decode(token).ok()?;
    let relative = String::from_utf8(decoded).ok()?;

    // Re-encoding has to give back the same token, so a near-miss is refused
    // instead of quietly resolving to whatever base64url decoded it to. The
    // bits past the last character are ignored on the way in, which leaves
    // three other spellings of every token.
    if relative.is_empty() || encode_token(&relative) != token {
        return None;
    }
    if relative.contains('\0') || Path::new(&relative).is_absolute() {
        return None;
    }
    if relative
        .split('/')
        .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        return None;
    }
    Some(relative)
}

/* -------------------------------------------------------------------------- */
/* Locating a torrent's folder                                                */
/* -------------------------------------------------------------------------- */

/// A torrent writes either into the engine's output root or into a folder of
/// its own directly under it, so both are accepted and nothing else is: the
/// path still comes from the engine rather than the request, and this keeps a
/// reveal or a stream from ever addressing the rest of the disk.
///
/// Resolved lexically, and deliberately: this path is one the engine itself
/// wrote. A path a token named came off the wire, and that one is resolved for
/// real, links and all, before the same question is asked of it.
pub fn dir_inside_root(output_dir: &Path, engine_root: &Path) -> Option<PathBuf> {
    let resolved = resolve(output_dir);
    let root = resolve(engine_root);
    if resolved == root {
        return Some(resolved);
    }
    // Not a plain prefix: `downloads-evil` is not inside `downloads`.
    inside_root(&resolved, &root).map(|_| resolved)
}

/// What the engine says about one torrent, which is all this module needs of
/// it: which torrent it is and where it wrote.
pub struct TorrentClaim<'a> {
    pub info_hash: &'a str,
    pub output_dir: &'a Path,
}

/// The claim that answers to this hash, and the folder it wrote into.
///
/// The TypeScript asks the engine over HTTP for this, because the engine is a
/// sidecar there. Here it is the same process, so the claims arrive as an
/// argument and what both sides are held to is the deciding: which torrent the
/// hash names, and whether where it wrote is somewhere this app will serve
/// from.
pub fn folder_for<'a>(
    claims: &'a [TorrentClaim<'a>],
    engine_root: &Path,
    hash: &str,
) -> Option<(&'a TorrentClaim<'a>, PathBuf)> {
    let wanted = hash.to_lowercase();
    let claim = claims
        .iter()
        .find(|candidate| candidate.info_hash.to_lowercase() == wanted)?;
    let dir = dir_inside_root(claim.output_dir, engine_root)?;
    Some((claim, dir))
}

/* -------------------------------------------------------------------------- */
/* Order                                                                      */
/* -------------------------------------------------------------------------- */

/// One piece of a name, in the order the pieces are weighed.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Piece {
    /// Punctuation, separators and symbols, ahead of everything that names
    /// something.
    Mark(char),
    /// A run of digits, as the number it spells: so episode 2 comes before
    /// episode 10 rather than after it.
    Number(u128),
    /// A letter, folded to its plain lower-case self — an accent sorts next to
    /// the letter it sits on, not past `z`.
    Letter(char),
    /// Everything else, by code point. This is where the port stops being able
    /// to follow full collation; see the note in the fixture.
    Other(char),
}

fn pieces(name: &str) -> Vec<Piece> {
    // Decomposed, so an accent becomes its letter followed by a mark that
    // carries no weight of its own.
    let folded: Vec<char> = name.nfd().filter(|c| !is_combining_mark(*c)).collect();
    let mut out = Vec::with_capacity(folded.len());
    let mut index = 0;

    while index < folded.len() {
        let c = folded[index];
        if c.is_ascii_digit() {
            let start = index;
            while index < folded.len() && folded[index].is_ascii_digit() {
                index += 1;
            }
            let digits: String = folded[start..index].iter().collect();
            // A run too long to be a number is weighed as what it is instead,
            // rather than wrapping round to a small one.
            match digits.trim_start_matches('0').parse::<u128>() {
                Ok(value) => out.push(Piece::Number(value)),
                Err(_) if digits.trim_start_matches('0').is_empty() => out.push(Piece::Number(0)),
                Err(_) => out.extend(digits.chars().map(Piece::Other)),
            }
            continue;
        }
        index += 1;
        out.push(if c.is_alphabetic() {
            if c.is_ascii() || c.is_lowercase() || c.is_uppercase() {
                Piece::Letter(c.to_lowercase().next().unwrap_or(c))
            } else {
                // A script with no case of its own is not a letter this
                // comparison can place; it keeps its own order.
                Piece::Other(c)
            }
        } else if c.is_alphanumeric() {
            Piece::Other(c)
        } else {
            Piece::Mark(c)
        });
    }
    out
}

/// The order `localeCompare` with `numeric: true` puts two names in, as far as
/// this port follows it: digit runs as numbers, letters before case, marks
/// ahead of digits ahead of letters, and an accent folded onto its letter.
///
/// Case only breaks a tie, and the lower-case name comes first.
pub fn compare_names(left: &str, right: &str) -> std::cmp::Ordering {
    pieces(left)
        .cmp(&pieces(right))
        .then_with(|| {
            // Lower-case first, which is the opposite of the code points.
            let cased = |text: &str| {
                text.chars()
                    .map(|c| (c.is_uppercase(), c))
                    .collect::<Vec<_>>()
            };
            cased(left).cmp(&cased(right))
        })
        .then_with(|| left.cmp(right))
}

/* -------------------------------------------------------------------------- */
/* Reading the folder                                                         */
/* -------------------------------------------------------------------------- */

/// Every media file in the folder, nested folders included.
///
/// Symlinks are skipped outright rather than resolved and checked: a torrent's
/// folder is bytes other people sent, and the only guarantee worth having is
/// that reading it never leaves it.
pub fn list_media_files(output_dir: &Path) -> Vec<TorrentMediaFile> {
    // Still downloading, or the folder was deleted from under us.
    let Ok(root) = std::fs::canonicalize(output_dir) else {
        return Vec::new();
    };

    let mut files = Vec::new();
    walk(&root, "", 0, &mut files);
    files.sort_by(|a, b| compare_names(&a.path, &b.path));
    files
}

fn walk(dir: &Path, prefix: &str, depth: u32, files: &mut Vec<TorrentMediaFile>) {
    if depth > MAX_DEPTH || files.len() >= MAX_FILES {
        return;
    }
    // An unreadable folder is one fewer folder, not an error for the caller.
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };

    for entry in entries.flatten() {
        if files.len() >= MAX_FILES {
            return;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        // Asked of the entry, so the answer is about the link and never about
        // what it points at.
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() {
            continue;
        }

        let relative = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };

        if kind.is_dir() {
            walk(&entry.path(), &relative, depth + 1, files);
            continue;
        }
        if !kind.is_file() || !is_playable_file(Some(&name)) {
            continue;
        }

        let Ok(meta) = entry.metadata() else { continue };
        let bytes = meta.len();
        // An empty file is a placeholder the engine has not filled yet.
        if bytes == 0 {
            continue;
        }

        files.push(TorrentMediaFile {
            token: encode_token(&relative),
            path: relative,
            name: name.clone(),
            bytes,
            kind: if is_audio_file_name(Some(&name)) {
                TorrentMediaKind::Audio
            } else {
                TorrentMediaKind::Video
            },
        });
    }
}

/// The absolute path a token names, or nothing when it names nothing playable.
///
/// The real path is taken first and the containment check the download routes
/// use is applied to it, so a symlink planted inside the folder cannot point
/// playback anywhere else.
pub fn resolve_media_file(output_dir: &Path, token: &str) -> Option<PathBuf> {
    let relative = decode_token(token)?;
    if !is_playable_file(Some(&relative)) {
        return None;
    }

    let root = std::fs::canonicalize(output_dir).ok()?;
    let mut target = root.clone();
    for segment in relative.split('/') {
        target.push(segment);
    }
    let real = std::fs::canonicalize(target).ok()?;

    let inside = inside_root(&real, &root)?;
    std::fs::metadata(&inside)
        .ok()
        .filter(|meta| meta.is_file())
        .map(|_| inside)
}

/* -------------------------------------------------------------------------- */
/* Reveal                                                                     */
/* -------------------------------------------------------------------------- */

/// Opens a path in the OS file manager: a folder opens itself, a file opens its
/// folder with the file selected.
///
/// The platform is an argument rather than a constant, so a test can exercise
/// all three branches on one machine — and so this says out loud that the
/// answer depends on which desktop is underneath.
///
/// Arguments go across as an array and never as a command line, so nothing in
/// a torrent's own file names can reach a shell.
pub fn reveal_on_disk(platform: &str, target: &Path) -> bool {
    // Asked of the disk first: without this a file manager would be launched
    // to show the user a window about nothing.
    let Ok(meta) = std::fs::metadata(target) else {
        return false;
    };
    let directory = meta.is_dir();

    let (bin, args): (&str, Vec<std::ffi::OsString>) = match platform {
        "darwin" if directory => ("open", vec![target.into()]),
        "darwin" => ("open", vec!["-R".into(), target.into()]),
        "win32" if directory => ("explorer", vec![target.into()]),
        "win32" => {
            // The switch and the path are one argument, with no space after
            // the comma: Explorer wants it that way.
            let mut arg = std::ffi::OsString::from("/select,");
            arg.push(target);
            ("explorer", vec![arg])
        }
        _ if directory => ("xdg-open", vec![target.into()]),
        // `xdg-open` has no way to select a file, so the folder holding it is
        // the most that can be asked for.
        _ => ("xdg-open", vec![target.parent().unwrap_or(target).into()]),
    };

    let Ok(mut child) = std::process::Command::new(bin).args(&args).spawn() else {
        return false;
    };
    // All this can honestly report is that the thing was launched. What it did
    // with the path afterwards is between the user and their desktop.
    let _ = child.wait();
    true
}
