//! Quitting. On its own because it is for good: once the app has said it is
//! going down, this process starts no further tools.
#![cfg(unix)]

mod server_support;

use serde_json::json;
use server_support::{script, start};

#[tokio::test(flavor = "multi_thread")]
async fn a_download_ends_with_the_app() {
    let server = start(|root| {
        let pid = root.join("pid");
        script(
            root,
            &format!(
                r#"for arg in "$@"; do
  [ "$arg" = "-J" ] && {{ printf '{{"title":"A clip"}}'; exit 0; }}
done
echo $$ > "{}"
exec sleep 60
"#,
                pid.display()
            ),
        )
    })
    .await;
    let (status, _) = server
        .post(
            "/api/jobs",
            &json!({ "url": "https://youtu.be/dQw4w9WgXcQ" }),
        )
        .await;
    assert_eq!(status, 201);

    let mut pid = String::new();
    for _ in 0..400 {
        pid = std::fs::read_to_string(server.root.join("pid")).unwrap_or_default();
        if pid.ends_with('\n') {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let alive = || {
        std::process::Command::new("kill")
            .args(["-0", pid.trim()])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    };
    assert!(!pid.trim().is_empty() && alive(), "the download is running");

    server.app.shutdown().await;
    assert!(!alive(), "the download outlived the app");
}
