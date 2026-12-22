//! Desktop shell for Pullbox.
//!
//! The web app is not rewritten in Rust: this shell opens a window on a page
//! that ships inside the bundle, starts the prebuilt Next.js standalone server
//! as a child process, and points the webview at it once it answers — retrying
//! that navigation, and explaining itself on that same page if it never works.
//! Rust owns the window, the lifetime of that child process, and — the one
//! piece of real logic down here — the BitTorrent engine in [`torrent`].

pub mod compress;
pub mod compress_presets;
pub mod deezer;
pub mod gallery;
pub mod hls;
pub mod jobs;
pub mod js;
pub mod lookup_cache;
pub mod lyrics;
pub mod music;
pub mod music_metadata;
pub mod musicbrainz;
pub mod net;
pub mod organize;
pub mod paths;
pub mod playback;
pub mod preferences;
pub mod probe_cache;
pub mod spawn;
pub mod tool_install;
pub mod tool_sources;
pub mod tools;
pub mod torrent;
pub mod torrent_files;
pub mod track_name;
pub mod validate;
pub mod version_pairs;
pub mod video_encoder;
pub mod youtube_versions;
pub mod zip;

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tauri::webview::PageLoadEvent;
use tauri::{Manager, RunEvent, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

/// An app launched from a file manager inherits a bare PATH, so the tools the
/// server shells out to (yt-dlp, gallery-dl, ffmpeg) would fail with ENOENT.
/// These are prepended to whatever the process did inherit.
///
/// Windows has no equivalent: its installers write their own directory into the
/// user's PATH, and a process started from Explorer does inherit that.
#[cfg(target_os = "macos")]
const TOOL_PATHS: &[&str] = &["/opt/homebrew/bin", "/usr/local/bin"];
#[cfg(target_os = "linux")]
const TOOL_PATHS: &[&str] = &["/usr/local/bin", "/var/lib/flatpak/exports/bin"];
#[cfg(target_os = "windows")]
const TOOL_PATHS: &[&str] = &[];

/// Fallback for the case where the launcher handed us no PATH at all.
#[cfg(unix)]
const FALLBACK_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";
#[cfg(windows)]
const FALLBACK_PATH: &str = r"C:\Windows\system32;C:\Windows";

/// How long the server is given to start answering before we give up.
const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);

/// How often the server is polled while waiting for it to come up.
const POLL_INTERVAL: Duration = Duration::from_millis(150);

/// How long one navigation to the server is given to produce a document before
/// it is tried again. A webview that drops a load reports nothing at all, so
/// the only way to notice is to stop waiting.
const NAVIGATION_TIMEOUT: Duration = Duration::from_secs(10);

/// How many times the webview is pointed at the server before giving up.
const NAVIGATION_ATTEMPTS: u32 = 3;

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

/// The last page the webview finished loading, written by the window's own
/// page-load events.
///
/// Without it the shell cannot tell a navigation that produced a document from
/// one the webview quietly dropped — the failure behind a window that opens
/// with correct chrome and an empty accessibility tree.
#[derive(Clone, Default)]
struct PageLoad(Arc<Mutex<Option<Url>>>);

impl PageLoad {
    fn set(&self, url: Option<Url>) {
        match self.0.lock() {
            Ok(mut guard) => *guard = url,
            Err(poisoned) => *poisoned.into_inner() = url,
        }
    }

    /// Whether the page that finished loading came from `target`'s host and
    /// port. The path is ignored, because the app routes on its own.
    fn came_from(&self, target: &Url) -> bool {
        let guard = match self.0.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard
            .as_ref()
            .is_some_and(|url| url.host_str() == target.host_str() && url.port() == target.port())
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

/// Builds the PATH handed to the child: the extra tool locations first, then
/// whatever this process inherited.
///
/// Split and joined through `std::env`, never around a literal separator: PATH
/// is delimited by `:` on Unix and `;` on Windows, and a hand-rolled `:` would
/// turn a Windows PATH into one nonsensical entry including the drive letters.
fn child_path() -> std::ffi::OsString {
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    let inherited = if inherited.is_empty() {
        std::ffi::OsString::from(FALLBACK_PATH)
    } else {
        inherited
    };

    let tools: Vec<PathBuf> = TOOL_PATHS.iter().map(PathBuf::from).collect();
    let mut parts = tools.clone();
    parts.extend(
        std::env::split_paths(&inherited)
            .filter(|part| !part.as_os_str().is_empty() && !tools.contains(part)),
    );

    // Joining only fails on a component that itself contains the separator,
    // which none of these can: they were parsed out of a PATH to begin with.
    std::env::join_paths(parts).unwrap_or(inherited)
}

/// CREATE_NO_WINDOW. Named here because the winapi crate is not a dependency
/// and a bare 0x08000000 at the call site says nothing.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The staged runtime keeps the host executable's extension: Windows will not
/// launch an `exec`-bit-less, extension-less file, and the stager names it to
/// match.
#[cfg(windows)]
const NODE_FILE: &str = "node.exe";
#[cfg(not(windows))]
const NODE_FILE: &str = "node";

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
        let candidate = resources.join("resources").join(NODE_FILE);
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    let candidate = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("resources")
        .join(NODE_FILE);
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
    // The platform's own video folder: ~/Movies on macOS, which is where this
    // app has always written, and the XDG or Known Folder equivalent elsewhere.
    // Falling back to the home directory keeps a machine with no such folder
    // configured working rather than refusing to start.
    let base = app
        .path()
        .video_dir()
        .or_else(|_| app.path().home_dir())
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    let dir = base.join("Pullbox");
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

    // `windows_subsystem = "windows"` in main.rs silences the console for this
    // process only. node.exe is a console-subsystem binary, so without this flag
    // Windows hands the child a console of its own and a black window sits next
    // to the app for as long as the server runs.
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);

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

/// Whether the server child is gone. No point waiting out a timeout for a
/// process that has already exited, or that was never managed.
fn server_died(child: &Mutex<Option<Child>>) -> bool {
    let Ok(mut guard) = child.lock() else {
        return true;
    };
    guard
        .as_mut()
        .is_none_or(|process| matches!(process.try_wait(), Ok(Some(_))))
}

/// Waits for the server to answer, and says which way it failed: a child that
/// exited on its own and one that is merely slow need different wording, and
/// the first is what the user actually hits when the bundle is broken.
fn wait_for_server(port: u16, child: &Mutex<Option<Child>>) -> Result<(), String> {
    let deadline = Instant::now() + STARTUP_TIMEOUT;
    while Instant::now() < deadline {
        if server_responds(port) {
            return Ok(());
        }
        if server_died(child) {
            return Err("the bundled server exited before it started listening".into());
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    Err(format!(
        "the bundled server did not answer within {} seconds",
        STARTUP_TIMEOUT.as_secs()
    ))
}

/// Opens the window on a page that ships inside the bundle, before anything
/// slow has been attempted.
///
/// The window used to be created only once the server answered, which left a
/// cold start with nothing on screen and gave a dropped navigation nowhere to
/// fall back to: the webview had never loaded a document, and a release build
/// has no reload button. Loading a local page first also proves the webview
/// itself works, so a later empty window can only be the navigation.
fn open_window(app: &tauri::AppHandle) -> tauri::Result<(WebviewWindow, PageLoad, Url)> {
    let load = PageLoad::default();
    let watch = load.clone();

    let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("Pullbox")
        .inner_size(1100.0, 820.0)
        .min_inner_size(420.0, 600.0)
        .background_color(WINDOW_BACKGROUND)
        .on_page_load(move |_window, payload| {
            if matches!(payload.event(), PageLoadEvent::Finished) {
                watch.set(Some(payload.url().clone()));
            }
        })
        .build()?;

    let status = window.url()?;
    Ok((window, load, status))
}

/// Points the window at the server, then checks that it actually produced a
/// page, and tries again if it did not.
fn show_app(
    window: &WebviewWindow,
    load: &PageLoad,
    port: u16,
    child: &Mutex<Option<Child>>,
) -> Result<(), String> {
    let url: Url = format!("http://127.0.0.1:{port}/")
        .parse()
        .expect("loopback url is well formed");

    for attempt in 1..=NAVIGATION_ATTEMPTS {
        load.set(None);
        window
            .navigate(url.clone())
            .map_err(|error| format!("could not point the window at the server: {error}"))?;

        let deadline = Instant::now() + NAVIGATION_TIMEOUT;
        while Instant::now() < deadline {
            if load.came_from(&url) {
                return Ok(());
            }
            if server_died(child) {
                return Err("the server stopped while the window was loading it".into());
            }
            std::thread::sleep(POLL_INTERVAL);
        }

        eprintln!(
            "pullbox: the window did not load the server (attempt {attempt} of {NAVIGATION_ATTEMPTS})"
        );
    }

    Err("the window could not load the server".into())
}

/// Puts the status page back in front of the user with the reason in the
/// fragment. A blank window that explains nothing is the defect this prevents.
fn show_failure(window: &WebviewWindow, status: &Url, reason: &str) {
    let mut url = status.clone();
    url.set_fragment(Some(reason));
    if let Err(error) = window.navigate(url) {
        eprintln!("pullbox: could not show the startup error: {error}");
    }
}

fn start(app: &tauri::AppHandle, window: &WebviewWindow, load: &PageLoad) -> Result<(), String> {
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
    if let Err(reason) = wait_for_server(port, &process.0) {
        process.shutdown();
        return Err(reason);
    }

    show_app(window, load, port, &process.0)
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

/// Asks GitHub whether a newer Pullbox exists and, with the user's consent,
/// installs it and restarts into it.
///
/// This lives in Rust rather than in the web app deliberately. The updater
/// earns its keep precisely when a release shipped broken — and the releases
/// that shipped broken were ones whose bundled server would not start, so the
/// page that a JavaScript updater would run on never loads. Down here it still
/// runs, and can carry the fix. It also keeps the webview, which is an
/// http://127.0.0.1 origin, from needing permission to install software.
///
/// Every failure is written to stderr and dropped: being offline, or behind a
/// proxy that blocks GitHub, must never be the reason the app will not open.
#[cfg(not(debug_assertions))]
fn check_for_update(app: &tauri::AppHandle) {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
    use tauri_plugin_updater::UpdaterExt;

    let handle = app.clone();
    let spawned = std::thread::Builder::new()
        .name("pullbox-updater".into())
        .spawn(move || {
            let updater = match handle.updater() {
                Ok(updater) => updater,
                Err(error) => {
                    eprintln!("pullbox: no updater: {error}");
                    return;
                }
            };

            let found = match tauri::async_runtime::block_on(updater.check()) {
                Ok(found) => found,
                Err(error) => {
                    eprintln!("pullbox: could not check for updates: {error}");
                    return;
                }
            };

            let Some(update) = found else {
                return;
            };

            // Worth saying out loud: the whole app comes down again, server and
            // node runtime included, because that is what the bundle holds.
            let agreed = handle
                .dialog()
                .message(format!(
                    "Pullbox {} is available. It downloads in full, some 65 MB, \
                     and Pullbox restarts once it is in place.",
                    update.version
                ))
                .title("An update is ready")
                .buttons(MessageDialogButtons::OkCancelCustom(
                    "Install and restart".into(),
                    "Not now".into(),
                ))
                .blocking_show();

            if !agreed {
                return;
            }

            if let Err(error) =
                tauri::async_runtime::block_on(update.download_and_install(|_, _| {}, || {}))
            {
                eprintln!("pullbox: could not install the update: {error}");
                handle
                    .dialog()
                    .message(format!("The update could not be installed: {error}"))
                    .title("Update failed")
                    .blocking_show();
                return;
            }

            handle.restart();
        });

    if let Err(error) = spawned {
        eprintln!("pullbox: could not watch for updates: {error}");
    }
}

#[cfg(debug_assertions)]
fn check_for_update(_app: &tauri::AppHandle) {}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let (window, load, status) = open_window(app.handle())?;
            let handle = app.handle().clone();

            // Starting the server has to happen off the main thread: blocking
            // it here would freeze the window that was just opened, and the
            // event loop it needs in order to paint has not started yet.
            let spawned = std::thread::Builder::new()
                .name("pullbox-startup".into())
                .spawn({
                    let window = window.clone();
                    let status = status.clone();
                    move || {
                        if let Err(reason) = start(&handle, &window, &load) {
                            eprintln!("pullbox: startup failed: {reason}");
                            show_failure(&window, &status, &reason);
                        }
                    }
                });

            if let Err(error) = spawned {
                let reason = format!("could not start the startup thread: {error}");
                eprintln!("pullbox: startup failed: {reason}");
                show_failure(&window, &status, &reason);
            }

            check_for_update(app.handle());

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
