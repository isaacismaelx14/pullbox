//! Port of the pure part of `src/lib/preferences.ts`.
//!
//! What this install is for. Pullbox does the same things whatever the answer;
//! the focus only decides which tools sit in the window's nav and which wait
//! in Tools. Nothing is taken away.
//!
//! Reading and writing the file wait for the fixture that pins them. Only the
//! value test is here, which is what the golden covers.

use serde::{Deserialize, Serialize};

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
