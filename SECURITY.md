# Security

## Reporting a vulnerability

Please report security issues privately, not as a public issue.

Use GitHub's private vulnerability reporting: open the repository's **Security**
tab and choose **Report a vulnerability**. That opens a private advisory
visible only to you and the maintainers.

A useful report says what the problem is, what an attacker could do with it,
and how to reproduce it — a link, a magnet, a file, a crafted request, whatever
triggers it. Include your platform, how Pullbox was installed, and the versions
of `yt-dlp` and `ffmpeg` you are running, since much of the attack surface
passes through them.

Expect an acknowledgement within a week. This is a spare-time project, so there
is no formal response window beyond that, and there is no bounty.

## What is in scope

Pullbox runs on one machine, for the person sitting at it. The interesting
boundary is therefore not authentication — there is none, and there are no
other users — but what the app does with input it did not write: a pasted link,
a magnet, the file list inside a torrent, a metadata response from a remote
service, a filename on disk.

In scope:

- Command injection, or any way to get an argument or a flag of your choosing
  into the `yt-dlp`, `gallery-dl`, `ffmpeg` or `ffprobe` invocations.
- Path traversal: reading, writing, serving, moving or revealing a file outside
  the configured output, compress or torrent directories. This includes paths
  arriving from inside a `.torrent` and names arriving from a remote service.
- Bypassing the host allowlist, so a URL reaches a downloader that should have
  been rejected.
- Causing the torrent engine to upload when sharing has not been turned on.
- Server-side request forgery through the metadata and cover-art lookups,
  including the image URL allowlist.
- Anything that lets a page open in the app's webview reach the local API or
  the filesystem in a way the UI does not.
- Exposure of the loopback torrent API or its token to another process or
  another user on the same machine.

Out of scope:

- Vulnerabilities in `yt-dlp`, `ffmpeg`, `gallery-dl`, `librqbit`, Next.js or
  Tauri themselves. Report those upstream; if Pullbox uses one of them in a way
  that makes an upstream issue exploitable when it otherwise would not be, that
  part is in scope here.
- Releases being unsigned. This is known and documented in the README.
- Deliberately exposing the app to a network. It binds loopback and is not
  built to be hosted; running it behind a tunnel or a reverse proxy is outside
  what it claims to do.
- An attacker who already has code execution or write access to the output
  folders on the machine.
- Reports consisting only of a scanner's output, with no demonstrated impact.

## Supported versions

The latest release and `main`. There are no backports.
