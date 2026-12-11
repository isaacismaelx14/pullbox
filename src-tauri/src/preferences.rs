//! Port of the pure part of `src/lib/preferences.ts`.
//!
//! What this install is for. Pullbox does the same things whatever the answer;
//! the focus only decides which tools sit in the window's nav and which wait
//! in Tools. Nothing is taken away.
//!
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::paths::{download_root, write_atomically};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Focus {
    Music,
    Video,
    Everything,
}

impl Focus {
    /// The three values this app writes, and nothing else.
    ///
    /// Case is not forgiven: the file is written by Pullbox, so a capitalised
    /// or padded value means someone edited it by hand, and the right answer
    /// then is to ask the question again rather than guess what they meant.
    /// TypeScript tests an `unknown` for being one of three strings; here the
    /// parameter's type already refuses everything that is not a string, which
    /// is the same decision made one step earlier.
    pub fn parse(value: &str) -> Option<Focus> {
        match value {
            "music" => Some(Focus::Music),
            "video" => Some(Focus::Video),
            "everything" => Some(Focus::Everything),
            _ => None,
        }
    }
}

/// Null until the first run has been answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
pub struct Preferences {
    pub focus: Option<Focus>,
}

fn file_in(root: &Path) -> PathBuf {
    root.join("preferences.json")
}

/// The answer on disk, or no answer at all.
///
/// Every way of failing lands on the same result on purpose. A missing file is
/// the normal state of a fresh install; a corrupt one is a question worth
/// asking again. Returning an error instead would leave the window with no nav
/// at all, which is a worse outcome than asking twice.
pub fn read_preferences_in(root: &Path) -> Preferences {
    let Ok(raw) = std::fs::read_to_string(file_in(root)) else {
        return Preferences::default();
    };
    let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
        return Preferences::default();
    };
    // An array passes JavaScript's `typeof === "object"` test and then has no
    // `focus` property, so it lands on no answer by the same route a valid
    // object with a wrong value does.
    let focus = parsed
        .get("focus")
        .and_then(Value::as_str)
        .and_then(Focus::parse);
    Preferences { focus }
}

/// Indented, because a person may well open this file to see what it says.
pub fn write_preferences_in(root: &Path, next: &Preferences) -> std::io::Result<()> {
    let body = serde_json::to_string_pretty(next).expect("preferences serialise");
    write_atomically(&file_in(root), &body)
}

pub fn read_preferences() -> Preferences {
    read_preferences_in(&download_root())
}

pub fn write_preferences(next: &Preferences) -> std::io::Result<()> {
    write_preferences_in(&download_root(), next)
}
