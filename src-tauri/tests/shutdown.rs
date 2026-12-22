//! Quitting. On its own because it is for good: once the app has said it is
//! going down, this process starts no further tools.
#![cfg(unix)]

mod server_support;

use serde_json::json;
use server_support::{Tools, alive, ffmpeg, ffprobe, script, start, until};

#[tokio::test(flavor = "multi_thread")]
async fn what_is_running_ends_with_the_app() {
    let server = start(|root| {
        std::fs::write(root.join("hold"), "").unwrap();
        Tools {
            ytdlp: script(
                root,
                "yt-dlp",
                &format!(
                    r#"for arg in "$@"; do
  [ "$arg" = "-J" ] && {{ printf '{{"title":"A clip"}}'; exit 0; }}
done
echo $$ >> "{}/runs"
exec sleep 60
"#,
                    root.display()
                ),
            ),
            ffmpeg: ffmpeg(root),
            ffprobe: ffprobe(root),
        }
    })
    .await;

    let (status, _) = server
        .post(
            "/api/jobs",
            &json!({ "url": "https://youtu.be/dQw4w9WgXcQ" }),
        )
        .await;
    assert_eq!(status, 201);
    let (_, loaded) = server.send("/api/convert", "film.mkv", b"a film").await;
    let id = loaded["job"]["id"].as_str().unwrap();
    let (status, _) = server
        .post(&format!("/api/convert/{id}"), &json!({ "target": "mp4" }))
        .await;
    assert_eq!(status, 200);

    let runs = || std::fs::read_to_string(server.root.join("runs")).unwrap_or_default();
    until("both tools start", || runs().lines().count() == 2).await;
    assert!(runs().lines().all(alive));

    server.app.shutdown().await;
    assert!(!runs().lines().any(alive), "a tool outlived the app");
    // Nothing on disk remembers a loaded file, so its copy goes too.
    let work = server.root.join("converted/.work");
    assert_eq!(std::fs::read_dir(work).unwrap().count(), 0);
}
