//! Where this install keeps what it downloads.
//!
//! `jobs.ts` owns this in the TypeScript, alongside the job index it also
//! writes here. It is split out because three modules need the path and none
//! of them needs anything else from that file, so waiting for the whole of
//! `jobs` to be ported would hold all three up for one constant.

use std::path::{Path, PathBuf};

/// An explicit directory from the environment wins, blank or padded aside.
///
/// `RETENTION_ENABLED` lives beside this in the TypeScript and is deliberately
/// not here: nothing ported so far expires a file, and a constant saying
/// deletion is allowed has no business existing before the code that would
/// honour it.
pub fn download_root_from(configured: Option<&str>, cwd: &Path) -> PathBuf {
    match configured.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => PathBuf::from(value),
        // Scratch space beside the working directory, which is why the
        // TypeScript treats this one as safe to expire and a named one not.
        None => cwd.join(".downloads"),
    }
}

pub fn download_root() -> PathBuf {
    let cwd = std::env::current_dir().unwrap_or_default();
    download_root_from(std::env::var("PULLBOX_OUTPUT_DIR").ok().as_deref(), &cwd)
}

/// Write to a sibling then rename, so a crash midway leaves the previous file
/// whole rather than a truncated one that parses to nothing.
pub fn write_atomically(file: &Path, body: &str) -> std::io::Result<()> {
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut temporary = file.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    std::fs::write(&temporary, body)?;
    std::fs::rename(&temporary, file)
}
