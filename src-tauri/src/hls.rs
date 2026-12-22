//! HLS, not a piped fragmented mp4.
//!
//! The desktop build runs in WebKit, and WebKit will not play a media response
//! that answers `Range` with 200: it asks for a range on every media request
//! and gives up when the server cannot serve one. A live encode has no length
//! to range over, so the piped-mp4 shape could never satisfy it — Chromium
//! played it only because Chromium is lenient about this.
//!
//! HLS sidesteps the problem instead of fighting it. Each segment is a small,
//! complete file on disk that ranges fine, the playlist grows as segments are
//! written, and WebKit plays HLS natively with no media-source shim. Playback
//! starts about two seconds in rather than after the whole file is converted.
//!
//! The sessions belong to whoever holds this struct, where the TypeScript
//! keeps them on `globalThis`. That is not a shape worth copying: it is there
//! because a dev-server reload re-evaluates the module and a second registry
//! would orphan every encoder the first one started, and nothing re-evaluates
//! a Rust module.
//!
//! The clock arrives as an argument for the same reason it does elsewhere
//! here: every scenario runs in a thread of one process, so there is no clock
//! to move that would not be moved for everybody.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use regex::Regex;
use uuid::Uuid;

/// Segment length, which is also the playlist's TARGETDURATION and therefore
/// the client's reload interval. A growing playlist is re-read on that cadence
/// and the player holds several segments before it starts, so startup is paced
/// by this number far more than by how fast ffmpeg runs: the encoder reaches a
/// playable playlist in about a second either way. Four seconds made that wait
/// several times longer than the work behind it.
const SEGMENT_SECONDS: u32 = 2;

/// Nothing has asked for this session in this long, so stop encoding it.
const IDLE_MS: i64 = 5 * 60_000;

/// Giving up is better than a request that hangs until the client times out.
const FIRST_SEGMENT_TIMEOUT_MS: i64 = 60_000;
const POLL: Duration = Duration::from_millis(150);

/// Exactly what `-hls_segment_filename` below produces, and nothing else.
static SEGMENT_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^seg\d{5}\.ts$").expect("SEGMENT_NAME is a valid pattern"));

/// A playlist that is still growing reads as a live broadcast, which a player
/// joins at its latest moment. This is a film, so it says where to begin.
const FROM_THE_START: &str = "#EXT-X-START:TIME-OFFSET=0";

pub const PLAYLIST_NAME: &str = "index.m3u8";

pub fn is_segment_name(name: &str) -> bool {
    SEGMENT_NAME.is_match(name)
}

fn joined(dir: &Path, name: &str) -> String {
    dir.join(name).to_string_lossy().into_owned()
}

pub fn hls_args(file_path: &Path, video_bitrate_kbps: i64, dir: &Path) -> Vec<String> {
    [
        "-nostdin",
        "-hide_banner",
        "-loglevel",
        "error",
        "-i",
        &file_path.to_string_lossy(),
        "-c:v",
        "h264_videotoolbox",
        "-b:v",
        &format!("{video_bitrate_kbps}k"),
        "-c:a",
        "aac",
        "-b:a",
        "128k",
        "-f",
        "hls",
        "-hls_time",
        &SEGMENT_SECONDS.to_string(),
        // `event`, not `vod`: the playlist is readable while it is still
        // growing, and segments are never dropped, so the player can seek back
        // over everything written so far.
        "-hls_playlist_type",
        "event",
        "-hls_list_size",
        "0",
        "-hls_flags",
        "independent_segments",
        "-hls_segment_filename",
        &joined(dir, "seg%05d.ts"),
        &joined(dir, PLAYLIST_NAME),
    ]
    .iter()
    .map(|part| (*part).to_string())
    .collect()
}

/* -------------------------------------------------------------------------- */
/* A session                                                                  */
/* -------------------------------------------------------------------------- */

pub struct Session {
    pub id: String,
    pub dir: PathBuf,
    pub file_path: PathBuf,
    child: Mutex<Child>,
    last_access: AtomicI64,
}

impl Session {
    /// Whether the encoder is gone and left badly.
    ///
    /// Asked of the process rather than remembered from a callback, which is
    /// the same answer by a shorter route: a clean exit means the whole file is
    /// segmented and the session stays usable, so only a bad one counts.
    pub fn failed(&self) -> bool {
        let Ok(mut child) = self.child.lock() else {
            return true;
        };
        matches!(child.try_wait(), Ok(Some(status)) if !status.success())
    }

    /// Whether the encoder has stopped, however it went.
    ///
    /// Not the same question as `failed`: a clean exit means the whole file is
    /// segmented, and that session is the most playable one there is.
    pub fn finished(&self) -> bool {
        let Ok(mut child) = self.child.lock() else {
            return true;
        };
        matches!(child.try_wait(), Ok(Some(_)))
    }

    pub fn last_access(&self) -> i64 {
        self.last_access.load(Ordering::Relaxed)
    }

    fn touch(&self, now: i64) {
        self.last_access.store(now, Ordering::Relaxed);
    }

    /// The playlist only names a segment once that segment is complete on disk.
    fn names_a_segment(&self) -> bool {
        std::fs::read_to_string(self.dir.join(PLAYLIST_NAME)).is_ok_and(|text| text.contains(".ts"))
    }

    /// Segment lines are bare filenames on disk, which would resolve against
    /// the route's own directory and miss. They are rewritten to the query form
    /// the stream route answers.
    pub fn read_playlist(&self, stream_path: &str, now: i64) -> Option<String> {
        self.touch(now);
        let text = std::fs::read_to_string(self.dir.join(PLAYLIST_NAME)).ok()?;
        Some(
            text.split('\n')
                .map(|line| {
                    let name = line.trim();
                    if is_segment_name(name) {
                        format!("{stream_path}?seg={}", encoded(name))
                    } else if name == "#EXTM3U" {
                        format!("{line}\n{FROM_THE_START}")
                    } else {
                        line.to_string()
                    }
                })
                .collect::<Vec<_>>()
                .join("\n"),
        )
    }

    pub fn read_segment(&self, name: &str, now: i64) -> Option<Vec<u8>> {
        // The name comes off the wire. Only the shape this module writes is
        // read back, so no traversal can reach past the session directory. The
        // refusal comes before the session is touched: a name that was never
        // ours must not keep alive a session nothing is really playing.
        if !is_segment_name(name) {
            return None;
        }

        self.touch(now);
        // Exactly the file's bytes, with nothing to slice out of a pool: a read
        // here answers with a vector of its own.
        std::fs::read(self.dir.join(name)).ok()
    }
}

/// Percent-encoding, for the handful of characters a URL path would read as
/// something else. A segment name cannot contain any of them — five digits
/// between `seg` and `.ts` leaves no room — so this is a guard against the
/// pattern above ever being loosened, not against anything ffmpeg writes.
fn encoded(name: &str) -> String {
    name.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => (byte as char).to_string(),
            other => format!("%{other:02X}"),
        })
        .collect()
}

/* -------------------------------------------------------------------------- */
/* The sessions                                                               */
/* -------------------------------------------------------------------------- */

#[derive(Default)]
pub struct Sessions {
    live: Mutex<HashMap<String, std::sync::Arc<Session>>>,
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

    fn locked(&self) -> std::sync::MutexGuard<'_, HashMap<String, std::sync::Arc<Session>>> {
        self.live.lock().unwrap_or_else(|poisoned| {
            // A caller that panicked mid-insert leaves the map intact; losing
            // every running encoder over it would be the worse outcome.
            poisoned.into_inner()
        })
    }

    /// Stops the encoder and takes the session's folder with it.
    ///
    /// The folder holds only segments this session wrote, under a uuid of its
    /// own, so there is nothing of the user's to lose here.
    pub fn destroy(&self, id: &str) {
        let session = self.locked().remove(id);
        let Some(session) = session else { return };
        if let Ok(mut child) = session.child.lock() {
            let _ = child.kill();
            // Reaped here rather than left behind: a killed child that nobody
            // waits for stays in the process table.
            let _ = child.wait();
        }
        let _ = std::fs::remove_dir_all(&session.dir);
    }

    /// Stops every session, for a process that is going down.
    ///
    /// The TypeScript hangs this off `exit`, `SIGINT` and `SIGTERM`. Which
    /// signals reach it is the host's business and no test can watch a process
    /// it has to end; what every host needs is somewhere to send that news,
    /// and this is it.
    pub fn destroy_all(&self) {
        let ids: Vec<String> = self.locked().keys().cloned().collect();
        for id in ids {
            self.destroy(&id);
        }
    }

    /// Stops every session nothing has asked for in a while.
    pub fn sweep(&self, now: i64) {
        let idle: Vec<String> = self
            .locked()
            .values()
            .filter(|session| now - session.last_access() > IDLE_MS)
            .map(|session| session.id.clone())
            .collect();
        for id in idle {
            self.destroy(&id);
        }
    }

    /// One session per file, reused while it lives. The player re-fetches the
    /// playlist as it grows, and without reuse each of those polls would start
    /// another encoder over the same video.
    pub fn ensure(
        &self,
        ffmpeg: &str,
        file_path: &Path,
        video_bitrate_kbps: i64,
        now: &dyn Fn() -> i64,
    ) -> Result<std::sync::Arc<Session>, String> {
        let found = self
            .locked()
            .values()
            .find(|session| session.file_path == file_path && !session.failed())
            .cloned();
        if let Some(session) = found {
            // Being asked for is itself a use: a player still fetching the
            // playlist is still watching.
            session.touch(now());
            return Ok(session);
        }

        let id = Uuid::new_v4().to_string();
        let dir = std::env::temp_dir().join("pullbox-hls").join(&id);
        std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;

        let child = crate::spawn::command(ffmpeg)
            .args(hls_args(file_path, video_bitrate_kbps, &dir))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| error.to_string())?;

        let session = std::sync::Arc::new(Session {
            id: id.clone(),
            dir,
            file_path: file_path.to_path_buf(),
            child: Mutex::new(child),
            last_access: AtomicI64::new(now()),
        });
        self.locked().insert(id.clone(), session.clone());

        match self.wait_for_first_segment(&session, now) {
            Ok(()) => Ok(session),
            Err(why) => {
                self.destroy(&id);
                Err(why)
            }
        }
    }

    fn wait_for_first_segment(
        &self,
        session: &Session,
        now: &dyn Fn() -> i64,
    ) -> Result<(), String> {
        let deadline = now() + FIRST_SEGMENT_TIMEOUT_MS;

        while now() < deadline {
            if session.names_a_segment() {
                return Ok(());
            }
            if session.failed() {
                return Err("That file could not be converted.".to_string());
            }
            std::thread::sleep(POLL);
        }

        Err("Converting that file took too long.".to_string())
    }
}
