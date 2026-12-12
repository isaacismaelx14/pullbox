//! Two pieces of `src/lib/music.ts`, ported ahead of the rest of it because
//! the cover fetch in `musicbrainz` cannot be ported without them.
//!
//! Everything else that module does — reading tags out of a file, writing them
//! back, the capability table per container — waits for its own port. Nothing
//! here guesses at that shape.

/// A cover is a picture, not a payload. Anything larger is a mistake.
pub const MAX_COVER_BYTES: usize = 12 * 1024 * 1024;

pub struct CoverImage {
    pub bytes: Vec<u8>,
    pub content_type: &'static str,
}

/// What the bytes actually are, whatever the server called them.
///
/// Twelve bytes is the floor for both signatures checked here, so anything
/// shorter is refused before it is read into.
pub fn sniff_image_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() < 12 {
        return None;
    }
    if bytes[0..3] == [0xff, 0xd8, 0xff] {
        return Some("image/jpeg");
    }
    if bytes[0..4] == [0x89, 0x50, 0x4e, 0x47] {
        return Some("image/png");
    }
    None
}
