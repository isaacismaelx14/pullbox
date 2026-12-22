//! Reading a pasted link.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::State;
use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{App, Reply, fresh, json_body, now, ok, refuse};
use crate::gallery::{self, PostItem};
use crate::jobs::{self, ProbeResult};
use crate::validate::{Source, SourceUrl, parse_source_url};
use crate::version_pairs::{Version, recall_in, remember_in};
use crate::youtube_versions::{self as versions, VersionKind};

impl App {
    /// A link's metadata, from the last few minutes' answers when it is there.
    pub(super) fn cached_probe(&self, url: &str, source: Source) -> Result<ProbeResult, String> {
        self.runtime.block_on(
            self.probes
                .cached_probe(url, Some(source), &now, |url, source| {
                    let answer = jobs::probe(
                        &self.config.ytdlp,
                        url,
                        source,
                        self.config.cookies.as_deref(),
                    );
                    async move { answer }
                }),
        )
    }
}

fn source_url(body: &Value) -> Result<(String, Source), axum::response::Response> {
    match parse_source_url(body.get("url").and_then(Value::as_str)) {
        SourceUrl::Resolved { url, source } => Ok((url, source)),
        SourceUrl::Rejected { error } => Err(refuse(StatusCode::BAD_REQUEST, &error)),
    }
}

pub async fn probe(State(app): State<Arc<App>>, body: Body) -> Reply {
    let (url, source) = source_url(&json_body(body).await?)?;
    app.blocking(move |app| read_link(app, &url, source)).await
}

/// The two tools see different things, so both are asked at once and neither is
/// allowed to sink the answer. yt-dlp knows nothing about an image-only post;
/// gallery-dl does not report a video's resolution ladder. A post can
/// legitimately produce one and not the other.
fn read_link(app: &App, url: &str, source: Source) -> Reply {
    let (meta, items) = std::thread::scope(|scope| {
        let items = gallery::uses_gallery(source).then(|| {
            scope.spawn(|| {
                gallery::list_items(&app.config.gallery, url, app.config.cookies.as_deref())
            })
        });
        let meta = app.cached_probe(url, source);
        let items = items.map(|asked| asked.join().expect("reading a post does not panic"));
        (meta, items)
    });

    // Only when neither tool could say anything is this actually a failure.
    let meta = match (meta, &items) {
        (Ok(meta), _) => Some(meta),
        (Err(_), Some(Ok(items))) if !items.is_empty() => None,
        (Err(_), Some(Err(why))) => return Err(refuse(StatusCode::BAD_GATEWAY, why)),
        (Err(why), _) => return Err(refuse(StatusCode::BAD_GATEWAY, &why)),
    };
    let items: Vec<PostItem> = items.and_then(Result::ok).unwrap_or_default();

    // Titles and lengths, and no links. The page only has to tell a person what
    // they pasted and how much of it there is, and the fan-out reads the links
    // from this same probe instead of trusting a list posted back to it.
    let playlist = meta
        .as_ref()
        .and_then(|meta| meta.playlist.as_ref())
        .map(|list| {
            json!({
                "title": list.title,
                "count": list.count,
                "items": list
                    .items
                    .iter()
                    .map(|item| json!({ "title": item.title, "duration": item.duration }))
                    .collect::<Vec<_>>(),
            })
        });

    Ok(ok(&json!({
        "url": url,
        "source": source,
        "title": meta.as_ref().map_or("Untitled", |meta| &meta.title),
        "thumbnail": meta.as_ref().and_then(|meta| meta.thumbnail.as_ref()),
        "duration": meta.as_ref().and_then(|meta| meta.duration),
        "uploader": meta.as_ref().and_then(|meta| meta.uploader.as_ref()),
        "heights": meta.as_ref().map(|meta| meta.heights.as_slice()).unwrap_or_default(),
        "appleNative": meta
            .as_ref()
            .map(|meta| meta.apple_native.as_slice())
            .unwrap_or_default(),
        "items": items,
        "playlist": playlist,
    })))
}

/// The other YouTube upload of the same recording, when there is one.
///
/// Kept apart from the probe on purpose: discovering a pair costs a search and
/// a second probe, and the options panel must not wait on it. Once discovered
/// it is remembered in both directions, so flipping between the two versions —
/// which is the whole point of the control this feeds — asks nothing again.
pub async fn counterpart(State(app): State<Arc<App>>, body: Body) -> Reply {
    let (url, source) = source_url(&json_body(body).await?)?;
    let video_id = (source == Source::Youtube)
        .then(|| versions::video_id_from(&url))
        .flatten();
    let (kind, counterpart) = match video_id {
        Some(video_id) => app.blocking(move |app| find_pair(app, video_id, url)).await,
        None => (None, None),
    };
    Ok(fresh(&json!({ "kind": kind, "counterpart": counterpart })))
}

fn find_pair(app: &App, video_id: String, url: String) -> (Option<VersionKind>, Option<Version>) {
    let root = &app.config.downloads.root;

    // Before anything costly: this pair may already be known, most often
    // because the user just arrived here from its other half.
    if let Some(known) = recall_in(root, &video_id, now()) {
        return (Some(known.kind), known.counterpart);
    }

    // A link the main probe could read may still fail here, and either way the
    // caller only loses an optional affordance. Not remembered: a transport
    // failure says nothing about whether a counterpart exists.
    let Ok(meta) = app.cached_probe(&url, Source::Youtube) else {
        return (None, None);
    };
    let kind = versions::classify(meta.music.as_ref());

    // A lecture or a vlog has no other version, and looking anyway costs the
    // page several seconds for an answer that was always going to be nothing.
    // An art track is music by definition; anything else has to say so.
    let counterpart = (kind == VersionKind::Song || meta.is_music)
        .then(|| {
            versions::find_counterpart(
                &video_id,
                &meta,
                &|query| versions::search(&app.config.ytdlp, app.config.cookies.as_deref(), query),
                &|url| app.cached_probe(url, Source::Youtube),
            )
        })
        .flatten();

    let this = Version {
        kind,
        video_id,
        url,
        title: meta.title,
        duration: meta.duration,
    };
    // Not being able to write it down only costs asking again.
    let _ = remember_in(root, &this, counterpart.as_ref(), now());
    (Some(kind), counterpart)
}
