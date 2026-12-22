//! HLS, not a piped fragmented mp4.
//!
//! The desktop build runs in WebKit, and WebKit will not play a media response
//! that answers `Range` with 200: it asks for a range on every media request
//! and gives up when the server cannot serve one. A live encode has no length
//! to range over, so the piped-mp4 shape could never satisfy it — Chromium
//! played it only because Chromium is lenient about this.
//!
//! HLS sidesteps the problem instead of fighting it. Each segment is a small,
//! complete file on disk that ranges fine, and WebKit plays HLS natively with
//! no media-source shim.
//!
//! The playlist names the whole film from the start, before most of it has
//! been converted, so the player knows its length and can go anywhere in it.
//! Every segment covers the same stretch of time whichever encoder writes it,
//! which is what makes that promise one that can be kept: a segment nobody is
//! about to reach is made by starting an encoder right there.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use regex::Regex;
use uuid::Uuid;

/// Short, because after a jump nothing plays until one whole segment exists.
const SEGMENT_SECONDS: usize = 2;

/// Too little to be sure of holding a frame, so it is left out of the count.
const SLIVER_SECONDS: f64 = 0.1;

/// How many segments past the one being written are still worth waiting for.
/// Beyond that, starting an encoder there is the quicker way.
const WORTH_WAITING_FOR: usize = 4;

/// Nothing has asked for this session in this long, so stop encoding it.
const IDLE_MS: i64 = 5 * 60_000;

/// Giving up is better than a request that hangs until the client times out.
const SEGMENT_TIMEOUT_MS: i64 = 60_000;
const POLL: Duration = Duration::from_millis(50);

static SEGMENT_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^seg(\d{5})\.ts$").expect("SEGMENT_NAME is a valid pattern"));

pub const FIRST_SEGMENT: &str = "seg00000.ts";

/// Where an encoder writes down each segment once it is complete.
const DONE: &str = "done";

fn segment_name(index: usize) -> String {
    format!("seg{index:05}.ts")
}

/// Which segment a name is for. The name comes off the wire, and one of any
/// other shape is nobody's.
fn segment_index(name: &str) -> Option<usize> {
    SEGMENT_NAME.captures(name)?[1].parse().ok()
}

/// The video to convert, and what is known about it.
#[derive(Debug, Clone)]
pub struct Source {
    pub ffmpeg: String,
    pub file_path: PathBuf,
    pub video_bitrate_kbps: i64,
    /// Seconds, or None when the container would not say.
    pub duration: Option<f64>,
}

impl Source {
    fn segments(&self) -> Option<usize> {
        let seconds = self.duration.filter(|held| *held > 0.0)?;
        let whole = (seconds - SLIVER_SECONDS) / SEGMENT_SECONDS as f64;
        Some((whole.ceil() as usize).max(1))
    }

    /// What makes segments `start` up to, and not including, `stop`.
    fn args(&self, start: usize, stop: Option<usize>, dir: &Path) -> Vec<String> {
        let from = start * SEGMENT_SECONDS;
        let in_dir = |name: &str| dir.join(name).to_string_lossy().into_owned();
        let mut args: Vec<String> = Vec::new();
        let mut add = |parts: &[&str]| args.extend(parts.iter().map(|part| (*part).to_string()));

        add(&["-nostdin", "-hide_banner", "-loglevel", "error"]);
        if from > 0 {
            add(&["-ss", &from.to_string()]);
        }
        add(&["-i", &self.file_path.to_string_lossy()]);
        // The capital leaves out a cover, which is a video stream too.
        add(&["-map", "0:V:0?", "-map", "0:a:0?"]);

        if let Some(duration) = self.duration {
            let until = stop
                .map(|stop| (stop * SEGMENT_SECONDS) as f64)
                .filter(|until| *until < duration)
                .unwrap_or(duration);
            add(&["-t", &format!("{:.3}", until - from as f64)]);
            // The picture often ends before the sound. Holding the last frame
            // is what makes the final segments the playlist promised exist.
            add(&["-vf", "tpad=stop=-1:stop_mode=clone"]);
        }

        let kbps = format!("{}k", self.video_bitrate_kbps);
        add(&[
            "-fps_mode",
            "cfr",
            "-c:v",
            "h264_videotoolbox",
            "-b:v",
            &kbps,
        ]);
        // A segment can only begin on a keyframe, so there is one at the start
        // of each and none in between.
        let keyframes = format!("expr:gte(t,n_forced*{SEGMENT_SECONDS})");
        add(&["-g", "9999", "-force_key_frames", &keyframes]);
        add(&["-c:a", "aac", "-b:a", "128k"]);

        add(&["-f", "segment", "-segment_format", "mpegts"]);
        // Half a frame early is still the same keyframe.
        add(&["-segment_time", &SEGMENT_SECONDS.to_string()]);
        add(&["-segment_time_delta", "0.05"]);
        // Both keep this encoder's segments where they belong in the film.
        add(&["-initial_offset", &from.to_string()]);
        add(&["-segment_start_number", &start.to_string()]);
        add(&["-segment_list", &in_dir(DONE), "-segment_list_type", "flat"]);
        add(&[&in_dir("seg%05d.ts")]);
        args
    }
}

/* -------------------------------------------------------------------------- */
/* A session                                                                  */
/* -------------------------------------------------------------------------- */

/// One encoder, and the unbroken stretch of segments it has written.
struct Run {
    start: usize,
    /// The first segment it leaves to an encoder that got there before it.
    stop: Option<usize>,
    dir: PathBuf,
    child: Child,
}

enum Encoder {
    Working,
    Finished,
    Failed,
}

impl Run {
    /// The segment it is working on, everything before which is complete.
    fn reached(&self) -> usize {
        let done = std::fs::read_to_string(self.dir.join(DONE)).unwrap_or_default();
        self.start
            + done
                .lines()
                .filter(|line| segment_index(line).is_some())
                .count()
    }

    fn encoder(&mut self) -> Encoder {
        match self.child.try_wait() {
            Ok(None) => Encoder::Working,
            Ok(Some(status)) if status.success() => Encoder::Finished,
            _ => Encoder::Failed,
        }
    }

    /// Whether it gets to this segment, however long that takes.
    fn heads_for(&self, index: usize) -> bool {
        index >= self.start && self.stop.is_none_or(|stop| index < stop)
    }

    fn end(&mut self) {
        let _ = self.child.kill();
        // Reaped here rather than left behind: a killed child that nobody
        // waits for stays in the process table.
        let _ = self.child.wait();
    }
}

#[derive(Default)]
struct Runs {
    /// Only the last one can still be working.
    list: Vec<Run>,
    started: usize,
    over: bool,
}

/// Why there is no segment to hand over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Missing {
    /// It is not part of the film, or nobody is making it any more.
    NotThere,
    /// It could not be made, and why.
    Failed(String),
}

pub struct Session {
    pub id: String,
    pub dir: PathBuf,
    pub source: Source,
    runs: Mutex<Runs>,
    last_access: AtomicI64,
}

impl Session {
    pub fn last_access(&self) -> i64 {
        self.last_access.load(Ordering::Relaxed)
    }

    fn touch(&self, now: i64) {
        self.last_access.store(now, Ordering::Relaxed);
    }

    fn runs(&self) -> MutexGuard<'_, Runs> {
        self.runs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The whole film, named before it exists. Without a length only what has
    /// been converted can be named, and the player comes back for the rest.
    pub fn playlist(&self, stream_path: &str) -> String {
        let (kind, count, complete) = match self.source.segments() {
            Some(count) => ("VOD", count, true),
            None => {
                let mut runs = self.runs();
                let first = runs.list.iter_mut().find(|run| run.start == 0);
                let complete = first.map_or((0, false), |run| {
                    // Asked first, so that a last segment is never left out of
                    // a list that says it is the end.
                    let finished = matches!(run.encoder(), Encoder::Finished);
                    (run.reached(), finished)
                });
                ("EVENT", complete.0, complete.1)
            }
        };

        let mut text = format!(
            "#EXTM3U\n#EXT-X-VERSION:6\n#EXT-X-TARGETDURATION:{SEGMENT_SECONDS}\n\
             #EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:{kind}\n\
             #EXT-X-INDEPENDENT-SEGMENTS\n"
        );
        if !complete {
            // One that is still growing reads as a live broadcast, which a
            // player joins at its latest moment unless told otherwise.
            text += "#EXT-X-START:TIME-OFFSET=0\n";
        }
        for index in 0..count {
            let left = self
                .source
                .duration
                .map(|whole| whole - (index * SEGMENT_SECONDS) as f64)
                .filter(|_| complete && index + 1 == count)
                .unwrap_or(SEGMENT_SECONDS as f64);
            text += &format!(
                "#EXTINF:{left:.3},\n{stream_path}?seg={}\n",
                segment_name(index)
            );
        }
        if complete {
            text += "#EXT-X-ENDLIST\n";
        }
        text
    }

    /// One segment, waiting for it to be made if it has to be.
    pub fn segment(&self, name: &str, now: &dyn Fn() -> i64) -> Result<Vec<u8>, Missing> {
        // Refused before the session is touched: a name that was never ours
        // must not keep alive a session nothing is really playing.
        let index = segment_index(name)
            .filter(|index| self.source.segments().is_none_or(|count| *index < count))
            .ok_or(Missing::NotThere)?;
        self.touch(now());
        let deadline = now() + SEGMENT_TIMEOUT_MS;

        let mut asked_of = None;
        loop {
            {
                let mut runs = self.runs();
                if let Some(found) = runs.read(index) {
                    return Ok(found);
                }
                if runs.over {
                    return Err(Missing::NotThere);
                }
                let mine = match asked_of {
                    Some(mine) => mine,
                    None => {
                        if !runs.soon(index) {
                            self.start(&mut runs, index).map_err(Missing::Failed)?;
                        }
                        *asked_of.insert(runs.started)
                    }
                };
                runs.expect(index, mine)?;
            }
            if now() >= deadline {
                return Err(Missing::Failed(
                    "Converting that file took too long.".to_string(),
                ));
            }
            std::thread::sleep(POLL);
        }
    }

    /// Moves the encoding to `index`: one encoder at a time, always where the
    /// player is.
    fn start(&self, runs: &mut Runs, index: usize) -> Result<(), String> {
        if let Some(mut last) = runs.list.pop() {
            last.end();
            if last.reached() > last.start {
                runs.list.push(last);
            } else {
                let _ = std::fs::remove_dir_all(&last.dir);
            }
        }

        let stop = runs
            .list
            .iter()
            .map(|run| run.start)
            .filter(|start| *start > index)
            .min();
        let dir = self.dir.join(runs.started.to_string());
        std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        let child = crate::spawn::command(&self.source.ffmpeg)
            .args(self.source.args(index, stop, &dir))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| error.to_string())?;
        runs.started += 1;
        runs.list.push(Run {
            start: index,
            stop,
            dir,
            child,
        });
        Ok(())
    }

    /// Stops the encoder and takes the session's folder with it.
    ///
    /// The folder holds only segments this session wrote, under a uuid of its
    /// own, so there is nothing of the user's to lose here.
    fn end(&self) {
        let mut runs = self.runs();
        runs.over = true;
        for run in &mut runs.list {
            run.end();
        }
        runs.list.clear();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Runs {
    fn read(&self, index: usize) -> Option<Vec<u8>> {
        self.list
            .iter()
            .filter(|run| run.start <= index && index < run.reached())
            .find_map(|run| std::fs::read(run.dir.join(segment_name(index))).ok())
    }

    /// Whether the encoder at work gets to this segment sooner than a new one.
    fn soon(&mut self, index: usize) -> bool {
        self.list.last_mut().is_some_and(|run| {
            matches!(run.encoder(), Encoder::Working)
                && run.heads_for(index)
                && index <= run.reached() + WORTH_WAITING_FOR
        })
    }

    /// Whether waiting for this segment still makes sense to somebody who was
    /// told to when encoder number `mine` was at work.
    fn expect(&mut self, index: usize, mine: usize) -> Result<(), Missing> {
        let started = self.started;
        let run = self.list.last_mut().ok_or(Missing::NotThere)?;
        if started != mine && !run.heads_for(index) {
            // The player went somewhere else, and so did the encoder. Taking
            // it back would leave the two requests fighting over it.
            return Err(Missing::NotThere);
        }
        let encoder = run.encoder();
        if matches!(encoder, Encoder::Working) || index < run.reached() {
            return Ok(());
        }
        Err(match encoder {
            Encoder::Failed => Missing::Failed("That file could not be converted.".to_string()),
            _ => Missing::NotThere,
        })
    }
}

/* -------------------------------------------------------------------------- */
/* The sessions                                                               */
/* -------------------------------------------------------------------------- */

#[derive(Default)]
pub struct Sessions {
    live: Mutex<HashMap<String, Arc<Session>>>,
}

impl Sessions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.locked().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn locked(&self) -> MutexGuard<'_, HashMap<String, Arc<Session>>> {
        // A caller that panicked mid-insert leaves the map intact; losing
        // every running encoder over it would be the worse outcome.
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn end(&self, which: impl Fn(&Session) -> bool) {
        let ending: Vec<Arc<Session>> = {
            let mut live = self.locked();
            let ids: Vec<String> = live
                .values()
                .filter(|session| which(session))
                .map(|session| session.id.clone())
                .collect();
            ids.iter().filter_map(|id| live.remove(id)).collect()
        };
        for session in ending {
            session.end();
        }
    }

    /// Stops every session, for a process that is going down.
    pub fn destroy_all(&self) {
        self.end(|_| true);
    }

    /// Stops every session nothing has asked for in a while.
    pub fn sweep(&self, now: i64) {
        self.end(|session| now - session.last_access() > IDLE_MS);
    }

    /// The session already playing this file, if there is one.
    pub fn playing(&self, file_path: &Path) -> Option<Arc<Session>> {
        self.locked()
            .values()
            .find(|session| session.source.file_path == file_path)
            .cloned()
    }

    /// One session per file, reused while it lives. It converts nothing until
    /// a segment is asked for.
    pub fn open(&self, source: Source, now: i64) -> Arc<Session> {
        let mut live = self.locked();
        if let Some(held) = live
            .values()
            .find(|session| session.source.file_path == source.file_path)
        {
            return Arc::clone(held);
        }
        let id = Uuid::new_v4().to_string();
        let session = Arc::new(Session {
            dir: std::env::temp_dir().join("pullbox-hls").join(&id),
            id: id.clone(),
            source,
            runs: Mutex::default(),
            last_access: AtomicI64::new(now),
        });
        live.insert(id, Arc::clone(&session));
        session
    }
}
