# Pullbox

A local web UI for `yt-dlp`. Paste a YouTube or Pinterest link, pick a format,
optionally trim a section, and save the file.

## Requirements

`yt-dlp` and `ffmpeg` must be on your PATH.

```bash
brew install yt-dlp ffmpeg
```

## Running

```bash
pnpm install && pnpm dev
```

Open http://localhost:3000.

## Desktop app (macOS, Apple Silicon)

`src-tauri/` wraps the same web app in a Tauri v2 shell. Nothing in `src/` is
desktop-specific: `pnpm dev` keeps working exactly as above.

```bash
pnpm desktop:build
```

That one command builds the Next.js app, completes the standalone output (Next
does not copy `.next/static` or `public` into it), stages the server and a
`node` sidecar as bundle resources, and produces
`src-tauri/target/release/bundle/macos/Pullbox.app`. Double-clicking it opens a
native window with no terminal involved. `pnpm desktop:dev` does the same
staging and then runs the shell as a debug build.

How the shell behaves:

- The prebuilt Next server runs as a child process, not as a Rust port. The
  shell asks the OS for a free loopback port, hands it to the child as `PORT`,
  and waits until the server answers before the window is shown.
- The child's `PATH` is prefixed with `/opt/homebrew/bin` and `/usr/local/bin`.
  An app launched from Finder inherits a bare `PATH`, so without this every
  download would fail to find `yt-dlp`, `gallery-dl` or `ffmpeg`.
- Downloads go to `~/Movies/Pullbox`. Because `PULLBOX_OUTPUT_DIR` is set, the
  six-hour retention sweep is off: a folder you own is never emptied on a timer.
- The child is killed when the window closes and when the app quits, so no
  server is left holding a port.

## What it does

- **Separate sections per source.** YouTube and Pinterest each keep their own
  draft, format choices and queue. Pasting a link for the other source switches
  the tab and carries the link across.
- **Metadata preview.** Pasting a link runs a metadata-only probe and shows the
  title, channel, duration and thumbnail before you commit to a download.
- **Video or audio.** Video downloads merge to MP4, capped at best, 1080p or
  720p. Audio downloads fetch an audio-only stream, so no video is transferred.
  YouTube publishes several renditions of the same resolution, so these pick the
  highest-bitrate one rather than yt-dlp's default (see below).
- **Trimming.** Give a start and end time as `mm:ss` or `hh:mm:ss` and only that
  section is fetched, cut on keyframes.
- **Live progress.** Each job streams progress over Server-Sent Events, so
  percentage, transfer speed and ETA update as the download runs.
- **Queue survives reloads.** Jobs live on the server, so refreshing the page
  reconnects to anything still running.

Two downloads run at a time; the rest queue.

## Audio formats, and what they actually buy you

Neither source delivers lossless audio. YouTube serves Opus or AAC, typically
around 130 kbps. That is the ceiling, and no conversion afterwards recovers what
the encoder already discarded.

| Choice       | What happens                                    | Use it when                                  |
| ------------ | ----------------------------------------------- | -------------------------------------------- |
| **MP3**      | Re-encodes to MP3 V0                            | You need a file that plays on anything        |
| **WAV**      | Decodes to uncompressed PCM                     | You are importing into an editor or DAW       |
| **Original** | Keeps the delivered stream, no re-encode        | You want the highest fidelity available       |

MP3 is a second lossy generation stacked on an already lossy source, so it is
the *lowest* fidelity of the three despite being the most familiar. WAV does not
add detail either: a 12 second clip arrives as roughly 190 KB of Opus and leaves
as a 2.3 MB PCM file at 1536 kbps holding the same information. It is worth
choosing when you want to avoid a re-encode while editing, not because it sounds
better. **Original** is the honest pick when fidelity is the goal.

## What "Best" selects

YouTube ships the same resolution several times over, in different codecs. One
1080p video offered six renditions ranging from 1.3 Mbps AV1 to 5 Mbps AVC1.

yt-dlp's default sort ranks codec above bitrate and prefers AV1, and AV1 is the
most efficient codec on the list, so the default always lands on the *smallest*
file at a given resolution. A control labelled "Best" that reliably picks the
lightest rendition is lying, so these downloads pass `-S res,br`: resolution
first, then bitrate.

One caveat worth knowing. A smaller AV1 file is not automatically a worse one,
because AV1 needs roughly half the bitrate of H.264 for comparable quality. On
the video above the swap went from AV1 at 1.3 Mbps to H.264 at 2.6 Mbps, which
is close to a wash on picture quality. The real wins are that the pick is now
honest, and that H.264 decodes on hardware and imports into editors that still
choke on AV1. The cost is roughly double the file size.

## Configuration

| Variable                        | Default        | Purpose                          |
| ------------------------------- | -------------- | -------------------------------- |
| `PULLBOX_YTDLP`                 | `yt-dlp`       | Path to the yt-dlp binary        |
| `PULLBOX_OUTPUT_DIR`            | `./.downloads` | Where finished files are written |
| `PULLBOX_COOKIES_FROM_BROWSER`  | unset          | Browser profile to read cookies from |

Finished files are written to a per-job folder under the output directory and
swept after six hours.

### When YouTube asks you to sign in

YouTube intermittently answers `Please sign in` to unauthenticated clients. Set
`PULLBOX_COOKIES_FROM_BROWSER` to a browser you are signed into and yt-dlp will
reuse its cookies:

```bash
PULLBOX_COOKIES_FROM_BROWSER=chrome pnpm dev
```

Accepted values are `brave`, `chrome`, `chromium`, `edge`, `firefox`, `opera`,
`safari`, `vivaldi` and `whale`. Anything else is ignored rather than passed
through. This also unlocks age-restricted items.

## Notes on safety

Links are checked against a host allowlist (YouTube and Pinterest only) before
they reach `yt-dlp`. Timecodes are parsed into integers rather than passed
through as text, and `yt-dlp` is always invoked with an argument array, never a
shell string. The file route refuses to serve any path that resolves outside the
output directory.

This runs on your own machine. Download only what you have the rights to.
