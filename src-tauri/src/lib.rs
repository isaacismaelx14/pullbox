//! Pullbox, the desktop app.
//!
//! One process: the window, and behind it the [`server`] the window's page
//! talks to, on a loopback port picked at launch. Everything the app does with
//! a file or a link lives in the modules below, and the page only shows it.

pub mod compress;
pub mod compress_presets;
pub mod convert;
pub mod convert_formats;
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
pub mod saved_lyrics;
pub mod server;
pub mod spawn;
pub mod tool_install;
pub mod tool_sources;
pub mod tools;
pub mod torrent;
pub mod torrent_files;
pub mod track_name;
pub mod upload;
pub mod validate;
pub mod version_pairs;
pub mod video_encoder;
pub mod youtube_versions;
pub mod zip;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tauri::webview::PageLoadEvent;
use tauri::{Manager, RunEvent, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

use server::{App, Config};

/// An app launched from a file manager inherits a bare PATH, so the tools
/// this app runs (yt-dlp, gallery-dl, ffmpeg) would not be found.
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

/// How long the window is given to load the page before it is pointed at it
/// again. A webview that drops a load reports nothing at all, so the only way
/// to notice is to stop waiting.
const NAVIGATION_TIMEOUT: Duration = Duration::from_secs(10);

/// How many times it is pointed there again before it is left alone.
const NAVIGATION_RETRIES: u32 = 2;

/// Where the server listens while the interface is served by Vite, whose proxy
/// names the same number.
const DEV_PORT: u16 = 5174;

const WINDOW_BACKGROUND: tauri::window::Color = tauri::window::Color(0x0a, 0x0b, 0x0c, 0xff);

/// The PATH the tools are looked for on: the extra locations first, then
/// whatever this process inherited.
///
/// Split and joined through `std::env`, never around a literal separator: PATH
/// is delimited by `:` on Unix and `;` on Windows, and a hand-rolled `:` would
/// turn a Windows PATH into one nonsensical entry including the drive letters.
fn tool_path() -> std::ffi::OsString {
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

/// Puts the tools on this process's own PATH, which every child inherits: the
/// folder the app installs into, then the package managers', then the rest.
fn find_tools() {
    let path = tools::path_with_tools_dir(&tool_path().to_string_lossy(), &tools::tools_dir());
    // SAFETY: called first thing in `run`, before any other thread exists, and
    // the environment is never written again after it.
    unsafe { std::env::set_var("PATH", path) };
}

fn env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// Where downloads go. Naming a folder also turns the registry's retention
/// sweep off, which is what we want: a folder the user owns must never be
/// emptied on a timer.
fn output_dir(app: &tauri::AppHandle) -> std::io::Result<PathBuf> {
    let dir = match env("PULLBOX_OUTPUT_DIR") {
        Some(named) => PathBuf::from(named),
        // The platform's own video folder: ~/Movies on macOS, which is where
        // this app has always written, and the XDG or Known Folder equivalent
        // elsewhere. Falling back to the home directory keeps a machine with no
        // such folder configured working rather than refusing to start.
        None => app
            .path()
            .video_dir()
            .or_else(|_| app.path().home_dir())
            .map_err(|error| std::io::Error::other(error.to_string()))?
            .join("Pullbox"),
    };
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Where a tool other than the downloader keeps its files: the folder the user
/// configured, or one next to the download folder. Never inside it, because the
/// job registry adopts any folder it finds in there as a download.
fn sibling_dir(output_dir: &Path, configured: Option<String>, name: &str) -> PathBuf {
    configured.map_or_else(|| output_dir.with_file_name(name), PathBuf::from)
}

fn config(app: &tauri::AppHandle) -> Result<Config, String> {
    let output_dir =
        output_dir(app).map_err(|error| format!("could not create the output folder: {error}"))?;
    let home = app
        .path()
        .home_dir()
        .map_err(|error| format!("could not find the home folder: {error}"))?;
    let compress_root = sibling_dir(
        &output_dir,
        env("PULLBOX_COMPRESS_DIR"),
        "Pullbox Compressed",
    );
    let convert_root = sibling_dir(&output_dir, env("PULLBOX_CONVERT_DIR"), "Pullbox Converted");
    Ok(Config {
        downloads: jobs::Roots {
            root: output_dir,
            retention: false,
        },
        compress_root,
        convert_root,
        torrent_root: torrent::default_output_dir(&home),
        ytdlp: jobs::ytdlp_bin(env("PULLBOX_YTDLP").as_deref()),
        gallery: gallery::gallery_bin(env("PULLBOX_GALLERYDL").as_deref()),
        ffmpeg: env("PULLBOX_FFMPEG").unwrap_or_else(|| "ffmpeg".into()),
        ffprobe: env("PULLBOX_FFPROBE").unwrap_or_else(|| "ffprobe".into()),
        cookies: jobs::cookie_browser(env("PULLBOX_COOKIES_FROM_BROWSER").as_deref()),
        contact: env("PULLBOX_CONTACT"),
    })
}

/// Starts the server and answers with the address the window should open.
///
/// The port is taken here and the rest happens behind it: a window that asks
/// before the registries have been read off disk waits in the listener's queue
/// instead of being turned away.
fn start_server(app: &tauri::AppHandle) -> Result<Url, String> {
    let config = config(app)?;
    let dev_url = tauri::is_dev()
        .then(|| app.config().build.dev_url.clone())
        .flatten();
    // Any free port will do, except while the interface is being worked on: it
    // is served from somewhere else then, and has to know where to call.
    let port = match dev_url {
        Some(_) => env("PULLBOX_PORT")
            .and_then(|port| port.parse().ok())
            .unwrap_or(DEV_PORT),
        None => 0,
    };

    let listener = tauri::async_runtime::block_on(tokio::net::TcpListener::bind((
        std::net::Ipv4Addr::LOCALHOST,
        port,
    )))
    .map_err(|error| format!("could not listen on a local port: {error}"))?;
    let address = listener
        .local_addr()
        .map_err(|error| format!("could not read the local port: {error}"))?;

    let assets = app.asset_resolver();
    let page: server::Page = Box::new(move |path| {
        assets
            .get(path.to_string())
            .map(|found| (found.bytes().to_vec(), found.mime_type().to_string()))
    });
    let dev_origin = dev_url
        .as_ref()
        .map(|url| url.origin().ascii_serialization());

    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let started = tauri::async_runtime::spawn_blocking(move || App::new(config)).await;
        let ended = match started {
            Ok(backend) => {
                handle.manage(Arc::clone(&backend));
                server::serve(backend, listener, page, dev_origin)
                    .await
                    .map_err(|error| error.to_string())
            }
            Err(error) => Err(error.to_string()),
        };
        if let Err(reason) = ended {
            give_up(&handle, &reason);
        }
    });

    match dev_url {
        Some(url) => Ok(url),
        None => format!("http://{address}/")
            .parse()
            .map_err(|error| format!("could not name the local address: {error}")),
    }
}

/// Says why there is nothing to show, then leaves. A window that explains
/// nothing is the defect this prevents.
fn give_up(app: &tauri::AppHandle, reason: &str) {
    eprintln!("pullbox: could not start: {reason}");
    let handle = app.clone();
    app.dialog()
        .message(format!("Pullbox could not start: {reason}."))
        .title("Pullbox could not start")
        .kind(MessageDialogKind::Error)
        .show(move |_| handle.exit(1));
}

fn open_window(app: &tauri::AppHandle, url: Url) -> tauri::Result<()> {
    let loaded = Arc::new(AtomicBool::new(false));
    let watch = Arc::clone(&loaded);

    let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url.clone()))
        .title("Pullbox")
        .inner_size(1100.0, 820.0)
        .min_inner_size(420.0, 600.0)
        .background_color(WINDOW_BACKGROUND)
        .on_page_load(move |_window, payload| {
            if matches!(payload.event(), PageLoadEvent::Finished) {
                watch.store(true, Ordering::Relaxed);
            }
        })
        .build()?;
    tauri::async_runtime::spawn(retry_navigation(window, url, loaded));
    Ok(())
}

/// Points the window at the page again if it never loaded it. A webview can
/// drop a load without a word, leaving correct chrome around an empty page, and
/// a release build has no reload button to get out of that.
async fn retry_navigation(window: WebviewWindow, url: Url, loaded: Arc<AtomicBool>) {
    for attempt in 1..=NAVIGATION_RETRIES {
        tokio::time::sleep(NAVIGATION_TIMEOUT).await;
        if loaded.load(Ordering::Relaxed) {
            return;
        }
        eprintln!("pullbox: the window did not load the page, trying again ({attempt})");
        if let Err(error) = window.navigate(url.clone()) {
            eprintln!("pullbox: could not point the window at the page: {error}");
        }
    }
}

/// Ends the tools still running. They are separate processes, so nothing else
/// would.
async fn stop(app: &tauri::AppHandle) {
    if let Some(backend) = app.try_state::<Arc<App>>() {
        backend.shutdown().await;
    }
}

/// SIGINT, SIGTERM and SIGHUP bypass Tauri's event loop entirely, so what the
/// app started outlives it unless it is ended here.
#[cfg(unix)]
fn watch_signals(app: &tauri::AppHandle) {
    use tokio::signal::unix::{SignalKind, signal};

    let app = app.clone();
    tauri::async_runtime::spawn(async move {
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
        stop(&app).await;
        std::process::exit(0);
    });
}

#[cfg(not(unix))]
fn watch_signals(_app: &tauri::AppHandle) {}

/// Asks GitHub whether a newer Pullbox exists and, with the user's consent,
/// installs it and restarts into it.
///
/// This lives in the shell rather than in the page deliberately. The updater
/// earns its keep precisely when a release shipped broken, which is when the
/// page a JavaScript updater would run on may never load. Down here it still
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

            let agreed = handle
                .dialog()
                .message(format!(
                    "Pullbox {} is available. Pullbox restarts once it is in place.",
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
    find_tools();

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let handle = app.handle();
            watch_signals(handle);
            match start_server(handle) {
                Ok(url) => open_window(handle, url)?,
                Err(reason) => give_up(handle, &reason),
            }
            check_for_update(handle);
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("failed to build the Pullbox desktop shell");

    app.run(|app, event| {
        if matches!(event, RunEvent::Exit) {
            // On the main thread, outside any runtime, so this may block.
            tauri::async_runtime::block_on(stop(app));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_folder_sits_beside_the_download_folder_unless_one_is_named() {
        let downloads = Path::new("/home/ana/Videos/Pullbox");
        assert_eq!(
            sibling_dir(downloads, None, "Pullbox Compressed"),
            Path::new("/home/ana/Videos/Pullbox Compressed")
        );
        assert_eq!(
            sibling_dir(downloads, Some("/mnt/big".into()), "Pullbox Compressed"),
            Path::new("/mnt/big")
        );
    }
}
