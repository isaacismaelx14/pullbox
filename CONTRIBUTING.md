# Contributing to Pullbox

Thanks for looking. Pullbox is a small project with a specific shape, so this
file is mostly about that shape rather than about process.

Bug reports and small, focused pull requests are welcome. For anything larger —
a new tool, a new source, a change to how the torrent engine handles uploading
— open an issue first so the design can be agreed before you spend the
afternoon on it.

## Setting up

You need Node 22+, pnpm 11 and Rust 1.92+, plus `yt-dlp` and `ffmpeg` on your
`PATH` (and `gallery-dl` if you are touching the multi-item code paths). The
README's prerequisites section has the install line for each platform. On
Debian or Ubuntu, the desktop shell also needs the webview packages listed
there.

```bash
pnpm install
pnpm dev            # web UI only, on http://localhost:3000
pnpm desktop:dev    # stages the server and runs the Tauri shell as a debug build
pnpm desktop:build  # the real bundles, under src-tauri/target/release/bundle/
```

`pnpm dev` is the fast loop for anything in `src/`. The BitTorrent engine lives
in the Rust shell, so torrents are absent there; run `cargo run --bin torrentd`
in `src-tauri` and export the `PULLBOX_TORRENT_API` and `PULLBOX_TORRENT_TOKEN`
it prints to get them back.

## Gates

All of these run in CI and all of them have to pass. Run them from the repo
root before opening a pull request.

```bash
pnpm exec prettier --check .
pnpm lint
pnpm exec tsc --noEmit
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo clippy --manifest-path src-tauri/Cargo.toml -- -D warnings
```

`pnpm exec prettier --write .` fixes formatting. Clippy is run with
`-D warnings`, so a warning is a failure.

The Rust side has unit tests, mostly around path containment in the torrent
engine. Run them with
`cargo test --manifest-path src-tauri/Cargo.toml`, and add to them when you
touch anything that resolves a path from input you did not write. There is no
JavaScript test runner in the project yet; if you add one, that is an issue
worth opening first.

## Layout

| Path              | What lives there                                              |
| ----------------- | ------------------------------------------------------------- |
| `src/app/api/`    | Route handlers. Thin: validate, call into `src/lib/`, answer  |
| `src/lib/`        | The logic. Everything that touches a binary or the filesystem |
| `src/components/` | The UI, one file per tool plus shared pieces                  |
| `src-tauri/src/`  | The desktop shell and the BitTorrent engine                   |
| `scripts/`        | `prepare-desktop.mjs`, which stages the server for the bundle |

Two boundaries worth knowing before you move code around:

- **Server-only modules stay server-only.** Anything reaching for
  `node:child_process` or `node:fs` can never be imported by a client
  component. Where the browser needs the same logic, the pure part is split
  into its own module — `compress-presets.ts` exists so the picker shows the
  numbers the encoder will actually use, and `track-name.ts` so the library can
  parse a filename without pulling in `ffprobe`. Only types cross that line,
  and types are erased.
- **The no-upload policy belongs to the engine.** `src/lib/torrent.ts` is a
  typed client for a loopback API; it cannot make anything able to upload. If
  you are changing sharing behaviour, the change belongs in
  `src-tauri/src/torrent.rs`, where the two sessions live.

Route handlers set `runtime = "nodejs"` and `dynamic = "force-dynamic"`, since
they shell out and read the filesystem. Follow the neighbours.

## Code style

TypeScript, strict, no `any` and no unsafe assertions. Prefer narrowing a
parsed `unknown` over asserting a shape — the lookup and preferences modules
show the pattern, including what happens when the file on disk is corrupt.

Prettier owns formatting, including Tailwind class order through
`prettier-plugin-tailwindcss`. Do not hand-sort classes; run the formatter.

### Comments explain why, not what

This is the one convention that matters most here, because the codebase leans
on it heavily. A comment earns its place by recording a decision someone would
otherwise undo:

```ts
// Matched against a fixed list so the value can never inject extra flags.
return COOKIE_BROWSERS.includes(raw) ? raw : null;
```

```ts
/**
 * A found pair is permanent, so only misses expire: a label can publish an art
 * track months after the clip, and a search that failed then should not keep
 * failing for ever.
 */
```

Rules of thumb drawn from the existing code:

- Comment the non-obvious decision, the measurement behind a constant, the
  trade-off, the failure mode that is deliberately swallowed. Not the
  mechanics of the line below.
- No comment that restates the code (`// loop over the jobs`), no section
  headers that only name the next function, no TODOs without an issue.
- Doc comments (`/** ... */`) go on exported types, functions and fields whose
  purpose or constraint is not visible from the name — "Null for folders
  adopted from disk, where the origin is unknowable" is worth three lines of
  reading later.
- Write them as prose, in English, in full sentences. They are read far more
  often than they are written.
- `catch {}` blocks say why the failure is acceptable, or they do not exist.

Rust follows the same idea with `///` and `//!`; `src-tauri/src/torrent.rs`
opens with a module comment explaining why `disable-upload` is a cargo feature
rather than a runtime flag, which is exactly the kind of thing that gets
"cleaned up" by someone who was never told.

## Branches and commits

Branch names are `<type>/<short-kebab-description>`, using the Conventional
Commits types: `feat`, `fix`, `refactor`, `chore`, `docs`, `test`, `perf`,
`ci`, `build`, `style`. For example `feat/torrent-file-picker` or
`fix/wav-cover-note`.

Commit messages are Conventional Commits, `type(scope): subject`, with the
subject lowercase, in the imperative, and describing the outcome rather than
the diff. The existing history is the reference:

```
feat(downloads): one queue for links, magnets and torrents
perf(downloads): stop asking youtube what it already answered
style: format deezer lookup modules
```

Do not add `Co-Authored-By`, "Generated with…" or any other AI attribution line
to commits or pull requests.

Keep formatting-only commits separate from behaviour changes, and add their
hashes to `.git-blame-ignore-revs` so `git blame` stays useful. Enable it once
per clone with:

```bash
git config blame.ignoreRevsFile .git-blame-ignore-revs
```

`AGENTS.md` carries a block between `<!-- BEGIN:nextjs-agent-rules -->` markers
that `next dev` writes and re-adds. Commit it as it is; deleting it from a diff
only recreates the change.

## Pull requests

One concern per pull request. Say what changed and why, and how you checked it
— especially for anything that depends on a platform you are not on, since the
macOS build is the only one that has been run by hand so far.

If your change touches what the app tells the user about itself — the footers,
the sharing copy, the README's claims — keep the voice it already has: plain,
concrete, and honest about limits.
