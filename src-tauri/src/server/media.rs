//! Handing files over: to be kept, or to be played.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use futures_util::stream;
use serde_json::json;
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use url::form_urlencoded;

use super::{App, header_text, now, ok, refuse, text_response};
use crate::musicbrainz::encode_component;
use crate::playback::{self, Asked};

const CHUNK: u64 = 256 * 1024;

/// Why a finished file could not be named.
pub enum Unavailable {
    NotReady,
    /// Recorded somewhere outside its own folder. Never served, whatever put it
    /// there.
    Outside,
}

impl Unavailable {
    fn parts(&self) -> (StatusCode, &'static str) {
        match self {
            Self::NotReady => (StatusCode::NOT_FOUND, "That file is not ready."),
            Self::Outside => (StatusCode::FORBIDDEN, "Forbidden."),
        }
    }

    /// For a media element or a link, which show nobody a body.
    pub fn text(self) -> Response {
        let (status, why) = self.parts();
        text_response(status, why)
    }

    /// For the page's own requests.
    pub fn json(self) -> Response {
        let (status, why) = self.parts();
        refuse(status, why)
    }
}

fn content_type(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .map(|found| found.to_string_lossy().to_lowercase());
    match extension.as_deref().unwrap_or_default() {
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "opus" => "audio/opus",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "flac" => "audio/flac",
        "aac" => "audio/aac",
        _ => "application/octet-stream",
    }
}

/// `length` bytes of a file from wherever it stands. A file that ends early
/// ends the response with an error, which is what tells the reader it is short.
fn bytes_of(file: File, length: u64) -> Body {
    Body::from_stream(stream::try_unfold(
        (file, length),
        |(mut file, left)| async move {
            if left == 0 {
                return Ok(None);
            }
            let mut buffer = vec![0u8; left.min(CHUNK) as usize];
            let read = file.read(&mut buffer).await?;
            if read == 0 {
                return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof));
            }
            buffer.truncate(read);
            Ok(Some((Bytes::from(buffer), (file, left - read as u64))))
        },
    ))
}

/// The whole file, under the name it should be saved as.
pub async fn attachment(path: PathBuf, name: Option<String>) -> Response {
    let gone = || text_response(StatusCode::GONE, "That file is no longer on disk.");
    let Ok(file) = File::open(&path).await else {
        return gone();
    };
    let size = match file.metadata().await {
        Ok(found) if found.is_file() => found.len(),
        _ => return gone(),
    };
    let name = name.unwrap_or_else(|| {
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    });

    (
        [
            (header::CONTENT_TYPE, content_type(&path).to_string()),
            (header::CONTENT_LENGTH, size.to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename*=UTF-8''{}", encode_component(&name)),
            ),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        bytes_of(file, size),
    )
        .into_response()
}

/// Says in advance whether playing this file means re-encoding it, so the
/// player can explain a slow first frame instead of looking like a hang.
pub async fn plan(app: &Arc<App>, path: PathBuf) -> Response {
    let plan = app
        .blocking(move |app| playback::plan_playback(&app.config.ffprobe, &path))
        .await;
    ok(&json!({ "mode": plan.mode, "duration": plan.duration }))
}

/// Plays a file: ranges of it when the webview can open it, and an HLS session
/// when it cannot.
pub async fn play(app: &Arc<App>, uri: &Uri, headers: &HeaderMap, path: PathBuf) -> Response {
    let range = header_text(headers, "range").map(str::to_owned);
    let stream_path = uri.path().to_owned();
    let segment = form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
        .find(|(key, _)| key == "seg")
        .map(|(_, value)| value.into_owned());

    let file_path = path.clone();
    let answer = app
        .blocking(move |app| {
            playback::answer(
                &app.playback,
                &app.config.ffprobe,
                &app.config.ffmpeg,
                &file_path,
                &Asked {
                    range: range.as_deref(),
                    segment: segment.as_deref(),
                    stream_path: &stream_path,
                },
                &now,
            )
        })
        .await;

    let body = match answer.body {
        playback::Body::Text(text) => Body::from(text),
        playback::Body::Bytes(bytes) => Body::from(bytes),
        playback::Body::Whole => match open_at(&path, 0).await {
            Ok((file, size)) => bytes_of(file, size),
            Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        },
        // Both ends are part of the slice.
        playback::Body::Slice { start, end } => match open_at(&path, start as u64).await {
            Ok((file, _)) => bytes_of(file, (end - start + 1) as u64),
            Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        },
    };

    let mut response = Response::new(body);
    *response.status_mut() =
        StatusCode::from_u16(answer.status).expect("the planner answers with real statuses");
    for (name, value) in answer.headers {
        if let (Ok(name), Ok(value)) = (
            header::HeaderName::try_from(name),
            HeaderValue::try_from(value),
        ) {
            response.headers_mut().insert(name, value);
        }
    }
    response
}

async fn open_at(path: &Path, start: u64) -> std::io::Result<(File, u64)> {
    let mut file = File::open(path).await?;
    let size = file.metadata().await?.len();
    if start > 0 {
        file.seek(std::io::SeekFrom::Start(start)).await?;
    }
    Ok((file, size))
}
