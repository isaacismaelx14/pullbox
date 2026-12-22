//! The BitTorrent side of Pullbox.
//!
//! This is the one part of the app that is genuinely Rust rather than a
//! wrapper around a command-line tool: BitTorrent is a stable, documented
//! protocol with nobody on the other end rewriting it, so a library can be
//! trusted to stay correct. [`librqbit`] is that library.
//!
//! # Not seeding is enforced, not requested
//!
//! The crate is built with librqbit's `disable-upload` feature. That feature is
//! what compiles the kill switch in at all — without it
//! `ManagedTorrentOptions::disable_upload` is a `const fn` that returns false
//! and the client will seed no matter what it is told. With it, a session
//! created with `disable_upload: true` never sends a bitfield, never sends
//! `have`, drops any incoming piece request, and stops dialling peers the
//! moment a torrent finishes.
//!
//! `disable_upload` is a property of a librqbit [`Session`], not of a torrent,
//! so the policy is expressed as two sessions:
//!
//! * [`Mode::Private`] — `disable_upload: true`, and no inbound listener at
//!   all, so nothing can even connect to us. Every torrent starts here.
//! * [`Mode::Sharing`] — `disable_upload: false` with a listener. Created
//!   lazily, and only ever by an explicit act of the user: sharing one torrent
//!   or turning on "share everything". If neither happens, this session is
//!   never constructed and the process holds no object capable of uploading.
//!
//! Sharing a torrent therefore *moves* it between sessions. The files stay
//! exactly where they are; only the engine that manages them changes.
//!
//! # Files are never destroyed
//!
//! `Session::delete` is only ever called with `delete_files: false`, so
//! forgetting a torrent and moving one between sessions both leave the bytes on
//! disk. New torrents are added with `overwrite: false`, which makes librqbit
//! open destination files with `create_new` and fail rather than write over
//! something that is already there. [`check_layout`] re-checks the same thing
//! up front so the user gets a readable error instead of an init failure, and
//! confirms every path the torrent declares resolves inside the output root.

use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use anyhow::{Context, bail};
use base64::Engine as _;
use base64::alphabet;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use librqbit::api::TorrentIdOrHash;
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, ByteBufOwned, DhtSessionConfig,
    ListenerOptions, ManagedTorrent, Session, SessionOptions, TorrentStatsState,
    ValidatedTorrentMetaV1Info,
};
use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use tokio::sync::Mutex;
use url::Url;

/// Resolving a magnet means finding peers and asking them for the info dict,
/// which can take a while on a cold swarm but should not hang a request.
const METADATA_TIMEOUT: Duration = Duration::from_secs(90);

/// A `.torrent` is normally a few hundred kilobytes; this is only here so a
/// mistaken file cannot make the engine hold something enormous.
const MAX_TORRENT_BASE64: usize = 16 * 1024 * 1024;

/// A v1 info hash is 40 hex characters, or the same 20 bytes in base32.
static BTIH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^urn:btih:(?:[0-9a-fA-F]{40}|[A-Za-z2-7]{32})$").expect("BTIH is a valid pattern")
});

/// How many files one torrent may declare before we stop describing it. Well
/// past any real release, and it bounds the work `check_layout` does on input
/// that came from a stranger.
const MAX_FILES: usize = 20_000;

/* -------------------------------------------------------------------------- */
/* Policy                                                                     */
/* -------------------------------------------------------------------------- */

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Download only. Cannot upload, by construction.
    Private,
    /// Upload allowed. Only ever reached by an explicit user action.
    Sharing,
}

impl Mode {
    fn session_options(self) -> SessionOptions {
        SessionOptions {
            // The whole point of this module.
            disable_upload: self == Mode::Private,
            // A private session does not listen at all: with no inbound socket
            // a peer cannot open a connection to us in the first place. The
            // sharing session needs one, or "sharing" would only ever reach
            // the handful of peers we happened to dial.
            listen: match self {
                Mode::Private => None,
                Mode::Sharing => Some(ListenerOptions::default()),
            },
            // Local service discovery announces us to the LAN. The private
            // session has nothing to announce and no socket to be reached on,
            // and only one process can hold the multicast port, so it goes to
            // the session that can actually serve a neighbour.
            disable_local_service_discovery: self == Mode::Private,
            // A DHT node persists its state, including its port, to a file in
            // the home directory. Two sessions reading the same file both try
            // to bind the same port and the second one fails to start, so
            // neither persists: each takes a random port and bootstraps.
            dht: Some(DhtSessionConfig {
                bootstrap_addrs: None,
                port: None,
                persistence: None,
            }),
            // Nothing is written to a database: the engine's memory of a
            // torrent lasts as long as the process. The downloaded files are
            // the durable artefact, and they are never touched on startup.
            persistence: None,
            ..Default::default()
        }
    }
}

/* -------------------------------------------------------------------------- */
/* Wire types                                                                 */
/* -------------------------------------------------------------------------- */

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineStatus {
    pub engine: &'static str,
    pub version: &'static str,
    pub output_dir: String,
    /// True when new torrents will be added straight into the sharing session.
    pub seed_all: bool,
    /// True once a session that is *able* to upload has been constructed.
    pub sharing_session_active: bool,
    pub torrents: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileView {
    /// Always relative to the output root, and always inside it.
    pub path: String,
    pub bytes: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewView {
    pub info_hash: String,
    pub name: String,
    pub total_bytes: u64,
    pub output_dir: String,
    pub files: Vec<FileView>,
    /// Peers seen while resolving the metadata. Zero is normal and harmless.
    pub seen_peers: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TorrentView {
    pub info_hash: String,
    pub name: String,
    /// "initializing" | "live" | "paused" | "error"
    pub state: &'static str,
    pub paused: bool,
    pub finished: bool,
    pub error: Option<String>,
    pub progress_bytes: u64,
    pub total_bytes: u64,
    /// Read straight out of the engine. With sharing off this stays at 0, and
    /// the UI shows it rather than taking anyone's word for it.
    pub uploaded_bytes: u64,
    pub download_bps: u64,
    pub upload_bps: u64,
    pub peers: u32,
    pub sharing: bool,
    pub output_dir: String,
}

/// What the caller asked us to add, already turned into bytes or a URL.
#[derive(Debug, PartialEq, Eq)]
pub enum Source {
    /// A magnet link, or an http(s) URL pointing at a `.torrent`.
    Url(String),
    /// A `.torrent` file's bytes, from the drop zone in the UI.
    Bytes(Vec<u8>),
}

impl Source {
    /// Reads whichever of the two shapes a request used, `url` or
    /// `torrentBase64`, and refuses anything malformed here rather than halfway
    /// down the engine.
    pub fn parse(body: &Value) -> Result<Self, String> {
        match body.get("torrentBase64").and_then(Value::as_str) {
            Some(raw) => Self::from_file(raw),
            None => Self::from_link(body.get("url").and_then(Value::as_str)),
        }
        .map_err(str::to_string)
    }

    fn from_file(raw: &str) -> Result<Self, &'static str> {
        if raw.is_empty() {
            return Err("That file is empty.");
        }
        if raw.len() > MAX_TORRENT_BASE64 {
            return Err("That .torrent file is too big to be real.");
        }
        match base64_decode(raw) {
            Some(bytes) if !bytes.is_empty() => Ok(Self::Bytes(bytes)),
            _ => Err("That does not look like a .torrent file."),
        }
    }

    /// Unlike the downloader there is no list of hosts here, and there should
    /// not be: a tracker or an index can live anywhere, and the thing being
    /// fetched is a bencoded file, not a page to be scraped. What is checked is
    /// the shape — that a magnet carries a BitTorrent v1 info hash, and that a
    /// link is http(s) — so nothing else ever reaches the engine.
    fn from_link(raw: Option<&str>) -> Result<Self, &'static str> {
        let trimmed = raw.unwrap_or_default().trim();
        if trimmed.is_empty() {
            return Err("Paste a magnet link or a .torrent link first.");
        }
        if trimmed.encode_utf16().count() > 4096 {
            return Err("That link is too long.");
        }

        let magnet = trimmed
            .get(..7)
            .is_some_and(|start| start.eq_ignore_ascii_case("magnet:"));
        let parsed = Url::parse(trimmed);
        if magnet {
            let parsed = parsed.map_err(|_| "That is not a valid magnet link.")?;
            let named = parsed
                .query_pairs()
                .any(|(key, value)| key == "xt" && BTIH.is_match(&value));
            if !named {
                return Err("That magnet link carries no BitTorrent info hash.");
            }
            return Ok(Self::Url(trimmed.to_string()));
        }

        let parsed = parsed.map_err(|_| "That is not a valid link.")?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err("Only magnet, http and https links are supported.");
        }
        Ok(Self::Url(parsed.to_string()))
    }

    fn as_add_torrent(&self) -> AddTorrent<'_> {
        match self {
            Self::Url(url) => AddTorrent::from_url(url.as_str()),
            Self::Bytes(bytes) => AddTorrent::from_bytes(bytes.clone()),
        }
    }
}

/// Base64 as the browser produced it. Line breaks are allowed in it, and the
/// padding is optional; nothing else is let through.
fn base64_decode(input: &str) -> Option<Vec<u8>> {
    const LENIENT: GeneralPurpose = GeneralPurpose::new(
        &alphabet::STANDARD,
        GeneralPurposeConfig::new()
            .with_decode_allow_trailing_bits(true)
            .with_decode_padding_mode(DecodePaddingMode::Indifferent),
    );
    let joined: String = input
        .chars()
        .filter(|found| !matches!(found, '\r' | '\n'))
        .collect();
    LENIENT.decode(joined).ok()
}

/// An info hash is the only id the routes accept, so it is checked as one.
pub fn is_info_hash(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/* -------------------------------------------------------------------------- */
/* Containment                                                                */
/* -------------------------------------------------------------------------- */

/// Resolves `path` lexically: no symlink following, no filesystem access, and
/// `..` is applied rather than kept. A path that tries to climb above `base`
/// comes back as `None` instead of silently clamping at the root.
fn resolve_within(base: &Path, path: &Path) -> Option<PathBuf> {
    let mut out = base.to_path_buf();
    for component in path.components() {
        match component {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() || !out.starts_with(base) {
                    return None;
                }
            }
            // An absolute path or a Windows prefix inside a torrent is not a
            // relative filename, so it is not something to interpret.
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(out)
}

/// True when `candidate` is `root` itself or something underneath it.
fn inside_root(candidate: &Path, root: &Path) -> bool {
    candidate == root || candidate.starts_with(root)
}

/// Everything a torrent declares about where it wants to write, checked against
/// the output root before a single byte is transferred.
///
/// A torrent is a file written by a stranger. librqbit's own validation already
/// rejects `..` and embedded separators in filenames, and this does not trust
/// that: it resolves each destination for real and refuses the torrent if any
/// of them lands outside the root, or on top of a file that already exists.
fn check_layout(
    output_dir: &Path,
    info: &ValidatedTorrentMetaV1Info<ByteBufOwned>,
    root: &Path,
) -> anyhow::Result<Vec<FileView>> {
    if !inside_root(output_dir, root) {
        bail!("this torrent wants to write outside the downloads folder");
    }

    let mut files = Vec::new();
    let mut total = 0usize;

    for details in info.iter_file_details() {
        total += 1;
        if total > MAX_FILES {
            bail!("this torrent declares more than {MAX_FILES} files");
        }
        // Padding files exist only to align pieces; no storage backend ever
        // creates them, so there is nothing to check or report.
        if details.attrs().padding {
            continue;
        }

        let relative = details.filename.to_pathbuf();
        let destination = resolve_within(output_dir, &relative)
            .filter(|candidate| inside_root(candidate, root))
            .with_context(|| {
                format!("this torrent declares a path outside the downloads folder: {relative:?}")
            })?;

        if destination.exists() {
            bail!(
                "{} is already on disk. Move or rename it first — Pullbox will not write over it.",
                destination.display()
            );
        }

        let shown = destination
            .strip_prefix(root)
            .unwrap_or(&destination)
            .to_string_lossy()
            .into_owned();
        files.push(FileView {
            path: shown,
            bytes: details.len,
        });
    }

    if files.is_empty() {
        bail!("this torrent has no files to download");
    }
    Ok(files)
}

/* -------------------------------------------------------------------------- */
/* Engine                                                                     */
/* -------------------------------------------------------------------------- */

pub struct Engine {
    root: PathBuf,
    /// Both are built on first use, so a user who never opens the Torrent tool
    /// never starts a BitTorrent session at all.
    private: Mutex<Option<Arc<Session>>>,
    sharing: Mutex<Option<Arc<Session>>>,
    seed_all: AtomicBool,
}

impl Engine {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            private: Mutex::new(None),
            sharing: Mutex::new(None),
            seed_all: AtomicBool::new(false),
        }
    }

    fn slot(&self, mode: Mode) -> &Mutex<Option<Arc<Session>>> {
        match mode {
            Mode::Private => &self.private,
            Mode::Sharing => &self.sharing,
        }
    }

    async fn session(&self, mode: Mode) -> anyhow::Result<Arc<Session>> {
        let mut guard = self.slot(mode).lock().await;
        if let Some(session) = guard.as_ref() {
            return Ok(session.clone());
        }
        std::fs::create_dir_all(&self.root)
            .with_context(|| format!("could not create {}", self.root.display()))?;
        let session = Session::new_with_opts(self.root.clone(), mode.session_options())
            .await
            .context("could not start the torrent engine")?;
        *guard = Some(session.clone());
        Ok(session)
    }

    async fn existing(&self, mode: Mode) -> Option<Arc<Session>> {
        self.slot(mode).lock().await.clone()
    }

    pub fn set_seed_all(&self, value: bool) {
        self.seed_all.store(value, Ordering::Relaxed);
    }

    fn seed_all(&self) -> bool {
        self.seed_all.load(Ordering::Relaxed)
    }

    pub async fn status(&self) -> EngineStatus {
        EngineStatus {
            engine: "librqbit",
            version: librqbit::version(),
            output_dir: self.root.to_string_lossy().into_owned(),
            seed_all: self.seed_all(),
            sharing_session_active: self.existing(Mode::Sharing).await.is_some(),
            torrents: self.list().await.len(),
        }
    }

    pub async fn list(&self) -> Vec<TorrentView> {
        let mut views = Vec::new();
        for mode in [Mode::Private, Mode::Sharing] {
            let Some(session) = self.existing(mode).await else {
                continue;
            };
            // The callback is `Fn`, so it hands back the handles rather than
            // pushing into the list from inside it.
            let handles: Vec<Arc<ManagedTorrent>> = session
                .with_torrents(|torrents| torrents.map(|(_, handle)| handle.clone()).collect());
            views.extend(handles.iter().map(|handle| view_of(handle, mode)));
        }
        views.sort_by(|a, b| a.name.cmp(&b.name));
        views
    }

    /// Resolves the metadata, checks where it wants to write, and returns both
    /// the description and the raw torrent so a later add does not have to
    /// resolve a magnet a second time.
    ///
    /// Always runs on the private session: metadata resolution talks to peers,
    /// and there is no reason for that conversation to be able to upload.
    async fn resolve(&self, source: &Source) -> anyhow::Result<(PreviewView, Vec<u8>)> {
        let session = self.session(Mode::Private).await?;
        let response = tokio::time::timeout(
            METADATA_TIMEOUT,
            session.add_torrent(
                source.as_add_torrent(),
                Some(AddTorrentOptions {
                    // Reads the torrent and stops. Nothing is written, nothing
                    // is registered, no transfer starts.
                    list_only: true,
                    ..Default::default()
                }),
            ),
        )
        .await
        .map_err(|_| anyhow::anyhow!("could not read that torrent in time"))??;

        let AddTorrentResponse::ListOnly(listed) = response else {
            bail!("the engine started that torrent instead of describing it");
        };

        let files = check_layout(&listed.output_folder, &listed.info, &self.root)?;
        let total = files.iter().map(|file| file.bytes).sum();

        Ok((
            PreviewView {
                info_hash: listed.info_hash.as_string(),
                name: listed
                    .info
                    .name()
                    .map(|name| name.into_owned())
                    .unwrap_or_else(|| listed.info_hash.as_string()),
                total_bytes: total,
                output_dir: listed.output_folder.to_string_lossy().into_owned(),
                files,
                seen_peers: listed.seen_peers.len(),
            },
            listed.torrent_bytes.to_vec(),
        ))
    }

    pub async fn preview(&self, source: &Source) -> anyhow::Result<PreviewView> {
        Ok(self.resolve(source).await?.0)
    }

    pub async fn add(&self, source: &Source) -> anyhow::Result<TorrentView> {
        let (_, bytes) = self.resolve(source).await?;

        let mode = if self.seed_all() {
            Mode::Sharing
        } else {
            Mode::Private
        };
        let session = self.session(mode).await?;
        let response = session
            .add_torrent(
                AddTorrent::from_bytes(bytes),
                Some(AddTorrentOptions {
                    // Never write on top of an existing file.
                    overwrite: false,
                    ..Default::default()
                }),
            )
            .await
            .context("could not start that torrent")?;

        let handle = response
            .into_handle()
            .context("the engine accepted the torrent but returned no handle")?;
        Ok(view_of(&handle, mode))
    }

    async fn locate(&self, hash: &str) -> Option<(Mode, Arc<Session>, Arc<ManagedTorrent>)> {
        let id = TorrentIdOrHash::parse(hash).ok()?;
        for mode in [Mode::Private, Mode::Sharing] {
            let Some(session) = self.existing(mode).await else {
                continue;
            };
            if let Some(handle) = session.get(id) {
                return Some((mode, session, handle));
            }
        }
        None
    }

    pub async fn set_paused(&self, hash: &str, paused: bool) -> anyhow::Result<TorrentView> {
        let (mode, session, handle) = self.locate(hash).await.context("no such torrent")?;
        if paused {
            session.pause(&handle).await.context("could not pause it")?;
        } else {
            session
                .unpause(&handle)
                .await
                .context("could not resume it")?;
        }
        Ok(view_of(&handle, mode))
    }

    /// Forgets a torrent. The downloaded files stay exactly where they are:
    /// `delete_files` is hardcoded to false, and nothing else in this module
    /// removes anything from disk.
    pub async fn forget(&self, hash: &str) -> anyhow::Result<()> {
        let (_, session, handle) = self.locate(hash).await.context("no such torrent")?;
        require_metadata(&handle)?;
        session
            .delete(handle.info_hash().into(), false)
            .await
            .context("could not remove that torrent from the list")
    }

    /// Moves a torrent between the private and sharing sessions.
    ///
    /// This is the only path by which anything in this process becomes able to
    /// upload, and it is reachable only from an explicit request.
    pub async fn set_sharing(&self, hash: &str, sharing: bool) -> anyhow::Result<TorrentView> {
        let (mode, session, handle) = self.locate(hash).await.context("no such torrent")?;
        let target = if sharing {
            Mode::Sharing
        } else {
            Mode::Private
        };
        if mode == target {
            return Ok(view_of(&handle, mode));
        }

        require_metadata(&handle)?;
        let bytes = handle.with_metadata(|metadata| metadata.torrent_bytes.clone())?;
        let folder = handle.output_folder().to_path_buf();
        if !inside_root(&folder, &self.root) {
            bail!("that torrent is not inside the downloads folder");
        }
        let folder = folder
            .to_str()
            .context("that torrent's folder is not valid text")?
            .to_string();

        // The destination session is brought up *before* the torrent leaves
        // the source. Starting a session can fail (it binds sockets), and
        // detaching first meant a failure here dropped the torrent out of both
        // sessions: the files survived, but it vanished from the list.
        let destination = self.session(target).await?;

        // Then taken out of the old session, so the same torrent is never live
        // in both at once — which is what would let a torrent the user
        // believes is private stay attached to an uploading session.
        session
            .delete(handle.info_hash().into(), false)
            .await
            .context("could not detach that torrent")?;

        let options = || AddTorrentOptions {
            // The files are this torrent's own, already written and about to
            // be re-checked piece by piece against the info dict. Reopening
            // them is the whole point of the move, and librqbit refuses to
            // resume a torrent without this.
            overwrite: true,
            output_folder: Some(folder.clone()),
            ..Default::default()
        };

        let moved = destination
            .add_torrent(AddTorrent::from_bytes(bytes.clone()), Some(options()))
            .await;

        let response = match moved {
            Ok(response) => response,
            Err(error) => {
                // Put it back where it was rather than leave the user with a
                // torrent that is in neither session.
                let _ = session
                    .add_torrent(AddTorrent::from_bytes(bytes), Some(options()))
                    .await;
                return Err(error).context("could not hand that torrent to the other session");
            }
        };

        let handle = response
            .into_handle()
            .context("the engine returned no handle for the moved torrent")?;
        Ok(view_of(&handle, target))
    }

    pub async fn shutdown(&self) {
        for mode in [Mode::Private, Mode::Sharing] {
            if let Some(session) = self.existing(mode).await {
                session.stop().await;
            }
        }
    }
}

/// `Session::delete` unwraps the resolved metadata, so calling it while a
/// magnet is still being resolved would take the engine down. This turns that
/// into an error the user can act on.
fn require_metadata(handle: &Arc<ManagedTorrent>) -> anyhow::Result<()> {
    if handle.metadata.load().is_some() {
        return Ok(());
    }
    bail!("this magnet has not resolved yet, so there is nothing to move or remove")
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn bytes_per_second(mbps: f64) -> u64 {
    if !mbps.is_finite() || mbps <= 0.0 {
        return 0;
    }
    (mbps * 1024.0 * 1024.0) as u64
}

fn view_of(handle: &Arc<ManagedTorrent>, mode: Mode) -> TorrentView {
    let stats = handle.stats();
    let (state, paused) = match stats.state {
        TorrentStatsState::Initializing { paused } => ("initializing", paused),
        TorrentStatsState::Live => ("live", false),
        TorrentStatsState::Paused => ("paused", true),
        TorrentStatsState::Error => ("error", false),
    };
    let live = stats.live.as_ref();

    TorrentView {
        info_hash: handle.info_hash().as_string(),
        name: handle
            .name()
            .unwrap_or_else(|| handle.info_hash().as_string()),
        state,
        paused,
        finished: stats.finished,
        error: stats.error,
        progress_bytes: stats.progress_bytes,
        total_bytes: stats.total_bytes,
        uploaded_bytes: stats.uploaded_bytes,
        download_bps: live.map_or(0, |l| bytes_per_second(l.download_speed.mbps)),
        upload_bps: live.map_or(0, |l| bytes_per_second(l.upload_speed.mbps)),
        peers: live.map_or(0, |l| l.snapshot.peer_stats.live),
        sharing: mode == Mode::Sharing,
        output_dir: handle.output_folder().to_string_lossy().into_owned(),
    }
}

/// Where torrents are written.
///
/// Deliberately a sibling of the downloads folder rather than a child of it:
/// the job registry adopts every directory under its own root and expires the
/// ones it put there, and torrent content is not its to sweep.
pub fn default_output_dir(home: &Path) -> PathBuf {
    if let Some(configured) = std::env::var_os("PULLBOX_TORRENT_DIR")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
    {
        return configured;
    }
    home.join("Movies").join("Pullbox Torrents")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_within_keeps_relative_paths_inside() {
        let base = Path::new("/tmp/root");
        assert_eq!(
            resolve_within(base, Path::new("show/ep1.mkv")),
            Some(PathBuf::from("/tmp/root/show/ep1.mkv"))
        );
        assert_eq!(
            resolve_within(base, Path::new("a/./b")),
            Some(PathBuf::from("/tmp/root/a/b"))
        );
    }

    #[test]
    fn resolve_within_rejects_escapes() {
        let base = Path::new("/tmp/root");
        assert_eq!(resolve_within(base, Path::new("../etc/passwd")), None);
        assert_eq!(resolve_within(base, Path::new("a/../../etc/passwd")), None);
        assert_eq!(resolve_within(base, Path::new("/etc/passwd")), None);
    }

    #[test]
    fn private_mode_disables_upload_and_listening() {
        let private = Mode::Private.session_options();
        assert!(private.disable_upload);
        assert!(private.listen.is_none());

        let sharing = Mode::Sharing.session_options();
        assert!(!sharing.disable_upload);
        assert!(sharing.listen.is_some());
    }

    #[test]
    fn base64_round_trips_known_value() {
        assert_eq!(base64_decode("ZDE6YWRl").unwrap(), b"d1:ade".to_vec());
        assert_eq!(base64_decode("ZDE6\r\nYWRl").unwrap(), b"d1:ade".to_vec());
        assert!(base64_decode("!!!").is_none());
    }

    #[test]
    fn a_link_has_to_name_a_torrent() {
        let ask = |url: &str| Source::parse(&serde_json::json!({ "url": url }));
        let hash = "a".repeat(40);

        let magnet = format!("magnet:?xt=urn:btih:{hash}&dn=x");
        assert_eq!(ask(&format!("  {magnet} ")), Ok(Source::Url(magnet)));
        assert_eq!(
            ask("https://example.org/a.torrent"),
            Ok(Source::Url("https://example.org/a.torrent".into()))
        );

        let refused = |url: &str| ask(url).unwrap_err();
        assert_eq!(refused(""), "Paste a magnet link or a .torrent link first.");
        assert_eq!(
            refused("magnet:?dn=x"),
            "That magnet link carries no BitTorrent info hash."
        );
        assert_eq!(refused("nonsense"), "That is not a valid link.");
        assert_eq!(
            refused("file:///etc/passwd"),
            "Only magnet, http and https links are supported."
        );
        assert_eq!(refused(&"a".repeat(4097)), "That link is too long.");
    }

    #[test]
    fn a_dropped_file_has_to_be_base64() {
        let ask = |raw: &str| Source::parse(&serde_json::json!({ "torrentBase64": raw }));
        assert_eq!(ask("ZDE6YWRl"), Ok(Source::Bytes(b"d1:ade".to_vec())));
        assert_eq!(ask("").unwrap_err(), "That file is empty.");
        assert_eq!(
            ask("not base64!").unwrap_err(),
            "That does not look like a .torrent file."
        );
    }

    #[test]
    fn an_info_hash_is_forty_hex_digits() {
        assert!(is_info_hash(&"aF".repeat(20)));
        assert!(!is_info_hash(&"a".repeat(39)));
        assert!(!is_info_hash(&"g".repeat(40)));
    }
}
