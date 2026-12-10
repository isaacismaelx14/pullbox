import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { createWriteStream } from "node:fs";
import fs from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { Readable, Transform } from "node:stream";
import { pipeline } from "node:stream/promises";
import type { ReadableStream as WebReadableStream } from "node:stream/web";
import { ensureToolsOnPath } from "./tools";
import { pickVideoEncoder, type VideoEncoder } from "./video-encoder";
import { safeFilename } from "./validate";
import {
  defaultPercent,
  isHeightCap,
  isPercent,
  type Analysis,
} from "./compress-presets";

export type { Analysis } from "./compress-presets";

// Before anything here spawns a child: the directory holding the copies
// Pullbox fetched for itself goes in front of the inherited PATH.
ensureToolsOnPath();

export const FFMPEG_BIN = process.env.PULLBOX_FFMPEG ?? "ffmpeg";
export const FFPROBE_BIN = process.env.PULLBOX_FFPROBE ?? "ffprobe";

const configuredDir = process.env.PULLBOX_COMPRESS_DIR?.trim();

export const COMPRESS_ROOT =
  configuredDir && configuredDir.length > 0
    ? configuredDir
    : path.join(process.cwd(), ".compressed");

const INDEX_FILE = path.join(
  /* turbopackIgnore: true */ COMPRESS_ROOT,
  "index.json",
);

/** A local tool, but an unbounded write is still an unbounded write. */
export const MAX_UPLOAD_BYTES = 4 * 1024 * 1024 * 1024;

const ENCODE_TIMEOUT_MS = 2 * 60 * 60 * 1000;
const PROBE_TIMEOUT_MS = 60_000;
const MAX_CONCURRENT = 1;

/**
 * Nothing here expires. These are files the user handed over by hand, so the
 * only thing that removes one is the user asking for it to be removed.
 */

export type CompressStatus =
  "uploading" | "analyzing" | "ready" | "encoding" | "done" | "error";

export type CompressSettings = {
  /** Share of the source bitrate to target, 10-100. */
  percent: number;
  heightCap: number | null;
  trim: { start: number; end: number } | null;
};

export type CompressJob = {
  id: string;
  /** The name the file arrived with, cleaned. */
  fileName: string;
  status: CompressStatus;
  percent: number | null;
  error: string | null;
  analysis: Analysis | null;
  settings: CompressSettings | null;
  inputPath: string;
  inputSize: number;
  outputPath: string | null;
  outputName: string | null;
  outputSize: number | null;
  /**
   * The encode finished but the file did not get smaller. That is a result,
   * not a success, and the UI is required to say so.
   */
  notSmaller: boolean;
  createdAt: number;
};

export type CompressJobView = Omit<CompressJob, "inputPath" | "outputPath">;

type Listener = (job: CompressJobView) => void;

type Registry = {
  jobs: Map<string, CompressJob>;
  listeners: Map<string, Set<Listener>>;
  running: number;
  queue: string[];
  ready: Promise<void> | null;
  saveTimer: ReturnType<typeof setTimeout> | null;
};

/** Survives dev-server hot reloads so an encode in flight is not orphaned. */
const registry: Registry = ((
  globalThis as typeof globalThis & { __pullboxCompress?: Registry }
).__pullboxCompress ??= {
  jobs: new Map(),
  listeners: new Map(),
  running: 0,
  queue: [],
  ready: null,
  saveTimer: null,
});

export function toCompressView(job: CompressJob): CompressJobView {
  const { inputPath: _in, outputPath: _out, ...view } = job;
  void _in;
  void _out;
  return view;
}

export function getCompressJob(id: string): CompressJob | undefined {
  return registry.jobs.get(id);
}

export function listCompressJobs(): CompressJobView[] {
  return [...registry.jobs.values()]
    .sort((a, b) => b.createdAt - a.createdAt)
    .map(toCompressView);
}

function emit(job: CompressJob) {
  const listeners = registry.listeners.get(job.id);
  if (!listeners) return;
  const view = toCompressView(job);
  for (const listener of listeners) {
    try {
      listener(view);
    } catch {
      // A dead subscriber must never take the job down with it.
    }
  }
}

export function subscribeCompress(id: string, listener: Listener): () => void {
  let set = registry.listeners.get(id);
  if (!set) {
    set = new Set();
    registry.listeners.set(id, set);
  }
  set.add(listener);
  return () => {
    set.delete(listener);
    if (set.size === 0) registry.listeners.delete(id);
  };
}

function jobDir(id: string) {
  // The root is configurable, so the bundler cannot see it is scoped.
  return path.join(/* turbopackIgnore: true */ COMPRESS_ROOT, id);
}

/* -------------------------------------------------------------------------- */
/* Persistence                                                                */
/* -------------------------------------------------------------------------- */

export function ensureCompressReady(): Promise<void> {
  registry.ready ??= load().catch(() => {
    // A broken index costs bookkeeping, never a file.
  });
  return registry.ready;
}

function scheduleSave() {
  if (registry.saveTimer) return;
  registry.saveTimer = setTimeout(() => {
    registry.saveTimer = null;
    void persist();
  }, 400);
}

async function persist() {
  const jobs = [...registry.jobs.values()];
  const body = JSON.stringify({ version: 1, jobs }, null, 2);
  const tmp = `${INDEX_FILE}.tmp`;
  try {
    await fs.mkdir(COMPRESS_ROOT, { recursive: true });
    await fs.writeFile(tmp, body, "utf8");
    await fs.rename(tmp, INDEX_FILE);
  } catch {
    // Losing the index costs bookkeeping, never a file.
  }
}

async function load() {
  await fs.mkdir(COMPRESS_ROOT, { recursive: true });

  let stored: CompressJob[] = [];
  try {
    const raw = await fs.readFile(INDEX_FILE, "utf8");
    const parsed = JSON.parse(raw) as { jobs?: unknown };
    if (Array.isArray(parsed.jobs)) stored = parsed.jobs as CompressJob[];
  } catch {
    // No index yet, or an unreadable one.
  }

  for (const job of stored) {
    if (!job || typeof job.id !== "string") continue;

    // No process survives the one that was running it, so anything caught
    // mid-flight comes back as a failure rather than stuck at 40%.
    if (
      job.status === "uploading" ||
      job.status === "analyzing" ||
      job.status === "encoding"
    ) {
      job.status = "error";
      job.error = "Interrupted by a restart.";
      job.percent = null;
    }

    // The input is what everything else hangs off. Without it the row is
    // pointing at nothing. The file itself is never deleted here.
    if (!job.inputPath || !(await isFile(job.inputPath))) continue;

    registry.jobs.set(job.id, job);
  }

  await persist();
}

async function isFile(target: string): Promise<boolean> {
  try {
    return (await fs.stat(target)).isFile();
  } catch {
    return false;
  }
}

/* -------------------------------------------------------------------------- */
/* Probing                                                                    */
/* -------------------------------------------------------------------------- */

function run(bin: string, args: string[], timeoutMs: number): Promise<string> {
  return new Promise((resolve, reject) => {
    const child = spawn(bin, args, { stdio: ["ignore", "pipe", "pipe"] });
    let stdout = "";
    let stderr = "";
    const timer = setTimeout(() => {
      child.kill("SIGKILL");
      reject(new Error("Reading that file timed out."));
    }, timeoutMs);

    child.stdout.on("data", (chunk) => (stdout += chunk));
    child.stderr.on("data", (chunk) => (stderr += chunk));
    child.on("error", (err) => {
      clearTimeout(timer);
      reject(
        (err as NodeJS.ErrnoException).code === "ENOENT"
          ? new Error(`${bin} is not installed or not on PATH.`)
          : err,
      );
    });
    child.on("close", (code) => {
      clearTimeout(timer);
      if (code === 0) resolve(stdout);
      else reject(new Error(firstUsefulLine(stderr) ?? `${bin} failed.`));
    });
  });
}

function firstUsefulLine(stderr: string): string | null {
  const line = stderr
    .split("\n")
    .map((l) => l.trim())
    .filter(Boolean)
    .at(-1);
  return line ? line.slice(0, 300) : null;
}

function numberOrNull(raw: unknown): number | null {
  if (typeof raw === "number") return Number.isFinite(raw) ? raw : null;
  if (typeof raw !== "string" || raw.length === 0 || raw === "N/A") return null;
  const value = Number(raw);
  return Number.isFinite(value) ? value : null;
}

type ProbeStream = Record<string, unknown>;

/** Metadata only. ffprobe never writes. */
export async function analyze(
  filePath: string,
  sizeBytes: number,
): Promise<Analysis> {
  const raw = await run(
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
    PROBE_TIMEOUT_MS,
  );

  let data: { streams?: unknown; format?: unknown };
  try {
    data = JSON.parse(raw) as { streams?: unknown; format?: unknown };
  } catch {
    throw new Error("Could not read that file.");
  }

  const streams: ProbeStream[] = Array.isArray(data.streams)
    ? (data.streams as ProbeStream[])
    : [];
  const format = (data.format ?? {}) as Record<string, unknown>;

  const video = streams.find((s) => s.codec_type === "video");
  if (!video) throw new Error("That file has no video track.");

  const audio = streams.find((s) => s.codec_type === "audio");

  const duration =
    numberOrNull(video.duration) ?? numberOrNull(format.duration) ?? 0;

  const width = numberOrNull(video.width) ?? 0;
  const height = numberOrNull(video.height) ?? 0;

  /**
   * The video stream's own bitrate is the number the target is a fraction of.
   * Plenty of containers omit it, and the next best truth is the file itself:
   * total bits over its duration. That slightly overstates the video share by
   * counting audio, which errs towards a larger output, not a corrupt one.
   */
  const bitrate =
    numberOrNull(video.bit_rate) ??
    numberOrNull(format.bit_rate) ??
    (duration > 0 ? Math.round((sizeBytes * 8) / duration) : 0);

  return {
    codec: typeof video.codec_name === "string" ? video.codec_name : "unknown",
    width: Math.round(width),
    height: Math.round(height),
    duration,
    bitrate: Math.round(bitrate),
    sizeBytes,
    audioCodec:
      audio && typeof audio.codec_name === "string" ? audio.codec_name : null,
    audioBitrate: audio ? numberOrNull(audio.bit_rate) : null,
  };
}

/* -------------------------------------------------------------------------- */
/* Upload                                                                     */
/* -------------------------------------------------------------------------- */

/** Extensions ffmpeg can be handed without a fight. */
const VIDEO_EXTENSIONS = new Set([
  ".mp4",
  ".mov",
  ".m4v",
  ".mkv",
  ".webm",
  ".avi",
  ".mpg",
  ".mpeg",
  ".ts",
  ".m2ts",
  ".wmv",
  ".flv",
  ".3gp",
  ".ogv",
]);

const TYPE_EXTENSIONS: Record<string, string> = {
  "video/mp4": ".mp4",
  "video/quicktime": ".mov",
  "video/x-matroska": ".mkv",
  "video/webm": ".webm",
  "video/x-msvideo": ".avi",
  "video/mpeg": ".mpeg",
  "video/mp2t": ".ts",
  "video/x-ms-wmv": ".wmv",
  "video/x-flv": ".flv",
  "video/3gpp": ".3gp",
  "video/ogg": ".ogv",
};

export class UploadTooLarge extends Error {}

/**
 * Streams the request body straight to disk, counting as it goes, then probes
 * what landed. Nothing is ever held whole in memory, which is the only way a
 * multi-gigabyte cap means anything: a buffered parse would have to accept the
 * whole file before it could refuse it.
 */
export async function receiveUpload(input: {
  body: WebReadableStream<Uint8Array>;
  contentType: string;
  fileName: string;
}): Promise<CompressJob> {
  await ensureCompressReady();

  const cleanName = safeFilename(input.fileName, "video");
  const givenExt = path.extname(cleanName).toLowerCase();
  const extension = VIDEO_EXTENSIONS.has(givenExt)
    ? givenExt
    : (TYPE_EXTENSIONS[input.contentType] ?? ".mp4");

  const id = randomUUID();
  const dir = jobDir(id);
  await fs.mkdir(dir, { recursive: true });

  const inputPath = path.join(dir, `input${extension}`);

  let bytes = 0;
  const meter = new Transform({
    transform(chunk: Buffer, _encoding, callback) {
      bytes += chunk.length;
      if (bytes > MAX_UPLOAD_BYTES) {
        callback(new UploadTooLarge("That file is over the 4 GB limit."));
        return;
      }
      callback(null, chunk);
    },
  });

  try {
    await pipeline(
      Readable.fromWeb(input.body),
      meter,
      createWriteStream(inputPath),
    );
  } catch (err) {
    await fs.rm(dir, { recursive: true, force: true }).catch(() => {});
    throw err;
  }

  let analysis: Analysis;
  try {
    analysis = await analyze(inputPath, bytes);
  } catch (err) {
    // Nothing usable was produced and the user never saw this file listed, so
    // removing what this request itself just wrote is not destroying their work.
    await fs.rm(dir, { recursive: true, force: true }).catch(() => {});
    throw err;
  }

  const job: CompressJob = {
    id,
    fileName: cleanName,
    status: "ready",
    percent: null,
    error: null,
    analysis,
    settings: {
      percent: defaultPercent(analysis.codec),
      heightCap: null,
      trim: null,
    },
    inputPath,
    inputSize: bytes,
    outputPath: null,
    outputName: null,
    outputSize: null,
    notSmaller: false,
    createdAt: Date.now(),
  };

  registry.jobs.set(id, job);
  scheduleSave();
  return job;
}

/* -------------------------------------------------------------------------- */
/* Encoding                                                                   */
/* -------------------------------------------------------------------------- */

/** Rejects anything that is not a settings object this encoder can honour. */
export function parseSettings(
  raw: Record<string, unknown>,
  analysis: Analysis,
): CompressSettings | { error: string } {
  const percent = raw.percent;
  if (!isPercent(percent)) {
    return { error: "Pick a compression amount between 10% and 100%." };
  }

  let heightCap: number | null = null;
  if (raw.heightCap !== null && raw.heightCap !== undefined) {
    if (!isHeightCap(raw.heightCap)) {
      return { error: "That is not a resolution this tool offers." };
    }
    heightCap = raw.heightCap;
  }

  let trim: { start: number; end: number } | null = null;
  if (raw.trim !== null && raw.trim !== undefined) {
    const value = raw.trim as { start?: unknown; end?: unknown };
    const start = Math.round(Number(value.start));
    const end = Math.round(Number(value.end));
    if (
      !Number.isInteger(start) ||
      !Number.isInteger(end) ||
      start < 0 ||
      end <= start
    ) {
      return { error: "The end time has to be after the start time." };
    }
    if (analysis.duration > 0 && start >= analysis.duration) {
      return { error: "The start time is past the end of the video." };
    }
    trim = { start, end };
  }

  return { percent, heightCap, trim };
}

export function startCompress(
  job: CompressJob,
  settings: CompressSettings,
): void {
  job.settings = settings;
  job.status = "encoding";
  job.percent = 0;
  job.error = null;
  job.notSmaller = false;
  job.outputPath = null;
  job.outputName = null;
  job.outputSize = null;

  registry.queue.push(job.id);
  emit(job);
  scheduleSave();
  pump();
}

function pump() {
  while (registry.running < MAX_CONCURRENT && registry.queue.length > 0) {
    const id = registry.queue.shift();
    if (!id) return;
    const job = registry.jobs.get(id);
    if (!job || job.status !== "encoding") continue;
    registry.running += 1;
    void execute(job).finally(() => {
      registry.running -= 1;
      pump();
    });
  }
}

/**
 * Builds the argument array. Never a shell string: the file name, the target
 * bitrate and the timecodes are all values, and values that can be quoted are
 * values that can be escaped out of.
 */
export function encodeArgs(input: {
  inputPath: string;
  outputPath: string;
  analysis: Analysis;
  settings: CompressSettings;
  /** Resolved from what this machine can actually run; see video-encoder. */
  encoder: VideoEncoder;
}): string[] {
  const { analysis, settings } = input;

  const args = ["-y", "-v", "error", "-nostats", "-progress", "pipe:1"];

  /**
   * Before -i, so ffmpeg seeks the container instead of decoding and throwing
   * away everything ahead of the cut. On a long file that is the difference
   * between instant and a minute of wasted work.
   */
  if (settings.trim) {
    args.push("-ss", String(settings.trim.start));
    args.push("-to", String(settings.trim.end));
  }

  args.push("-i", input.inputPath);

  /**
   * Whatever this machine turned out to have. Hardware H.265 where there is
   * any — measured at roughly three times the speed of libx265 for the same
   * output size, which is what makes this usable on a laptop — and software
   * H.265 otherwise.
   */
  args.push("-c:v", input.encoder.name);

  /**
   * Required for H.265. Without hvc1 the mp4 declares the generic hev1 sample
   * entry and QuickTime simply refuses to play the file it just produced.
   * H.264 needs no such help: its default avc1 tag is already right.
   */
  if (input.encoder.codec === "hevc") {
    args.push("-tag:v", "hvc1");
  }

  /**
   * A fraction of what the source already spends, never a fixed quality level.
   * A fixed -q:v on an efficiently encoded AV1 source measured 2.3x LARGER than
   * the input, because a quality target knows nothing about how many bits the
   * source needed. A percentage of the source is what makes smaller the
   * guaranteed direction.
   */
  const target = Math.max(
    50_000,
    Math.round(analysis.bitrate * (settings.percent / 100)),
  );
  args.push("-b:v", String(target));

  // Only ever a cap. Scaling a 720p source up to 1080p would cost bitrate and
  // add nothing. -2 keeps the aspect ratio on an even width, which H.265 needs.
  if (
    settings.heightCap !== null &&
    analysis.height > 0 &&
    settings.heightCap < analysis.height
  ) {
    args.push("-vf", `scale=-2:${settings.heightCap}`);
  }

  if (!analysis.audioCodec) {
    args.push("-an");
  } else if (
    analysis.audioCodec.toLowerCase() === "aac" &&
    analysis.audioBitrate !== null &&
    analysis.audioBitrate <= 128_000
  ) {
    // Already at or under what we would re-encode to, so a second generation
    // would cost quality and save nothing.
    args.push("-c:a", "copy");
  } else {
    args.push("-c:a", "aac", "-b:a", "128k");
  }

  args.push("-movflags", "+faststart");
  args.push(input.outputPath);
  return args;
}

async function execute(job: CompressJob) {
  const analysis = job.analysis;
  const settings = job.settings;
  if (!analysis || !settings) {
    job.status = "error";
    job.error = "That file was never analysed.";
    emit(job);
    scheduleSave();
    return;
  }

  const dir = jobDir(job.id);
  const base = path.parse(job.fileName).name;
  const outputName = `${safeFilename(base, "video")} (compressed).mp4`;
  const outputPath = path.join(dir, outputName);

  let encoder;
  try {
    encoder = await pickVideoEncoder();
  } catch (cause) {
    job.status = "error";
    job.error = cause instanceof Error ? cause.message : String(cause);
    emit(job);
    scheduleSave();
    return;
  }

  const args = encodeArgs({
    inputPath: job.inputPath,
    outputPath,
    analysis,
    settings,
    encoder,
  });

  // What the encoder will actually write, which is what progress is measured
  // against. A trimmed encode finishes at the length of the trim.
  const span = settings.trim
    ? settings.trim.end - settings.trim.start
    : analysis.duration;

  const child = spawn(FFMPEG_BIN, args, { stdio: ["ignore", "pipe", "pipe"] });
  let stderr = "";

  const timer = setTimeout(() => {
    child.kill("SIGKILL");
  }, ENCODE_TIMEOUT_MS);

  let buffer = "";
  child.stdout.on("data", (chunk: Buffer) => {
    buffer += chunk.toString();
    const lines = buffer.split(/\r?\n/);
    buffer = lines.pop() ?? "";
    for (const line of lines) handleProgress(job, line, span);
  });

  child.stderr.on("data", (chunk: Buffer) => {
    stderr += chunk.toString();
  });

  const code = await new Promise<number | null>((resolve) => {
    child.on("error", (err) => {
      stderr +=
        (err as NodeJS.ErrnoException).code === "ENOENT"
          ? "ffmpeg is not installed or not on PATH."
          : String(err);
      resolve(1);
    });
    child.on("close", resolve);
  });

  clearTimeout(timer);

  if (code !== 0) {
    job.status = "error";
    job.error = firstUsefulLine(stderr) ?? "The compression failed.";
    job.percent = null;
    // A half-written output is not a result. It is also a file this process
    // created moments ago, never anything the user put there.
    await fs.rm(outputPath, { force: true }).catch(() => {});
    emit(job);
    scheduleSave();
    return;
  }

  let outputSize: number;
  try {
    const stat = await fs.stat(outputPath);
    outputSize = stat.size;
  } catch {
    job.status = "error";
    job.error = "ffmpeg finished but produced no file.";
    job.percent = null;
    emit(job);
    scheduleSave();
    return;
  }

  job.outputPath = outputPath;
  job.outputName = outputName;
  job.outputSize = outputSize;
  // The guardrail. Reported, not hidden, and the file stays on disk either way.
  job.notSmaller = outputSize >= job.inputSize;
  job.percent = 100;
  job.status = "done";
  emit(job);
  scheduleSave();
}

/**
 * `-progress pipe:1` emits a block of key=value lines per update. out_time_us
 * is the position reached in the output, in microseconds, which is the only
 * value here that maps onto a percentage. Older builds only carry out_time_ms,
 * which despite its name is also microseconds.
 */
function handleProgress(job: CompressJob, line: string, span: number) {
  const trimmed = line.trim();
  if (!trimmed) return;

  const [key, value] = trimmed.split("=");

  if (key === "progress" && value === "end") {
    job.percent = 100;
    emit(job);
    return;
  }

  if (key !== "out_time_us" && key !== "out_time_ms") return;
  if (span <= 0) return;

  const micros = numberOrNull(value);
  if (micros === null) return;

  const next = Math.max(0, Math.min(99, (micros / (span * 1_000_000)) * 100));
  // Whole percents only, so a two-hour encode does not push thousands of
  // indistinguishable events down the stream.
  if (job.percent !== null && Math.floor(next) === Math.floor(job.percent)) {
    return;
  }
  job.percent = next;
  emit(job);
}

/* -------------------------------------------------------------------------- */
/* Actions                                                                    */
/* -------------------------------------------------------------------------- */

/** Removes the job and the files it holds. Only ever on an explicit request. */
export async function deleteCompressJob(id: string): Promise<boolean> {
  const job = registry.jobs.get(id);
  if (!job) return false;
  if (job.status === "encoding" || job.status === "analyzing") return false;

  registry.jobs.delete(id);
  registry.listeners.delete(id);
  registry.queue = registry.queue.filter((queued) => queued !== id);
  await fs.rm(jobDir(id), { recursive: true, force: true }).catch(() => {});
  await persist();
  return true;
}

/**
 * Opens the enclosing folder with the result selected. The path comes from the
 * registry rather than the request, and the command is an argument array, so
 * nothing the caller sends reaches a shell.
 */
export async function revealCompressJob(id: string): Promise<boolean> {
  const job = registry.jobs.get(id);
  if (!job?.outputPath) return false;

  const resolved = path.resolve(job.outputPath);
  const root = path.resolve(COMPRESS_ROOT);
  if (!resolved.startsWith(root + path.sep)) return false;
  if (!(await isFile(resolved))) return false;

  const platform = os.platform();
  const command =
    platform === "darwin"
      ? { bin: "open", args: ["-R", resolved] }
      : platform === "win32"
        ? { bin: "explorer", args: [`/select,${resolved}`] }
        : { bin: "xdg-open", args: [path.dirname(resolved)] };

  return new Promise((resolve) => {
    const child = spawn(command.bin, command.args, { stdio: "ignore" });
    child.on("error", () => resolve(false));
    child.on("close", () => resolve(true));
  });
}
