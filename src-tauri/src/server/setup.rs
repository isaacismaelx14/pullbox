//! What the first screen needs to know, and the tools it can install.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;

use super::{App, Reply, event_stream, fresh, json_body, ok, refuse};
use crate::preferences::{Focus, Preferences, read_preferences_in, write_preferences_in};
use crate::tool_install::{install_tools, published_downloads, subscribe_install};
use crate::tools::tool_report;

pub async fn preferences(State(app): State<Arc<App>>) -> Response {
    let held = app
        .blocking(|app| read_preferences_in(&app.config.downloads.root))
        .await;
    fresh(&held)
}

pub async fn set_preferences(State(app): State<Arc<App>>, body: Body) -> Reply {
    let body = json_body(body).await?;
    // Null is a legitimate value: it is how the first-run question is asked
    // again after someone decides they picked wrong.
    let focus = match body.get("focus") {
        Some(Value::Null) => None,
        Some(Value::String(name)) if Focus::parse(name).is_some() => Focus::parse(name),
        _ => return Err(refuse(StatusCode::BAD_REQUEST, "Unknown focus.")),
    };
    let next = Preferences { focus };
    app.blocking(move |app| write_preferences_in(&app.config.downloads.root, &next))
        .await
        .map_err(|error| refuse(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()))?;
    Ok(fresh(&next))
}

/// What is present, and whether this machine can be helped automatically at
/// all.
pub async fn tools(State(app): State<Arc<App>>) -> Response {
    ok(&app.blocking(|_| tool_report()).await)
}

/// Starts the download and streams its progress over the same response: there
/// is exactly one consumer, the screen that asked for it.
pub async fn install() -> Response {
    event_stream(|feed| async move {
        let mut progress = subscribe_install();
        // On its own task, so navigating away stops the telling and not the
        // download, which is hundreds of megabytes somebody already paid for.
        let mut installing = tokio::spawn(install_tools(published_downloads()));
        let ended = loop {
            tokio::select! {
                ended = &mut installing => break ended,
                report = progress.recv() => match report {
                    Ok(report) => feed.event("progress", &report).await,
                    // Missed some. The next one supersedes them all.
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => break (&mut installing).await,
                },
            }
        };
        match ended {
            Ok(Ok(result)) => feed.event("done", &result).await,
            Ok(Err(why)) => feed.event("failed", &json!({ "message": why })).await,
            Err(error) => {
                feed.event("failed", &json!({ "message": error.to_string() }))
                    .await;
            }
        }
    })
}
