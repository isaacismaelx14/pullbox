import { spawn, type ChildProcess } from "node:child_process";
import fs from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { randomUUID } from "node:crypto";
import { FFMPEG_BIN } from "./compress";

/**
 * HLS, not a piped fragmented mp4.
 *
 * The desktop build runs in WebKit, and WebKit will not play a media response
 * that answers `Range` with 200: it asks for a range on every media request
 * and gives up when the server cannot serve one. A live encode has no length
 * to range over, so the piped-mp4 shape could never satisfy it — Chromium
 * played it only because Chromium is lenient about this.
 *
 * HLS sidesteps the problem instead of fighting it. Each segment is a small,
 * complete file on disk that ranges fine, the playlist grows as segments are
 * written, and WebKit plays HLS natively with no media-source shim. Playback
 * starts about two seconds in rather than after the whole file is converted.
 */

/**
 * Segment length, which is also the playlist's TARGETDURATION and therefore
 * the client's reload interval. A growing playlist is re-read on that cadence
 * and the player holds several segments before it starts, so startup is paced
 * by this number far more than by how fast ffmpeg runs: the encoder reaches a
 * playable playlist in about a second either way. Four seconds made that wait
 * several times longer than the work behind it.
 */
const SEGMENT_SECONDS = 2;

/** Nothing has asked for this session in this long, so stop encoding it. */
const IDLE_MS = 5 * 60_000;
const SWEEP_MS = 60_000;

/** Giving up is better than a request that hangs until the client times out. */
const FIRST_SEGMENT_TIMEOUT_MS = 60_000;
const POLL_MS = 150;

/** Exactly what `-hls_segment_filename` below produces, and nothing else. */
const SEGMENT_NAME = /^seg\d{5}\.ts$/;

const PLAYLIST_NAME = "index.m3u8";

export type HlsSession = {
  id: string;
  dir: string;
  filePath: string;
  child: ChildProcess;
  /** Set when ffmpeg dies before writing a playable segment. */
  failed: boolean;
  lastAccess: number;
};

/**
 * On `globalThis` for the same reason the job registry is: a dev-server reload
 * re-evaluates the module, and a second registry would orphan every encoder
 * the first one started.
 */
type Registry = {
  sessions: Map<string, HlsSession>;
  sweep: NodeJS.Timeout | null;
  exitHooked: boolean;
};

const globalRef = globalThis as typeof globalThis & {
  __pullboxHls?: Registry;
};

function registry(): Registry {
  if (!globalRef.__pullboxHls) {
    globalRef.__pullboxHls = {
      sessions: new Map(),
      sweep: null,
      exitHooked: false,
    };
  }
  return globalRef.__pullboxHls;
}

/* -------------------------------------------------------------------------- */
/* Lifecycle                                                                  */
/* -------------------------------------------------------------------------- */

function destroy(session: HlsSession): void {
  registry().sessions.delete(session.id);
  session.child.kill("SIGKILL");
  // The directory holds only segments this session wrote, under a uuid of its
  // own, so there is nothing of the user's to lose here.
  void fs.rm(session.dir, { recursive: true, force: true }).catch(() => {});
}

function startSweep(): void {
  const state = registry();
  if (state.sweep) return;

  state.sweep = setInterval(() => {
    const now = Date.now();
    for (const session of [...state.sessions.values()]) {
      if (now - session.lastAccess > IDLE_MS) destroy(session);
    }
    if (state.sessions.size === 0 && state.sweep) {
      clearInterval(state.sweep);
      state.sweep = null;
    }
  }, SWEEP_MS);

  // Node keeps running for a bare interval; this one should never hold it open.
  state.sweep.unref?.();

  if (!state.exitHooked) {
    state.exitHooked = true;
    for (const signal of ["exit", "SIGINT", "SIGTERM"] as const) {
      process.on(signal, () => {
        for (const session of [...state.sessions.values()]) {
          session.child.kill("SIGKILL");
        }
      });
    }
  }
}

/* -------------------------------------------------------------------------- */
/* Encoding                                                                   */
/* -------------------------------------------------------------------------- */

export function hlsArgs(input: {
  filePath: string;
  videoBitrateKbps: number;
  dir: string;
}): string[] {
  return [
    "-nostdin",
    "-hide_banner",
    "-loglevel",
    "error",
    "-i",
    input.filePath,
    "-c:v",
    "h264_videotoolbox",
    "-b:v",
    `${input.videoBitrateKbps}k`,
    "-c:a",
    "aac",
    "-b:a",
    "128k",
    "-f",
    "hls",
    "-hls_time",
    String(SEGMENT_SECONDS),
    // `event`, not `vod`: the playlist is readable while it is still growing,
    // and segments are never dropped, so the player can seek back over
    // everything written so far.
    "-hls_playlist_type",
    "event",
    "-hls_list_size",
    "0",
    "-hls_flags",
    "independent_segments",
    "-hls_segment_filename",
    path.join(input.dir, "seg%05d.ts"),
    path.join(input.dir, PLAYLIST_NAME),
  ];
}

/** The playlist only names a segment once that segment is complete on disk. */
async function playlistHasSegment(dir: string): Promise<boolean> {
  try {
    const text = await fs.readFile(path.join(dir, PLAYLIST_NAME), "utf8");
    return text.includes(".ts");
  } catch {
    return false;
  }
}

async function waitForFirstSegment(session: HlsSession): Promise<void> {
  const deadline = Date.now() + FIRST_SEGMENT_TIMEOUT_MS;

  while (Date.now() < deadline) {
    if (await playlistHasSegment(session.dir)) return;
    if (session.failed) throw new Error("That file could not be converted.");
    await new Promise((resolve) => setTimeout(resolve, POLL_MS));
  }

  destroy(session);
  throw new Error("Converting that file took too long.");
}

/**
 * One session per file, reused while it lives. The player re-fetches the
 * playlist as it grows, and without reuse each of those polls would start
 * another encoder over the same video.
 */
export async function ensureSession(input: {
  filePath: string;
  videoBitrateKbps: number;
}): Promise<HlsSession> {
  const state = registry();

  for (const session of state.sessions.values()) {
    if (session.filePath === input.filePath && !session.failed) {
      session.lastAccess = Date.now();
      return session;
    }
  }

  const id = randomUUID();
  const dir = path.join(os.tmpdir(), "pullbox-hls", id);
  await fs.mkdir(dir, { recursive: true });

  const child = spawn(
    FFMPEG_BIN,
    hlsArgs({
      filePath: input.filePath,
      videoBitrateKbps: input.videoBitrateKbps,
      dir,
    }),
    { stdio: ["ignore", "ignore", "pipe"] },
  );

  const session: HlsSession = {
    id,
    dir,
    filePath: input.filePath,
    child,
    failed: false,
    lastAccess: Date.now(),
  };

  child.stderr?.resume();
  child.on("error", () => {
    session.failed = true;
  });
  child.on("close", (code) => {
    // A clean exit means the whole file is segmented; the session stays alive
    // so the player can keep reading and seeking until it goes idle.
    if (code !== 0) session.failed = true;
  });

  state.sessions.set(id, session);
  startSweep();

  try {
    await waitForFirstSegment(session);
  } catch (error) {
    destroy(session);
    throw error;
  }

  return session;
}

/* -------------------------------------------------------------------------- */
/* Reading                                                                    */
/* -------------------------------------------------------------------------- */

/**
 * Segment lines are bare filenames on disk, which would resolve against the
 * route's own directory and miss. They are rewritten to the query form the
 * stream route answers.
 */
export async function readPlaylist(
  session: HlsSession,
  streamPath: string,
): Promise<string> {
  session.lastAccess = Date.now();
  const text = await fs.readFile(path.join(session.dir, PLAYLIST_NAME), "utf8");

  return text
    .split("\n")
    .map((line) => {
      const name = line.trim();
      if (!SEGMENT_NAME.test(name)) return line;
      return `${streamPath}?seg=${encodeURIComponent(name)}`;
    })
    .join("\n");
}

export async function readSegment(
  session: HlsSession,
  name: string,
): Promise<ArrayBuffer | null> {
  // The name comes off the wire. Only the shape this module writes is read
  // back, so no traversal can reach past the session directory.
  if (!SEGMENT_NAME.test(name)) return null;

  session.lastAccess = Date.now();
  try {
    const buffer = await fs.readFile(path.join(session.dir, name));
    // Node hands back a Buffer, which is a view onto a pooled allocation that
    // may be larger than the file; the response needs just this file's bytes.
    return buffer.buffer.slice(
      buffer.byteOffset,
      buffer.byteOffset + buffer.byteLength,
    ) as ArrayBuffer;
  } catch {
    return null;
  }
}
