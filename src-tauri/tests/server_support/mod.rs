//! The app's own server on a port of its own, over folders nobody else uses
//! and stubs in place of the tools.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use pullbox_lib::jobs::Roots;
use pullbox_lib::server::{self, App, Config};
use serde_json::Value;

pub const DEV_ORIGIN: &str = "http://localhost:5173";

pub struct Running {
    #[allow(dead_code)]
    pub app: Arc<App>,
    pub root: PathBuf,
    pub base: String,
    pub http: reqwest::Client,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Running {
    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    #[allow(dead_code)]
    pub fn downloads(&self) -> PathBuf {
        self.root.join("downloads")
    }

    pub async fn get(&self, path: &str) -> reqwest::Response {
        self.http.get(self.url(path)).send().await.unwrap()
    }

    pub async fn post(&self, path: &str, body: &Value) -> (u16, Value) {
        let response = self
            .http
            .post(self.url(path))
            .body(body.to_string())
            .send()
            .await
            .unwrap();
        (response.status().as_u16(), json(response).await)
    }

    /// Asks for the only download there is until `settled` accepts it.
    #[allow(dead_code)]
    pub async fn job(&self, settled: impl Fn(&Value) -> bool) -> Value {
        for _ in 0..400 {
            let job = json(self.get("/api/jobs").await).await["jobs"][0].take();
            if settled(&job) {
                return job;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("the download never got there");
    }
}

pub async fn json(response: reqwest::Response) -> Value {
    serde_json::from_str(&response.text().await.unwrap()).unwrap()
}

/// `prepare` runs before the server reads its folders, and answers with the
/// yt-dlp to use.
pub async fn start(prepare: impl FnOnce(&Path) -> String) -> Running {
    let root = std::env::temp_dir().join(format!("pullbox-server-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(root.join("downloads")).unwrap();
    let ytdlp = prepare(&root);

    let config = Config {
        downloads: Roots {
            root: root.join("downloads"),
            retention: false,
        },
        compress_root: root.join("compressed"),
        torrent_root: root.join("torrents"),
        ytdlp,
        gallery: "pullbox-no-such-tool".into(),
        ffmpeg: "pullbox-no-such-tool".into(),
        ffprobe: "pullbox-no-such-tool".into(),
        cookies: None,
        contact: None,
    };
    let app = App::new(config);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let page: server::Page = Box::new(|path| {
        (path == "/index.html").then(|| (b"<p>Pullbox</p>".to_vec(), "text/html".to_string()))
    });
    tokio::spawn(server::serve(
        Arc::clone(&app),
        listener,
        page,
        Some(DEV_ORIGIN.to_string()),
    ));
    Running {
        app,
        root,
        base,
        http: reqwest::Client::new(),
    }
}

/// A shell script that can be run, under a name of its own.
#[cfg(unix)]
#[allow(dead_code)]
pub fn script(root: &Path, body: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let path = root.join("yt-dlp");
    std::fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.to_string_lossy().into_owned()
}
