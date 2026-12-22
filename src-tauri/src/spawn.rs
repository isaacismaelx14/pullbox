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

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

/// Short enough that a program exiting immediately is not held up by the
/// granularity, long enough that waiting out twenty seconds is not a thousand
/// syscalls.
const POLL: Duration = Duration::from_millis(20);

/// CREATE_NO_WINDOW. Named here because the winapi crate is not a dependency
/// and a bare 0x08000000 at the call site says nothing.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Every child this app starts begins here.
///
/// The tools are console programs and this is not one, so on Windows each of
/// them would otherwise be handed a console of its own and flash a black
/// window over the app.
pub fn command(bin: &str) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(bin);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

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

/// The last thing a tool said, which is where ffmpeg and ffprobe put the reason.
pub fn last_line(stderr: &str) -> Option<String> {
    let line = stderr
        .split('\n')
        .map(str::trim)
        .rfind(|line| !line.is_empty())?;
    Some(line.chars().take(300).collect())
}

pub fn run(bin: &str, args: &[String], timeout: Duration) -> Outcome {
    let spawned = command(bin)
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

/* -------------------------------------------------------------------------- */
/* Children that run for minutes                                              */
/* -------------------------------------------------------------------------- */

/// The long-running children, so quitting the app can end them. A download or
/// an encode outlives any one request, and nothing else would stop it: a child
/// is not killed when the process that started it goes away.
#[derive(Default)]
struct Running {
    /// Set once the app is going down, and never cleared.
    closing: bool,
    next: u64,
    held: HashMap<u64, Arc<Mutex<Child>>>,
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Kills every streaming child and refuses to start another. For a process
/// that is going down, not for cancelling one job.
pub fn kill_all() {
    let held: Vec<Arc<Mutex<Child>>> = {
        let mut running = locked(&RUNNING);
        let running = running.get_or_insert_default();
        running.closing = true;
        running.held.values().cloned().collect()
    };
    for child in held {
        let mut child = locked(&child);
        let _ = child.kill();
        let _ = child.wait();
    }
}

pub enum Ended {
    Exited {
        ok: bool,
        stderr: String,
    },
    Missing,
    Failed(std::io::Error),
    /// The app is quitting. Whatever the job last recorded should stand: it
    /// reads back as interrupted, which is what happened.
    Stopped,
}

/// A way to end one child from outside the thread that is reading it.
pub struct Leash(Arc<Mutex<Child>>);

impl Leash {
    /// Ends the child, and returns once it is gone and has let go of its files.
    /// Does nothing to one that already finished.
    pub fn kill(&self) {
        let mut child = locked(&self.0);
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// [`stream_leashed`], for a child nobody ends early.
pub fn stream(
    bin: &str,
    args: &[String],
    timeout: Duration,
    on_line: &mut dyn FnMut(&str),
) -> Ended {
    stream_leashed(bin, args, timeout, &mut |_| {}, on_line)
}

/// Runs a child to its end, handing over each line as it is printed. `on_start`
/// is given the means to end it sooner, which then reads as a failed exit.
///
/// A deadline that passes kills the child, which then reads as a failed exit:
/// what it managed to print is still the best explanation there is.
///
/// Lines are read as bytes and decoded afterwards. A tool printing one byte
/// that is not UTF-8 would otherwise end the reading early, and a child whose
/// pipe nobody is reading blocks for ever.
pub fn stream_leashed(
    bin: &str,
    args: &[String],
    timeout: Duration,
    on_start: &mut dyn FnMut(Leash),
    on_line: &mut dyn FnMut(&str),
) -> Ended {
    let (id, child, stdout, stderr) = {
        // Held across the spawn, so a child cannot start in the gap between
        // `kill_all` taking its list and the app actually exiting.
        let mut running = locked(&RUNNING);
        let running = running.get_or_insert_default();
        if running.closing {
            return Ended::Stopped;
        }
        let spawned = command(bin)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let mut child = match spawned {
            Ok(child) => child,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ended::Missing,
            Err(error) => return Ended::Failed(error),
        };
        let stdout = child.stdout.take();
        let stderr = child.stderr.take().map(drain);
        let child = Arc::new(Mutex::new(child));
        running.next += 1;
        running.held.insert(running.next, Arc::clone(&child));
        (running.next, child, stdout, stderr)
    };

    on_start(Leash(Arc::clone(&child)));

    // Watches from outside the read below, which only returns once the child
    // has closed its output and so could never notice a child that hung.
    let (finished, waiting) = mpsc::channel::<()>();
    let watchdog = {
        let child = Arc::clone(&child);
        thread::spawn(move || {
            if let Err(mpsc::RecvTimeoutError::Timeout) = waiting.recv_timeout(timeout) {
                let _ = locked(&child).kill();
            }
        })
    };

    if let Some(stdout) = stdout {
        let mut reader = BufReader::new(stdout);
        let mut line = Vec::new();
        while reader.read_until(b'\n', &mut line).unwrap_or(0) > 0 {
            on_line(String::from_utf8_lossy(&line).trim_end_matches(['\r', '\n']));
            line.clear();
        }
    }

    let ok = loop {
        match locked(&child).try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) => {}
            Err(_) => break false,
        }
        thread::sleep(POLL);
    };
    drop(finished);
    let _ = watchdog.join();

    let stderr = stderr
        .map(|handle| text(handle.join().unwrap_or_default()))
        .unwrap_or_default();

    let closing = {
        let mut running = locked(&RUNNING);
        let running = running.get_or_insert_default();
        running.held.remove(&id);
        running.closing
    };
    if closing && !ok {
        return Ended::Stopped;
    }
    Ended::Exited { ok, stderr }
}
