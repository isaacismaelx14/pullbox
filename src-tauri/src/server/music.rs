//! The music library: tags, covers, lyrics, and the lookups that fill them in.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use url::form_urlencoded;

use super::{App, Reply, fresh, json_body, now, ok, read_body, refuse, text_response};
use crate::lyrics;
use crate::music::{
    self, AudioTags, CoverChange, MAX_COVER_BYTES, WriteRequest, describe_track, resolve_track,
};
use crate::music_metadata::lookup_recordings;
use crate::musicbrainz::{self, Client, Query};
use crate::saved_lyrics::lyrics_for;
use crate::track_name::parse_track_name;

const LOOKUP_TIMEOUT: Duration = Duration::from_secs(15);

/// The player is already playing by the time this is asked, so it gives up
/// sooner than a lookup somebody is waiting for.
const LYRICS_TIMEOUT: Duration = Duration::from_secs(8);

const UNKNOWN: &str = "Unknown track.";

impl App {
    /// The MusicBrainz and Deezer client, sharing the one-a-second budget
    /// everything here has to stay inside.
    fn lookups<T>(&self, work: impl FnOnce(&Client<'_>) -> T) -> T {
        work(&Client {
            send: &|asking| self.ask(asking, LOOKUP_TIMEOUT),
            gate: &self.gate,
            now: &now,
            rest: &|wait| std::thread::sleep(Duration::from_millis(wait.max(0) as u64)),
            contact: self.config.contact.as_deref(),
        })
    }

    fn describe(&self, id: &str) -> Option<music::MusicTrack> {
        describe_track(
            &self.jobs,
            &self.config.downloads.root,
            &self.config.ffprobe,
            &self.facts,
            id,
        )
    }
}

fn unknown() -> Response {
    refuse(StatusCode::NOT_FOUND, UNKNOWN)
}

pub async fn list(State(app): State<Arc<App>>) -> Response {
    let tracks = app
        .blocking(|app| {
            music::list_tracks(
                &app.jobs,
                &app.config.downloads.root,
                &app.config.ffprobe,
                &app.facts,
            )
        })
        .await;
    ok(&json!({ "tracks": tracks }))
}

pub async fn track(State(app): State<Arc<App>>, Path(id): Path<String>) -> Reply {
    let track = app
        .blocking(move |app| app.describe(&id))
        .await
        .ok_or_else(unknown)?;
    Ok(ok(&json!({ "track": track })))
}

/// Writes the five text tags and leaves any existing cover alone. The cover is
/// its own route because replacing a picture and correcting a spelling are
/// different actions with different ways of failing.
pub async fn retag(State(app): State<Arc<App>>, Path(id): Path<String>, body: Body) -> Reply {
    let body = json_body(body).await;
    app.blocking(move |app| {
        let resolved =
            resolve_track(&app.jobs, &app.config.downloads.root, &id).ok_or_else(unknown)?;
        let tags =
            music::parse_tag_patch(&body?).map_err(|why| refuse(StatusCode::BAD_REQUEST, &why))?;
        write(app, &id, &resolved, &tags, CoverChange::Keep)
    })
    .await
}

/// Rewrites the file and answers with what it now says.
fn write(
    app: &App,
    id: &str,
    resolved: &music::Resolved,
    tags: &AudioTags,
    cover: CoverChange,
) -> Reply {
    music::write_audio_tags(
        &app.config.ffprobe,
        &app.config.ffmpeg,
        WriteRequest {
            file_path: &resolved.file_path,
            file_name: &resolved.file_name,
            tags,
            cover,
        },
    )
    .map_err(|why| refuse(StatusCode::UNPROCESSABLE_ENTITY, &why))?;
    app.facts.forget(&resolved.file_path);
    Ok(ok(&json!({ "track": app.describe(id) })))
}

/// One path for every change of cover. The text tags are read back out of the
/// file and written again unchanged, because the remux rebuilds the whole
/// header: passing them through is what keeps a cover change from clearing the
/// credits.
fn change_cover(app: &App, id: &str, cover: CoverChange) -> Reply {
    let resolved = resolve_track(&app.jobs, &app.config.downloads.root, id).ok_or_else(unknown)?;
    let tags = music::read_audio_facts(&app.config.ffprobe, &resolved.file_path)
        .map(|facts| facts.tags)
        .unwrap_or_default();
    write(app, id, &resolved, &tags, cover)
}

/// The picture already inside the file. 404 simply means there is none.
pub async fn cover(State(app): State<Arc<App>>, Path(id): Path<String>) -> Reply {
    let missing = |why| text_response(StatusCode::NOT_FOUND, why);
    app.blocking(move |app| {
        let resolved = resolve_track(&app.jobs, &app.config.downloads.root, &id)
            .ok_or_else(|| missing(UNKNOWN))?;
        let cover = music::read_cover(&app.config.ffprobe, &app.config.ffmpeg, &resolved.file_path)
            .ok_or_else(|| missing("No cover art."))?;
        Ok((
            [
                (header::CONTENT_TYPE, cover.content_type),
                // The picture changes in place, so a kept copy would show the
                // old one.
                (header::CACHE_CONTROL, "no-store"),
            ],
            cover.bytes,
        )
            .into_response())
    })
    .await
}

/// Raw image bytes from the file picker.
pub async fn upload_cover(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
    request: Request,
) -> Reply {
    let too_large = || {
        refuse(
            StatusCode::PAYLOAD_TOO_LARGE,
            "That image is too large to embed.",
        )
    };
    let bytes = read_body(request.into_body(), MAX_COVER_BYTES)
        .await
        .ok_or_else(too_large)?;
    if music::sniff_image_type(&bytes).is_none() {
        return Err(refuse(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Covers have to be a JPEG or a PNG.",
        ));
    }
    app.blocking(move |app| change_cover(app, &id, CoverChange::Replace(bytes)))
        .await
}

/// A cover an archive holds, named by the lookup results.
pub async fn fetch_cover(State(app): State<Arc<App>>, Path(id): Path<String>, body: Body) -> Reply {
    let body = json_body(body).await?;
    let url = body
        .get("url")
        .and_then(Value::as_str)
        .ok_or_else(|| refuse(StatusCode::BAD_REQUEST, "No cover link given."))?
        .to_string();
    app.blocking(move |app| {
        let cover = app
            .lookups(|client| musicbrainz::fetch_cover(client, &url))
            .map_err(|why| refuse(StatusCode::UNPROCESSABLE_ENTITY, &why))?;
        change_cover(app, &id, CoverChange::Replace(cover.bytes))
    })
    .await
}

pub async fn remove_cover(State(app): State<Arc<App>>, Path(id): Path<String>) -> Reply {
    app.blocking(move |app| change_cover(app, &id, CoverChange::Remove))
        .await
}

/// Sends the three search terms and nothing else: no file names, no paths, no
/// identifiers of the person running it.
pub async fn lookup(State(app): State<Arc<App>>, request: Request) -> Reply {
    let query = request.uri().query().unwrap_or_default().to_string();
    let term = |name: &str| {
        form_urlencoded::parse(query.as_bytes())
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
            .filter(|value| !value.is_empty())
    };
    let (track, artist, album) = (term("track"), term("artist"), term("album"));
    if track.is_none() && artist.is_none() && album.is_none() {
        return Err(refuse(
            StatusCode::BAD_REQUEST,
            "Fill in a title or an artist first.",
        ));
    }

    // What sits in the title field is usually the upload's name, not the
    // song's. MusicBrainz matches recordings, so it is sent the song.
    let parsed = track
        .as_deref()
        .map(|track| parse_track_name(track, artist.as_deref()));
    let track = parsed
        .as_ref()
        .map(|parsed| parsed.title.clone())
        .filter(|title| !title.is_empty())
        .or(track);
    let artist = parsed
        .and_then(|parsed| parsed.artist)
        .filter(|name| !name.is_empty())
        .or(artist);

    let found = app
        .blocking(move |app| {
            app.lookups(|client| {
                let ask = |track, artist, album| {
                    lookup_recordings(
                        client,
                        &app.config.downloads.root,
                        &Query {
                            track,
                            artist,
                            album,
                        },
                    )
                };
                let found = ask(track.as_deref(), artist.as_deref(), album.as_deref())?;
                // The artist is the term most likely to be wrong, because it
                // often holds a channel name rather than a credit. Dropping it
                // beats answering nothing.
                if found.is_empty() && track.is_some() && artist.is_some() {
                    return ask(track.as_deref(), None, None);
                }
                Ok(found)
            })
        })
        .await
        .map_err(|why: String| refuse(StatusCode::BAD_GATEWAY, &why))?;
    Ok(ok(&json!({ "suggestions": found })))
}

/// Not finding words is an ordinary answer, not a failure.
pub async fn lyrics(State(app): State<Arc<App>>, Path(id): Path<String>) -> Reply {
    let found = app
        .blocking(move |app| {
            let track = app.describe(&id)?;
            // The tag usually holds the upload's name; LRCLIB matches songs.
            let parsed = parse_track_name(
                track.tags.title.as_deref().unwrap_or(&track.job_title),
                track.tags.artist.as_deref(),
            );
            Some(lyrics_for(
                &app.config.downloads.root,
                &|asking| app.ask(asking, LYRICS_TIMEOUT),
                &lyrics::Query {
                    track: &parsed.title,
                    artist: track.tags.artist.as_deref().or(parsed.artist.as_deref()),
                    album: track.tags.album.as_deref(),
                    duration_seconds: track.duration_seconds,
                },
            ))
        })
        .await
        .ok_or_else(|| refuse(StatusCode::NOT_FOUND, "No such track."))?;
    Ok(fresh(&json!({ "lyrics": found })))
}
