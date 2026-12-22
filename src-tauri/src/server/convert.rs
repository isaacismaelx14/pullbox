//! The converter.

use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use serde::Deserialize;
use serde_json::json;
use tokio::sync::broadcast::error::RecvError;

use super::media::{self, Unavailable};
use super::upload::receive;
use super::{App, Reply, event_stream, json_body, ok, refuse, reply, text_response};
use crate::convert::{self, ConvertStatus, Refused, to_convert_view, work_root};
use crate::convert_formats::Target;
use crate::tools::node_platform;

fn unknown() -> Response {
    refuse(StatusCode::NOT_FOUND, "Unknown file.")
}

pub async fn upload(State(app): State<Arc<App>>, request: Request) -> Reply {
    let (upload, bytes) = receive(&app, request, work_root(&app.config.convert_root)).await?;
    let view = app
        .blocking(move |app| {
            convert::finish_upload(&app.convert_jobs, &app.config.ffprobe, upload, bytes)
        })
        .await
        .map_err(|why| refuse(StatusCode::BAD_REQUEST, &why))?;
    Ok(reply(StatusCode::CREATED, &json!({ "job": view })))
}

/// Starts a conversion. The body is validated here, not trusted.
pub async fn start(State(app): State<Arc<App>>, Path(id): Path<String>, body: Body) -> Reply {
    if app.convert_jobs.get(&id).is_none() {
        return Err(unknown());
    }
    let body = json_body(body).await?;
    let target = Target::deserialize(&body["target"]).map_err(|_| {
        refuse(
            StatusCode::BAD_REQUEST,
            "That is not a format this tool offers.",
        )
    })?;
    let portable = body["portable"] == true;

    let view = app
        .convert_jobs
        .start(&id, target, portable)
        .map_err(|refused| match refused {
            Refused::Unknown => unknown(),
            Refused::Busy => refuse(
                StatusCode::CONFLICT,
                "That file is already being converted.",
            ),
            Refused::Redundant => refuse(
                StatusCode::BAD_REQUEST,
                "That file is already in that format.",
            ),
        })?;
    let _ = app.convert_changes.send(view.clone());
    let _ = app.convert_queue.send(id);
    Ok(ok(&json!({ "job": view })))
}

pub async fn cancel(State(app): State<Arc<App>>, Path(id): Path<String>) -> Reply {
    let view = app
        .blocking(move |app| app.convert_jobs.cancel(&id))
        .await
        .ok_or_else(unknown)?;
    let _ = app.convert_changes.send(view.clone());
    Ok(ok(&json!({ "job": view })))
}

/// Lets go of the uploaded copy. Finished files are never touched.
pub async fn close(State(app): State<Arc<App>>, Path(id): Path<String>) -> Reply {
    let closed = app
        .blocking(move |app| app.convert_jobs.close(&app.config.convert_root, &id))
        .await;
    if closed {
        Ok(ok(&json!({ "ok": true })))
    } else {
        Err(unknown())
    }
}

/// One file's progress. It ends whenever nothing more is coming until the next
/// start, which includes a file somebody cancelled.
pub async fn events(State(app): State<Arc<App>>, Path(id): Path<String>) -> Reply {
    // Listening before reading, so nothing falls between the two.
    let mut changes = app.convert_changes.subscribe();
    let job = app
        .convert_jobs
        .get(&id)
        .ok_or_else(|| text_response(StatusCode::NOT_FOUND, "Unknown file."))?;

    Ok(event_stream(|feed| async move {
        let mut view = to_convert_view(&job);
        loop {
            feed.data(&view).await;
            if view.status != ConvertStatus::Converting {
                return;
            }
            view = loop {
                match changes.recv().await {
                    Ok(view) if view.id == id => break view,
                    Ok(_) => {}
                    Err(RecvError::Lagged(_)) => match app.convert_jobs.get(&id) {
                        Some(job) => break to_convert_view(&job),
                        None => return,
                    },
                    Err(RecvError::Closed) => return,
                }
            };
        }
    }))
}

fn finished(app: &App, id: &str) -> Result<PathBuf, Unavailable> {
    app.convert_jobs
        .get(id)
        .and_then(|job| job.output_path)
        .ok_or(Unavailable::NotReady)
}

pub async fn playback(State(app): State<Arc<App>>, Path(id): Path<String>) -> Reply {
    let path = finished(&app, &id).map_err(Unavailable::json)?;
    Ok(media::plan(&app, path).await)
}

pub async fn stream(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Reply {
    let path = finished(&app, &id).map_err(Unavailable::text)?;
    Ok(media::play(&app, &uri, &headers, path).await)
}

pub async fn reveal(State(app): State<Arc<App>>, Path(id): Path<String>) -> Reply {
    let opened = app
        .blocking(move |app| convert::reveal_job(&app.convert_jobs, node_platform(), &id))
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
