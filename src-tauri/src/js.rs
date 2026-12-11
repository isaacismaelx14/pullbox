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
