import { spawn } from "node:child_process";
import fs from "node:fs/promises";
import path from "node:path";
import { FFPROBE_BIN } from "./compress";
import {
  DOWNLOAD_ROOT,
  getJob,
  listJobs,
  relocateJobFile,
  type Job,
} from "./jobs";
import { insideRoot } from "./playback";
import { formatDuration } from "./validate";

/* -------------------------------------------------------------------------- */
/* Shape                                                                      */
/* -------------------------------------------------------------------------- */

export type OrganizeKind =
  | "music"
  | "movie"
  | "video"
  | "image"
  | "archive"
  | "other";

export const ORGANIZE_KINDS: readonly OrganizeKind[] = [
  "music",
  "movie",
  "video",
  "image",
  "archive",
  "other",
];

export function isOrganizeKind(value: unknown): value is OrganizeKind {
  return (
    typeof value === "string" &&
    (ORGANIZE_KINDS as readonly string[]).includes(value)
  );
}

/**
 * Everything organized lands two levels down, under one container folder, and
 * that nesting is load-bearing rather than cosmetic. `adoptOrphanFolders` in
 * jobs.ts walks the top level of DOWNLOAD_ROOT and turns any folder holding a
 * file into a job of its own — so a bare `Music/` beside the job folders would
 * come back after a restart as one bogus job whose "delete" would take the
 * whole category with it. `Organized/` holds only directories, which that scan
 * skips, and the category folders are never seen by it at all.
 */
export const ORGANIZED_DIR_NAME = "Organized";

export const KIND_FOLDERS: Record<OrganizeKind, string> = {
  music: "Music",
  movie: "Movies",
  video: "Video",
  image: "Images",
  archive: "Archives",
  other: "Other",
};

/**
 * Where the line between a movie and a clip falls is a judgement, not a fact,
 * so duration only proposes an answer and the user gets the last word on every
 * single file.
 */
const MOVIE_MIN_SECONDS = 35 * 60;

const ARCHIVE_EXTENSIONS = new Set([
  ".zip",
  ".rar",
  ".7z",
  ".tar",
  ".gz",
  ".tgz",
  ".bz2",
  ".xz",
]);

/** Codecs that carry one still frame rather than moving pictures. */
const STILL_CODECS = new Set([
  "mjpeg",
  "png",
  "webp",
  "bmp",
  "tiff",
  "gif",
  "apng",
  "jpeg2000",
]);

export type PlanEntry = {
  id: string;
  title: string;
  kind: OrganizeKind;
  /** Whether `kind` came from the file itself or from the user overriding it. */
  overridden: boolean;
  /** What the classification was read from, in the user's words. */
  evidence: string;
  /** Paths relative to the output root: nothing absolute reaches the browser. */
  from: string;
  to: string;
  fileSize: number | null;
  /** True when the file already sits where this kind would put it. */
  settled: boolean;
  /**
   * True when the file has already been organized once. Such a file is never
   * picked by default: its folder is where the user put it, and a fresh read of
   * the file would otherwise keep proposing to undo an override they made.
   */
  filed: boolean;
  /** Why this file cannot be moved at all, or null when it can. */
  blocked: string | null;
};

export type MoveResult = {
  id: string;
  title: string;
  from: string;
  to: string;
  ok: boolean;
  error: string | null;
};

/* -------------------------------------------------------------------------- */
/* Classification                                                             */
/* -------------------------------------------------------------------------- */

type ProbeStream = {
  codec_type?: unknown;
  codec_name?: unknown;
  duration?: unknown;
  width?: unknown;
  height?: unknown;
  nb_frames?: unknown;
  disposition?: Record<string, unknown>;
};

type ProbeResult = {
  streams?: unknown;
  format?: { duration?: unknown; format_name?: unknown };
};

const PROBE_TIMEOUT_MS = 30_000;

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
      { stdio: ["ignore", "pipe", "pipe"] }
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
          : err
      );
    });
    child.on("close", (code) => {
      clearTimeout(timer);
      if (code === 0) resolve(stdout);
      else reject(new Error("Could not read that file."));
    });
  });
}

export type Classification = {
  kind: OrganizeKind;
  evidence: string;
  durationSeconds: number | null;
};

/** Nothing ffprobe recognises, so the name is all that is left to go on. */
function classifyByName(filePath: string): Classification {
  const extension = path.extname(filePath).toLowerCase();
  if (ARCHIVE_EXTENSIONS.has(extension)) {
    return {
      kind: "archive",
      evidence: `Archive · ${extension || "no extension"}`,
      durationSeconds: null,
    };
  }
  return {
    kind: "other",
    evidence: `Not readable as media · ${extension || "no extension"}`,
    durationSeconds: null,
  };
}

/**
 * Reads the container and the streams rather than trusting the extension: a
 * `.mp4` holding nothing but an AAC track is music, and a `.webm` of one frame
 * is a picture. The extension is consulted only when ffprobe refuses the file.
 */
export async function classify(filePath: string): Promise<Classification> {
  let parsed: ProbeResult;
  try {
    parsed = JSON.parse(await probeJson(filePath)) as ProbeResult;
  } catch {
    return classifyByName(filePath);
  }

  const streams: ProbeStream[] = Array.isArray(parsed.streams)
    ? (parsed.streams as ProbeStream[])
    : [];
  if (streams.length === 0) return classifyByName(filePath);

  const formatName = stringOrNull(parsed.format?.format_name) ?? "";
  const audio = streams.filter(
    (stream) => stringOrNull(stream.codec_type) === "audio"
  );

  /**
   * Cover art rides along in an audio file as a one-frame video stream, so a
   * tagged MP3 looks exactly like a video until the attachment is set aside.
   */
  const video = streams.filter(
    (stream) =>
      stringOrNull(stream.codec_type) === "video" &&
      stream.disposition?.attached_pic !== 1
  );

  const duration =
    numberOrNull(parsed.format?.duration) ??
    streams.reduce<number | null>((longest, stream) => {
      const value = numberOrNull(stream.duration);
      if (value === null) return longest;
      return longest === null || value > longest ? value : longest;
    }, null);

  if (video.length === 0 && audio.length > 0) {
    const codec = stringOrNull(audio[0].codec_name) ?? "audio";
    const length = duration === null ? "" : ` · ${formatDuration(duration)}`;
    return {
      kind: "music",
      evidence: `Audio only · ${codec}${length}`,
      durationSeconds: duration,
    };
  }

  if (video.length > 0) {
    const first = video[0];
    const codec = stringOrNull(first.codec_name) ?? "video";
    const width = numberOrNull(first.width);
    const height = numberOrNull(first.height);
    const size = width && height ? `${width}×${height}` : null;

    const frames = numberOrNull(first.nb_frames);
    const still =
      /image2|_pipe/.test(formatName) ||
      STILL_CODECS.has(codec) ||
      (duration === null && (frames === null || frames <= 1));

    if (still) {
      return {
        kind: "image",
        evidence: ["Still image", codec, size].filter(Boolean).join(" · "),
        durationSeconds: null,
      };
    }

    const movie = duration !== null && duration >= MOVIE_MIN_SECONDS;
    return {
      kind: movie ? "movie" : "video",
      evidence: [
        movie ? "Feature length" : "Video",
        codec,
        size,
        duration === null ? null : formatDuration(duration),
      ]
        .filter(Boolean)
        .join(" · "),
      durationSeconds: duration,
    };
  }

  return classifyByName(filePath);
}

/* -------------------------------------------------------------------------- */
/* Planning                                                                   */
/* -------------------------------------------------------------------------- */

function organizedRoot(): string {
  return path.join(
    /* turbopackIgnore: true */ DOWNLOAD_ROOT,
    ORGANIZED_DIR_NAME
  );
}

function relative(absolute: string): string {
  return path.relative(path.resolve(DOWNLOAD_ROOT), absolute) || absolute;
}

async function exists(target: string): Promise<boolean> {
  try {
    await fs.stat(target);
    return true;
  } catch {
    return false;
  }
}

async function isFile(target: string): Promise<boolean> {
  try {
    return (await fs.stat(target)).isFile();
  } catch {
    return false;
  }
}

/**
 * A name nothing is using yet, inside `dir`. `reserved` carries the names this
 * same plan has already handed out, so two files called `track.mp3` from two
 * different jobs do not both plan for the one free slot.
 */
async function freeName(
  dir: string,
  fileName: string,
  reserved: Set<string>
): Promise<string> {
  const extension = path.extname(fileName);
  const stem = path.basename(fileName, extension);

  for (let attempt = 1; attempt < 1000; attempt += 1) {
    const candidate =
      attempt === 1 ? fileName : `${stem} (${attempt})${extension}`;
    const key = candidate.toLowerCase();
    if (!reserved.has(key) && !(await exists(path.join(dir, candidate)))) {
      reserved.add(key);
      return candidate;
    }
  }

  // 999 files of one name is not a real library; refusing beats guessing.
  throw new Error(`Too many files already named like ${fileName}.`);
}

/** Jobs that finished and still have a file, newest first. */
function organizableJobs(): Job[] {
  const jobs: Job[] = [];
  for (const view of listJobs()) {
    const job = getJob(view.id);
    if (!job || job.status !== "done" || !job.filePath) continue;
    jobs.push(job);
  }
  return jobs;
}

async function planOne(
  job: Job,
  overrides: Record<string, OrganizeKind>,
  reserved: Map<string, Set<string>>
): Promise<PlanEntry> {
  const filePath = job.filePath as string;
  const base = {
    id: job.id,
    title: job.title,
    fileSize: job.fileSize,
  };

  const source = insideRoot(filePath, DOWNLOAD_ROOT);
  if (!source) {
    return {
      ...base,
      kind: "other",
      overridden: false,
      evidence: "Outside the output folder",
      from: filePath,
      to: "",
      settled: false,
      filed: false,
      blocked: "This file sits outside the output folder, so it stays put.",
    };
  }

  if (!(await isFile(source))) {
    return {
      ...base,
      kind: "other",
      overridden: false,
      evidence: "Missing",
      from: relative(source),
      to: "",
      settled: false,
      filed: false,
      blocked: "This file is not on disk any more.",
    };
  }

  const override = overrides[job.id];
  const read = await classify(source);
  const kind = override ?? read.kind;

  const destinationDir = path.join(organizedRoot(), KIND_FOLDERS[kind]);
  const settled = path.dirname(source) === path.resolve(destinationDir);
  const filed = insideRoot(source, organizedRoot()) !== null;

  let names = reserved.get(destinationDir);
  if (!names) {
    names = new Set();
    reserved.set(destinationDir, names);
  }

  // A file already in its folder keeps its own name; asking for a free one
  // would answer "name (2)" and read as a pointless rename in the preview.
  const fileName = settled
    ? path.basename(source)
    : await freeName(destinationDir, path.basename(source), names);

  const target = path.join(destinationDir, fileName);

  return {
    ...base,
    kind,
    overridden: override !== undefined && override !== read.kind,
    evidence: read.evidence,
    from: relative(source),
    to: relative(target),
    settled,
    filed,
    blocked: null,
  };
}

export async function planOrganize(
  overrides: Record<string, OrganizeKind> = {}
): Promise<PlanEntry[]> {
  const reserved = new Map<string, Set<string>>();
  const entries: PlanEntry[] = [];

  // Sequential on purpose: `freeName` hands out names from shared state, and
  // each one has to see what the previous entry took.
  for (const job of organizableJobs()) {
    entries.push(await planOne(job, overrides, reserved));
  }

  return entries;
}

/* -------------------------------------------------------------------------- */
/* Moving                                                                     */
/* -------------------------------------------------------------------------- */

/**
 * Moves a file without ever replacing one. `rename` on its own happily
 * overwrites whatever is already at the destination, so the name is first
 * claimed with an exclusive create: the kernel either hands back a new empty
 * file or fails with EEXIST, which also closes the gap between checking a name
 * is free and using it. The rename then lands on a placeholder this call owns.
 */
async function moveNoClobber(from: string, to: string): Promise<void> {
  const reservation = await fs.open(to, "wx");
  await reservation.close();

  try {
    await fs.rename(from, to);
    return;
  } catch (err) {
    if ((err as NodeJS.ErrnoException).code !== "EXDEV") {
      // Only ever the empty placeholder opened above, never a real file.
      await fs.unlink(to).catch(() => {});
      throw err;
    }
  }

  /**
   * Different filesystem, so the move has to be a copy. The source is dropped
   * only once the copy exists and measures the same, because a half-written
   * copy plus an unlinked source is how files disappear for good.
   */
  try {
    await fs.copyFile(from, to);
    const [sourceStat, targetStat] = await Promise.all([
      fs.stat(from),
      fs.stat(to),
    ]);
    if (sourceStat.size !== targetStat.size) {
      throw new Error("The copy came out a different size.");
    }
  } catch (err) {
    await fs.unlink(to).catch(() => {});
    throw err;
  }

  await fs.unlink(from);
}

function messageOf(err: unknown): string {
  return err instanceof Error ? err.message : "Something went wrong.";
}

/**
 * One file, moved and recorded. These two have to agree: the index holds the
 * absolute path that the history, the in-app player and "Show in Finder" all
 * read, so a file moved without the index rewritten is a file the app can no
 * longer find. The index is therefore written straight after the move, and if
 * that write fails the file goes back where it came from rather than being left
 * somewhere only the filesystem knows about.
 */
async function moveOne(
  id: string,
  kind: OrganizeKind
): Promise<MoveResult> {
  const job = getJob(id);
  if (!job || job.status !== "done" || !job.filePath) {
    return {
      id,
      title: job?.title ?? "Unknown",
      from: "",
      to: "",
      ok: false,
      error: "That download has no finished file.",
    };
  }

  const source = insideRoot(job.filePath, DOWNLOAD_ROOT);
  if (!source) {
    return {
      id,
      title: job.title,
      from: job.filePath,
      to: "",
      ok: false,
      error: "That file sits outside the output folder.",
    };
  }
  if (!(await isFile(source))) {
    return {
      id,
      title: job.title,
      from: relative(source),
      to: "",
      ok: false,
      error: "That file is not on disk any more.",
    };
  }

  const destinationDir = path.join(organizedRoot(), KIND_FOLDERS[kind]);
  if (path.dirname(source) === path.resolve(destinationDir)) {
    return {
      id,
      title: job.title,
      from: relative(source),
      to: relative(source),
      ok: true,
      error: null,
    };
  }

  let target: string;
  try {
    await fs.mkdir(destinationDir, { recursive: true });
    target = path.join(
      destinationDir,
      await freeName(destinationDir, path.basename(source), new Set())
    );
  } catch (err) {
    return {
      id,
      title: job.title,
      from: relative(source),
      to: "",
      ok: false,
      error: messageOf(err),
    };
  }

  // Belt and braces: the destination is built from the root, but it is checked
  // against the root anyway, so no future change to the folder names can walk
  // out of it.
  if (!insideRoot(target, DOWNLOAD_ROOT)) {
    return {
      id,
      title: job.title,
      from: relative(source),
      to: relative(target),
      ok: false,
      error: "That destination is outside the output folder.",
    };
  }

  try {
    await moveNoClobber(source, target);
  } catch (err) {
    return {
      id,
      title: job.title,
      from: relative(source),
      to: relative(target),
      ok: false,
      error: messageOf(err),
    };
  }

  if (await relocateJobFile(id, target)) {
    return {
      id,
      title: job.title,
      from: relative(source),
      to: relative(target),
      ok: true,
      error: null,
    };
  }

  try {
    await moveNoClobber(target, source);
    return {
      id,
      title: job.title,
      from: relative(source),
      to: relative(target),
      ok: false,
      error: "Could not update the download history, so the file was put back.",
    };
  } catch {
    return {
      id,
      title: job.title,
      from: relative(source),
      to: relative(target),
      ok: false,
      error: `Could not update the download history, and the file could not be put back. It is now at ${relative(target)}.`,
    };
  }
}

/**
 * Nothing here is implicit: the caller names every file and the folder it goes
 * to, and only job ids cross the wire, so no path from the browser is ever
 * resolved. One failure does not stop the rest, and every outcome is reported.
 */
export async function applyOrganize(
  requests: { id: string; kind: OrganizeKind }[]
): Promise<MoveResult[]> {
  const results: MoveResult[] = [];
  const seen = new Set<string>();

  for (const request of requests) {
    if (seen.has(request.id)) continue;
    seen.add(request.id);
    results.push(await moveOne(request.id, request.kind));
  }

  return results;
}
