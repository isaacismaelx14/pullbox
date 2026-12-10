## What this changes

<!-- One concern per pull request. What changed, and why. -->

## Why

<!-- The problem it solves, or a link to the issue it closes. -->

## How it was checked

<!--
What you actually ran or clicked. The macOS build is the only one that has been
run by hand, so if your change touches the shell, packaging or anything
platform-specific, say which platform you tested on.
-->

## Checklist

- [ ] `pnpm exec prettier --check .`
- [ ] `pnpm lint`
- [ ] `pnpm exec tsc --noEmit`
- [ ] `cargo fmt --manifest-path src-tauri/Cargo.toml --check` (if the Rust shell changed)
- [ ] `cargo clippy --manifest-path src-tauri/Cargo.toml -- -D warnings` (if the Rust shell changed)
- [ ] Conventional Commits in the subject lines, branch named `<type>/<short-kebab-description>`
- [ ] New comments explain _why_, and only where the decision is not obvious
- [ ] The README and the in-app copy still describe what the app actually does
