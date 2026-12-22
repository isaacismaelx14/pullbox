//! Torrents, over the engine running in this same process.

use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use serde_json::{Value, json};
use tokio::time::MissedTickBehavior;

use super::{App, Reply, event_stream, json_body, media, ok, refuse, reply, text_response};
use crate::tools::node_platform;
use crate::torrent::{Source, TorrentView, is_info_hash};
use crate::torrent_files::{
    TorrentClaim, folder_for, list_media_files, resolve_media_file, reveal_on_disk,
};

/// Fast enough to read as live, slow enough not to spend the machine on it.
const POLL: Duration = Duration::from_millis(800);

const UNKNOWN: &str = "Unknown torrent.";

/// What the engine would not do is nearly always what it was given, so it is
/// answered as a bad request, with the whole chain of reasons: that is where
/// the useful half of a librqbit error lives.
fn refused(error: anyhow::Error) -> Response {
    refuse(StatusCode::BAD_REQUEST, &format!("{error:#}"))
}

/// Runs an engine operation to its end whether or not the page is still there
/// to hear about it. Moving a torrent between sessions takes it out of one
/// before it is in the other, and a request that is dropped is dropped wherever
/// it happened to be waiting.
async fn to_the_end<T, F>(app: Arc<App>, work: impl FnOnce(Arc<App>) -> F) -> Result<T, Response>
where
    T: Send + 'static,
    F: Future<Output = anyhow::Result<T>> + Send + 'static,
{
    match tokio::spawn(work(app)).await {
        Ok(done) => done.map_err(refused),
        Err(error) => Err(refuse(
            StatusCode::INTERNAL_SERVER_ERROR,
            &error.to_string(),
        )),
    }
}

async fn snapshot(app: &App) -> Value {
    json!({
        "status": app.engine.status().await,
        "torrents": app.engine.list().await,
    })
}

pub async fn list(State(app): State<Arc<App>>) -> Response {
    ok(&snapshot(&app).await)
}

/// One stream for the whole list, rather than one per torrent. A torrent's
/// useful state is its place in a swarm, which only makes sense next to the
/// others.
pub async fn events(State(app): State<Arc<App>>) -> Response {
    event_stream(|feed| async move {
        let mut tick = tokio::time::interval(POLL);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            feed.data(&snapshot(&app).await).await;
        }
    })
}

async fn source(body: Body) -> Result<Source, Response> {
    Source::parse(&json_body(body).await?).map_err(|why| refuse(StatusCode::BAD_REQUEST, &why))
}

/// Describes a torrent without starting it. This is where one that wants to
/// escape the folder, or that would land on top of a file already there, is
/// refused — before any transfer begins.
pub async fn preview(State(app): State<Arc<App>>, body: Body) -> Reply {
    let source = source(body).await?;
    let preview = app.engine.preview(&source).await.map_err(refused)?;
    Ok(ok(&json!({ "preview": preview })))
}

pub async fn add(State(app): State<Arc<App>>, body: Body) -> Reply {
    let source = source(body).await?;
    let torrent = to_the_end(app, |app| async move { app.engine.add(&source).await }).await?;
    Ok(reply(StatusCode::CREATED, &json!({ "torrent": torrent })))
}

/// The one boolean a switch sends.
async fn switch(body: Body, name: &str) -> Result<bool, Response> {
    json_body(body)
        .await?
        .get(name)
        .and_then(Value::as_bool)
        .ok_or_else(|| {
            refuse(
                StatusCode::BAD_REQUEST,
                &format!("{name} has to be true or false."),
            )
        })
}

/// Whether a new torrent goes straight into the session that can upload. Off is
/// the default, and the engine starts from off every time, so this never
/// becomes a setting someone forgot about.
pub async fn settings(State(app): State<Arc<App>>, body: Body) -> Reply {
    app.engine.set_seed_all(switch(body, "seedAll").await?);
    Ok(ok(&json!({ "status": app.engine.status().await })))
}

fn known(hash: &str) -> Result<(), Response> {
    if is_info_hash(hash) {
        Ok(())
    } else {
        Err(refuse(StatusCode::BAD_REQUEST, UNKNOWN))
    }
}

/// Forgets a torrent. It deletes nothing: the download stays on disk, and the
/// user removes it themselves if they want to.
pub async fn forget(State(app): State<Arc<App>>, Path(hash): Path<String>) -> Reply {
    known(&hash)?;
    to_the_end(app, |app| async move { app.engine.forget(&hash).await }).await?;
    Ok(ok(&json!({ "ok": true })))
}

pub async fn paused(State(app): State<Arc<App>>, Path(hash): Path<String>, body: Body) -> Reply {
    known(&hash)?;
    let paused = switch(body, "paused").await?;
    let torrent = to_the_end(app, |app| async move {
        app.engine.set_paused(&hash, paused).await
    })
    .await?;
    Ok(ok(&json!({ "torrent": torrent })))
}

/// Starts or stops sharing one torrent.
///
/// The only route that can make anything here able to upload, and it does
/// nothing on its own: it carries the boolean the user clicked.
pub async fn sharing(State(app): State<Arc<App>>, Path(hash): Path<String>, body: Body) -> Reply {
    known(&hash)?;
    let sharing = switch(body, "sharing").await?;
    let torrent = to_the_end(app, |app| async move {
        app.engine.set_sharing(&hash, sharing).await
    })
    .await?;
    Ok(ok(&json!({ "torrent": torrent })))
}

/* -------------------------------------------------------------------------- */
/* What a torrent wrote                                                       */
/* -------------------------------------------------------------------------- */

/// The torrent with this hash and the folder it wrote into, which is the
/// engine's own answer and never anything the request carried.
async fn folder(app: &App, hash: &str) -> Option<(TorrentView, PathBuf)> {
    let mut torrents = app.engine.list().await;
    let claims: Vec<TorrentClaim<'_>> = torrents
        .iter()
        .map(|view| TorrentClaim {
            info_hash: &view.info_hash,
            output_dir: FsPath::new(&view.output_dir),
        })
        .collect();
    let (_, dir) = folder_for(&claims, &app.config.torrent_root, hash)?;
    let at = torrents
        .iter()
        .position(|view| view.info_hash.eq_ignore_ascii_case(hash))?;
    Some((torrents.swap_remove(at), dir))
}

fn missing(why: &str) -> Response {
    refuse(StatusCode::NOT_FOUND, why)
}

/// The media files a torrent has on disk right now.
///
/// Read from the folder rather than from the engine's list: those are the files
/// the torrent *declares*, which while it downloads is a promise, and after a
/// delete is a memory. An empty list is a successful answer.
pub async fn files(State(app): State<Arc<App>>, Path(hash): Path<String>) -> Reply {
    known(&hash)?;
    let (torrent, dir) = folder(&app, &hash).await.ok_or_else(|| missing(UNKNOWN))?;
    let output_dir = dir.to_string_lossy().into_owned();
    let files = app.blocking(move |_| list_media_files(&dir)).await;
    Ok(ok(&json!({
        "outputDir": output_dir,
        "finished": torrent.finished,
        "files": files,
    })))
}

pub async fn reveal(State(app): State<Arc<App>>, Path(hash): Path<String>) -> Reply {
    known(&hash)?;
    let (_, dir) = folder(&app, &hash).await.ok_or_else(|| missing(UNKNOWN))?;
    if app
        .blocking(move |_| reveal_on_disk(node_platform(), &dir))
        .await
    {
        Ok(ok(&json!({ "ok": true })))
    } else {
        Err(missing("That folder is not on disk any more."))
    }
}

/// Opens the folder with this one file selected. The viewer offers it when a
/// file will not play here, which for a torrent is the likeliest failure: the
/// answer then is the user's own player, and this is how they find the file.
pub async fn reveal_file(
    State(app): State<Arc<App>>,
    Path((hash, file)): Path<(String, String)>,
) -> Reply {
    known(&hash)?;
    let (_, dir) = folder(&app, &hash).await.ok_or_else(|| missing(UNKNOWN))?;
    let opened = app
        .blocking(move |_| {
            resolve_media_file(&dir, &file)
                .is_some_and(|path| reveal_on_disk(node_platform(), &path))
        })
        .await;
    if opened {
        Ok(ok(&json!({ "ok": true })))
    } else {
        Err(missing("That file is not on disk any more."))
    }
}

/// One file out of a torrent's folder, or why it is not there.
async fn media_file(app: &Arc<App>, hash: &str, file: String) -> Result<PathBuf, &'static str> {
    if !is_info_hash(hash) {
        return Err(UNKNOWN);
    }
    let (_, dir) = folder(app, hash).await.ok_or(UNKNOWN)?;
    app.blocking(move |_| resolve_media_file(&dir, &file))
        .await
        .ok_or("That file is not on disk.")
}

pub async fn file_playback(
    State(app): State<Arc<App>>,
    Path((hash, file)): Path<(String, String)>,
) -> Reply {
    let path = media_file(&app, &hash, file).await.map_err(missing)?;
    Ok(media::plan(&app, path).await)
}

/// Plays one file through the same planner the downloads use. A torrent is
/// usually an MKV, and WebKit cannot open one at all.
pub async fn stream_file(
    State(app): State<Arc<App>>,
    Path((hash, file)): Path<(String, String)>,
    uri: Uri,
    headers: HeaderMap,
) -> Reply {
    let path = media_file(&app, &hash, file)
        .await
        .map_err(|why| text_response(StatusCode::NOT_FOUND, why))?;
    Ok(media::play(&app, &uri, &headers, path).await)
}
