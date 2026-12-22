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

    /// Hands a video to a tool, the way the page does.
    #[allow(dead_code)]
    pub async fn send(&self, tool: &str, name: &str, bytes: &'static [u8]) -> (u16, Value) {
        let response = self
            .http
            .post(self.url(tool))
            .header("content-type", "video/x-matroska")
            .header("x-pullbox-filename", name)
            .body(bytes)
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

/// The tools a test stands in for. The rest are not there to be found.
pub struct Tools {
    pub ytdlp: String,
    pub ffmpeg: String,
    pub ffprobe: String,
}

impl Default for Tools {
    fn default() -> Self {
        let missing = || "pullbox-no-such-tool".to_string();
        Self {
            ytdlp: missing(),
            ffmpeg: missing(),
            ffprobe: missing(),
        }
    }
}

/// `prepare` runs before the server reads its folders.
pub async fn start(prepare: impl FnOnce(&Path) -> Tools) -> Running {
    let root = std::env::temp_dir().join(format!("pullbox-server-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(root.join("downloads")).unwrap();
    let tools = prepare(&root);

    let config = Config {
        downloads: Roots {
            root: root.join("downloads"),
            retention: false,
        },
        compress_root: root.join("compressed"),
        convert_root: root.join("converted"),
        torrent_root: root.join("torrents"),
        ytdlp: tools.ytdlp,
        gallery: "pullbox-no-such-tool".into(),
        ffmpeg: tools.ffmpeg,
        ffprobe: tools.ffprobe,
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

/// A shell script that can be run, under the name given.
#[cfg(unix)]
#[allow(dead_code)]
pub fn script(root: &Path, name: &str, body: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let path = root.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.to_string_lossy().into_owned()
}

/// ffprobe finding an MKV with H.264 and AAC in it, ten seconds long, unless
/// what was sent says otherwise.
#[cfg(unix)]
#[allow(dead_code)]
pub fn ffprobe(root: &Path) -> String {
    script(
        root,
        "ffprobe",
        r#"for last; do :; done
if [ "$(cat "$last")" != "a film" ]; then
  echo "$last: Invalid data found when processing input" >&2; exit 1
fi
printf '%s' '{"format":{"format_name":"matroska,webm","duration":"10"},"streams":[
  {"index":0,"codec_type":"video","codec_name":"h264","pix_fmt":"yuv420p","width":1280,"height":720},
  {"index":1,"codec_type":"audio","codec_name":"aac","channels":2}]}'
"#,
    )
}

/// ffmpeg reaching the halfway mark, then waiting for as long as `hold` is in
/// the test's folder. Each run leaves its process id in `runs`.
#[cfg(unix)]
#[allow(dead_code)]
pub fn ffmpeg(root: &Path) -> String {
    let here = root.display();
    script(
        root,
        "ffmpeg",
        &format!(
            r#"for last; do :; done
printf half > "$last"
echo out_time_us=5000000
echo $$ >> "{here}/runs"
while [ -e "{here}/hold" ]; do sleep 0.02; done
if [ -e "{here}/fail" ]; then
  echo "Unknown encoder 'libvpx-vp9'" >&2; echo "Encoder not found" >&2; exit 1
fi
printf converted > "$last"
"#
        ),
    )
}

#[cfg(unix)]
#[allow(dead_code)]
pub fn alive(pid: &str) -> bool {
    std::process::Command::new("kill")
        .args(["-0", pid.trim()])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

/// Waits for something another thread or process is about to do.
#[allow(dead_code)]
pub async fn until(what: &str, ready: impl Fn() -> bool) {
    for _ in 0..400 {
        if ready() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("{what}: never happened");
}
