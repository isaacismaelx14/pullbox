import { spawn } from "node:child_process";
import { createReadStream } from "node:fs";
import fs from "node:fs/promises";
import path from "node:path";
import { Readable } from "node:stream";
import { FFPROBE_BIN } from "./compress";
import { ensureSession, readPlaylist, readSegment } from "./hls";

/**
 * WebKit, which is the webview the desktop build runs in, cannot open a
 * Matroska container at all and cannot decode VP9 or AV1 — exactly what this
 * app writes above 1080p. So a file is either handed over untouched, when the
 * webview can already play it, or re-encoded to H.264 on the way out.
 *
 * `h264_videotoolbox` measures at roughly 2.6x realtime on this hardware, so
 * the transcode keeps ahead of playback and nothing has to land on disk first.
 */
export type PlaybackMode = "direct" | "transcode";

export type PlaybackPlan = {
  mode: PlaybackMode;
  /** Seconds, or null when the container would not say. */
  duration: number | null;
  /** What the transcode will aim for, in kbit/s. Null on the direct path. */
  videoBitrateKbps: number | null;
};

const PROBE_TIMEOUT_MS = 30_000;

/** Containers WebKit opens. Read from the name, which is the honest answer. */
const DIRECT_VIDEO_CONTAINERS = new Set([".mp4", ".m4v", ".mov"]);
const DIRECT_AUDIO_CONTAINERS = new Set([".mp3", ".m4a", ".wav"]);
const DIRECT_VIDEO_CODECS = new Set(["h264", "hevc"]);
const DIRECT_AUDIO_CODECS = new Set(["aac", "mp3", "alac"]);

const CONTENT_TYPES: Record<string, string> = {
  ".mp4": "video/mp4",
  ".m4v": "video/mp4",
  ".mov": "video/quicktime",
  ".mp3": "audio/mpeg",
  ".m4a": "audio/mp4",
  ".wav": "audio/wav",
};

/* -------------------------------------------------------------------------- */
/* Probing                                                                    */
/* -------------------------------------------------------------------------- */

type ProbeStream = Record<string, unknown>;

/**
 * A cover embedded in an MP3 or M4A is carried as a video stream of one PNG or
 * JPEG frame. Counting it as video makes an ordinary song look like a video in
 * an audio container, which sends it down the transcode path — so the better
 * the artwork, the worse the playback. ffmpeg marks these with attached_pic.
 */
function isAttachedPicture(stream: ProbeStream): boolean {
  const disposition = stream.disposition;
  if (typeof disposition !== "object" || disposition === null) return false;
  return (disposition as Record<string, unknown>).attached_pic === 1;
}

function numberOrNull(raw: unknown): number | null {
  if (typeof raw === "number") return Number.isFinite(raw) ? raw : null;
  if (typeof raw !== "string" || raw.length === 0 || raw === "N/A") return null;
  const value = Number(raw);
  return Number.isFinite(value) ? value : null;
}

function stringOrNull(raw: unknown): string | null {
  return typeof raw === "string" && raw.length > 0 ? raw.toLowerCase() : null;
}

/** Metadata only. ffprobe never writes, and the path goes after `--`. */
function probeJson(filePath: string): Promise<string> {
  return new Promise((resolve, reject) => {
    const child = spawn(
      FFPROBE_BIN,
      [
        "-v",
        "error",
        "-print_format",
        "json",
        "-show_format",
        "-show_streams",
        "--",
        filePath,
      ],
      { stdio: ["ignore", "pipe", "pipe"] },
    );

    let stdout = "";
    const timer = setTimeout(() => {
      child.kill("SIGKILL");
      reject(new Error("Reading that file timed out."));
    }, PROBE_TIMEOUT_MS);

    child.stdout.on("data", (chunk) => (stdout += chunk));
    child.stderr.resume();
    child.on("error", (err) => {
      clearTimeout(timer);
      reject(
        (err as NodeJS.ErrnoException).code === "ENOENT"
          ? new Error(`${FFPROBE_BIN} is not installed or not on PATH.`)
          : err,
      );
    });
    child.on("close", (code) => {
      clearTimeout(timer);
      if (code === 0) resolve(stdout);
      else reject(new Error("Could not read that file."));
    });
  });
}

/**
 * A 480p clip gets nothing out of a 6000k ceiling, so the target is the lower
 * of what the height warrants and what the source actually carries.
 */
function targetBitrateKbps(height: number, sourceBitrate: number): number {
  const byHeight =
    height >= 2000
      ? 6000
      : height >= 1400
        ? 4500
        : height >= 1000
          ? 3000
          : height >= 700
            ? 1800
            : 1000;

  if (sourceBitrate > 0) {
    const sourceKbps = Math.round(sourceBitrate / 1000);
    return Math.max(400, Math.min(byHeight, sourceKbps));
  }
  return byHeight;
}

export async function planPlayback(filePath: string): Promise<PlaybackPlan> {
  const extension = path.extname(filePath).toLowerCase();

  let data: { streams?: unknown; format?: unknown };
  try {
    data = JSON.parse(await probeJson(filePath)) as {
      streams?: unknown;
      format?: unknown;
    };
  } catch {
    // Unreadable metadata is not a reason to refuse: let ffmpeg try.
    return { mode: "transcode", duration: null, videoBitrateKbps: 6000 };
  }

  const streams: ProbeStream[] = Array.isArray(data.streams)
    ? (data.streams as ProbeStream[])
    : [];
  const format = (data.format ?? {}) as Record<string, unknown>;

  const video = streams.find(
    (s) => s.codec_type === "video" && !isAttachedPicture(s),
  );
  const audio = streams.find((s) => s.codec_type === "audio");

  const duration =
    numberOrNull(video?.duration) ?? numberOrNull(format.duration) ?? null;

  const videoCodec = stringOrNull(video?.codec_name);
  const audioCodec = stringOrNull(audio?.codec_name);
  const audioPlayable =
    audioCodec === null || DIRECT_AUDIO_CODECS.has(audioCodec);

  // Audio-only files need no help at all when the container is a plain one.
  if (!video) {
    const direct = DIRECT_AUDIO_CONTAINERS.has(extension);
    return {
      mode: direct ? "direct" : "transcode",
      duration,
      videoBitrateKbps: direct ? null : 1000,
    };
  }

  if (
    DIRECT_VIDEO_CONTAINERS.has(extension) &&
    videoCodec !== null &&
    DIRECT_VIDEO_CODECS.has(videoCodec) &&
    audioPlayable
  ) {
    return { mode: "direct", duration, videoBitrateKbps: null };
  }

  const height = numberOrNull(video.height) ?? 0;
  const sourceBitrate =
    numberOrNull(video.bit_rate) ?? numberOrNull(format.bit_rate) ?? 0;

  return {
    mode: "transcode",
    duration,
    videoBitrateKbps: targetBitrateKbps(height, sourceBitrate),
  };
}

/* -------------------------------------------------------------------------- */
/* Direct path                                                                */
/* -------------------------------------------------------------------------- */

type ByteRange = { start: number; end: number };

/**
 * `bytes=start-end`, `bytes=start-` and the suffix form `bytes=-last` are the
 * three a `<video>` element actually sends. Anything else is treated as absent,
 * which is what RFC 9110 asks of a server that will not honour it.
 */
export function parseByteRange(
  header: string | null,
  size: number,
): ByteRange | "unsatisfiable" | null {
  if (!header) return null;

  const match = /^bytes=(\d*)-(\d*)$/.exec(header.trim());
  if (!match) return null;

  const [, rawStart, rawEnd] = match;
  if (rawStart === "" && rawEnd === "") return null;

  if (rawStart === "") {
    const length = Number(rawEnd);
    // An empty file has no last byte, so it has no suffix either. Without the
    // second half of this test the span would end one before it began, and the
    // read that followed would be refused outright rather than answered.
    if (length <= 0 || size === 0) return "unsatisfiable";
    return { start: Math.max(0, size - length), end: size - 1 };
  }

  const start = Number(rawStart);
  if (start >= size) return "unsatisfiable";

  const end = rawEnd === "" ? size - 1 : Math.min(Number(rawEnd), size - 1);
  if (end < start) return "unsatisfiable";

  return { start, end };
}

function webStream(
  filePath: string,
  range?: ByteRange,
): ReadableStream<Uint8Array> {
  const node = range
    ? createReadStream(filePath, { start: range.start, end: range.end })
    : createReadStream(filePath);
  return Readable.toWeb(node) as ReadableStream<Uint8Array>;
}

async function directResponse(
  request: Request,
  filePath: string,
): Promise<Response> {
  let size: number;
  try {
    const stat = await fs.stat(filePath);
    if (!stat.isFile()) throw new Error("not a file");
    size = stat.size;
  } catch {
    return new Response("That file is no longer on disk.", { status: 410 });
  }

  const contentType =
    CONTENT_TYPES[path.extname(filePath).toLowerCase()] ??
    "application/octet-stream";
  const range = parseByteRange(request.headers.get("range"), size);

  if (range === "unsatisfiable") {
    return new Response("That range is outside the file.", {
      status: 416,
      headers: {
        "Content-Range": `bytes */${size}`,
        "Accept-Ranges": "bytes",
        "Cache-Control": "no-store",
      },
    });
  }

  if (range) {
    return new Response(webStream(filePath, range), {
      status: 206,
      headers: {
        "Content-Type": contentType,
        "Content-Length": String(range.end - range.start + 1),
        "Content-Range": `bytes ${range.start}-${range.end}/${size}`,
        "Accept-Ranges": "bytes",
        "Cache-Control": "no-store",
      },
    });
  }

  return new Response(webStream(filePath), {
    headers: {
      "Content-Type": contentType,
      "Content-Length": String(size),
      "Accept-Ranges": "bytes",
      "Cache-Control": "no-store",
    },
  });
}

/* -------------------------------------------------------------------------- */
/* Transcode path                                                             */
/* -------------------------------------------------------------------------- */

/**
 * The transcode is served as HLS. See `hls.ts` for why a piped fragmented mp4
 * cannot work here: WebKit demands a `206` on every media request, and a live
 * encode has no length to range over.
 */
async function transcodeResponse(
  request: Request,
  filePath: string,
  plan: PlaybackPlan,
): Promise<Response> {
  const url = new URL(request.url);
  const segment = url.searchParams.get("seg");

  let session;
  try {
    session = await ensureSession({
      filePath,
      videoBitrateKbps: plan.videoBitrateKbps ?? 6000,
    });
  } catch (error) {
    return new Response(
      error instanceof Error ? error.message : "Could not convert that file.",
      { status: 500 },
    );
  }

  if (segment !== null) {
    const bytes = await readSegment(session, segment);
    if (!bytes) return new Response("No such segment.", { status: 404 });
    return new Response(bytes, {
      headers: {
        "Content-Type": "video/mp2t",
        "Content-Length": String(bytes.byteLength),
        "Cache-Control": "no-store",
      },
    });
  }

  const playlist = await readPlaylist(session, url.pathname);
  return new Response(playlist, {
    headers: {
      "Content-Type": "application/vnd.apple.mpegurl",
      // The playlist grows while the encode runs, so a cached copy would
      // freeze playback at whatever length it had on the first request.
      "Cache-Control": "no-store",
    },
  });
}

/* -------------------------------------------------------------------------- */
/* Entry points                                                               */
/* -------------------------------------------------------------------------- */

/**
 * Keeps the containment check in one place so neither caller can drift from
 * the download and compression `file` routes it was copied from.
 */
export function insideRoot(filePath: string, root: string): string | null {
  const resolved = path.resolve(filePath);
  const resolvedRoot = path.resolve(root);
  return resolved.startsWith(resolvedRoot + path.sep) ? resolved : null;
}

export async function playbackResponse(
  request: Request,
  filePath: string,
): Promise<Response> {
  const plan = await planPlayback(filePath);
  return plan.mode === "direct"
    ? directResponse(request, filePath)
    : transcodeResponse(request, filePath, plan);
}
