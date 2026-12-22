//! A video handed over by hand: the folder it lands in, and what ffprobe says
//! about it. Shared by the tools that take one, Compress and Convert.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::spawn::{self, Outcome};
use crate::validate::safe_filename;

/// A local tool, but an unbounded write is still an unbounded write.
pub const MAX_UPLOAD_BYTES: u64 = 4 * 1024 * 1024 * 1024;

const PROBE_TIMEOUT: Duration = Duration::from_secs(60);

/// Extensions ffmpeg can be handed without a fight.
const VIDEO_EXTENSIONS: [&str; 14] = [
    "mp4", "mov", "m4v", "mkv", "webm", "avi", "mpg", "mpeg", "ts", "m2ts", "wmv", "flv", "3gp",
    "ogv",
];

fn extension_of_type(content_type: &str) -> Option<&'static str> {
    Some(match content_type {
        "video/mp4" => "mp4",
        "video/quicktime" => "mov",
        "video/x-matroska" => "mkv",
        "video/webm" => "webm",
        "video/x-msvideo" => "avi",
        "video/mpeg" => "mpeg",
        "video/mp2t" => "ts",
        "video/x-ms-wmv" => "wmv",
        "video/x-flv" => "flv",
        "video/3gpp" => "3gp",
        "video/ogg" => "ogv",
        _ => return None,
    })
}

/// Where an upload is written, before anything is known about it.
///
/// Dropping it takes the folder away again, so a transfer that is cut short, or
/// a file that turns out not to be a video, leaves nothing behind whichever way
/// the request ended. Nobody ever saw that file listed, so this destroys
/// nothing of theirs.
pub struct Upload {
    pub id: String,
    /// The name the file arrived with, cleaned.
    pub file_name: String,
    dir: PathBuf,
    pub input_path: PathBuf,
    kept: bool,
}

impl Upload {
    /// The file has a job now, so its folder outlives the request.
    pub fn keep(mut self) {
        self.kept = true;
    }
}

impl Drop for Upload {
    fn drop(&mut self) {
        if !self.kept {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

/// Makes the folder an upload lands in, `root` being where they all go.
pub fn begin(root: &Path, file_name: &str, content_type: &str) -> std::io::Result<Upload> {
    let file_name = safe_filename(file_name, "video");
    let given = Path::new(&file_name)
        .extension()
        .map(|found| found.to_string_lossy().to_lowercase())
        .filter(|found| VIDEO_EXTENSIONS.contains(&found.as_str()));
    let extension =
        given.unwrap_or_else(|| extension_of_type(content_type).unwrap_or("mp4").to_string());

    let id = uuid::Uuid::new_v4().to_string();
    let dir = root.join(&id);
    std::fs::create_dir_all(&dir)?;
    Ok(Upload {
        input_path: dir.join(format!("input.{extension}")),
        id,
        dir,
        file_name,
        kept: false,
    })
}

/// Metadata only. ffprobe never writes.
pub fn probe(ffprobe: &str, file_path: &Path) -> Result<Value, String> {
    let args: Vec<String> = [
        "-v",
        "error",
        "-print_format",
        "json",
        "-show_format",
        "-show_streams",
        // So a file whose name starts with a dash is a file and not an option.
        "--",
    ]
    .iter()
    .map(ToString::to_string)
    .chain(std::iter::once(file_path.to_string_lossy().into_owned()))
    .collect();

    let raw = match spawn::run(ffprobe, &args, PROBE_TIMEOUT) {
        Outcome::Done {
            ok: true, stdout, ..
        } => stdout,
        Outcome::Done { stderr, .. } => {
            return Err(spawn::last_line(&stderr).unwrap_or_else(|| format!("{ffprobe} failed.")));
        }
        Outcome::Missing => {
            return Err(format!("{ffprobe} is not installed or not on PATH."));
        }
        Outcome::Failed(error) => return Err(error.to_string()),
        Outcome::TimedOut => return Err("Reading that file timed out.".to_string()),
    };
    serde_json::from_str(&raw).map_err(|_| "Could not read that file.".to_string())
}
