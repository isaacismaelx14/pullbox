//! What a request looks like when the thing that sends it is an argument.
//!
//! The TypeScript reaches for the global `fetch`, which is also how its
//! fixtures replace the network without a seam in the source. Rust has no
//! global to replace, so the sender arrives as an argument and the modules
//! that make requests say so in their signatures. That is the same trade the
//! clock and the tool paths made in the ports before this one.

/// A request, as these modules need to describe one. No method: everything
/// here is a GET, and a module that needed more would say so.
pub struct Asking<'a> {
    pub url: &'a str,
    pub accept: &'a str,
    /// MusicBrainz will block a client that does not identify itself; Deezer
    /// does not ask, so nothing is volunteered.
    pub user_agent: Option<&'a str>,
}

pub struct Answered {
    pub status: u16,
    /// Lower-cased names, as a reader of them would expect.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Answered {
    /// The same range `Response.ok` covers.
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(held, _)| held.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn text(&self) -> std::borrow::Cow<'_, str> {
        String::from_utf8_lossy(&self.body)
    }
}

/// Anything that can answer a request. A failure is a message, because what
/// the caller does with one is decide whether to try somewhere else.
pub type Sender<'a> = &'a dyn Fn(&Asking<'_>) -> Result<Answered, String>;
