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
  const result = spawnSync(command, args, {
    cwd: root,
    stdio: "inherit",
    // Windows ships pnpm as pnpm.cmd, and Node will not resolve a .cmd from
    // PATH unless the call goes through a shell. Without this the build fails
    // in the same instant it starts, having printed nothing.
    shell: process.platform === "win32",
  });

  // Separated on purpose: a command that never started and one that ran and
  // failed are different problems, and reporting both as "failed" is what made
  // the Windows case take a round trip through CI to understand.
  if (result.error) {
    throw new Error(
      `${command} ${args.join(" ")} could not start: ${result.error.message}`,
    );
  }
  if (result.status !== 0) {
    throw new Error(
      `${command} ${args.join(" ")} exited with status ${result.status}`,
    );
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
    // The whole reason the shipped app could not start. pnpm lays the server's
    // dependencies out as relative links into a store — `node_modules/next`
    // points at `.pnpm/next@…/node_modules/next` — and cpSync, left to itself,
    // rewrites every one of them as an absolute path back into the directory
    // it copied from. On this machine that still resolves, so the staged copy
    // looks fine; inside a bundle on someone else's computer the links name a
    // build directory that was never there, and the server dies on
    // `Cannot find module 'next'` before it can listen.
    verbatimSymlinks: true,
    filter: excludes
      ? (from) => !excludes.has(path.relative(source, from))
      : undefined,
  });
}

/**
 * Refuses to hand the bundler a server that cannot run anywhere but here.
 *
 * Everything the staged tree needs has to be inside it, named relatively. A
 * link that is absolute, or that climbs out of the directory, resolves on the
 * machine that built it and nowhere else — which is exactly how a release went
 * out that opened a window only to say the server had died. The build is the
 * last place this is cheap to notice, so it is noticed here.
 */
function assertSelfContained(root) {
  const escapees = [];

  const walk = (dir) => {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      const here = path.join(dir, entry.name);
      if (entry.isSymbolicLink()) {
        const target = fs.readlinkSync(here);
        const resolved = path.resolve(path.dirname(here), target);
        if (
          path.isAbsolute(target) ||
          path.relative(root, resolved).startsWith("..")
        ) {
          escapees.push(`${path.relative(root, here)} -> ${target}`);
        }
        continue; // Never follow one: the store is full of cycles.
      }
      if (entry.isDirectory()) walk(here);
    }
  };

  walk(root);

  if (escapees.length > 0) {
    throw new Error(
      `the staged server points outside itself, so it will not run once bundled:\n  ${escapees
        .slice(0, 10)
        .join(
          "\n  ",
        )}${escapees.length > 10 ? `\n  …and ${escapees.length - 10} more` : ""}`,
    );
  }

  // The one require that has to work before anything else can.
  const entry = path.join(root, "node_modules", "next", "package.json");
  if (!fs.existsSync(entry)) {
    throw new Error(`the staged server cannot resolve next: no ${entry}`);
  }

  console.log(
    `  self-contained: no link leaves ${path.relative(root, root) || "the staged server"}`,
  );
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
assertSelfContained(stagedServer);

step("Staging the node runtime");
// Staged as a resource, not a Tauri externalBin. External binaries land in
// Contents/MacOS/, which macOS reserves for the app's own executable, and a
// child launched from there inherits the bundle identity: it showed up as its
// own Dock tile and intercepted Apple events meant for the app.
// Windows refuses to execute a file with no extension, so the staged copy
// keeps the host executable's own name. The Rust shell looks for the matching
// one, and a stale copy from the other platform is removed rather than left to
// be bundled alongside it.
const NODE_NAMES = { win32: "node.exe", other: "node" };
const nodeName = NODE_NAMES[process.platform] ?? NODE_NAMES.other;
const sidecar = path.join(path.dirname(stagedServer), nodeName);
fs.mkdirSync(path.dirname(sidecar), { recursive: true });
for (const name of new Set(Object.values(NODE_NAMES))) {
  if (name !== nodeName) {
    fs.rmSync(path.join(path.dirname(stagedServer), name), { force: true });
  }
}
// The node running this script is the one the app should ship with.
fs.copyFileSync(process.execPath, sidecar);
fs.chmodSync(sidecar, 0o755);

// Leftover from the externalBin layout; stale copies would still be bundled.
fs.rmSync(binaries, { recursive: true, force: true });

console.log(`\nReady. node ${process.version} staged at ${sidecar}`);
