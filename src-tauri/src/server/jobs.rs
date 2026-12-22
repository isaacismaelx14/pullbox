//! Downloads.

use std::collections::BTreeSet;
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;

use super::media::{self, Unavailable};
use super::{App, Reply, event_stream, json_body, now, ok, refuse, reply};
use crate::compress::js_number;
use crate::jobs::{self, Asked, Clip, JobStatus, JobView};
use crate::js::slice_utf16;
use crate::playback::inside_root;
use crate::tools::node_platform;
use crate::validate::{Source, SourceUrl, is_quality, parse_source_url, parse_timecode};

const MAX_TITLE: usize = 200;

/// The furthest position a post can have, and the most of them one download
/// may name.
const MAX_ITEM: f64 = 500.0;
const MAX_ITEMS: usize = 200;

pub async fn list(State(app): State<Arc<App>>) -> Response {
    ok(&json!({ "jobs": app.jobs.list() }))
}

/// Takes a job into the registry and puts it in line.
fn enqueue(app: &App, asked: Asked) -> JobView {
    let job = jobs::create_job(&app.jobs, &app.config.downloads, asked, now());
    let view = jobs::to_view(&job);
    let _ = app.job_changes.send(view.clone());
    // Only fails once the workers are gone, and they end with the app.
    let _ = app.job_queue.send(job.id);
    view
}

/// What JavaScript calls truthy, which is how the form's fields are read: an
/// empty box arrives as an empty string, not as nothing.
fn given(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null | Value::Bool(false)) => false,
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Number(number)) => number.as_f64() != Some(0.0),
        Some(_) => true,
    }
}

/// Positions in a post. Every one is checked to be a small positive integer,
/// then deduped and sorted, because this list is joined straight into a
/// gallery-dl `--range` argument.
fn item_nums(body: &Value) -> Result<Option<Vec<i64>>, &'static str> {
    let Some(asked) = body
        .get("itemNums")
        .and_then(Value::as_array)
        .filter(|list| !list.is_empty())
    else {
        return Ok(None);
    };
    let mut seen = BTreeSet::new();
    for entry in asked {
        let number = js_number(Some(entry));
        if number.fract() != 0.0 || !(1.0..=MAX_ITEM).contains(&number) {
            return Err("That item does not exist in this post.");
        }
        seen.insert(number as i64);
    }
    if seen.len() > MAX_ITEMS {
        return Err("That is too many items for one download.");
    }
    Ok(Some(seen.into_iter().collect()))
}

fn clip(body: &Value) -> Result<Option<Clip>, &'static str> {
    let (start, end) = (body.get("clipStart"), body.get("clipEnd"));
    if !given(start) && !given(end) {
        return Ok(None);
    }
    let read = |value: Option<&Value>| parse_timecode(value.and_then(Value::as_str));
    let (Some(start), Some(end)) = (read(start), read(end)) else {
        return Err("Use mm:ss or hh:mm:ss for the clip range.");
    };
    if end <= start {
        return Err("The end time has to be after the start time.");
    }
    Ok(Some(Clip {
        start: start as f64,
        end: end as f64,
    }))
}

pub async fn create(State(app): State<Arc<App>>, body: Body) -> Reply {
    let body = json_body(body).await?;
    let bad = |why: &str| refuse(StatusCode::BAD_REQUEST, why);

    let (url, source) = match parse_source_url(body.get("url").and_then(Value::as_str)) {
        SourceUrl::Resolved { url, source } => (url, source),
        SourceUrl::Rejected { error } => return Err(bad(&error)),
    };
    let quality = body
        .get("quality")
        .and_then(Value::as_str)
        .filter(|value| is_quality(Some(value)))
        .unwrap_or("best")
        .to_string();

    if body.get("playlist") == Some(&Value::Bool(true)) {
        return app
            .blocking(move |app| create_list(app, &url, source, &quality))
            .await;
    }

    let asked = Asked {
        item_nums: item_nums(&body).map_err(bad)?,
        clip: clip(&body).map_err(bad)?,
        title: body
            .get("title")
            .and_then(Value::as_str)
            .map_or_else(|| "Untitled".into(), |title| slice_utf16(title, MAX_TITLE)),
        thumbnail: body
            .get("thumbnail")
            .and_then(Value::as_str)
            .map(str::to_owned),
        music: None,
        url,
        source,
        quality,
    };
    let view = app.blocking(move |app| enqueue(app, asked)).await;
    Ok(reply(StatusCode::CREATED, &json!({ "job": view })))
}

/// A list is not one download. Each item becomes its own job, which is what the
/// queue and the cards were already built for, and the only honest reading of a
/// link that names several hundred recordings.
///
/// The items come from the probe, not from the request. The page was never sent
/// their links, so accepting a list of URLs here would be a new way to name
/// arbitrary targets, and the probe is already holding the titles and the
/// artwork.
fn create_list(app: &App, url: &str, source: Source, quality: &str) -> Reply {
    let meta = app
        .cached_probe(url, source)
        .map_err(|why| refuse(StatusCode::BAD_GATEWAY, &why))?;
    let items = meta
        .playlist
        .map(|list| list.items)
        .filter(|items| !items.is_empty())
        .ok_or_else(|| refuse(StatusCode::BAD_REQUEST, "That link does not hold a list."))?;

    let created: Vec<JobView> = items
        .into_iter()
        .map(|item| {
            enqueue(
                app,
                Asked {
                    url: item.url,
                    source,
                    quality: quality.to_string(),
                    item_nums: None,
                    clip: None,
                    title: slice_utf16(&item.title, MAX_TITLE),
                    thumbnail: item.thumbnail,
                    music: None,
                },
            )
        })
        .collect();
    Ok(reply(StatusCode::CREATED, &json!({ "jobs": created })))
}

/// One connection for the whole queue.
///
/// A browser holds six connections to an origin and no more, so a stream per
/// download would strand most of the queue, and the page's own requests, behind
/// it. This one never ends on its own: a finished job is news like any other,
/// and the connection stays up for whatever is queued next.
pub async fn events(State(app): State<Arc<App>>) -> Response {
    event_stream(|feed| async move {
        // Listening before reading, so nothing falls between the two.
        let mut changes = app.job_changes.subscribe();
        for view in app.jobs.list() {
            feed.data(&view).await;
        }
        loop {
            match changes.recv().await {
                Ok(view) => feed.data(&view).await,
                // Too far behind to catch up line by line, so start again from
                // where things stand.
                Err(RecvError::Lagged(_)) => {
                    for view in app.jobs.list() {
                        feed.data(&view).await;
                    }
                }
                Err(RecvError::Closed) => return,
            }
        }
    })
}

pub async fn delete(State(app): State<Arc<App>>, Path(id): Path<String>) -> Reply {
    if !app.jobs.has(&id) {
        return Err(refuse(StatusCode::NOT_FOUND, "Unknown job."));
    }
    let removed = app
        .blocking(move |app| jobs::delete_job(&app.jobs, &app.config.downloads.root, &id))
        .await;
    if removed {
        Ok(ok(&json!({ "ok": true })))
    } else {
        Err(refuse(
            StatusCode::CONFLICT,
            "That download is still running.",
        ))
    }
}

fn finished(app: &App, id: &str) -> Result<(PathBuf, Option<String>), Unavailable> {
    let job = app
        .jobs
        .get(id)
        .filter(|job| job.status == JobStatus::Done)
        .ok_or(Unavailable::NotReady)?;
    let path = job.file_path.ok_or(Unavailable::NotReady)?;
    let path =
        inside_root(FsPath::new(&path), &app.config.downloads.root).ok_or(Unavailable::Outside)?;
    Ok((path, job.file_name))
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
            jobs::reveal_job(&app.jobs, &app.config.downloads.root, node_platform(), &id)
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
