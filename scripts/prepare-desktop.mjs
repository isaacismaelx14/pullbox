/**
 * Stages everything the Tauri shell bundles.
 *
 * `next build` with `output: "standalone"` does not copy the static assets or
 * the public folder into `.next/standalone`, so the server there is incomplete
 * until this runs. Doing it in a script, wired to a pnpm script, keeps the
 * build from being done half-way by accident.
 */
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import process from "node:process";

const root = path.resolve(import.meta.dirname, "..");
const standalone = path.join(root, ".next", "standalone");
const stagedServer = path.join(root, "src-tauri", "resources", "server");
/** Kept only so the old externalBin staging directory can be cleaned up. */
const binaries = path.join(root, "src-tauri", "binaries");

function step(message) {
  console.log(`\n→ ${message}`);
}

function run(command, args) {
  const result = spawnSync(command, args, { cwd: root, stdio: "inherit" });
  if (result.status !== 0) {
    throw new Error(`${command} ${args.join(" ")} failed`);
  }
}

/**
 * Next traces the whole project root into `.next/standalone`, which drags in
 * the local scratch workspaces and the desktop shell itself. None of it is
 * read at runtime, and `.compressed` alone is larger than the rest of the app,
 * so it is dropped on the way into the bundle.
 */
const STAGING_EXCLUDES = new Set([
  ".compressed",
  ".downloads",
  "src-tauri",
  "tsconfig.tsbuildinfo",
]);

function copyInto(source, destination, label, excludes) {
  if (!fs.existsSync(source)) {
    throw new Error(`missing ${label}: ${source}`);
  }
  fs.rmSync(destination, { recursive: true, force: true });
  fs.cpSync(source, destination, {
    recursive: true,
    filter: excludes
      ? (from) => !excludes.has(path.relative(source, from))
      : undefined,
  });
}

if (process.platform !== "darwin") {
  throw new Error("the desktop shell is currently macOS only");
}

step("Building the Next.js app");
run("pnpm", ["build"]);

step("Completing the standalone output");
if (!fs.existsSync(path.join(standalone, "server.js"))) {
  throw new Error(`no standalone server at ${standalone}`);
}
copyInto(
  path.join(root, ".next", "static"),
  path.join(standalone, ".next", "static"),
  "static assets",
);
copyInto(
  path.join(root, "public"),
  path.join(standalone, "public"),
  "public folder",
);

step("Staging the server as a Tauri resource");
// Staged under a plain directory name because Tauri's resource matcher walks a
// named directory, while a glob would skip the dot-prefixed paths inside.
copyInto(standalone, stagedServer, "standalone output", STAGING_EXCLUDES);

step("Staging the node runtime");
// Staged as a resource, not a Tauri externalBin. External binaries land in
// Contents/MacOS/, which macOS reserves for the app's own executable, and a
// child launched from there inherits the bundle identity: it showed up as its
// own Dock tile and intercepted Apple events meant for the app.
const sidecar = path.join(path.dirname(stagedServer), "node");
fs.mkdirSync(path.dirname(sidecar), { recursive: true });
// The node running this script is the one the app should ship with.
fs.copyFileSync(process.execPath, sidecar);
fs.chmodSync(sidecar, 0o755);

// Leftover from the externalBin layout; stale copies would still be bundled.
fs.rmSync(binaries, { recursive: true, force: true });

console.log(`\nReady. node ${process.version} staged at ${sidecar}`);
