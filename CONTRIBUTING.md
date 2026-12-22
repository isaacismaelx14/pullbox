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
pnpm dev     # opens the desktop app as a debug build
pnpm build   # the real bundles, under src-tauri/target/release/bundle/
```

`pnpm dev` is the loop for everything. The interface comes from Vite, so a
change under `src/` shows up in the open window; a change under `src-tauri/`
rebuilds and restarts the app. To stay off your own library, set
`PULLBOX_OUTPUT_DIR` and `PULLBOX_TORRENT_DIR` to scratch folders. Compressed and
converted files follow the first one, unless `PULLBOX_COMPRESS_DIR` or
`PULLBOX_CONVERT_DIR` says otherwise.

## Gates

All of these run in CI and all of them have to pass. Run them from the repo
root before opening a pull request.

```bash
pnpm exec prettier --check .
pnpm lint
pnpm typecheck
pnpm test
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml
```

`pnpm exec prettier --write .` fixes formatting. Clippy is run with
`-D warnings`, so a warning is a failure.

The tests are mostly in `src-tauri/tests/`. `server.rs` talks to the app's own
server over HTTP. The `fixture_*` and `golden_*` suites run each module against
the cases in `tests/`, which were cut from the TypeScript backend this one
replaced: a comment that mentions "the TypeScript" means that code, which is in
the history before `src/app/api/` was removed. Add to the unit tests when you
touch anything that resolves a path from input you did not write.

`pnpm test` covers the three modules the interface has its own copy of; see
below.

## Layout

| Path                    | What lives there                                       |
| ----------------------- | ------------------------------------------------------ |
| `src/components/`       | The UI, one file per tool plus shared pieces           |
| `src/lib/`              | Types of what the server answers, and a few pure rules |
| `src-tauri/src/server/` | The routes. Thin: validate, call a module, answer      |
| `src-tauri/src/`        | The logic: downloads, encoding, music, torrents, files |
| `src-tauri/src/lib.rs`  | The desktop shell: the window, the port, the updater   |
| `tests/`                | Fixtures both suites read                              |

Three boundaries worth knowing before you move code around:

- **The interface decides nothing.** It fetches from the app's own server and
  shows the answer. Where a screen has to know a rule before asking — the
  numbers in the compression picker, whether a pasted link is supported — the
  rule exists twice, in `src/lib/` and in Rust, and `tests/golden/` holds both
  copies to the same answers. Change them together.
- **The modules know nothing about HTTP.** Status codes, headers and streams
  stay in `src-tauri/src/server/`. Paths, tool names and clocks arrive in the
  modules as arguments, which is what lets the tests hand them a temporary
  folder and a stub.
- **The no-upload policy belongs to the engine.** If you are changing sharing
  behaviour, the change belongs in `src-tauri/src/torrent.rs`, where the two
  sessions live. No route can make anything able to upload on its own.

## Code style

TypeScript, strict, no `any` and no unsafe assertions. Prefer narrowing a
parsed `unknown` over asserting a shape.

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

## Pull requests

One concern per pull request. Say what changed and why, and how you checked it
— especially for anything that depends on a platform you are not on, since the
macOS build is the only one that has been run by hand so far.

If your change touches what the app tells the user about itself — the footers,
the sharing copy, the README's claims — keep the voice it already has: plain,
concrete, and honest about limits.
