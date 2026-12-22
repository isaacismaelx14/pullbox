//! The converter: a file handed over by hand and moved into another container.
//!
//! Unlike Compress there is no index on disk. A finished file lives in a folder
//! of its own under a real name, so nothing has to be remembered to find it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use regex::Regex;
use serde::Serialize;

use crate::convert_formats::{
    Offer, Source, Target, convert_args, offers, plan_conversion, source_from_probe,
};
use crate::spawn::{self, Ended, Leash};
use crate::torrent_files::reveal_on_disk;
use crate::upload::{self, Upload};
use crate::validate::safe_filename;

const STALE_WORK: Duration = Duration::from_secs(24 * 60 * 60);

/// A film re-encoded in software can take most of a day, and there is a button
/// to stop it, so nothing here decides that it has taken too long.
const NO_DEADLINE: Duration = Duration::MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ConvertStatus {
    /// Loaded and waiting: nobody has started it, or somebody cancelled it.
    Ready,
    Converting,
    Done,
    Error,
}

#[derive(Debug, Clone)]
pub struct ConvertJob {
    pub id: String,
    /// The name the file arrived with, cleaned.
    pub file_name: String,
    pub status: ConvertStatus,
    pub percent: Option<f64>,
    pub error: Option<String>,
    pub source: Source,
    pub target: Option<Target>,
    pub portable: bool,
    pub input_path: PathBuf,
    pub output_path: Option<PathBuf>,
    pub output_size: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceView {
    pub container: Option<Target>,
    pub width: i64,
    pub height: i64,
    pub duration: f64,
    pub size_bytes: i64,
}

/// What reaches a client: no paths, and every plan already made.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConvertJobView {
    pub id: String,
    pub file_name: String,
    pub status: ConvertStatus,
    pub percent: Option<f64>,
    pub error: Option<String>,
    pub source: SourceView,
    pub offers: Vec<Offer>,
    pub target: Option<Target>,
    pub portable: bool,
    pub output_name: Option<String>,
    pub output_size: Option<i64>,
}

pub fn to_convert_view(job: &ConvertJob) -> ConvertJobView {
    ConvertJobView {
        id: job.id.clone(),
        file_name: job.file_name.clone(),
        status: job.status,
        percent: job.percent,
        error: job.error.clone(),
        source: SourceView {
            container: job.source.container,
            width: job.source.picture.width,
            height: job.source.picture.height,
            duration: job.source.duration,
            size_bytes: job.source.size_bytes,
        },
        offers: offers(&job.source),
        target: job.target,
        portable: job.portable,
        output_name: job
            .output_path
            .as_deref()
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().into_owned()),
        output_size: job.output_size,
    }
}

/* -------------------------------------------------------------------------- */
/* The registry                                                               */
/* -------------------------------------------------------------------------- */

struct Held {
    job: ConvertJob,
    /// Goes up whenever a conversion starts or is called off, so a worker that
    /// was overtaken can tell that the job is no longer its own. The status
    /// cannot say it: the same file may already be waiting again in another
    /// format.
    run: u64,
    /// Started, and not picked up by a worker yet.
    waiting: bool,
    leash: Option<Leash>,
}

impl Held {
    /// Takes the job away from whoever is working on it.
    fn call_off(&mut self) -> Option<Leash> {
        self.run += 1;
        self.waiting = false;
        self.leash.take()
    }
}

#[derive(Default)]
pub struct Jobs(Mutex<HashMap<String, Held>>);

/// Why a conversion did not start.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    Unknown,
    Busy,
    Redundant,
}

impl Jobs {
    pub fn new() -> Self {
        Self::default()
    }

    fn locked(&self) -> MutexGuard<'_, HashMap<String, Held>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn get(&self, id: &str) -> Option<ConvertJob> {
        self.locked().get(id).map(|held| held.job.clone())
    }

    /// Puts a file in line. The caller then queues its id for [`convert`].
    pub fn start(
        &self,
        id: &str,
        target: Target,
        portable: bool,
    ) -> Result<ConvertJobView, Refused> {
        let mut jobs = self.locked();
        let held = jobs.get_mut(id).ok_or(Refused::Unknown)?;
        if held.job.status == ConvertStatus::Converting {
            return Err(Refused::Busy);
        }
        if plan_conversion(&held.job.source, target, portable).redundant {
            return Err(Refused::Redundant);
        }
        held.run += 1;
        held.waiting = true;
        let job = &mut held.job;
        job.target = Some(target);
        job.portable = portable;
        job.status = ConvertStatus::Converting;
        job.percent = Some(0.0);
        job.error = None;
        job.output_path = None;
        job.output_size = None;
        Ok(to_convert_view(job))
    }

    /// Stops the work and leaves the file loaded, ready for another choice.
    ///
    /// Losing the race against the finish line is not an error: the answer
    /// carries the finished job, which is what the caller should now show.
    pub fn cancel(&self, id: &str) -> Option<ConvertJobView> {
        let (view, leash) = {
            let mut jobs = self.locked();
            let held = jobs.get_mut(id)?;
            let mut leash = None;
            if held.job.status == ConvertStatus::Converting {
                leash = held.call_off();
                held.job.status = ConvertStatus::Ready;
                held.job.percent = None;
            }
            (to_convert_view(&held.job), leash)
        };
        if let Some(leash) = leash {
            leash.kill();
        }
        Some(view)
    }

    /// Lets go of a file: stops anything running on it and removes the uploaded
    /// copy. What was already converted stays where it is, because it is the
    /// user's by then.
    pub fn close(&self, root: &Path, id: &str) -> bool {
        let Some(mut held) = self.locked().remove(id) else {
            return false;
        };
        if let Some(leash) = held.call_off() {
            leash.kill();
        }
        let _ = std::fs::remove_dir_all(work_root(root).join(id));
        true
    }

    /// Lets go of every file, for an app that is quitting: nothing on disk
    /// remembers them, and each is a full copy of somebody's video.
    pub fn close_all(&self, root: &Path) {
        let ids: Vec<String> = self.locked().keys().cloned().collect();
        for id in ids {
            self.close(root, &id);
        }
    }

    /// Hands a waiting job to a worker, once however often it was queued.
    fn claim(&self, id: &str) -> Option<(ConvertJob, u64)> {
        let mut jobs = self.locked();
        let held = jobs.get_mut(id).filter(|held| held.waiting)?;
        held.waiting = false;
        Some((held.job.clone(), held.run))
    }

    /// Changes a job on behalf of one run of it. None once that run has been
    /// overtaken, and then nothing is changed.
    fn during<T>(&self, id: &str, run: u64, change: impl FnOnce(&mut Held) -> T) -> Option<T> {
        let mut jobs = self.locked();
        jobs.get_mut(id).filter(|held| held.run == run).map(change)
    }
}

/* -------------------------------------------------------------------------- */
/* Taking a file in                                                           */
/* -------------------------------------------------------------------------- */

/// Uploads and half-written results. Kept apart from the finished files so the
/// folder the user opens only ever holds things that are done, and on the same
/// volume so that finishing is a rename.
pub fn work_root(root: &Path) -> PathBuf {
    root.join(".work")
}

/// Clears uploads an earlier run left behind. Only what is a day old goes, so a
/// second window sharing the folder never loses the file it is working on.
pub fn sweep(root: &Path, now: SystemTime) {
    let Ok(entries) = std::fs::read_dir(work_root(root)) else {
        return;
    };
    for entry in entries.flatten() {
        let stale = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|changed| now.duration_since(changed).ok())
            .is_some_and(|age| age >= STALE_WORK);
        if stale {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Reads what landed and takes it into the registry, ready to be converted.
pub fn finish_upload(
    jobs: &Jobs,
    ffprobe: &str,
    upload: Upload,
    bytes: i64,
) -> Result<ConvertJobView, String> {
    let extension = Path::new(&upload.file_name)
        .extension()
        .map(|found| found.to_string_lossy().into_owned())
        .unwrap_or_default();
    let source = upload::probe(ffprobe, &upload.input_path)
        .and_then(|data| source_from_probe(&data, &extension, bytes))
        .map_err(|why| {
            // ffprobe opens its complaints with the path, which here is a
            // scratch copy the user has never heard of.
            if why.contains(upload.input_path.to_string_lossy().as_ref()) {
                "That file could not be read. It may be damaged, or not a video.".to_string()
            } else {
                why
            }
        })?;

    let job = ConvertJob {
        id: upload.id.clone(),
        file_name: upload.file_name.clone(),
        status: ConvertStatus::Ready,
        percent: None,
        error: None,
        source,
        target: None,
        portable: false,
        input_path: upload.input_path.clone(),
        output_path: None,
        output_size: None,
    };
    let view = to_convert_view(&job);
    jobs.locked().insert(
        job.id.clone(),
        Held {
            job,
            run: 0,
            waiting: false,
            leash: None,
        },
    );
    upload.keep();
    Ok(view)
}

/* -------------------------------------------------------------------------- */
/* Converting                                                                 */
/* -------------------------------------------------------------------------- */

/// out_time_us is the position reached in the output, in microseconds.
///
/// Whole percents only, so a long encode does not push thousands of
/// indistinguishable events down the stream.
fn progress_of(line: &str, duration: f64, held: Option<f64>) -> Option<f64> {
    let micros: u64 = line.trim().strip_prefix("out_time_us=")?.parse().ok()?;
    if duration <= 0.0 {
        return None;
    }
    let next = (micros as f64 / (duration * 1_000_000.0) * 100.0).min(99.0);
    held.is_none_or(|held| next.floor() > held.floor())
        .then_some(next)
}

/// ffmpeg's last line for a missing encoder is only "Encoder not found".
fn explain(stderr: &str) -> String {
    static MISSING: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"Unknown encoder '([^']+)'").expect("MISSING is a valid pattern")
    });
    match MISSING.captures(stderr) {
        Some(found) => format!(
            "This copy of ffmpeg was built without {}, which this conversion needs.",
            &found[1]
        ),
        None => spawn::last_line(stderr).unwrap_or_else(|| "The conversion failed.".to_string()),
    }
}

/// A name nothing in the folder has yet. Never overwrites an earlier result.
fn free_path(root: &Path, file_name: &str, target: Target) -> PathBuf {
    let stem = Path::new(file_name)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let base = safe_filename(&stem, "video");
    let extension = target.extension();
    let mut copy = 1;
    loop {
        let suffix = if copy == 1 {
            String::new()
        } else {
            format!(" ({copy})")
        };
        let candidate = root.join(format!("{base}{suffix}.{extension}"));
        if !candidate.exists() {
            return candidate;
        }
        copy += 1;
    }
}

/// Runs one waiting conversion to its end, reporting every change as it goes.
pub fn convert(
    jobs: &Jobs,
    root: &Path,
    ffmpeg: &str,
    id: &str,
    on_change: &dyn Fn(&ConvertJobView),
) {
    // Cancelled or closed while it waited its turn, which is allowed.
    let Some((job, run)) = jobs.claim(id) else {
        return;
    };
    let Some(target) = job.target else { return };
    let report = |change: &mut dyn FnMut(&mut ConvertJob)| {
        let view = jobs.during(id, run, |held| {
            change(&mut held.job);
            to_convert_view(&held.job)
        });
        if let Some(view) = view {
            on_change(&view);
        }
    };

    // Written out of sight and moved into place at the end, so the folder never
    // shows a file that looks finished and is not.
    let partial = work_root(root)
        .join(id)
        .join(format!("output.{}", target.extension()));
    let args = convert_args(&job.input_path, &partial, &job.source, target, job.portable);

    let mut percent = Some(0.0);
    let ended = spawn::stream_leashed(
        ffmpeg,
        &args,
        NO_DEADLINE,
        &mut |leash| {
            let mut leash = Some(leash);
            jobs.during(id, run, |held| held.leash = leash.take());
            // Called off in the moment between the claim and the spawn.
            if let Some(leash) = leash {
                leash.kill();
            }
        },
        &mut |line| {
            if let Some(next) = progress_of(line, job.source.duration, percent) {
                percent = Some(next);
                report(&mut |job| job.percent = percent);
            }
        },
    );

    let finished = match ended {
        Ended::Exited { ok: true, .. } => jobs
            .during(id, run, |held| {
                // Moved while the job is held, so it cannot be cancelled with
                // its file already in the folder.
                let size = std::fs::metadata(&partial)?.len() as i64;
                let output = free_path(root, &held.job.file_name, target);
                std::fs::rename(&partial, &output)?;
                held.leash = None;
                held.job.output_path = Some(output);
                held.job.output_size = Some(size);
                held.job.percent = Some(100.0);
                held.job.status = ConvertStatus::Done;
                Ok(to_convert_view(&held.job))
            })
            .map(|moved: std::io::Result<ConvertJobView>| moved.map_err(|error| error.to_string())),
        Ended::Exited { stderr, .. } => Some(Err(explain(&stderr))),
        Ended::Missing => Some(Err("ffmpeg is not installed or not on PATH.".to_string())),
        Ended::Failed(error) => Some(Err(error.to_string())),
        Ended::Stopped => None,
    };
    match finished {
        Some(Ok(view)) => return on_change(&view),
        Some(Err(why)) => report(&mut |job| {
            job.status = ConvertStatus::Error;
            job.error = Some(why.clone());
            job.percent = None;
        }),
        None => {}
    }
    let _ = std::fs::remove_file(&partial);
}

/// Opens the folder the result sits in, with the result selected.
pub fn reveal_job(jobs: &Jobs, platform: &str, id: &str) -> bool {
    jobs.get(id)
        .and_then(|job| job.output_path)
        .and_then(|path| std::path::absolute(path).ok())
        .is_some_and(|path| reveal_on_disk(platform, &path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_moves_in_whole_percents_and_stops_short_of_the_end() {
        assert_eq!(
            progress_of("out_time_us=1000000", 10.0, Some(0.0)),
            Some(10.0)
        );
        assert_eq!(progress_of("out_time_us=1050000", 10.0, Some(10.0)), None);
        assert_eq!(progress_of("out_time_us=900000", 10.0, Some(10.0)), None);
        assert_eq!(
            progress_of("out_time_us=99000000", 10.0, Some(50.0)),
            Some(99.0)
        );
        assert_eq!(progress_of("out_time_us=N/A", 10.0, None), None);
        assert_eq!(progress_of("out_time_us=1000000", 0.0, None), None);
    }

    #[test]
    fn a_missing_encoder_is_named() {
        let said =
            "[vost#0:0] Unknown encoder 'libx265'\nError opening output files: Encoder not found\n";
        assert_eq!(
            explain(said),
            "This copy of ffmpeg was built without libx265, which this conversion needs."
        );
        assert_eq!(explain("first\nthe reason\n\n"), "the reason");
        assert_eq!(explain(""), "The conversion failed.");
    }

    #[test]
    fn only_day_old_leftovers_are_swept() {
        let root = std::env::temp_dir().join(format!("pullbox-sweep-{}", uuid::Uuid::new_v4()));
        let left = work_root(&root).join("left");
        std::fs::create_dir_all(&left).unwrap();
        std::fs::write(root.join("done.mp4"), b"mine").unwrap();

        let now = SystemTime::now();
        sweep(&root, now + STALE_WORK / 2);
        assert!(left.exists());
        sweep(&root, now + STALE_WORK * 2);
        assert!(!left.exists());
        assert!(root.join("done.mp4").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
