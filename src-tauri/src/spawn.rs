//! Running one child process with a deadline, reading everything it says.
//!
//! Node hands `spawn` a stream per pipe and a timer that can kill the child,
//! so both modules ported against it have a timeout and would otherwise grow
//! a copy of this each: gallery-dl gets forty-five seconds, an encoder probe
//! twenty. `std::process` has neither a timeout nor a non-blocking read, so
//! the wait is a poll of `try_wait` while two threads drain the pipes.
//!
//! Draining in threads is not tidiness. A child whose pipe nobody is reading
//! blocks once the pipe buffer fills, so reading only after it exits would
//! deadlock on any output larger than that buffer — and a post with fifty
//! items is well past it.

use std::io::Read;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// Short enough that a program exiting immediately is not held up by the
/// granularity, long enough that waiting out twenty seconds is not a thousand
/// syscalls.
const POLL: Duration = Duration::from_millis(20);

pub enum Outcome {
    /// The child ran to its end. `ok` is Node's `code === 0`.
    Done {
        ok: bool,
        stdout: String,
        stderr: String,
    },
    /// The binary is not there. Told apart from a failed run because the fix
    /// differs: install the tool rather than read its error.
    Missing,
    /// Something else stopped it from starting, which is what Node rejects
    /// with the raw error for.
    Failed(std::io::Error),
    /// The deadline passed and the child was killed. What that means is the
    /// caller's to decide: gallery-dl reports it, the encoder probe treats it
    /// as a candidate that does not work.
    TimedOut,
}

fn drain<R: Read + Send + 'static>(mut pipe: R) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut buffer = Vec::new();
        let _ = pipe.read_to_end(&mut buffer);
        buffer
    })
}

/// Decoded the way `Buffer.prototype.toString("utf8")` decodes: invalid bytes
/// become the replacement character rather than an error.
fn text(bytes: Vec<u8>) -> String {
    String::from_utf8_lossy(&bytes).into_owned()
}

pub fn run(bin: &str, args: &[String], timeout: Duration) -> Outcome {
    let spawned = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();

    let mut child = match spawned {
        Ok(child) => child,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Outcome::Missing,
        Err(error) => return Outcome::Failed(error),
    };

    // Taken before the wait, so the threads are already draining while the
    // child runs. `piped()` above is what guarantees both are present.
    let out = child.stdout.take().map(drain);
    let err = child.stderr.take().map(drain);

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            // A child whose state cannot be read is not going to be waited
            // out usefully; report it the way a failed spawn is reported.
            Err(error) => {
                let _ = child.kill();
                return Outcome::Failed(error);
            }
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            // Reaped so the process does not linger as a zombie; the output
            // is dropped because a timed-out run has nothing to say.
            let _ = child.wait();
            return Outcome::TimedOut;
        }
        thread::sleep(POLL);
    };

    let collect = |handle: Option<thread::JoinHandle<Vec<u8>>>| {
        handle.map(|handle| text(handle.join().unwrap_or_default()))
    };

    Outcome::Done {
        ok: status.success(),
        stdout: collect(out).unwrap_or_default(),
        stderr: collect(err).unwrap_or_default(),
    }
}
