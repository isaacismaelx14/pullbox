//! The app's server, asked over HTTP the way the window asks it.

mod server_support;

use serde_json::json;
use server_support::{DEV_ORIGIN, Tools, json as body_of, start};

fn no_tool(_: &std::path::Path) -> Tools {
    Tools::default()
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_window_is_answered() {
    let server = start(no_tool).await;
    let ask = async |name: &str, value: &str| {
        server
            .http
            .get(server.url("/api/preferences"))
            .header(name, value)
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    };

    assert_eq!(ask("origin", &server.base).await, 200);
    assert_eq!(ask("origin", DEV_ORIGIN).await, 200);
    assert_eq!(ask("origin", "https://example.com").await, 403);
    assert_eq!(ask("origin", "null").await, 403);
    // A name an attacker points at 127.0.0.1 arrives as the host.
    assert_eq!(ask("host", "example.com").await, 403);
    // An <img> on another site carries no origin at all.
    assert_eq!(ask("sec-fetch-site", "cross-site").await, 403);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_page_and_the_routes_share_an_address() {
    let server = start(no_tool).await;

    let page = server.get("/").await;
    assert_eq!(page.status(), 200);
    assert_eq!(page.headers()["content-type"], "text/html");
    assert_eq!(page.text().await.unwrap(), "<p>Pullbox</p>");

    assert_eq!(server.get("/missing.js").await.status(), 404);
    let unknown = server.get("/api/missing").await;
    assert_eq!(unknown.status(), 404);
    assert_eq!(body_of(unknown).await, json!({ "error": "Unknown route." }));
}

#[tokio::test(flavor = "multi_thread")]
async fn preferences_are_written_and_read_back() {
    let server = start(no_tool).await;
    let put = async |body: &str| {
        server
            .http
            .put(server.url("/api/preferences"))
            .body(body.to_string())
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    };

    assert_eq!(put(r#"{"focus":"music"}"#).await, 200);
    let held = body_of(server.get("/api/preferences").await).await;
    assert_eq!(held, json!({ "focus": "music" }));

    assert_eq!(put(r#"{"focus":"painting"}"#).await, 400);
    assert_eq!(put("{}").await, 400);
    assert_eq!(put("not json").await, 400);
    let held = body_of(server.get("/api/preferences").await).await;
    assert_eq!(held, json!({ "focus": "music" }));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_file_is_saved_under_its_own_name_and_deleted() {
    let server = start(|root| {
        let dir = root.join("downloads/adopted");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("café.zip"), b"0123456789").unwrap();
        no_tool(root)
    })
    .await;

    let whole = server.get("/api/jobs/adopted/file").await;
    assert_eq!(whole.status(), 200);
    assert_eq!(
        whole.headers()["content-disposition"],
        "attachment; filename*=UTF-8''caf%C3%A9.zip"
    );
    assert_eq!(whole.bytes().await.unwrap().as_ref(), b"0123456789");

    assert_eq!(server.get("/api/jobs/other/file").await.status(), 404);

    let gone = server
        .http
        .delete(server.url("/api/jobs/adopted"))
        .send()
        .await
        .unwrap();
    assert_eq!(gone.status(), 200);
    assert!(!server.downloads().join("adopted").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_upload_leaves_nothing_behind() {
    let server = start(no_tool).await;
    let send = async |content_type: &str, body: &'static [u8]| {
        let response = server
            .http
            .post(server.url("/api/compress"))
            .header("content-type", content_type)
            .body(body)
            .send()
            .await
            .unwrap();
        response.status().as_u16()
    };

    assert_eq!(send("text/plain", b"words").await, 415);
    assert_eq!(send("video/mp4", b"").await, 400);
    // Nothing here can read it, so it cannot be analysed.
    assert_eq!(send("video/mp4", b"not a video").await, 400);

    let left: Vec<_> = std::fs::read_dir(server.root.join("compressed"))
        .map(|found| {
            found
                .flatten()
                .filter(|entry| entry.path().is_dir())
                .collect()
        })
        .unwrap_or_default();
    assert!(left.is_empty(), "{left:?}");
    let listed = body_of(server.get("/api/compress").await).await;
    assert_eq!(listed, json!({ "jobs": [] }));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_refuses_what_it_cannot_ask_for() {
    let server = start(no_tool).await;
    let video = "https://youtu.be/dQw4w9WgXcQ";
    for body in [
        json!({}),
        json!({ "url": "https://example.com/video" }),
        json!({ "url": video, "itemNums": [0] }),
        json!({ "url": video, "itemNums": [1.5] }),
        json!({ "url": video, "itemNums": ["1 --exec"] }),
        json!({ "url": video, "clipStart": "0:10", "clipEnd": "0:05" }),
    ] {
        let (status, answer) = server.post("/api/jobs", &body).await;
        assert_eq!(status, 400, "{body}");
        assert!(answer["error"].is_string(), "{body}");
    }
    let listed = body_of(server.get("/api/jobs").await).await;
    assert_eq!(listed, json!({ "jobs": [] }));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_torrent_is_named_by_its_hash_and_nothing_else() {
    let server = start(no_tool).await;
    let (status, answer) = server
        .post("/api/torrent/preview", &json!({ "url": "magnet:?dn=x" }))
        .await;
    assert_eq!(status, 400);
    assert_eq!(
        answer["error"],
        "That magnet link carries no BitTorrent info hash."
    );

    let (status, _) = server
        .post("/api/torrent/..%2F..%2Fetc/reveal", &json!({}))
        .await;
    assert_eq!(status, 400);

    let unheld = format!("/api/torrent/{}/sharing", "a".repeat(40));
    let (status, _) = server.post(&unheld, &json!({ "sharing": "yes" })).await;
    assert_eq!(status, 400);
}

/// The stub stands in for a whole download: the probe, the progress lines, and
/// the file left in the folder the template names.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_download_is_followed_from_start_to_finish() {
    let server = start(|root| {
        let ytdlp = server_support::script(
            root,
            "yt-dlp",
            r#"template=""; take=""
for arg in "$@"; do
  [ "$arg" = "-J" ] && { printf '{"title":"A clip","duration":3}'; exit 0; }
  [ -n "$take" ] && { template="$arg"; take=""; }
  [ "$arg" = "-o" ] && take=yes
done
printf 'bytes' > "$(dirname "$template")/A clip.mp3"
"#,
        );
        Tools {
            ytdlp,
            ..Tools::default()
        }
    })
    .await;

    let mut events = server.get("/api/jobs/events").await;
    let (status, created) = server
        .post(
            "/api/jobs",
            &json!({ "url": "https://youtu.be/dQw4w9WgXcQ", "quality": "mp3" }),
        )
        .await;
    assert_eq!(status, 201, "{created}");
    let id = created["job"]["id"].as_str().unwrap().to_string();

    let done = server
        .job(|job| matches!(job["status"].as_str(), Some("done" | "error")))
        .await;
    assert_eq!(done["status"], "done", "{done}");
    assert_eq!(done["fileName"], "A clip.mp3");
    assert!(done.get("filePath").is_none(), "a path left the app");

    let mut told = String::new();
    while !told.contains(r#""status":"done""#) {
        let chunk = tokio::time::timeout(std::time::Duration::from_secs(5), events.chunk())
            .await
            .expect("the end is announced")
            .unwrap()
            .unwrap();
        told.push_str(&String::from_utf8_lossy(&chunk));
    }
    assert!(told.contains(&id));

    let file = server.get(&format!("/api/jobs/{id}/file")).await;
    assert_eq!(file.bytes().await.unwrap().as_ref(), b"bytes");
}
