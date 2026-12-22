//! The compressor.

use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use serde_json::json;
use tokio::sync::broadcast::error::RecvError;

use super::media::{self, Unavailable};
use super::upload::receive;
use super::{App, Reply, event_stream, json_body, now, ok, refuse, reply, text_response};
use crate::compress::{self, CompressStatus, to_compress_view};
use crate::playback::inside_root;
use crate::tools::node_platform;

pub async fn list(State(app): State<Arc<App>>) -> Response {
    ok(&json!({ "jobs": app.compress_jobs.list() }))
}

pub async fn upload(State(app): State<Arc<App>>, request: Request) -> Reply {
    let (upload, bytes) = receive(&app, request, app.config.compress_root.clone()).await?;
    let view = app
        .blocking(move |app| {
            compress::finish_upload(
                &app.compress_jobs,
                &app.config.compress_root,
                &app.config.ffprobe,
                upload,
                bytes,
                now(),
            )
        })
        .await
        .map_err(|why| refuse(StatusCode::BAD_REQUEST, &why))?;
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
