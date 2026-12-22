//! The compressor.

use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use futures_util::StreamExt;
use serde_json::json;
use tokio::io::AsyncWriteExt;
use tokio::sync::broadcast::error::RecvError;

use super::media::{self, Unavailable};
use super::{
    App, Reply, event_stream, header_text, json_body, now, ok, refuse, reply, text_response,
};
use crate::compress::{self, CompressStatus, MAX_UPLOAD_BYTES, to_compress_view};
use crate::js::slice_utf16;
use crate::playback::inside_root;
use crate::tools::node_platform;

const TOO_LARGE: &str = "That file is over the 4 GB limit.";

pub async fn list(State(app): State<Arc<App>>) -> Response {
    ok(&json!({ "jobs": app.compress_jobs.list() }))
}

/// Percent-encoded by the page, because a header cannot carry a name with an
/// accent in it. A value that does not decode is used as it came.
fn decoded(raw: &str) -> String {
    let mut bytes = Vec::with_capacity(raw.len());
    let mut rest = raw.as_bytes();
    while let Some((&first, after)) = rest.split_first() {
        if first == b'%' {
            let Some(byte) = after
                .get(..2)
                .and_then(|hex| std::str::from_utf8(hex).ok())
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
            else {
                return raw.to_string();
            };
            bytes.push(byte);
            rest = &after[2..];
        } else {
            bytes.push(first);
            rest = after;
        }
    }
    String::from_utf8(bytes).unwrap_or_else(|_| raw.to_string())
}

/// The file arrives as the raw request body rather than a multipart field. It
/// goes to disk as it comes in and is counted on the way, so the size limit
/// holds on exactly the files it exists for.
pub async fn upload(State(app): State<Arc<App>>, request: Request) -> Reply {
    let content_type = header_text(request.headers(), "content-type")
        .and_then(|value| value.split(';').next())
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    if !content_type.starts_with("video/") {
        return Err(refuse(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "That is not a video file.",
        ));
    }

    // The declared length is a courtesy, not a guarantee, so it only saves the
    // pointless transfer.
    let declared = header_text(request.headers(), "content-length")
        .and_then(|value| value.parse::<u64>().ok());
    if declared.is_some_and(|length| length > MAX_UPLOAD_BYTES) {
        return Err(refuse(StatusCode::PAYLOAD_TOO_LARGE, TOO_LARGE));
    }

    let file_name = header_text(request.headers(), "x-pullbox-filename")
        .filter(|name| !name.is_empty())
        .map_or_else(|| "video".to_string(), decoded);
    let file_name = slice_utf16(&file_name, 200);

    let bad = |why: &str| refuse(StatusCode::BAD_REQUEST, why);
    let upload = app
        .blocking(move |app| {
            compress::begin_upload(&app.config.compress_root, &file_name, &content_type)
        })
        .await
        .map_err(|error| bad(&error.to_string()))?;

    let mut file = tokio::fs::File::create(&upload.input_path)
        .await
        .map_err(|error| bad(&error.to_string()))?;
    let mut chunks = request.into_body().into_data_stream();
    let mut bytes = 0u64;
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk.map_err(|_| bad("Could not read that file."))?;
        bytes += chunk.len() as u64;
        if bytes > MAX_UPLOAD_BYTES {
            return Err(refuse(StatusCode::PAYLOAD_TOO_LARGE, TOO_LARGE));
        }
        file.write_all(&chunk)
            .await
            .map_err(|error| bad(&error.to_string()))?;
    }
    // The last write is still in flight until this, and the probe reads next.
    file.flush()
        .await
        .map_err(|error| bad(&error.to_string()))?;
    drop(file);
    if bytes == 0 {
        return Err(bad("No file was sent."));
    }

    let view = app
        .blocking(move |app| {
            compress::finish_upload(
                &app.compress_jobs,
                &app.config.compress_root,
                &app.config.ffprobe,
                upload,
                bytes as i64,
                now(),
            )
        })
        .await
        .map_err(|why| bad(&why))?;
    Ok(reply(StatusCode::CREATED, &json!({ "job": view })))
}

/// Starts the encode. Every number in the body is validated, not trusted.
pub async fn start(State(app): State<Arc<App>>, Path(id): Path<String>, body: Body) -> Reply {
    let job = app
        .compress_jobs
        .get(&id)
        .ok_or_else(|| refuse(StatusCode::NOT_FOUND, "Unknown file."))?;
    let analysis = job
        .analysis
        .ok_or_else(|| refuse(StatusCode::CONFLICT, "That file has not been analysed yet."))?;
    let busy = || {
        refuse(
            StatusCode::CONFLICT,
            "That file is already being compressed.",
        )
    };
    if job.status == CompressStatus::Encoding {
        return Err(busy());
    }

    let body = json_body(body).await?;
    let settings = compress::parse_settings(&body, &analysis)
        .map_err(|why| refuse(StatusCode::BAD_REQUEST, &why))?;

    let view = app
        .blocking(move |app| {
            let view = app.compress_jobs.enqueue(&id, settings)?;
            let _ = app.compress_changes.send(view.clone());
            compress::persist(&app.compress_jobs, &app.config.compress_root);
            let _ = app.compress_queue.send(id);
            Some(view)
        })
        .await
        .ok_or_else(busy)?;
    Ok(ok(&json!({ "job": view })))
}

pub async fn delete(State(app): State<Arc<App>>, Path(id): Path<String>) -> Reply {
    if app.compress_jobs.get(&id).is_none() {
        return Err(refuse(StatusCode::NOT_FOUND, "Unknown file."));
    }
    let removed = app
        .blocking(move |app| {
            compress::delete_job(&app.compress_jobs, &app.config.compress_root, &id)
        })
        .await;
    if removed {
        Ok(ok(&json!({ "ok": true })))
    } else {
        Err(refuse(
            StatusCode::CONFLICT,
            "That file is still being compressed.",
        ))
    }
}

/// One file's progress, which ends when the encode does.
pub async fn events(State(app): State<Arc<App>>, Path(id): Path<String>) -> Reply {
    // Listening before reading, so nothing falls between the two.
    let mut changes = app.compress_changes.subscribe();
    let job = app
        .compress_jobs
        .get(&id)
        .ok_or_else(|| text_response(StatusCode::NOT_FOUND, "Unknown file."))?;

    Ok(event_stream(|feed| async move {
        feed.data(&to_compress_view(&job)).await;
        // "Ready" only ends the stream when nothing has been started yet, which
        // is the state a freshly uploaded file sits in.
        if matches!(
            job.status,
            CompressStatus::Done | CompressStatus::Error | CompressStatus::Ready
        ) {
            return;
        }
        loop {
            let view = match changes.recv().await {
                Ok(view) if view.id == id => view,
                Ok(_) => continue,
                Err(RecvError::Lagged(_)) => match app.compress_jobs.get(&id) {
                    Some(job) => to_compress_view(&job),
                    None => return,
                },
                Err(RecvError::Closed) => return,
            };
            feed.data(&view).await;
            if matches!(view.status, CompressStatus::Done | CompressStatus::Error) {
                return;
            }
        }
    }))
}

fn finished(app: &App, id: &str) -> Result<(PathBuf, Option<String>), Unavailable> {
    let job = app
        .compress_jobs
        .get(id)
        .filter(|job| job.status == CompressStatus::Done)
        .ok_or(Unavailable::NotReady)?;
    let path = job.output_path.ok_or(Unavailable::NotReady)?;
    let path = inside_root(&path, &app.config.compress_root).ok_or(Unavailable::Outside)?;
    Ok((path, job.output_name))
}

pub async fn file(State(app): State<Arc<App>>, Path(id): Path<String>) -> Reply {
    let (path, name) = finished(&app, &id).map_err(Unavailable::text)?;
    Ok(media::attachment(path, name).await)
}

pub async fn playback(State(app): State<Arc<App>>, Path(id): Path<String>) -> Reply {
    let (path, _) = finished(&app, &id).map_err(Unavailable::json)?;
    Ok(media::plan(&app, path).await)
}

pub async fn stream(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Reply {
    let (path, _) = finished(&app, &id).map_err(Unavailable::text)?;
    Ok(media::play(&app, &uri, &headers, path).await)
}

pub async fn reveal(State(app): State<Arc<App>>, Path(id): Path<String>) -> Reply {
    let opened = app
        .blocking(move |app| {
            compress::reveal_job(
                &app.compress_jobs,
                &app.config.compress_root,
                node_platform(),
                &id,
            )
        })
        .await;
    if opened {
        Ok(ok(&json!({ "ok": true })))
    } else {
        Err(refuse(
            StatusCode::NOT_FOUND,
            "That file is not on disk any more.",
        ))
    }
}
