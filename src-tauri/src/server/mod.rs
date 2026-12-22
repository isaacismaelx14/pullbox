//! The backend the window talks to: every `/api` route, and the page itself.
//!
//! It runs inside the app rather than beside it. The interface is ordinary web
//! code that fetches, streams events and plays media, and all three want an
//! HTTP origin: a `<video>` asks for byte ranges, an upload is a request body
//! four gigabytes long, and progress arrives as server-sent events. So there is
//! a listener, on loopback only, and nothing else to start, ship or wait for.
//!
//! The modules above this one decide things and know nothing about HTTP. What
//! lives here is the translation: reading a request, picking a status, and
//! moving work that blocks off the threads that answer.

mod compress;
mod convert;
mod jobs;
mod media;
mod music;
mod organize;
mod probe;
mod setup;
mod torrent;
mod upload;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use futures_util::{StreamExt, stream};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::runtime::Handle;
use tokio::sync::broadcast;

use crate::compress::CompressJobView;
use crate::convert::ConvertJobView;
use crate::hls::Sessions;
use crate::jobs::{JobView, ProbeResult, Roots};
use crate::music::FactsCache;
use crate::musicbrainz::Gate;
use crate::net::{Answered, Asking};
use crate::probe_cache::ProbeCache;
use crate::torrent::Engine;
use crate::video_encoder;

/// Two transfers at once: enough to keep a queue moving, few enough that a
/// source does not start answering with a rate limit.
const CONCURRENT_DOWNLOADS: usize = 2;

/// One encode at a time. A second would only make both slower, since either
/// one already takes everything the machine has.
const CONCURRENT_ENCODES: usize = 1;

/// One conversion at a time, for the same reason.
const CONCURRENT_CONVERSIONS: usize = 1;

/// Room for a burst of progress lines. A reader that falls further behind than
/// this is sent the state as it stands instead.
const CHANGES_HELD: usize = 256;

/// How often an idle event stream says it is still there.
const HEARTBEAT: Duration = Duration::from_secs(15);

/// How often abandoned playback sessions are looked for.
const SWEEP: Duration = Duration::from_secs(60);

/// No JSON this app sends is anywhere near this, except a dropped `.torrent`,
/// which has a limit of its own just below it.
const MAX_JSON_BYTES: usize = 17 * 1024 * 1024;

/// The most a lookup or a cover may answer with.
const MAX_ANSWER_BYTES: usize = 16 * 1024 * 1024;

/// Where everything lives and what it runs, read once by whoever starts this.
pub struct Config {
    pub downloads: Roots,
    pub compress_root: PathBuf,
    pub convert_root: PathBuf,
    pub torrent_root: PathBuf,
    pub ytdlp: String,
    pub gallery: String,
    pub ffmpeg: String,
    pub ffprobe: String,
    /// The browser whose cookies the download tools may read, if any.
    pub cookies: Option<String>,
    /// How MusicBrainz can reach whoever runs this, if they said.
    pub contact: Option<String>,
}

pub struct App {
    config: Arc<Config>,
    engine: Engine,
    jobs: Arc<crate::jobs::Jobs>,
    job_changes: broadcast::Sender<JobView>,
    job_queue: mpsc::Sender<String>,
    compress_jobs: Arc<crate::compress::Jobs>,
    compress_changes: broadcast::Sender<CompressJobView>,
    compress_queue: mpsc::Sender<String>,
    convert_jobs: Arc<crate::convert::Jobs>,
    convert_changes: broadcast::Sender<ConvertJobView>,
    convert_queue: mpsc::Sender<String>,
    playback: Sessions,
    probes: ProbeCache<ProbeResult>,
    facts: FactsCache,
    gate: Gate,
    http: reqwest::Client,
    runtime: Handle,
}

impl App {
    /// Reads both registries off disk and starts their workers. It blocks on
    /// that reading, and has to be called with a runtime around it.
    pub fn new(config: Config) -> Arc<Self> {
        let config = Arc::new(config);

        let jobs = Arc::new(crate::jobs::Jobs::new());
        crate::jobs::load(&jobs, &config.downloads, now());
        let (job_changes, _) = broadcast::channel(CHANGES_HELD);
        let job_queue = workers("pullbox-download", CONCURRENT_DOWNLOADS, {
            let (config, jobs, changes) =
                (Arc::clone(&config), Arc::clone(&jobs), job_changes.clone());
            move |id| {
                // Deleted while it waited its turn, which is allowed.
                if !jobs.claim(id) {
                    return;
                }
                let tools = crate::jobs::Tools {
                    ytdlp: &config.ytdlp,
                    gallery: &config.gallery,
                    cookies: config.cookies.as_deref(),
                };
                crate::jobs::execute(&jobs, &config.downloads, &tools, id, &|view| {
                    // Nobody listening is ordinary: the window may be closed.
                    let _ = changes.send(view.clone());
                });
            }
        });

        let compress_jobs = Arc::new(crate::compress::Jobs::new());
        crate::compress::load(&compress_jobs, &config.compress_root);
        let (compress_changes, _) = broadcast::channel(CHANGES_HELD);
        let compress_queue = workers("pullbox-encode", CONCURRENT_ENCODES, {
            let (config, jobs, changes) = (
                Arc::clone(&config),
                Arc::clone(&compress_jobs),
                compress_changes.clone(),
            );
            move |id| {
                crate::compress::encode(
                    &jobs,
                    &config.compress_root,
                    &config.ffmpeg,
                    id,
                    &|| video_encoder::pick_video_encoder_in(&config.ffmpeg),
                    &|view| {
                        let _ = changes.send(view.clone());
                    },
                );
            }
        });

        crate::convert::sweep(&config.convert_root, SystemTime::now());
        let convert_jobs = Arc::new(crate::convert::Jobs::new());
        let (convert_changes, _) = broadcast::channel(CHANGES_HELD);
        let convert_queue = workers("pullbox-convert", CONCURRENT_CONVERSIONS, {
            let (config, jobs, changes) = (
                Arc::clone(&config),
                Arc::clone(&convert_jobs),
                convert_changes.clone(),
            );
            move |id| {
                crate::convert::convert(&jobs, &config.convert_root, &config.ffmpeg, id, &|view| {
                    let _ = changes.send(view.clone());
                });
            }
        });

        Arc::new(Self {
            engine: Engine::new(config.torrent_root.clone()),
            config,
            jobs,
            job_changes,
            job_queue,
            compress_jobs,
            compress_changes,
            compress_queue,
            convert_jobs,
            convert_changes,
            convert_queue,
            playback: Sessions::new(),
            probes: ProbeCache::new(),
            facts: FactsCache::new(),
            gate: Gate::new(),
            http: reqwest::Client::new(),
            runtime: Handle::current(),
        })
    }

    /// Ends everything that would otherwise outlive the app.
    pub async fn shutdown(&self) {
        crate::spawn::kill_all();
        self.convert_jobs.close_all(&self.config.convert_root);
        self.playback.destroy_all();
        self.engine.shutdown().await;
    }

    /// Runs something that blocks — a tool, or a walk over the disk — on a
    /// thread that is allowed to.
    async fn blocking<T, F>(self: &Arc<Self>, work: F) -> T
    where
        T: Send + 'static,
        F: FnOnce(&App) -> T + Send + 'static,
    {
        let app = Arc::clone(self);
        match self.runtime.spawn_blocking(move || work(&app)).await {
            Ok(done) => done,
            // The runtime only cancels blocking work it never started, on its
            // way out. What is left is a panic, which stays one.
            Err(error) => std::panic::resume_unwind(error.into_panic()),
        }
    }

    /// One GET, for the modules that take their sender as an argument. Only
    /// ever called from `blocking`, since it waits for the answer.
    fn ask(&self, asking: &Asking<'_>, timeout: Duration) -> Result<Answered, String> {
        self.runtime.block_on(async {
            let mut request = self
                .http
                .get(asking.url)
                .timeout(timeout)
                .header(header::ACCEPT, asking.accept);
            if let Some(agent) = asking.user_agent {
                request = request.header(header::USER_AGENT, agent);
            }
            let mut response = request.send().await.map_err(|error| error.to_string())?;

            let status = response.status().as_u16();
            let headers = response
                .headers()
                .iter()
                .filter_map(|(name, value)| {
                    Some((name.to_string(), value.to_str().ok()?.to_string()))
                })
                .collect();
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
                body.extend_from_slice(&chunk);
                if body.len() > MAX_ANSWER_BYTES {
                    break;
                }
            }
            Ok(Answered {
                status,
                headers,
                body,
            })
        })
    }
}

pub(crate) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

/// A queue with a fixed number of threads taking from it, first in, first out.
/// They end when the queue's sender is dropped.
fn workers(
    name: &str,
    count: usize,
    run: impl Fn(&str) + Send + Sync + 'static,
) -> mpsc::Sender<String> {
    let (queue, waiting) = mpsc::channel::<String>();
    let waiting = Arc::new(Mutex::new(waiting));
    let run = Arc::new(run);
    for _ in 0..count {
        let (waiting, run) = (Arc::clone(&waiting), Arc::clone(&run));
        std::thread::Builder::new()
            .name(name.to_string())
            .spawn(move || {
                loop {
                    let next = waiting
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .recv();
                    let Ok(id) = next else { return };
                    run(&id);
                }
            })
            .expect("a thread to run the queue on");
    }
    queue
}

/* -------------------------------------------------------------------------- */
/* Serving                                                                    */
/* -------------------------------------------------------------------------- */

/// A file of the interface by its path, with its content type.
pub type Page = Box<dyn Fn(&str) -> Option<(Vec<u8>, String)> + Send + Sync>;

struct Front {
    page: Page,
    host: String,
    origins: Vec<String>,
}

/// Answers on `listener` until the process ends.
///
/// `dev_origin` is where the interface is being served from while it is being
/// worked on, which is then allowed to call this from there.
pub async fn serve(
    app: Arc<App>,
    listener: TcpListener,
    page: Page,
    dev_origin: Option<String>,
) -> std::io::Result<()> {
    let host = listener.local_addr()?.to_string();
    let front = Arc::new(Front {
        page,
        origins: std::iter::once(format!("http://{host}"))
            .chain(dev_origin)
            .collect(),
        host,
    });

    let sweeping = Arc::clone(&app);
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(SWEEP);
        loop {
            tick.tick().await;
            sweeping.blocking(|app| app.playback.sweep(now())).await;
        }
    });

    let router = routes()
        .with_state(app)
        .fallback({
            let front = Arc::clone(&front);
            move |request: Request| async move { static_file(&front, &request) }
        })
        .layer(middleware::from_fn_with_state(front, only_this_window));
    axum::serve(listener, router).await
}

fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/api/jobs", get(jobs::list).post(jobs::create))
        .route("/api/jobs/events", get(jobs::events))
        .route("/api/jobs/{id}", axum::routing::delete(jobs::delete))
        .route("/api/jobs/{id}/file", get(jobs::file))
        .route("/api/jobs/{id}/playback", get(jobs::playback))
        .route("/api/jobs/{id}/reveal", post(jobs::reveal))
        .route("/api/jobs/{id}/stream", get(jobs::stream))
        .route("/api/compress", get(compress::list).post(compress::upload))
        .route(
            "/api/compress/{id}",
            post(compress::start).delete(compress::delete),
        )
        .route("/api/compress/{id}/events", get(compress::events))
        .route("/api/compress/{id}/file", get(compress::file))
        .route("/api/compress/{id}/playback", get(compress::playback))
        .route("/api/compress/{id}/reveal", post(compress::reveal))
        .route("/api/compress/{id}/stream", get(compress::stream))
        .route("/api/convert", post(convert::upload))
        .route(
            "/api/convert/{id}",
            post(convert::start).delete(convert::close),
        )
        .route("/api/convert/{id}/cancel", post(convert::cancel))
        .route("/api/convert/{id}/events", get(convert::events))
        .route("/api/convert/{id}/playback", get(convert::playback))
        .route("/api/convert/{id}/reveal", post(convert::reveal))
        .route("/api/convert/{id}/stream", get(convert::stream))
        .route("/api/music", get(music::list))
        .route("/api/music/lookup", get(music::lookup))
        .route("/api/music/{id}", get(music::track).patch(music::retag))
        .route(
            "/api/music/{id}/cover",
            get(music::cover)
                .put(music::upload_cover)
                .post(music::fetch_cover)
                .delete(music::remove_cover),
        )
        .route("/api/music/{id}/lyrics", get(music::lyrics))
        .route("/api/organize/plan", post(organize::plan))
        .route("/api/organize/apply", post(organize::apply))
        .route("/api/preferences", get(setup::preferences))
        .route("/api/preferences", put(setup::set_preferences))
        .route("/api/tools", get(setup::tools))
        .route("/api/tools/install", post(setup::install))
        .route("/api/probe", post(probe::probe))
        .route("/api/probe/counterpart", post(probe::counterpart))
        .route("/api/torrent", get(torrent::list).post(torrent::add))
        .route("/api/torrent/events", get(torrent::events))
        .route("/api/torrent/preview", post(torrent::preview))
        .route("/api/torrent/settings", post(torrent::settings))
        .route(
            "/api/torrent/{hash}",
            axum::routing::delete(torrent::forget),
        )
        .route("/api/torrent/{hash}/paused", post(torrent::paused))
        .route("/api/torrent/{hash}/sharing", post(torrent::sharing))
        .route("/api/torrent/{hash}/reveal", post(torrent::reveal))
        .route("/api/torrent/{hash}/files", get(torrent::files))
        .route(
            "/api/torrent/{hash}/files/{file}/playback",
            get(torrent::file_playback),
        )
        .route(
            "/api/torrent/{hash}/files/{file}/reveal",
            post(torrent::reveal_file),
        )
        .route(
            "/api/torrent/{hash}/files/{file}/stream",
            get(torrent::stream_file),
        )
}

/// Turns away anything that is not this app's own page.
///
/// Loopback keeps other machines out and does nothing about the browser on this
/// one, where any site can aim a request at 127.0.0.1. The host check answers a
/// name rebound to loopback, and the origin check answers a page that simply
/// posts here: neither can start a download or read what is on disk.
async fn only_this_window(
    State(front): State<Arc<Front>>,
    request: Request,
    next: Next,
) -> Response {
    if front.is_ours(request.headers()) {
        next.run(request).await
    } else {
        text_response(StatusCode::FORBIDDEN, "Forbidden.")
    }
}

impl Front {
    fn is_ours(&self, headers: &HeaderMap) -> bool {
        let named_right = header_text(headers, "host") == Some(&self.host);
        let from_us = headers.get(header::ORIGIN).is_none_or(|origin| {
            self.origins
                .iter()
                .any(|allowed| origin.as_bytes() == allowed.as_bytes())
        });
        // An image or a media element from another site carries no origin.
        let same_site = header_text(headers, "sec-fetch-site") != Some("cross-site");
        named_right && from_us && same_site
    }
}

fn static_file(front: &Front, request: &Request) -> Response {
    let path = request.uri().path();
    if path.starts_with("/api/") {
        return refuse(StatusCode::NOT_FOUND, "Unknown route.");
    }
    if !matches!(*request.method(), Method::GET | Method::HEAD) {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let wanted = if path == "/" { "/index.html" } else { path };
    match (front.page)(wanted) {
        Some((bytes, content_type)) => (
            [
                (header::CONTENT_TYPE, content_type),
                // The port changes on every launch, so a kept copy could never
                // be asked for again and would only pile up.
                (header::CACHE_CONTROL, "no-store".to_string()),
            ],
            bytes,
        )
            .into_response(),
        None => text_response(StatusCode::NOT_FOUND, "Not found."),
    }
}

/* -------------------------------------------------------------------------- */
/* Requests and answers                                                       */
/* -------------------------------------------------------------------------- */

/// An answer the page can show. `Err` is a finished response too, so a handler
/// can leave early with `?`.
type Reply = Result<Response, Response>;

fn reply(status: StatusCode, body: &impl Serialize) -> Response {
    axum::Json(json!(body)).into_response().with_status(status)
}

fn ok(body: &impl Serialize) -> Response {
    reply(StatusCode::OK, body)
}

/// The same, for an answer that must not be read from a cache.
fn fresh(body: &impl Serialize) -> Response {
    let mut response = ok(body);
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn refuse(status: StatusCode, why: &str) -> Response {
    reply(status, &json!({ "error": why }))
}

fn text_response(status: StatusCode, message: &'static str) -> Response {
    (status, message).into_response()
}

trait WithStatus {
    fn with_status(self, status: StatusCode) -> Self;
}

impl WithStatus for Response {
    fn with_status(mut self, status: StatusCode) -> Self {
        *self.status_mut() = status;
        self
    }
}

/// Reads a body whole, or answers None when it is longer than `limit`.
///
/// The rest of an oversized one is still taken in and dropped. Answering with
/// it unread closes the connection on a sender halfway through, which then
/// reports a network failure instead of the reason it was refused.
async fn read_body(body: Body, limit: usize) -> Option<Vec<u8>> {
    let mut chunks = body.into_data_stream();
    let mut held = Vec::new();
    let mut fits = true;
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk.ok()?;
        fits = fits && held.len() + chunk.len() <= limit;
        if fits {
            held.extend_from_slice(&chunk);
        }
    }
    fits.then_some(held)
}

/// A JSON body, or the refusal every route gives for one it cannot read.
async fn json_body(body: Body) -> Result<Value, Response> {
    read_body(body, MAX_JSON_BYTES)
        .await
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .ok_or_else(|| refuse(StatusCode::BAD_REQUEST, "Malformed request."))
}

fn header_text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

/* -------------------------------------------------------------------------- */
/* Event streams                                                              */
/* -------------------------------------------------------------------------- */

/// The writing half of one event stream.
struct Feed(tokio::sync::mpsc::Sender<String>);

impl Feed {
    async fn data(&self, value: &impl Serialize) {
        self.write(format!("data: {}\n\n", json!(value))).await;
    }

    async fn event(&self, name: &str, value: &impl Serialize) {
        self.write(format!("event: {name}\ndata: {}\n\n", json!(value)))
            .await;
    }

    async fn write(&self, message: String) {
        // A closed stream is dealt with where it is watched for, below.
        let _ = self.0.send(message).await;
    }
}

/// Streams whatever `produce` writes until it returns, or until the page stops
/// listening, at which point it is dropped wherever it was waiting.
fn event_stream<F>(produce: impl FnOnce(Feed) -> F) -> Response
where
    F: Future<Output = ()> + Send + 'static,
{
    let (sender, receiver) = tokio::sync::mpsc::channel::<String>(16);
    let gone = sender.clone();
    let producing = produce(Feed(sender));
    tokio::spawn(async move {
        tokio::select! {
            () = producing => {}
            () = gone.closed() => {}
        }
    });

    let body = stream::unfold(receiver, |mut receiver| async move {
        let message = match tokio::time::timeout(HEARTBEAT, receiver.recv()).await {
            Ok(message) => message?,
            Err(_) => ": keep-alive\n\n".to_string(),
        };
        Some((
            Ok::<_, std::convert::Infallible>(Bytes::from(message)),
            receiver,
        ))
    });

    (
        [
            (header::CONTENT_TYPE, "text/event-stream; charset=utf-8"),
            (header::CACHE_CONTROL, "no-cache, no-transform"),
        ],
        Body::from_stream(body),
    )
        .into_response()
}
