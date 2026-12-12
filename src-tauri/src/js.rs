//! JavaScript arithmetic and string semantics that Rust does not share.
//!
//! Each of these exists because the obvious Rust equivalent rounds or counts
//! differently on a narrow set of inputs. A port that reaches for the obvious
//! one reads correctly, passes review, and then disagrees with the TypeScript
//! on one value in a thousand. They live in one module so a second, slightly
//! different copy never gets written.

/// `Math.round`: ties go toward positive infinity, not away from zero. Rust's
/// own `round` disagrees on negative halves.
pub fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}

/// `Number.prototype.toFixed`: ties round away from zero, where Rust's
/// `{:.N}` rounds half to even and would print "2" for 2.5.
pub fn to_fixed(value: f64, digits: usize) -> String {
    let factor = 10f64.powi(digits as i32);
    let scaled = value * factor;
    let rounded = if scaled < 0.0 {
        -(-scaled + 0.5).floor()
    } else {
        (scaled + 0.5).floor()
    };
    format!("{:.*}", digits, rounded / factor)
}

/// `String.prototype.slice` over ASCII, negative indices included.
pub fn js_slice(text: &str, start: isize, end: Option<isize>) -> &str {
    let len = text.len() as isize;
    let resolve = |index: isize| -> usize {
        if index < 0 {
            (len + index).max(0) as usize
        } else {
            index.min(len) as usize
        }
    };
    let from = resolve(start);
    let to = resolve(end.unwrap_or(len));
    if to <= from { "" } else { &text[from..to] }
}

/// `String.prototype.slice(0, units)` for text that may not be ASCII.
///
/// JavaScript counts UTF-16 code units, so three hundred accented characters
/// are six hundred bytes: a byte slice would cut in a different place and
/// could panic on a character boundary. [`js_slice`] above stays as it is
/// because every caller of it works on ASCII.
///
/// One known divergence, and it cannot be closed: where the cut falls between
/// the halves of a surrogate pair JavaScript keeps the lone high surrogate,
/// which a Rust `String` cannot hold, so the character is dropped here
/// instead. Everything reaching this is an error message meant for a human.
pub fn slice_utf16(text: &str, units: usize) -> String {
    let mut taken = 0usize;
    let mut end = text.len();
    for (index, character) in text.char_indices() {
        let width = character.len_utf16();
        if taken + width > units {
            end = index;
            break;
        }
        taken += width;
    }
    text[..end].to_string()
}
