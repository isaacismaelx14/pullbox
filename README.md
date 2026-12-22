<img src="docs/images/banner.png" alt="Pullbox" width="100%">

# Pullbox

[![CI](https://github.com/isaacismaelx14/pullbox/actions/workflows/ci.yml/badge.svg)](https://github.com/isaacismaelx14/pullbox/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

A local desktop app for pulling media down to your own machine and tidying it
up afterwards. Paste a link, a magnet or a `.torrent`, pick a format, and the
file lands in a folder you own. It also compresses video, converts it between
formats, keeps a music library with real file tags and synced lyrics, and sorts
finished files into folders.

Nothing is uploaded. The app is a single Tauri v2 program written in Rust,
with its interface in React, and all of it runs on your machine; the only
traffic that leaves is the download itself and the optional metadata lookups
described below.

<img src="docs/images/01-download.png" alt="The download screen" width="100%">

## What Pullbox needs

Pullbox shells out to `yt-dlp`, `ffmpeg` and `ffprobe`. **You do not have to
install them.** On first launch Pullbox offers to fetch them itself, checks each
download against a published sha256, and keeps them in its own folder. Nothing
is installed system-wide, and removing that folder undoes all of it.

Where they come from is worth knowing, because you are trusting it. `yt-dlp`
comes from the yt-dlp project's own releases, checked against the
`SHA2-256SUMS` published beside them. The FFmpeg project publishes source
rather than binaries, so the builds come from the hosts that publish current
static ones: [Martin Riedl's build server](https://ffmpeg.martin-riedl.de) on
macOS and Linux, and [BtbN/FFmpeg-Builds](https://github.com/BtbN/FFmpeg-Builds)
on Windows. Each download carries its own sha256 and is checked against it. On
Windows a single archive holds both `ffmpeg` and `ffprobe`; everywhere else
they are separate downloads, so it is three files rather than two.

They are fetched rather than bundled on purpose. `yt-dlp` ages badly, because
the sites it reads keep changing, so a copy frozen inside an installer stops
working weeks after release. Fetching also keeps the GPL ffmpeg build something
your machine gets from its builder rather than something this MIT project
redistributes. When a site that used to work stops, **Tools → Fetch current
copies** gets a current `yt-dlp`, which is almost always the fix.

If you would rather manage them yourself, Pullbox uses whatever is already on
your `PATH` and never shows the setup screen:

| Platform | Install                                      |
| -------- | -------------------------------------------- |
| macOS    | `brew install yt-dlp ffmpeg`                 |
| Windows  | `winget install yt-dlp.yt-dlp Gyan.FFmpeg`   |
| Linux    | your distro's `yt-dlp` and `ffmpeg` packages |

On Windows, Scoop (`scoop install yt-dlp ffmpeg`) and Chocolatey
(`choco install yt-dlp ffmpeg`) work just as well. On Linux, if your distro's
`yt-dlp` is old, `pipx install yt-dlp` gets a current one, and the distro
package still covers `ffmpeg`.

One ordering detail, because it is the opposite of what you might assume: if
Pullbox has fetched a copy of its own, that copy wins over the one on your
`PATH`. Installing `yt-dlp` through Homebrew later does not take over. Delete
the folder Pullbox keeps its copies in — the one `PULLBOX_TOOLS_DIR` points at
— to hand control back to your package manager.

`gallery-dl` is optional. It is what enumerates the individual items of a
Pinterest, Instagram or X post, so without it a multi-item post cannot be
listed or picked apart; single-item links still work through `yt-dlp` alone.
Install it with `brew install gallery-dl`, `pipx install gallery-dl` or your
package manager.

If a binary lives somewhere unusual, point Pullbox at it instead of fighting
your `PATH` — see [Configuration](#configuration) for `PULLBOX_YTDLP`,
`PULLBOX_FFMPEG`, `PULLBOX_FFPROBE` and `PULLBOX_GALLERYDL`. `PULLBOX_TOOLS_DIR`
moves the folder Pullbox keeps its own copies in.

## Install

Download the artifact for your platform from the GitHub Releases page. The
release workflow builds:

- **macOS** — a `.dmg` per architecture, one built on an Apple silicon runner
  and one on an Intel runner.
- **Windows** — an `.msi` and an NSIS `.exe`.
- **Linux** — a `.deb` and an `.AppImage`.

Releases carry an **ad-hoc signature** and are **not notarized**, so every
platform will stop you the first time.

#### macOS: three steps, and the third one is buried

1. Open it. macOS refuses, saying it cannot check the app for malicious
   software. Click **Done** — not **Move to Trash**.
2. Open **System Settings → Privacy & Security** and scroll to the bottom.
   There is a line naming Pullbox and a button marked **Open Anyway**.
3. Click it and confirm with Touch ID or your password. Pullbox opens, and
   every later launch opens normally.

Do not go looking for the old right-click → Open shortcut. macOS Sequoia
removed it, so on Sequoia and later the detour through System Settings is the
only route.

An earlier release said the app was _damaged_ and offered nothing but the
Trash. That was a broken bundle rather than a verdict about you, and it is
fixed — "cannot be verified" is the message to expect now.

**Windows** — SmartScreen warns; choose **More info**, then **Run anyway**.

If you would rather not go through any of this, build it from source below. It
is the same code, and a build that never came from a browser carries no
quarantine flag, so it simply opens.

#### You only do this once

Pullbox updates itself. On startup it asks GitHub whether a newer release
exists, and if one does it offers to install it and restart. The update is
fetched by the app rather than by a browser, so it carries no quarantine flag
and none of the above happens again — the detour through System Settings is a
first-run tax, not a recurring one.

Updates are whole, not incremental: about 10 MB on macOS, measured. Declining
is free, and the offer comes back next launch. If the check cannot reach GitHub it is dropped in
silence; being offline never stops the app from opening.

### Platform support, honestly

The macOS build is the one that has been built and run. The Windows and Linux
builds are produced by CI and have not been manually tested yet. The desktop
shell is checked on all three in CI — formatting, Clippy — but that is not the
same as someone opening the app.

## What it does

### Download

Paste a link and Pullbox probes it for metadata first — title, channel,
duration, thumbnail — before anything is committed to disk. Then pick:

- **Video or audio.** The resolution rungs come from what the video actually
  offers, so a 480p source never shows a 1080p button it cannot honour. Video
  lands in MP4 when the streams fit it and MKV when they do not — above 1080p
  that is usually VP9 and Opus, and forcing those into an `.mp4` would only
  hide the real limit behind a familiar extension. Audio fetches an audio-only
  stream, so no video is transferred.
- **A format.** MP3, WAV or Original for audio; see
  [Audio formats](#audio-formats-and-what-they-actually-buy-you).
- **A section.** Give a start and an end as `mm:ss` or `hh:mm:ss` and only that
  stretch is fetched, cut on keyframes.

Accepted hosts are YouTube, Pinterest, Instagram, TikTok and X. Everything else
is rejected before a URL is handed to `yt-dlp`. Progress streams over
Server-Sent Events, the queue lives on the server so a reload reconnects to
whatever is still running, and two downloads run at a time.

### Song or Clip

<img src="docs/images/02-versions.png" alt="A pasted link offering Song and Clip, with the format options below" width="100%">

Most music is published on YouTube twice: the label's master as an art track —
what the Song tab plays — and the official clip, which usually carries intro or
outro dialogue the master does not. They are separate videos with separate ids.

Pullbox tells the two apart from their metadata (an art track is the only one
carrying both a track name and an album), looks for the other one, and offers
it as a choice next to the thumbnail. A candidate has to pass every check —
same recording name, same lead artist, right kind — because a near miss is a
remix or a reupload, which is worse than offering nothing. Most uploads exist
only once, so most of the time nothing is offered.

Found pairs are remembered on disk. The relation is permanent and symmetric, so
flipping between the two never pays for the search twice; only failed lookups
expire, since a label can publish an art track months after the clip.

### Torrents

Magnets and `.torrent` links go into the same queue as everything else, because
a `yt-dlp` job and a torrent are two transfers of the same thing: a file that
is not here yet. You can preview a torrent's file list before committing to it,
and pause and resume what is running.

**Sharing stays off until you turn it on.** That is a property of the running
code, not a promise: the engine — librqbit, compiled with its `disable-upload`
feature — keeps two sessions, one that cannot upload and has no inbound
listener, and one that can. Turning sharing on for a torrent moves it between
them. The app says plainly, once, that downloading without sharing takes from
the swarm and gives nothing back, and then leaves the choice to you.

### Music

<img src="docs/images/03-music.png" alt="The music library" width="100%">

Everything you downloaded as audio, with covers, credits and lyrics.

- **Real tags.** Editing title, artist, album, year or genre writes into the
  file itself through `ffmpeg`, and the editor says up front what the container
  can actually hold — a WAV takes text tags that most players ignore and has
  nowhere to put a picture, so it tells you rather than pretending the edit
  stuck.
- **Lookups.** Credits and cover art come from Deezer's public search first,
  and from MusicBrainz and the Cover Art Archive for what only they know. Both
  are rate-limited here, and queried with the artist and title already in the
  file: no key, no account, nothing user-specific sent.
- **A player with synced lyrics.** Timed lyrics come from LRCLIB, which needs
  no key and receives a song name, an artist and a length. Once found they are
  kept on disk, so they open at once and work offline.

### Compress

Drop a video in and Pullbox probes it, then offers three targets whose numbers
come from measurement rather than a nominal table, scaled by how much headroom
the source codec already uses — an AV1 source has far less to give back than an
H.264 one. You can also cap the height and trim. Nothing is uploaded, and
nothing here expires either, because these are files you handed over by hand.

The output is H.265. Pullbox picks the encoder from what your machine can
actually run — the GPU where there is one, which on an Apple silicon Mac is
roughly three times faster than software for the same size, and `libx265`
otherwise. Expect a desktop with a discrete GPU to be quick and a small Linux
box to take its time.

### Convert

Changes a video to MP4, MOV, MKV or WebM. Most conversions need no re-encoding:
an MKV and an MP4 usually hold the very same H.264, so Pullbox lifts the tracks
out of one container and puts them into the other, bit for bit, in seconds.
Every audio track and every text subtitle comes along.

Before anything runs, the tool says what will happen to each track:

- **Copied as is.** The same data in a new file.
- **Lossless.** Sound an MP4 or MOV cannot carry becomes ALAC, which discards
  nothing.
- **Re-encoded.** Only for what the format cannot hold, such as H.264 going into
  a WebM. It is done in software at a quality meant to be indistinguishable from
  the source, which is still not the same data, and it takes longer.

Anything that cannot follow, such as image-based subtitles into an MP4, is
listed rather than dropped in silence. When a copy would land in an MP4 that
QuickTime or a phone may not open, VP9 being the usual case, **Make it play
everywhere** re-encodes just those tracks. It is off until you turn it on.

Results go to `Pullbox Converted`, next to the download folder, and never
overwrite an earlier one.

### Organize

Proposes a category for each finished file — Music, Movies, Video, Images,
Archives, Other — from what `ffprobe` says it is, falling back to the name when
`ffprobe` refuses the file. Where the line between a movie and a clip falls is
a judgement, not a fact, so duration only proposes and you get the last word on
every single file. Files are moved on this machine, into one `Organized/`
folder, never copied away.

### The one question on first run

Pullbox asks what you are here for — music, video or everything — and the
answer only decides which tools sit in the window's nav: the rest wait in
Tools, one click away. Nothing is removed, and you can change it whenever you
like. Choosing music also opens the download form on audio.

## Running from source

Prerequisites: Node 22+, pnpm 11, Rust 1.92+, plus `yt-dlp` and `ffmpeg` as
above. On Debian or Ubuntu the shell also needs the webview and its build
dependencies, the same set CI installs:

```bash
sudo apt-get install -y libwebkit2gtk-4.1-dev libappindicator3-dev \
  librsvg2-dev patchelf libxdo-dev libssl-dev build-essential file
```

Then:

```bash
pnpm install
pnpm dev     # opens the app as a debug build
pnpm build   # the real bundles, under src-tauri/target/release/bundle/
```

Both open or produce the desktop app; there is no separate web version. With
`pnpm dev` the interface comes from Vite, so a change under `src/` shows up in
the open window, and a change under `src-tauri/` rebuilds and restarts it.

## How the app behaves

- It is one process. The window's page is served by the app itself, from a
  loopback port the OS picks at launch, and the same server answers its
  requests. It refuses anything that did not come from that window, so a web
  page open in your browser cannot reach it.
- The tools are looked for in the app's own folder first and then in the places
  package managers put them: `/opt/homebrew/bin` and `/usr/local/bin` on macOS,
  `/usr/local/bin` and the Flatpak exports on Linux. An app launched from a
  file manager inherits a bare `PATH`, so without this every download would
  fail to find `yt-dlp`, `gallery-dl` or `ffmpeg`. Windows needs nothing here,
  because the installers write to the user's `PATH` and a process started from
  Explorer inherits it.
- Downloads go to a `Pullbox` folder inside your videos folder —
  `~/Movies/Pullbox` on macOS, the XDG or Known Folder equivalent elsewhere.
  Torrents go to a sibling, `~/Movies/Pullbox Torrents`, because every folder
  under the first is read as a download of its own. Neither is ever emptied for
  you.
- Compressed and converted files go to siblings too, `Pullbox Compressed` and
  `Pullbox Converted`.
- Whatever tool is still running when the app quits is ended with it.

## Configuration

Environment variables, all optional. The four binary paths are the escape hatch
for a tool installed somewhere `PATH` will not find it.

| Variable                       | Default      | Purpose                                        |
| ------------------------------ | ------------ | ---------------------------------------------- |
| `PULLBOX_YTDLP`                | `yt-dlp`     | Path to the yt-dlp binary                      |
| `PULLBOX_FFMPEG`               | `ffmpeg`     | Path to the ffmpeg binary                      |
| `PULLBOX_FFPROBE`              | `ffprobe`    | Path to the ffprobe binary                     |
| `PULLBOX_GALLERYDL`            | `gallery-dl` | Path to the gallery-dl binary                  |
| `PULLBOX_OUTPUT_DIR`           | see above    | Where finished downloads are written           |
| `PULLBOX_COMPRESS_DIR`         | see above    | Where compressed files are written             |
| `PULLBOX_CONVERT_DIR`          | see above    | Where converted files are written              |
| `PULLBOX_TORRENT_DIR`          | see above    | Where torrent content is written               |
| `PULLBOX_COOKIES_FROM_BROWSER` | unset        | Browser profile to read cookies from           |
| `PULLBOX_CONTACT`              | unset        | Contact appended to the MusicBrainz user agent |

`PULLBOX_CONTACT` is empty by default rather than filled with a guess.
MusicBrainz asks for a way to reach whoever runs a client and throttles harder
without one; set it to a URL or address you are willing to publish and it is
appended verbatim to the user agent. Nothing else user-specific is ever sent.

### When YouTube asks you to sign in

YouTube intermittently answers `Please sign in` to unauthenticated clients. Set
`PULLBOX_COOKIES_FROM_BROWSER` to a browser you are signed into and `yt-dlp`
will reuse its cookies:

```bash
PULLBOX_COOKIES_FROM_BROWSER=chrome pnpm dev
```

Accepted values are `brave`, `chrome`, `chromium`, `edge`, `firefox`, `opera`,
`safari`, `vivaldi` and `whale`. Anything else is ignored rather than passed
through. This also unlocks age-restricted items, and it is what lets
`gallery-dl` enumerate an Instagram carousel — Instagram answers an anonymous
request with a redirect to its login page, so without cookies a carousel there
lists zero items. Pinterest and X work without it.

## Audio formats, and what they actually buy you

The sources here do not deliver lossless audio. YouTube serves Opus or AAC,
typically around 130 kbps. That is the ceiling, and no conversion afterwards
recovers what the encoder already discarded.

| Choice       | What happens                             | Use it when                             |
| ------------ | ---------------------------------------- | --------------------------------------- |
| **MP3**      | Re-encodes to MP3 V0                     | You need a file that plays on anything  |
| **WAV**      | Decodes to uncompressed PCM              | You are importing into an editor or DAW |
| **Original** | Keeps the delivered stream, no re-encode | You want the highest fidelity available |

MP3 is a second lossy generation stacked on an already lossy source, so it is
the _lowest_ fidelity of the three despite being the most familiar. WAV does
not add detail either: a 12 second clip arrives as roughly 190 KB of Opus and
leaves as a 2.3 MB PCM file at 1536 kbps holding the same information. It is
worth choosing when you want to avoid a re-encode while editing, not because it
sounds better. **Original** is the honest pick when fidelity is the goal.

## What "Best" selects

YouTube ships the same resolution several times over, in different codecs. One
1080p video offered six renditions ranging from 1.3 Mbps AV1 to 5 Mbps AVC1.

yt-dlp's default sort ranks codec above bitrate and prefers AV1, and AV1 is the
most efficient codec on the list, so the default always lands on the _smallest_
file at a given resolution. A control labelled "Best" that reliably picks the
lightest rendition is lying, so these downloads pass `-S res,br`: resolution
first, then bitrate.

One caveat worth knowing. A smaller AV1 file is not automatically a worse one,
because AV1 needs roughly half the bitrate of H.264 for comparable quality. On
the video above the swap went from AV1 at 1.3 Mbps to H.264 at 2.6 Mbps, which
is close to a wash on picture quality. The real wins are that the pick is now
honest, and that H.264 decodes on hardware and imports into editors that still
choke on AV1. The cost is roughly double the file size.

## Notes on safety

Links are checked against a host allowlist before they reach `yt-dlp` or
`gallery-dl`, so the tool cannot be pointed at arbitrary endpoints. URL
shorteners that forward anywhere are deliberately absent from that list.
Timecodes are parsed into integers rather than passed through as text, and the
external tools are always invoked with an argument array, never a shell string.
The file and playback routes refuse any path that resolves outside their output
directory, and the torrent engine does the same for paths inside a torrent.

This is built to run on your own machine, for you. It is not built to be
hosted: "open the containing folder" opens it on the machine running the
server, and there is no account system because there is no second user.

## Responsible use

Pullbox runs locally and does what you point it at. What you point it at is on
you: download only what you have the rights to, and respect the people who made
the thing and the terms of the sites involved. Sharing a torrent stays off
until you turn it on, and when you turn it on you are uploading to strangers
under your own address.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for the setup and the checks that have
to pass. Security reports go through [SECURITY.md](SECURITY.md). Taking part is
covered by the [Code of Conduct](CODE_OF_CONDUCT.md).

## License

MIT. See [LICENSE](LICENSE).
