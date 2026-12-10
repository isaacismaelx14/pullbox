import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import fs from "node:fs/promises";
import path from "node:path";
import { FFMPEG_BIN, FFPROBE_BIN } from "./compress";
import {
  DOWNLOAD_ROOT,
  getJob,
  listJobs,
  type Job,
  type MusicTags,
} from "./jobs";
import { AUDIO_EXTENSIONS } from "@/lib/validate";

const FFPROBE_TIMEOUT_MS = 20_000;
const FFMPEG_TIMEOUT_MS = 120_000;

/** A cover is a picture, not a payload. Anything larger is a mistake. */
export const MAX_COVER_BYTES = 12 * 1024 * 1024;

export type AudioTags = {
  title: string | null;
  artist: string | null;
  album: string | null;
  /** Kept as text because a tag can legitimately read "1998" and nothing more. */
  year: string | null;
  genre: string | null;
};

export const EMPTY_TAGS: AudioTags = {
  title: null,
  artist: null,
  album: null,
  year: null,
  genre: null,
};

/**
 * What a container can actually hold. This is the honest answer to "will my
 * edit survive", and the UI is expected to show it rather than let someone
 * save five fields into a file that keeps none of them.
 */
export type TagCapability = {
  tags: boolean;
  cover: boolean;
  /** Set whenever the container is worse than it looks. */
  note: string | null;
};

const FULL: TagCapability = { tags: true, cover: true, note: null };

/**
 * WAV predates tagging. ffmpeg can write a RIFF INFO chunk, which is real but
 * widely ignored, and there is nowhere at all to put a picture. Saying so is
 * the point: the alternative is handing back a file that looks tagged and is
 * not.
 */
const WAV: TagCapability = {
  tags: true,
  cover: false,
  note: "WAV stores text tags in a chunk many players ignore, and it cannot hold cover art at all. Download as MP3 or M4A for tags that travel.",
};

const VORBIS: TagCapability = {
  tags: true,
  cover: false,
  note: "This container keeps text tags, but embedding a cover into it is not something ffmpeg can do by copying streams.",
};

const CAPABILITIES: Record<string, TagCapability> = {
  ".mp3": FULL,
  ".m4a": FULL,
  ".m4b": FULL,
  ".mp4": FULL,
  ".flac": FULL,
  ".wav": WAV,
  ".opus": VORBIS,
  ".ogg": VORBIS,
  ".oga": VORBIS,
  ".aiff": { tags: true, cover: false, note: VORBIS.note },
  ".aac": {
    tags: false,
    cover: false,
    note: "A raw AAC stream has no tag container. Convert it to M4A first.",
  },
};

export function audioExtension(fileName: string | null): string | null {
  if (!fileName) return null;
  const extension = path.extname(fileName).toLowerCase();
  return AUDIO_EXTENSIONS.has(extension) ? extension : null;
}

export function isAudioFile(fileName: string | null): boolean {
  return audioExtension(fileName) !== null;
}

/**
 * The per-file answer, which the per-container one cannot give. An Ogg or
 * Opus file can carry a cover that yt-dlp put there as a Vorbis picture
 * comment, and ffmpeg cannot copy that through a remux: it would come out the
 * other side as a correctly tagged file with the artwork gone. Rather than
 * lose it quietly, the editor is closed for that one case and says why.
 */
export function trackCapability(
  fileName: string | null,
  hasCover: boolean,
): TagCapability {
  const base = tagCapability(fileName);
  if (!base.tags || base.cover || !hasCover) return base;

  return {
    tags: false,
    cover: false,
    note: `This ${
      path
        .extname(fileName ?? "")
        .replace(".", "")
        .toUpperCase() || "file"
    } already carries a cover that cannot survive a re-tag, so Pullbox will not rewrite it. Download the track as MP3 or M4A to edit its credits.`,
  };
}

export function tagCapability(fileName: string | null): TagCapability {
  const extension = audioExtension(fileName);
  if (!extension) return { tags: false, cover: false, note: null };
  return (
    CAPABILITIES[extension] ?? {
      tags: false,
      cover: false,
      note: "Pullbox does not know how to tag this container.",
    }
  );
}

/* -------------------------------------------------------------------------- */
/* Validation                                                                 */
/* -------------------------------------------------------------------------- */

const MAX_TAG_LENGTH = 300;

/**
 * Tag values end up as single argv entries, never in a shell, so the real
 * risk is not injection but junk: a newline or a control byte written into a
 * file no editor can show straight again.
 */
function cleanTagValue(raw: unknown): string | null {
  if (typeof raw !== "string") return null;
  const cleaned = raw
    .replace(/[\u0000-\u001f\u007f]/g, " ")
    .replace(/\s+/g, " ")
    .trim()
    .slice(0, MAX_TAG_LENGTH);
  return cleaned.length > 0 ? cleaned : null;
}

/**
 * Turns a request body into tags, or into the one sentence that says what is
 * wrong with it. A field left out is cleared, which is what an empty input in
 * the editor means.
 */
export function parseTagPatch(
  raw: unknown,
): { tags: AudioTags } | { error: string } {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    return { error: "Malformed request." };
  }
  const body = raw as Record<string, unknown>;

  const year = cleanTagValue(body.year);
  if (year !== null && !/^\d{4}$/.test(year)) {
    return { error: "Use a four-digit year, or leave it empty." };
  }

  return {
    tags: {
      title: cleanTagValue(body.title),
      artist: cleanTagValue(body.artist),
      album: cleanTagValue(body.album),
      year,
      genre: cleanTagValue(body.genre),
    },
  };
}

/* -------------------------------------------------------------------------- */
/* Reading                                                                    */
/* -------------------------------------------------------------------------- */

export type AudioFacts = {
  tags: AudioTags;
  hasCover: boolean;
  durationSeconds: number | null;
};

type ProbeStream = {
  codec_type?: unknown;
  codec_name?: unknown;
  disposition?: { attached_pic?: unknown };
  tags?: Record<string, unknown>;
};

/** Tag keys differ per container; the value we want does not. */
function pick(tags: Record<string, string>, ...keys: string[]): string | null {
  for (const key of keys) {
    const value = cleanTagValue(tags[key]);
    if (value !== null) return value;
  }
  return null;
}

export async function readAudioFacts(filePath: string): Promise<AudioFacts> {
  const raw = await run(
    FFPROBE_BIN,
    [
      "-v",
      "error",
      "-show_entries",
      // Stream tags matter as much as format tags: Ogg and Opus keep their
      // Vorbis comments on the audio stream, so a reader that only looks at
      // the container reports a fully tagged opus as having no tags at all.
      "format=duration:format_tags:stream_tags:stream=codec_type,codec_name,disposition",
      "-of",
      "json",
      "--",
      filePath,
    ],
    FFPROBE_TIMEOUT_MS,
  );

  let parsed: {
    format?: { duration?: unknown; tags?: Record<string, unknown> };
    streams?: ProbeStream[];
  };
  try {
    parsed = JSON.parse(raw.toString("utf8"));
  } catch {
    throw new Error("Could not read that file.");
  }

  const streams = Array.isArray(parsed.streams) ? parsed.streams : [];
  const audio = streams.find((stream) => stream.codec_type === "audio");

  // Containers disagree on case: FLAC writes ARTIST, MP4 writes artist. They
  // also disagree on where: the audio stream is read first and the container
  // overrides it, which is the order of specificity in every format here.
  const lower: Record<string, string> = {};
  for (const source of [audio?.tags, parsed.format?.tags]) {
    for (const [key, value] of Object.entries(source ?? {})) {
      if (typeof value === "string") lower[key.toLowerCase()] = value;
    }
  }

  // Deliberately not `creation_time`: that is when the file was muxed, which
  // for anything re-tagged would read back as this year's release.
  const date = pick(lower, "date", "year", "tyer", "originalyear");

  const hasCover = streams.some(
    (stream) =>
      stream.disposition?.attached_pic === 1 ||
      (stream.codec_type === "video" && isCoverCodec(stream.codec_name)),
  );

  const duration = Number(parsed.format?.duration);

  return {
    tags: {
      title: pick(lower, "title", "inam"),
      artist: pick(lower, "artist", "album_artist", "iart"),
      album: pick(lower, "album", "iprd"),
      // A tag often holds a full date; the editor only ever shows the year.
      year: date ? (/(\d{4})/.exec(date)?.[1] ?? null) : null,
      genre: pick(lower, "genre", "ignr"),
    },
    hasCover,
    durationSeconds:
      Number.isFinite(duration) && duration > 0 ? duration : null,
  };
}

function isCoverCodec(codec: unknown): boolean {
  return codec === "mjpeg" || codec === "png" || codec === "bmp";
}

export type CoverImage = { bytes: Buffer; contentType: string };

/**
 * Pulls the attached picture out without touching the file. Null simply means
 * there is no cover in there, which is the common case for anything Pullbox
 * downloaded before tags were kept.
 */
export async function readCover(filePath: string): Promise<CoverImage | null> {
  const facts = await readAudioFacts(filePath).catch(() => null);
  if (!facts?.hasCover) return null;

  let bytes: Buffer;
  try {
    bytes = await run(
      FFMPEG_BIN,
      [
        "-nostdin",
        "-v",
        "error",
        "-i",
        filePath,
        "-map",
        "0:v:0",
        "-frames:v",
        "1",
        "-c",
        "copy",
        "-f",
        "image2pipe",
        "-",
      ],
      FFMPEG_TIMEOUT_MS,
    );
  } catch {
    return null;
  }

  if (bytes.length === 0) return null;
  return { bytes, contentType: sniffImageType(bytes) ?? "image/jpeg" };
}

/**
 * Trusts the bytes over the declared type, because the declared type arrives
 * from outside. Null means it is not an image this app will embed.
 */
export function sniffImageType(bytes: Buffer): string | null {
  if (bytes.length < 12) return null;
  if (bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff) {
    return "image/jpeg";
  }
  if (
    bytes[0] === 0x89 &&
    bytes[1] === 0x50 &&
    bytes[2] === 0x4e &&
    bytes[3] === 0x47
  ) {
    return "image/png";
  }
  return null;
}

/* -------------------------------------------------------------------------- */
/* Writing                                                                    */
/* -------------------------------------------------------------------------- */

/** Which of ffmpeg's global keys each field maps to. */
const TAG_KEYS: Record<keyof AudioTags, string> = {
  title: "title",
  artist: "artist",
  album: "album",
  year: "date",
  genre: "genre",
};

export type CoverChange =
  { kind: "keep" } | { kind: "remove" } | { kind: "replace"; bytes: Buffer };

/**
 * Tags are not editable in place: every one of these containers needs the
 * stream rewritten around the new header. So the whole file is remuxed beside
 * itself — stream copy, no re-encode, so the audio is bit-identical — and the
 * original is only replaced once ffmpeg has exited 0 and left something real
 * behind. A failure anywhere in here leaves the file on disk untouched.
 */
export async function writeAudioTags(input: {
  filePath: string;
  fileName: string;
  tags: AudioTags;
  cover: CoverChange;
}): Promise<void> {
  const capability = tagCapability(input.fileName);
  if (!capability.tags) {
    throw new Error(capability.note ?? "This file cannot hold tags.");
  }
  if (input.cover.kind === "replace" && !capability.cover) {
    throw new Error(capability.note ?? "This file cannot hold cover art.");
  }

  const extension = path.extname(input.filePath).toLowerCase();
  const directory = path.dirname(input.filePath);
  const stamp = randomUUID();

  // Temporaries sit beside the original so the final step is a rename within
  // one filesystem, which is atomic: there is no instant where the user's
  // file is half-written or missing.
  const target = path.join(directory, `.pullbox-tag-${stamp}${extension}`);
  const coverPath =
    input.cover.kind === "replace"
      ? path.join(directory, `.pullbox-cover-${stamp}`)
      : null;

  const existing = await readAudioFacts(input.filePath).catch(() => null);
  const keepCover =
    input.cover.kind === "keep" && (existing?.hasCover ?? false);

  // The same rule the UI shows, enforced here as well: a picture this
  // container holds but ffmpeg cannot copy is never dropped on the quiet.
  if (keepCover && !capability.cover) {
    throw new Error(
      trackCapability(input.fileName, true).note ??
        "This file has a cover that cannot survive a re-tag.",
    );
  }

  try {
    if (coverPath && input.cover.kind === "replace") {
      await fs.writeFile(coverPath, input.cover.bytes);
    }

    const args = ["-nostdin", "-v", "error", "-y", "-i", input.filePath];
    if (coverPath) args.push("-i", coverPath);

    args.push("-map", "0:a:0");
    if (coverPath) args.push("-map", "1:v:0");
    else if (keepCover) args.push("-map", "0:v:0");

    args.push("-c", "copy");
    if (coverPath || keepCover) args.push("-disposition:v:0", "attached_pic");
    // Without this the cover lands in an ID3v2.4 frame that Finder and the
    // Music app both decline to read.
    if (extension === ".mp3") args.push("-id3v2_version", "3");

    for (const [field, key] of Object.entries(TAG_KEYS)) {
      const value = input.tags[field as keyof AudioTags];
      // An empty assignment is how ffmpeg deletes a tag, so clearing a field
      // in the editor clears it in the file.
      args.push("-metadata", `${key}=${value ?? ""}`);
    }

    args.push("--", target);

    await run(FFMPEG_BIN, args, FFMPEG_TIMEOUT_MS);

    const written = await fs.stat(target);
    if (!written.isFile() || written.size === 0) {
      throw new Error("Writing the tags produced an empty file.");
    }

    await fs.rename(target, input.filePath);
  } catch (error) {
    // Only ever removes the temporaries this function created. The original
    // is never a candidate for deletion, on any path through here.
    await fs.rm(target, { force: true }).catch(() => {});
    throw error instanceof Error
      ? new Error(
          firstUsefulLine(error.message) ?? "Could not save those tags.",
        )
      : new Error("Could not save those tags.");
  } finally {
    if (coverPath) await fs.rm(coverPath, { force: true }).catch(() => {});
  }
}

/** ffmpeg talks in paragraphs; a form field needs one line. */
function firstUsefulLine(message: string): string | null {
  const line = message
    .split("\n")
    .map((entry) => entry.trim())
    .filter(Boolean)
    .at(-1);
  return line ? line.slice(0, 300) : null;
}

/* -------------------------------------------------------------------------- */
/* The library                                                                */
/* -------------------------------------------------------------------------- */

export type MusicTrack = {
  id: string;
  /** What the download was called, which is not what the recording is called. */
  jobTitle: string;
  fileName: string;
  fileSize: number | null;
  durationSeconds: number | null;
  /** Read out of the file itself, so it reflects every edit immediately. */
  tags: AudioTags;
  /** What the source said at download time, offered as a one-click fill. */
  sourceTags: MusicTags | null;
  hasCover: boolean;
  capability: TagCapability;
  createdAt: number;
};

/**
 * Resolving an id always goes through the registry and then re-checks that the
 * path is inside the output folder, exactly as the file route does. Nothing a
 * request sends is ever joined into a path.
 */
export async function resolveTrack(
  id: string,
): Promise<{ job: Job; filePath: string } | null> {
  const job = getJob(id);
  if (!job?.filePath || job.status !== "done") return null;
  if (!isAudioFile(job.fileName)) return null;

  const resolved = path.resolve(job.filePath);
  const root = path.resolve(DOWNLOAD_ROOT);
  if (!resolved.startsWith(root + path.sep)) return null;

  try {
    if (!(await fs.stat(resolved)).isFile()) return null;
  } catch {
    return null;
  }

  return { job, filePath: resolved };
}

type CacheEntry = { key: string; facts: AudioFacts };

/** Far more than any local library, and still a fixed ceiling on memory. */
const MAX_CACHED_FILES = 2000;

const factsCache: Map<string, CacheEntry> = ((
  globalThis as typeof globalThis & {
    __pullboxTagCache?: Map<string, CacheEntry>;
  }
).__pullboxTagCache ??= new Map());

/**
 * One ffprobe per file is cheap, but the library re-reads on every poll and
 * after every save. Keying on size and mtime means an edit invalidates its own
 * entry without anything having to remember to.
 */
async function cachedFacts(filePath: string): Promise<AudioFacts> {
  let key = "";
  try {
    const stat = await fs.stat(filePath);
    key = `${stat.size}:${stat.mtimeMs}`;
  } catch {
    // Without a stat there is nothing to key on, so just read it.
  }

  const hit = factsCache.get(filePath);
  if (key && hit?.key === key) return hit.facts;

  const facts = await readAudioFacts(filePath);
  if (key) {
    // Bounded, because this map outlives every reload. A Map iterates in
    // insertion order, so the first key is the one touched longest ago.
    if (factsCache.size >= MAX_CACHED_FILES) {
      const oldest = factsCache.keys().next();
      if (!oldest.done) factsCache.delete(oldest.value);
    }
    factsCache.set(filePath, { key, facts });
  }
  return facts;
}

export function forgetCachedFacts(filePath: string): void {
  factsCache.delete(filePath);
}

/**
 * Every finished download whose file is audio. A video download is not a
 * track and never appears here, which is why this filters on the produced
 * file rather than on the quality that was asked for.
 */
export async function listTracks(): Promise<MusicTrack[]> {
  const candidates = listJobs().filter(
    (job) => job.status === "done" && isAudioFile(job.fileName),
  );

  const tracks = await Promise.all(
    candidates.map(async (view): Promise<MusicTrack | null> => {
      const resolved = await resolveTrack(view.id);
      if (!resolved) return null;

      // A file that cannot be probed still belongs in the list; it just shows
      // up with nothing filled in rather than taking the whole view down.
      const facts = await cachedFacts(resolved.filePath).catch(() => null);

      return {
        id: view.id,
        jobTitle: view.title,
        fileName: view.fileName ?? path.basename(resolved.filePath),
        fileSize: view.fileSize,
        durationSeconds: facts?.durationSeconds ?? null,
        tags: facts?.tags ?? EMPTY_TAGS,
        sourceTags: view.music ?? null,
        hasCover: facts?.hasCover ?? false,
        capability: trackCapability(view.fileName, facts?.hasCover ?? false),
        createdAt: view.createdAt,
      };
    }),
  );

  return tracks.filter((track): track is MusicTrack => track !== null);
}

export async function describeTrack(id: string): Promise<MusicTrack | null> {
  const resolved = await resolveTrack(id);
  if (!resolved) return null;

  const facts = await cachedFacts(resolved.filePath).catch(() => null);
  const fileName = resolved.job.fileName ?? path.basename(resolved.filePath);

  return {
    id,
    jobTitle: resolved.job.title,
    fileName,
    fileSize: resolved.job.fileSize,
    durationSeconds: facts?.durationSeconds ?? null,
    tags: facts?.tags ?? EMPTY_TAGS,
    sourceTags: resolved.job.music ?? null,
    hasCover: facts?.hasCover ?? false,
    capability: trackCapability(fileName, facts?.hasCover ?? false),
    createdAt: resolved.job.createdAt,
  };
}

/* -------------------------------------------------------------------------- */
/* Process plumbing                                                          */
/* -------------------------------------------------------------------------- */

/**
 * Always an argument array, never a command string, and every call here puts
 * the file path last so a name starting with a dash cannot read as a flag.
 */
function run(bin: string, args: string[], timeoutMs: number): Promise<Buffer> {
  return new Promise((resolve, reject) => {
    const child = spawn(bin, args, { stdio: ["ignore", "pipe", "pipe"] });
    const stdout: Buffer[] = [];
    let stdoutBytes = 0;
    let stderr = "";
    let settled = false;

    const timer = setTimeout(() => {
      child.kill("SIGKILL");
      if (!settled) {
        settled = true;
        reject(new Error("That took too long and was stopped."));
      }
    }, timeoutMs);

    child.stdout.on("data", (chunk: Buffer) => {
      stdoutBytes += chunk.length;
      // A cover stream is bounded; a corrupt file claiming otherwise is not
      // allowed to fill memory.
      if (stdoutBytes > MAX_COVER_BYTES) {
        child.kill("SIGKILL");
        return;
      }
      stdout.push(chunk);
    });
    child.stderr.on("data", (chunk: Buffer) => {
      stderr = (stderr + chunk.toString()).slice(-4000);
    });

    child.on("error", (err) => {
      clearTimeout(timer);
      if (settled) return;
      settled = true;
      reject(
        (err as NodeJS.ErrnoException).code === "ENOENT"
          ? new Error(`${path.basename(bin)} is not installed or not on PATH.`)
          : err,
      );
    });

    child.on("close", (code) => {
      clearTimeout(timer);
      if (settled) return;
      settled = true;
      if (code === 0) resolve(Buffer.concat(stdout));
      else reject(new Error(stderr || `${path.basename(bin)} failed.`));
    });
  });
}
