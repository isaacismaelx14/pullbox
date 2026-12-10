//! Desktop shell for Pullbox.
//!
//! The web app is not rewritten in Rust: this shell starts the prebuilt
//! Next.js standalone server as a child process, waits until it answers, and
//! then points a native webview at it. Rust owns the window, the lifetime of
//! that child process, and — the one piece of real logic down here — the
//! BitTorrent engine in [`torrent`].

pub mod torrent;

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tauri::{Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};

/// A macOS app launched from Finder inherits a bare PATH, so the tools the
/// server shells out to (yt-dlp, gallery-dl, ffmpeg) would fail with ENOENT.
/// These are prepended to whatever the process did inherit.
const TOOL_PATHS: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];

/// Fallback for the case where the launcher handed us no PATH at all.
const FALLBACK_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

/// How long the server is given to start answering before we give up.
const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);

/// How often the server is polled while waiting for it to come up.
const POLL_INTERVAL: Duration = Duration::from_millis(150);

const WINDOW_BACKGROUND: tauri::window::Color = tauri::window::Color(0x0a, 0x0b, 0x0c, 0xff);

/// Owns the Next.js child process so it can be killed exactly once, from
/// whichever path ends the app first (window close, Cmd+Q, or a failed start).
struct ServerProcess(Mutex<Option<Child>>);

impl ServerProcess {
    fn new(child: Child) -> Self {
        Self(Mutex::new(Some(child)))
    }

    fn shutdown(&self) {
        // A poisoned mutex still has to release the port, so take the guard either way.
        let mut guard = match self.0.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some(mut child) = guard.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for ServerProcess {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Asks the OS for an unused loopback port, then releases it so the child can
/// bind it. Port 3000 is frequently taken on a developer machine.
fn reserve_port() -> std::io::Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    drop(listener);
    Ok(port)
}

/// Builds the PATH handed to the child: the Homebrew locations first, then
/// whatever this process inherited.
fn child_path() -> String {
    let inherited = std::env::var("PATH").unwrap_or_default();
    let inherited = if inherited.trim().is_empty() {
        FALLBACK_PATH.to_string()
    } else {
        inherited
    };

    let mut parts: Vec<&str> = TOOL_PATHS.to_vec();
    parts.extend(
        inherited
            .split(':')
            .filter(|part| !part.is_empty() && !TOOL_PATHS.contains(part)),
    );
    parts.join(":")
}

/// Locates the bundled `node` runtime.
///
/// It ships as a resource rather than a Tauri `externalBin` on purpose. External
/// binaries are placed in `Contents/MacOS/`, the directory macOS reserves for an
/// app's own executable, and anything launched from there inherits the bundle's
/// identity: the server child appeared as a second Dock tile and swallowed Apple
/// events addressed to the app. `Contents/Resources/` carries no such identity.
///
/// A bare `cargo build` does not stage resources, so the source tree is tried too.
fn sidecar_node(app: &tauri::AppHandle) -> Option<PathBuf> {
    if let Ok(resources) = app.path().resource_dir() {
        let candidate = resources.join("resources/node");
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    let candidate = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("resources")
        .join("node");
    candidate.is_file().then_some(candidate)
}

/// Locates the bundled Next.js standalone output.
fn server_dir(app: &tauri::AppHandle) -> Option<PathBuf> {
    if let Ok(resources) = app.path().resource_dir() {
        let candidate = resources.join("resources/server");
        if candidate.join("server.js").is_file() {
            return Some(candidate);
        }
    }

    let candidate = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/server");
    candidate.join("server.js").is_file().then_some(candidate)
}

/// `.downloads` resolves against the process working directory, which is
/// meaningless inside a bundle. Setting an explicit directory also turns the
/// server's retention sweep off, which is what we want: a folder the user owns
/// must never be emptied on a timer.
fn output_dir(app: &tauri::AppHandle) -> std::io::Result<PathBuf> {
    let home = app
        .path()
        .home_dir()
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    let dir = home.join("Movies").join("Pullbox");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Keeps the tokio runtime the BitTorrent engine lives on alive for as long as
/// the process, and carries the loopback address and token the Next.js server
/// needs in order to drive it.
struct TorrentEngine {
    runtime: tokio::runtime::Runtime,
    running: torrent::Running,
}

/// Brings the engine up before the server child is spawned, because the child
/// is told where to find it through its environment.
///
/// A failure here is not fatal: the other four tools do not involve BitTorrent,
/// so the app starts without the engine and the Torrent panel says so.
fn start_torrent_engine(app: &tauri::AppHandle) -> Option<TorrentEngine> {
    let home = app.path().home_dir().ok()?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("pullbox-torrent")
        .build()
        .inspect_err(|error| eprintln!("pullbox: no torrent runtime: {error}"))
        .ok()?;

    let (running, server) = runtime
        .block_on(torrent::serve(torrent::default_output_dir(&home)))
        .inspect_err(|error| eprintln!("pullbox: torrent engine did not start: {error:#}"))
        .ok()?;
    runtime.spawn(server);

    Some(TorrentEngine { runtime, running })
}

fn spawn_server(
    node: &Path,
    server_dir: &Path,
    port: u16,
    output_dir: &Path,
    torrent: Option<&TorrentEngine>,
) -> std::io::Result<Child> {
    let mut command = Command::new(node);

    if let Some(engine) = torrent {
        // Without these two the Torrent tool reports the engine as unavailable
        // rather than guessing at a port.
        command
            .env("PULLBOX_TORRENT_API", engine.running.base_url())
            .env("PULLBOX_TORRENT_TOKEN", &engine.running.token);
    }

    command
        .arg(server_dir.join("server.js"))
        .current_dir(server_dir)
        // Next's standalone server defaults to 0.0.0.0; keep it on loopback.
        .env("HOSTNAME", "127.0.0.1")
        .env("PORT", port.to_string())
        .env("NODE_ENV", "production")
        .env("PATH", child_path())
        .env("PULLBOX_OUTPUT_DIR", output_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
}

/// One HTTP request over a raw socket. Any well-formed status line means the
/// server is listening and serving, which is all we are waiting for.
fn server_responds(port: u16) -> bool {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = TcpStream::connect_timeout(&address, Duration::from_millis(500)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));

    let request = format!(
        "GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nAccept: */*\r\n\r\n"
    );
    if stream.write_all(request.as_bytes()).is_err() {
        return false;
    }

    let mut head = [0u8; 16];
    let mut filled = 0;
    while filled < head.len() {
        match stream.read(&mut head[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(_) => return false,
        }
    }

    head[..filled].starts_with(b"HTTP/1.")
}

fn wait_for_server(port: u16, child: &Mutex<Option<Child>>) -> bool {
    let deadline = Instant::now() + STARTUP_TIMEOUT;
    while Instant::now() < deadline {
        if server_responds(port) {
            return true;
        }
        // No point waiting out the timeout if the server already died.
        if let Ok(mut guard) = child.lock()
            && let Some(process) = guard.as_mut()
            && matches!(process.try_wait(), Ok(Some(_)))
        {
            return false;
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    false
}

fn open_app_window(app: &tauri::AppHandle, port: u16) -> tauri::Result<()> {
    let url = format!("http://127.0.0.1:{port}")
        .parse()
        .expect("loopback url is well formed");

    // The window is built only once the server answers. Creating it earlier
    // would make the webview load a connection-refused page that `show()`
    // would then reveal.
    WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url))
        .title("Pullbox")
        .inner_size(1100.0, 820.0)
        .min_inner_size(420.0, 600.0)
        .background_color(WINDOW_BACKGROUND)
        .visible(false)
        .build()?
        .show()
}

/// Shown instead of an empty window when the server never came up.
fn open_error_window(app: &tauri::AppHandle) -> tauri::Result<()> {
    WebviewWindowBuilder::new(app, "startup-error", WebviewUrl::App("index.html".into()))
        .title("Pullbox")
        .inner_size(560.0, 420.0)
        .min_inner_size(420.0, 320.0)
        .background_color(WINDOW_BACKGROUND)
        .build()
        .map(|_| ())
}

fn start(app: &tauri::AppHandle) -> Result<(), String> {
    let node = sidecar_node(app).ok_or("the bundled node runtime is missing")?;
    let server_dir = server_dir(app).ok_or("the bundled server resources are missing")?;
    let output_dir =
        output_dir(app).map_err(|error| format!("could not create the output folder: {error}"))?;
    let port = reserve_port().map_err(|error| format!("could not reserve a port: {error}"))?;

    let torrent_engine = start_torrent_engine(app);

    let child = spawn_server(
        &node,
        &server_dir,
        port,
        &output_dir,
        torrent_engine.as_ref(),
    )
    .map_err(|error| format!("could not start the server: {error}"))?;
    app.manage(ServerProcess::new(child));
    if let Some(engine) = torrent_engine {
        app.manage(engine);
    }
    install_signal_handlers(app);

    let process = app.state::<ServerProcess>();
    if !wait_for_server(port, &process.0) {
        process.shutdown();
        return Err("the server did not start within 30 seconds".into());
    }

    open_app_window(app, port).map_err(|error| format!("could not open the window: {error}"))
}

/// Kills the server child. Tauri's own exit events do not fire for a signal, so
/// before this existed `kill` on the app left the node process running and
/// holding its port — the reason the signal handler below is here at all.
fn stop_children(app: &tauri::AppHandle) {
    if let Some(process) = app.try_state::<ServerProcess>() {
        process.shutdown();
    }
}

/// SIGINT, SIGTERM and SIGHUP bypass Tauri's event loop entirely, so the child
/// outlives the app unless something reaps it here. Runs on its own thread with
/// a single-threaded runtime of its own, so it does not depend on the torrent
/// engine having started.
#[cfg(unix)]
fn install_signal_handlers(app: &tauri::AppHandle) {
    use tokio::signal::unix::{SignalKind, signal};

    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("pullbox-signals".into())
        .spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            runtime.block_on(async move {
                let (Ok(mut interrupt), Ok(mut terminate), Ok(mut hangup)) = (
                    signal(SignalKind::interrupt()),
                    signal(SignalKind::terminate()),
                    signal(SignalKind::hangup()),
                ) else {
                    return;
                };
                tokio::select! {
                    _ = interrupt.recv() => {}
                    _ = terminate.recv() => {}
                    _ = hangup.recv() => {}
                }
                stop_children(&app);
                // The torrent sessions are left to die with the process: they
                // keep no database, and every finished piece is already on
                // disk, so there is no state that needs unwinding.
                std::process::exit(0);
            });
        });

    if let Err(error) = spawned {
        eprintln!("pullbox: could not watch for signals: {error}");
    }
}

#[cfg(not(unix))]
fn install_signal_handlers(_app: &tauri::AppHandle) {}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .setup(|app| {
            if let Err(error) = start(app.handle()) {
                eprintln!("pullbox: startup failed: {error}");
                open_error_window(app.handle())?;
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("failed to build the Pullbox desktop shell");

    app.run(|app, event| {
        if matches!(event, RunEvent::ExitRequested { .. } | RunEvent::Exit) {
            stop_children(app);
            // This callback runs on the main thread, outside any runtime, so
            // blocking on the engine's own runtime here is safe.
            if let Some(engine) = app.try_state::<TorrentEngine>() {
                engine.runtime.block_on(engine.running.engine.shutdown());
            }
        }
    });
}
