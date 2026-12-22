//! Convert, asked over HTTP the way the window asks it.
#![cfg(unix)]

mod server_support;

use std::time::Duration;

use serde_json::{Value, json};
use server_support::{Running, Tools, alive, ffmpeg, ffprobe, json as body_of, start, until};

async fn converter() -> Running {
    start(|root| Tools {
        ffmpeg: ffmpeg(root),
        ffprobe: ffprobe(root),
        ..Tools::default()
    })
    .await
}

/// Loads a film and answers with the address of its job.
async fn load(server: &Running, name: &str) -> String {
    let (status, loaded) = server.send("/api/convert", name, b"a film").await;
    assert_eq!(status, 201, "{loaded}");
    format!("/api/convert/{}", loaded["job"]["id"].as_str().unwrap())
}

/// Every state the job is reported in, up to the one that ends the stream.
async fn follow(server: &Running, job: &str) -> Vec<Value> {
    let path = format!("{job}/events");
    let events = server.get(&path);
    let told = tokio::time::timeout(Duration::from_secs(10), async { events.await.text().await })
        .await
        .expect("the stream ends by itself")
        .unwrap();
    told.lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .map(|data| serde_json::from_str(data).unwrap())
        .collect()
}

/// What the user would see in the folder, which hides dotfiles.
fn results(server: &Running) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(server.root.join("converted"))
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| !name.starts_with('.'))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

fn uploads(server: &Running) -> usize {
    std::fs::read_dir(server.root.join("converted/.work")).map_or(0, Iterator::count)
}

fn runs(server: &Running) -> Vec<String> {
    std::fs::read_to_string(server.root.join("runs"))
        .unwrap_or_default()
        .lines()
        .map(ToString::to_string)
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_film_changes_container_and_keeps_its_name() {
    let server = converter().await;
    let (status, loaded) = server
        .send("/api/convert", "Caf%C3%A9.mkv", b"a film")
        .await;
    assert_eq!(status, 201);
    let job = &loaded["job"];
    assert_eq!(job["fileName"], "Café.mkv");
    assert_eq!(job["status"], "ready");
    assert_eq!(job["source"]["container"], "mkv");
    assert_eq!(job["offers"][0]["target"], "mp4");
    assert_eq!(job["offers"][0]["plan"]["picture"]["how"], "copy");
    assert_eq!(job["offers"][2]["plan"]["redundant"], true);
    let here = server.root.to_string_lossy().into_owned();
    assert!(!loaded.to_string().contains(&here), "a path left the app");

    let job = format!("/api/convert/{}", job["id"].as_str().unwrap());
    for expected in ["Café.mp4", "Café (2).mp4"] {
        let (status, _) = server.post(&job, &json!({ "target": "mp4" })).await;
        assert_eq!(status, 200);
        let last = follow(&server, &job).await.pop().unwrap();
        assert_eq!(last["status"], "done", "{last}");
        assert_eq!(last["outputName"], expected);
        assert_eq!(last["outputSize"], 9);
    }

    // Closing takes the copy that was sent, never what came out of it.
    let closed = server.http.delete(server.url(&job)).send().await.unwrap();
    assert_eq!(closed.status(), 200);
    assert_eq!(uploads(&server), 0);
    assert_eq!(results(&server), ["Café (2).mp4", "Café.mp4"]);
    assert_eq!(server.get(&format!("{job}/events")).await.status(), 404);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_an_offered_change_is_started() {
    let server = converter().await;
    let job = load(&server, "film.mkv").await;
    for (body, why) in [
        (json!({}), "That is not a format this tool offers."),
        (
            json!({ "target": "../mp4" }),
            "That is not a format this tool offers.",
        ),
        (
            json!({ "target": "mkv" }),
            "That file is already in that format.",
        ),
    ] {
        let (status, answer) = server.post(&job, &body).await;
        assert_eq!((status, answer["error"].as_str()), (400, Some(why)));
    }
    let (status, _) = server
        .post("/api/convert/missing", &json!({ "target": "mp4" }))
        .await;
    assert_eq!(status, 404);
    assert!(runs(&server).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_ends_the_work_and_leaves_the_file_loaded() {
    let server = converter().await;
    let hold = server.root.join("hold");
    std::fs::write(&hold, "").unwrap();
    let job = load(&server, "film.mkv").await;
    server.post(&job, &json!({ "target": "mp4" })).await;
    until("ffmpeg starts", || runs(&server).len() == 1).await;
    let (status, answer) = server.post(&job, &json!({ "target": "mov" })).await;
    assert_eq!(status, 409, "{answer}");

    let (status, answer) = server.post(&format!("{job}/cancel"), &json!({})).await;
    assert_eq!((status, &answer["job"]["status"]), (200, &json!("ready")));
    assert!(!alive(&runs(&server)[0]), "ffmpeg is still going");
    assert!(results(&server).is_empty());

    // Straight into another format, with the first run barely gone.
    std::fs::remove_file(&hold).unwrap();
    let (status, _) = server.post(&job, &json!({ "target": "mov" })).await;
    assert_eq!(status, 200);
    let last = follow(&server, &job).await.pop().unwrap();
    assert_eq!(last["status"], "done", "{last}");
    assert_eq!(results(&server), ["film.mov"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_called_off_in_the_queue_never_runs() {
    let server = converter().await;
    let hold = server.root.join("hold");
    std::fs::write(&hold, "").unwrap();
    let (first, second) = (
        load(&server, "first.mkv").await,
        load(&server, "second.mkv").await,
    );
    server.post(&first, &json!({ "target": "mp4" })).await;
    server.post(&second, &json!({ "target": "mp4" })).await;
    until("ffmpeg starts", || runs(&server).len() == 1).await;
    // Twice in the queue by now, and still to be converted only once.
    server.post(&format!("{second}/cancel"), &json!({})).await;
    server.post(&second, &json!({ "target": "mov" })).await;

    std::fs::remove_file(&hold).unwrap();
    follow(&server, &first).await;
    follow(&server, &second).await;
    let third = load(&server, "third.mkv").await;
    server.post(&third, &json!({ "target": "mp4" })).await;
    follow(&server, &third).await;
    assert_eq!(results(&server), ["first.mp4", "second.mov", "third.mp4"]);
    assert_eq!(runs(&server).len(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failure_says_why_and_leaves_no_file() {
    let server = converter().await;
    std::fs::write(server.root.join("fail"), "").unwrap();
    let job = load(&server, "film.mkv").await;
    server.post(&job, &json!({ "target": "webm" })).await;
    let last = follow(&server, &job).await.pop().unwrap();
    assert_eq!(last["status"], "error");
    assert_eq!(
        last["error"],
        "This copy of ffmpeg was built without libvpx-vp9, which this conversion needs."
    );
    assert!(results(&server).is_empty());
    let playback = server.get(&format!("{job}/playback")).await;
    assert_eq!(playback.status(), 404);
    assert_eq!(body_of(playback).await["error"], "That file is not ready.");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_cannot_be_read_leaves_nothing_behind() {
    let server = converter().await;
    let (status, answer) = server.send("/api/convert", "film.mkv", b"noise").await;
    assert_eq!(status, 400);
    assert_eq!(
        answer["error"],
        "That file could not be read. It may be damaged, or not a video."
    );
    assert_eq!(uploads(&server), 0);
}
