//! Filing downloads into folders, always in two steps: a plan that touches
//! nothing, then the moves somebody confirmed.

use std::collections::HashMap;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Value, json};

use super::{App, Reply, json_body, ok, refuse};
use crate::jobs::{JobStatus, relocate_job_file};
use crate::organize::{Candidate, OrganizeKind, apply_organize, organize_kind, plan_organize};

const MAX_MOVES: usize = 500;
const MAX_ID: usize = 200;

fn candidates(app: &App) -> Vec<Candidate> {
    app.jobs
        .list()
        .into_iter()
        .filter_map(|view| app.jobs.get(&view.id))
        .map(|job| Candidate {
            done: job.status == JobStatus::Done,
            file_size: job.file_size.map(|size| size as i64),
            id: job.id,
            title: job.title,
            file_path: job.file_path,
            created_at: job.created_at,
        })
        .collect()
}

fn is_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID
}

fn kind_of(value: &Value) -> Option<OrganizeKind> {
    value.as_str().and_then(organize_kind)
}

/// A POST because it carries the corrections, not because it changes anything:
/// planning reads the index and probes files, and moves nothing. The plan is
/// the whole point — the user sees exactly what would happen before it does.
pub async fn plan(State(app): State<Arc<App>>, body: Body) -> Response {
    // An empty body is the ordinary first call: classify everything fresh.
    let body = json_body(body).await.unwrap_or_default();
    let overrides: HashMap<String, OrganizeKind> = body
        .get("overrides")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(id, _)| is_id(id))
        .filter_map(|(id, kind)| Some((id.clone(), kind_of(kind)?)))
        .collect();

    let entries = app
        .blocking(move |app| {
            plan_organize(
                &app.config.downloads.root,
                &app.config.ffprobe,
                &candidates(app),
                &overrides,
            )
        })
        .await;
    ok(&json!({ "entries": entries }))
}

/// Only a job id and a category cross the wire. The paths are worked out here
/// from the app's own index, so nothing the page sends is ever treated as a
/// place on disk.
fn moves(body: &Value) -> Option<Vec<(String, OrganizeKind)>> {
    let asked = body.get("moves")?.as_array()?;
    if asked.is_empty() || asked.len() > MAX_MOVES {
        return None;
    }
    asked
        .iter()
        .map(|entry| {
            let id = entry.get("id")?.as_str().filter(|id| is_id(id))?;
            Some((id.to_string(), kind_of(entry.get("kind")?)?))
        })
        .collect()
}

pub async fn apply(State(app): State<Arc<App>>, body: Body) -> Reply {
    let body = json_body(body).await?;
    let moves = moves(&body)
        .ok_or_else(|| refuse(StatusCode::BAD_REQUEST, "Pick the files to move first."))?;
    let results = app
        .blocking(move |app| {
            let root = &app.config.downloads.root;
            apply_organize(root, &candidates(app), &moves, &|id, next| {
                relocate_job_file(&app.jobs, root, id, next)
            })
        })
        .await;
    Ok(ok(&json!({ "results": results })))
}
