//! Port of `parseLrc` from `src/lib/lyrics.ts`.
//!
//! Only the parser. `findLyrics` talks to lrclib over HTTP and belongs with
//! the rest of the network work, not here.

use regex::Regex;
use serde::Serialize;
use std::sync::LazyLock;

/// The fraction separator accepts a colon as well as a point, so `[00:12:50]`
/// is twelve and a half seconds rather than twelve minutes fifty. The seconds
/// field is not range-checked either: `[00:99.00]` reads as ninety-nine.
static STAMP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\[(\d{1,3}):(\d{2})(?:[.:](\d{1,3}))?\]").expect("STAMP is a valid pattern")
});

#[derive(Debug, Clone, Serialize)]
pub struct LyricLine {
    /// Seconds from the start of the recording.
    pub at: f64,
    pub text: String,
}

/// JavaScript string positions count UTF-16 code units, not bytes, so a line
/// with accented text ahead of its stamp measures differently than `start()`.
fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

pub fn parse_lrc(source: &str) -> Vec<LyricLine> {
    let mut lines: Vec<LyricLine> = Vec::new();

    for raw in source
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
    {
        let mut stamps: Vec<f64> = Vec::new();

        for caps in STAMP.captures_iter(raw) {
            let whole = caps.get(0).expect("group zero always matches");

            // Only stamps at the front belong to this line's text. JavaScript
            // measures against the regex's lastIndex, which `exec` has already
            // advanced past this match, so from the second stamp onward the
            // bound sits beyond the match's own start and the test cannot
            // fire. In practice it drops a line whose *first* stamp starts
            // more than twelve units in, and accepts every stamp after that
            // wherever it sits.
            let position = utf16_len(&raw[..whole.start()]);
            let bound = if stamps.is_empty() {
                0
            } else {
                utf16_len(&raw[..whole.end()])
            };
            if position > bound + 12 {
                break;
            }

            let minutes: f64 = caps[1].parse().expect("one to three digits");
            let seconds: f64 = caps[2].parse().expect("exactly two digits");
            let fraction = caps.get(3).map_or(0.0, |digits| {
                format!("0.{}", digits.as_str())
                    .parse()
                    .expect("digits after a decimal point")
            });
            stamps.push(minutes * 60.0 + seconds + fraction);
        }

        if stamps.is_empty() {
            continue;
        }

        // The body starts after the last bracket on the line, so a `]` inside
        // the lyric swallows everything before it. A stamp cannot be read
        // without a bracket, so the fallback never runs in practice.
        let body = raw.rfind(']').map_or(raw, |end| &raw[end + 1..]).trim();

        // An empty stamped line is a real pause in the song, worth keeping so
        // the view can rest between verses.
        for at in stamps {
            lines.push(LyricLine {
                at,
                text: body.to_string(),
            });
        }
    }

    // Both languages sort stably, so two stamps on the same second keep the
    // order the file gave them.
    lines.sort_by(|left, right| left.at.total_cmp(&right.at));
    lines
}
