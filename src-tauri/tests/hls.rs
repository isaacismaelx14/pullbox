//! Playing a file that has to be converted, with a stand-in for ffmpeg that
//! writes segments up to where a test lets it.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

use pullbox_lib::hls::Sessions;
use pullbox_lib::playback::{self, Answer, Asked, Body};

/// Writes segments from the number it was given, each holding who made it, for
/// as long as the test's `upto` is past them. A length ends it, as in ffmpeg.
const FFMPEG: &str = r#"#!/bin/sh
number=0; length=1000000
while [ $# -gt 1 ]; do
  case $1 in
    -segment_start_number) number=$2 ;;
    -segment_list) list=$2 ;;
    -t) length=${2%.*} ;;
  esac
  shift
done
echo "$$ $number $length" >> "$HERE/runs"
[ -e "$HERE/broken" ] && exit 1
from=$number
while [ $((number - from)) -lt $(((length + 1) / 2)) ]; do
  until [ "$number" -lt "$(cat "$HERE/upto")" ]; do
    [ -e "$HERE/broken" ] && exit 1
    sleep 0.02
  done
  name=$(printf 'seg%05d.ts' "$number")
  printf 'segment %s of the run from %s' "$number" "$from" > "$(dirname "$list")/$name"
  echo "$name" >> "$list"
  number=$((number + 1))
done
"#;

struct Film {
    root: PathBuf,
    sessions: Sessions,
    /// How far a test has moved the clock, which otherwise runs by itself: a
    /// request that is never answered has to fail a test, not hang it.
    moved: AtomicI64,
    began: Instant,
}

impl Drop for Film {
    fn drop(&mut self) {
        self.sessions.destroy_all();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn tool(path: &Path, body: &str) {
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl Film {
    /// `duration` as ffprobe would say it.
    fn new(duration: &str) -> Self {
        let root = std::env::temp_dir().join(format!("pullbox-play-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("film.mkv"), "a film").unwrap();
        let here = root.display().to_string();
        tool(&root.join("ffmpeg"), &FFMPEG.replace("$HERE", &here));
        tool(
            &root.join("ffprobe"),
            &format!(
                "#!/bin/sh\necho asked >> '{here}/probes'\nprintf '%s' '{{\"streams\":[\
                 {{\"codec_type\":\"video\",\"codec_name\":\"vp9\",\"height\":1080}}],\
                 \"format\":{{\"duration\":\"{duration}\"}}}}'\n"
            ),
        );
        let film = Self {
            root,
            sessions: Sessions::new(),
            moved: AtomicI64::new(0),
            began: Instant::now(),
        };
        film.upto(3);
        film
    }

    fn upto(&self, segment: usize) {
        let next = self.root.join("upto.next");
        std::fs::write(&next, segment.to_string()).unwrap();
        std::fs::rename(next, self.root.join("upto")).unwrap();
    }

    fn ask(&self, segment: Option<&str>) -> Answer {
        let tool = |name: &str| self.root.join(name).to_string_lossy().into_owned();
        playback::answer(
            &self.sessions,
            &tool("ffprobe"),
            &tool("ffmpeg"),
            &self.root.join("film.mkv"),
            &Asked {
                range: None,
                segment,
                stream_path: "/stream",
            },
            &|| self.now(),
        )
    }

    fn now(&self) -> i64 {
        self.moved.load(Ordering::Relaxed) + self.began.elapsed().as_millis() as i64
    }

    fn playlist(&self) -> String {
        let answer = self.ask(None);
        assert_eq!(answer.status, 200);
        text(answer)
    }

    fn segment(&self, index: usize) -> (u16, String) {
        let answer = self.ask(Some(&format!("seg{index:05}.ts")));
        (answer.status, text(answer))
    }

    /// The process, first segment and length of every encoder so far.
    fn runs(&self) -> Vec<(String, usize, usize)> {
        std::fs::read_to_string(self.root.join("runs"))
            .unwrap_or_default()
            .lines()
            .map(|line| {
                let parts: Vec<&str> = line.split(' ').collect();
                (
                    parts[0].to_string(),
                    parts[1].parse().unwrap(),
                    parts[2].parse().unwrap(),
                )
            })
            .collect()
    }

    fn starts(&self) -> Vec<usize> {
        self.runs().iter().map(|run| run.1).collect()
    }
}

fn text(answer: Answer) -> String {
    match answer.body {
        Body::Text(text) => text,
        Body::Bytes(bytes) => String::from_utf8(bytes).unwrap(),
        other => panic!("not an answer to this: {other:?}"),
    }
}

fn made(index: usize, from: usize) -> (u16, String) {
    (200, format!("segment {index} of the run from {from}"))
}

fn alive(pid: &str) -> bool {
    std::process::Command::new("kill")
        .args(["-0", pid])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

fn until(what: &str, ready: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn the_whole_film_is_named_before_it_is_converted() {
    let film = Film::new("5.5");
    film.upto(1);
    assert_eq!(
        film.playlist(),
        "#EXTM3U\n#EXT-X-VERSION:6\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:0\n\
         #EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-INDEPENDENT-SEGMENTS\n\
         #EXTINF:2.000,\n/stream?seg=seg00000.ts\n\
         #EXTINF:2.000,\n/stream?seg=seg00001.ts\n\
         #EXTINF:1.500,\n/stream?seg=seg00002.ts\n#EXT-X-ENDLIST\n"
    );
}

#[test]
fn a_leftover_too_short_for_a_frame_is_not_promised() {
    let film = Film::new("4.04");
    let playlist = film.playlist();
    assert_eq!(playlist.matches("seg=").count(), 2);
    assert!(playlist.contains("#EXTINF:2.040,\n/stream?seg=seg00001.ts"));
}

#[test]
fn a_jump_far_ahead_starts_there_and_leaves_one_encoder() {
    let film = Film::new("1000");
    film.playlist();
    let first = film.runs()[0].0.clone();
    std::thread::scope(|scope| {
        let jump = scope.spawn(|| film.segment(400));
        until("a second encoder", || film.runs().len() == 2);
        film.upto(402);
        assert_eq!(jump.join().unwrap(), made(400, 400));
    });
    assert_eq!(film.starts(), [0, 400]);
    assert!(!alive(&first));
    // Going back to the beginning needs nobody.
    assert_eq!(film.segment(0), made(0, 0));
    assert_eq!(film.starts(), [0, 400]);
}

#[test]
fn the_next_few_segments_are_waited_for() {
    let film = Film::new("1000");
    film.playlist();
    until("three segments", || film.segment(2).0 == 200);
    std::thread::scope(|scope| {
        let next = scope.spawn(|| film.segment(6));
        std::thread::sleep(Duration::from_millis(150));
        film.upto(7);
        assert_eq!(next.join().unwrap(), made(6, 0));
    });
    assert_eq!(film.starts(), [0]);
}

#[test]
fn an_encoder_stops_where_another_has_been() {
    let film = Film::new("1000");
    film.upto(1000);
    assert_eq!(film.segment(300), made(300, 300));
    assert_eq!(film.segment(297), made(297, 297));
    // Three segments of two seconds, up to the ones already there.
    assert_eq!(film.runs()[1].2, 6);
    assert_eq!(film.segment(299), made(299, 297));
    assert_eq!(film.segment(300), made(300, 300));
    assert_eq!(film.starts(), [300, 297]);
}

#[test]
fn a_request_left_behind_does_not_take_the_encoder_back() {
    let film = Film::new("1000");
    film.playlist();
    std::thread::scope(|scope| {
        let left = scope.spawn(|| film.segment(100));
        until("the first jump", || film.runs().len() == 2);
        let wanted = scope.spawn(|| film.segment(400));
        assert_eq!(left.join().unwrap().0, 404);
        film.upto(401);
        assert_eq!(wanted.join().unwrap(), made(400, 400));
    });
    assert_eq!(film.starts(), [0, 100, 400]);
}

#[test]
fn only_what_is_in_the_film_is_answered() {
    let film = Film::new("5.5");
    for name in ["", "seg00003.ts", "seg0000.ts", "../../etc/passwd", "done"] {
        let answer = film.ask(Some(name));
        assert_eq!(answer.status, 404, "{name}");
        assert_eq!(text(answer), "No such segment.");
    }
    assert!(film.runs().is_empty());
}

#[test]
fn a_file_that_cannot_be_converted_is_refused_at_the_start() {
    let film = Film::new("1000");
    std::fs::write(film.root.join("broken"), "").unwrap();
    let answer = film.ask(None);
    assert_eq!(answer.status, 500);
    assert_eq!(text(answer), "That file could not be converted.");

    // And is not held against it once it can be.
    std::fs::remove_file(film.root.join("broken")).unwrap();
    assert!(film.playlist().contains("VOD"));
}

#[test]
fn an_encoder_that_never_gets_anywhere_is_given_up_on() {
    let film = Film::new("1000");
    film.upto(0);
    std::thread::scope(|scope| {
        let asked = scope.spawn(|| film.ask(None));
        until("an encoder", || film.runs().len() == 1);
        film.moved.store(61_000, Ordering::Relaxed);
        let answer = asked.join().unwrap();
        assert_eq!(answer.status, 500);
        assert_eq!(text(answer), "Converting that file took too long.");
    });
}

#[test]
fn a_length_nobody_knows_grows_as_it_is_converted() {
    let film = Film::new("N/A");
    film.upto(1);
    let playlist = film.playlist();
    assert!(playlist.contains("#EXT-X-PLAYLIST-TYPE:EVENT"));
    assert!(playlist.contains("#EXT-X-START:TIME-OFFSET=0"));
    assert!(!playlist.contains("ENDLIST"));
    assert_eq!(playlist.matches("seg=").count(), 1);
    film.upto(4);
    until("more of it", || {
        film.playlist().matches("seg=").count() == 4
    });
    assert_eq!(film.starts(), [0]);
}

#[test]
fn a_session_ends_when_nobody_is_watching_and_picks_up_where_it_was() {
    let film = Film::new("1000");
    film.upto(1000);
    film.segment(200);
    film.upto(0);
    let encoder = film.runs()[0].0.clone();
    let minutes = |count: i64| count * 60_000;

    film.sessions.sweep(minutes(4));
    assert_eq!(film.sessions.len(), 1);
    film.sessions.sweep(minutes(6));
    assert_eq!(film.sessions.len(), 0);
    assert!(!alive(&encoder));

    // The player is still open, paused, and asks for the one it needs next.
    film.upto(1000);
    assert_eq!(film.segment(230), made(230, 230));
}

#[test]
fn a_file_is_probed_once_however_many_segments_it_has() {
    let film = Film::new("1000");
    film.playlist();
    for index in 0..3 {
        film.segment(index);
    }
    let probes = std::fs::read_to_string(film.root.join("probes")).unwrap();
    assert_eq!(probes.lines().count(), 1);
}
