/**
 * Walks one torrent-files scenario and prints what it answered.
 *
 * Spawned once per scenario, for two reasons that both come down to module
 * load time. The engine's address is frozen when src/lib/torrent.ts loads, so
 * a scenario that asks where a torrent wrote has to have its stub engine
 * listening before the import; and `os.platform` is patched in place, so a
 * reveal scenario can exercise all three branches on one machine instead of
 * only the one this machine runs.
 */
import fs from "node:fs/promises";
import http from "node:http";
import os from "node:os";
import path from "node:path";

const scenario = JSON.parse(process.argv[2]);
const root = process.env.PULLBOX_TORRENT_DIR;
const recorded = process.env.STUB_ARGV;

const absolute = (spelled) =>
  spelled.replace("{{root}}", root).split("/").join(path.sep);

/* The folder the scenario describes. */

for (const spelled of scenario.folders ?? []) {
  await fs.mkdir(absolute(spelled), { recursive: true });
}

for (const [spelled, file] of Object.entries(scenario.files ?? {})) {
  const target = absolute(spelled);
  await fs.mkdir(path.dirname(target), { recursive: true });
  // A file of no bytes is a placeholder the engine has not filled yet, and
  // the module has something to say about those.
  await fs.writeFile(target, "x".repeat(file.bytes ?? 1));
}

for (const [spelled, target] of Object.entries(scenario.symlinks ?? {})) {
  const link = absolute(spelled);
  await fs.mkdir(path.dirname(link), { recursive: true });
  await fs.symlink(absolute(target), link);
}

/* The engine, when one is wanted. */

let engine;
if (scenario.engine) {
  engine = http.createServer((request, response) => {
    if (request.url !== "/torrents") {
      response.writeHead(404).end();
      return;
    }
    response.writeHead(200, { "content-type": "application/json" }).end(
      JSON.stringify({
        torrents: (scenario.engine.torrents ?? []).map((torrent, index) => ({
          infoHash: torrent.infoHash,
          name: torrent.name ?? `torrent ${index}`,
          state: "live",
          paused: false,
          finished: true,
          error: null,
          progressBytes: 1,
          totalBytes: 1,
          uploadedBytes: 0,
          downloadBps: 0,
          uploadBps: 0,
          peers: 0,
          sharing: false,
          outputDir: absolute(torrent.outputDir),
        })),
        status: {
          engine: "stub",
          version: "0",
          outputDir: absolute(scenario.engine.outputDir),
          seedAll: false,
        },
      }),
    );
  });
  await new Promise((resolve) => engine.listen(0, "127.0.0.1", resolve));
  process.env.PULLBOX_TORRENT_API = `http://127.0.0.1:${engine.address().port}`;
  process.env.PULLBOX_TORRENT_TOKEN = "stub";
}

/* The platform, when the scenario is about a file manager. */

if (scenario.platform) {
  // Patched before the import, and on the module object the source itself
  // holds, so the branch under test is the one this scenario named.
  os.platform = () => scenario.platform;
}

const files = await import("../../../src/lib/torrent-files.ts");

// `realpath` is applied to the root inside the module, and on macOS that turns
// /var into /private/var, so the answers are reported against the root the
// module resolved rather than the one this probe was handed.
const resolvedRoot = await fs.realpath(root).catch(() => root);

/**
 * A path only means something here next to the folder it sits in.
 *
 * Which root to measure against is not a detail: a token is resolved for real,
 * links and all, while the folder the engine named is only resolved
 * lexically. So the same two folders have two spellings, and an answer is
 * reported against the one the call that produced it used.
 */
const relative = (absolutePath, against = resolvedRoot) =>
  absolutePath === null
    ? null
    : path.relative(against, absolutePath).split(path.sep).join("/");

/** Either spelling of the root, so an argv reads the same on every machine. */
const unroot = (value) =>
  value.replaceAll(resolvedRoot, "{{root}}").replaceAll(root, "{{root}}");

let answer;
if (scenario.ask === "encode") {
  answer = { token: files.encodeToken(scenario.relative) };
} else if (scenario.ask === "list") {
  answer = { files: await files.listMediaFiles(absolute(scenario.dir)) };
} else if (scenario.ask === "count") {
  // How many, not which: the walk stops counting before it sorts, so which
  // files survive the cap is whatever order the filesystem handed back.
  const found = await files.listMediaFiles(absolute(scenario.dir));
  answer = { count: found.length };
} else if (scenario.ask === "resolve") {
  const resolved = await files.resolveMediaFile(
    absolute(scenario.dir),
    scenario.token ?? files.encodeToken(scenario.relative),
  );
  answer = { path: relative(resolved) };
} else if (scenario.ask === "folder") {
  const found = await files.torrentFolder(scenario.hash);
  answer =
    found === null
      ? { folder: null }
      : {
          folder: {
            name: found.torrent.name,
            dir: relative(found.dir, path.resolve(root)),
          },
        };
} else if (scenario.ask === "reveal") {
  const ok = await files.revealOnDisk(absolute(scenario.target));
  const written = await fs.readFile(recorded, "utf8").catch(() => null);
  const lines = (written ?? "").split("\n").filter((line) => line.length > 0);
  answer = {
    ok,
    // What the stub was handed, or nothing at all when no file manager was
    // reached: that difference is half of what these scenarios are for.
    spawned:
      lines.length === 0
        ? null
        : { bin: lines[0], args: lines.slice(1).map(unroot) },
  };
} else {
  throw new Error(`the probe does not know how to ask "${scenario.ask}"`);
}

process.stdout.write(JSON.stringify(answer));
if (engine) engine.close();
process.exit(0);
