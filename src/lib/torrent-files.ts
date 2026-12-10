/**
 * What a finished torrent left on disk.
 *
 * The engine knows which files a torrent *declares* — that is what `preview`
 * returns — but nothing in the Rust shell exposes the finished folder, and the
 * jobs index never hears about a torrent at all. So the honest source for
 * "what can I watch now" is the folder itself, read here, on the Node side,
 * with the engine consulted only for where that folder is.
 *
 * Everything in this module degrades to "nothing there" rather than throwing:
 * a torrent that is still checking, was deleted from disk, or holds no media
 * is an ordinary state of the world, not a failure to report.
 */

import { spawn } from "node:child_process";
import fs from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { insideRoot } from "./playback";
import { snapshot, type TorrentView } from "./torrent";
import { isAudioFileName, isPlayableFile } from "./validate";

/** Deeper than this inside a torrent is not a media layout any more. */
const MAX_DEPTH = 5;

/** A list this long is already unusable; it is for choosing, not auditing. */
const MAX_FILES = 300;

export type TorrentMediaKind = "video" | "audio";

export type TorrentMediaFile = {
  /**
   * The file's id in a URL: its path inside the torrent's folder, in
   * base64url. A position in the list would be shorter and wrong — the list is
   * rebuilt from disk on every request, so an index starts pointing at a
   * different file the moment one more file lands or is deleted.
   */
  token: string;
  /** Path relative to the torrent's folder. Always `/` separated. */
  path: string;
  name: string;
  bytes: number;
  kind: TorrentMediaKind;
};

export type TorrentFolder = { torrent: TorrentView; dir: string };

/* -------------------------------------------------------------------------- */
/* Tokens                                                                     */
/* -------------------------------------------------------------------------- */

export function encodeToken(relative: string): string {
  return Buffer.from(relative, "utf8").toString("base64url");
}

function decodeToken(token: string): string | null {
  if (!/^[A-Za-z0-9_-]{1,2048}$/.test(token)) return null;

  const relative = Buffer.from(token, "base64url").toString("utf8");
  // Re-encoding has to give back the same token, so a near-miss is refused
  // instead of quietly resolving to whatever base64url decoded it to.
  if (relative.length === 0 || encodeToken(relative) !== token) return null;
  if (relative.includes("\0") || path.isAbsolute(relative)) return null;

  const segments = relative.split("/");
  if (segments.some((s) => s.length === 0 || s === "." || s === "..")) {
    return null;
  }
  return relative;
}

/* -------------------------------------------------------------------------- */
/* Locating a torrent's folder                                                */
/* -------------------------------------------------------------------------- */

/**
 * A torrent writes either into the engine's output root or into a folder of
 * its own directly under it, so both are accepted and nothing else is: the
 * path still comes from the engine rather than the request, and this keeps a
 * reveal or a stream from ever addressing the rest of the disk.
 */
function dirInsideRoot(outputDir: string, engineRoot: string): string | null {
  const resolved = path.resolve(outputDir);
  const root = path.resolve(engineRoot);
  return resolved === root || resolved.startsWith(root + path.sep)
    ? resolved
    : null;
}

/**
 * The torrent and the folder it wrote into, or null when the engine has never
 * heard of that info hash. Throws only what the engine client throws, so a
 * route can hand it to `engineErrorStatus` unchanged.
 */
export async function torrentFolder(
  hash: string,
): Promise<TorrentFolder | null> {
  const snap = await snapshot();
  const wanted = hash.toLowerCase();
  const torrent = snap.torrents.find(
    (candidate) => candidate.infoHash.toLowerCase() === wanted,
  );
  if (!torrent) return null;

  const dir = dirInsideRoot(torrent.outputDir, snap.status.outputDir);
  return dir === null ? null : { torrent, dir };
}

/* -------------------------------------------------------------------------- */
/* Reading the folder                                                         */
/* -------------------------------------------------------------------------- */

/**
 * Every media file in the folder, nested folders included.
 *
 * Symlinks are skipped outright rather than resolved and checked: a torrent's
 * folder is bytes other people sent, and the only guarantee worth having is
 * that reading it never leaves it.
 */
export async function listMediaFiles(
  outputDir: string,
): Promise<TorrentMediaFile[]> {
  let root: string;
  try {
    root = await fs.realpath(outputDir);
  } catch {
    // Still downloading, or the folder was deleted from under us.
    return [];
  }

  const files: TorrentMediaFile[] = [];

  async function walk(dir: string, prefix: string, depth: number) {
    if (depth > MAX_DEPTH || files.length >= MAX_FILES) return;

    let entries;
    try {
      entries = await fs.readdir(dir, { withFileTypes: true });
    } catch {
      // An unreadable folder is one fewer folder, not an error for the caller.
      return;
    }

    for (const entry of entries) {
      if (files.length >= MAX_FILES) return;
      if (entry.isSymbolicLink() || entry.name.startsWith(".")) continue;

      const relative =
        prefix.length > 0 ? `${prefix}/${entry.name}` : entry.name;

      if (entry.isDirectory()) {
        await walk(path.join(dir, entry.name), relative, depth + 1);
        continue;
      }
      if (!entry.isFile() || !isPlayableFile(entry.name)) continue;

      let bytes: number;
      try {
        bytes = (await fs.stat(path.join(dir, entry.name))).size;
      } catch {
        continue;
      }
      // An empty file is a placeholder the engine has not filled yet.
      if (bytes === 0) continue;

      files.push({
        token: encodeToken(relative),
        path: relative,
        name: entry.name,
        bytes,
        kind: isAudioFileName(entry.name) ? "audio" : "video",
      });
    }
  }

  await walk(root, "", 0);

  // Numeric, so episode 2 comes before episode 10 rather than after it.
  return files.sort((a, b) =>
    a.path.localeCompare(b.path, undefined, { numeric: true }),
  );
}

/**
 * The absolute path a token names, or null when it names nothing playable.
 * The real path is taken first and the containment check the download routes
 * use is applied to it, so a symlink planted inside the folder cannot point
 * playback anywhere else.
 */
export async function resolveMediaFile(
  outputDir: string,
  token: string,
): Promise<string | null> {
  const relative = decodeToken(token);
  if (relative === null || !isPlayableFile(relative)) return null;

  let root: string;
  try {
    root = await fs.realpath(outputDir);
  } catch {
    return null;
  }

  let real: string;
  try {
    real = await fs.realpath(path.join(root, ...relative.split("/")));
  } catch {
    return null;
  }

  const inside = insideRoot(real, root);
  if (inside === null) return null;

  try {
    if (!(await fs.stat(inside)).isFile()) return null;
  } catch {
    return null;
  }
  return inside;
}

/* -------------------------------------------------------------------------- */
/* Reveal                                                                     */
/* -------------------------------------------------------------------------- */

/**
 * Opens a path in the OS file manager: a folder opens itself, a file opens its
 * folder with the file selected. Same shape as `revealJob` in lib/jobs, down
 * to spawning an argument array so nothing reaches a shell.
 */
export async function revealOnDisk(target: string): Promise<boolean> {
  let directory: boolean;
  try {
    directory = (await fs.stat(target)).isDirectory();
  } catch {
    return false;
  }

  const platform = os.platform();
  const command =
    platform === "darwin"
      ? { bin: "open", args: directory ? [target] : ["-R", target] }
      : platform === "win32"
        ? {
            bin: "explorer",
            args: directory ? [target] : [`/select,${target}`],
          }
        : {
            bin: "xdg-open",
            args: [directory ? target : path.dirname(target)],
          };

  return new Promise((resolve) => {
    const child = spawn(command.bin, command.args, { stdio: "ignore" });
    child.on("error", () => resolve(false));
    child.on("close", () => resolve(true));
  });
}
