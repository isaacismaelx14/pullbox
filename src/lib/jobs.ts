import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import fs from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { downloadArgs, GALLERY_BIN } from "./gallery";
import { ensureToolsOnPath } from "./tools";
import {
  isAudioFormat,
  parseHeight,
  safeFilename,
  type Quality,
  type Source,
} from "./validate";

// Before anything here spawns a child: the directory holding the copies
// Pullbox fetched for itself goes in front of the inherited PATH.
ensureToolsOnPath();

export const YTDLP_BIN = process.env.PULLBOX_YTDLP ?? "yt-dlp";

const configuredOutputDir = process.env.PULLBOX_OUTPUT_DIR?.trim();

export const DOWNLOAD_ROOT =
  configuredOutputDir && configuredOutputDir.length > 0
    ? configuredOutputDir
    : path.join(process.cwd(), ".downloads");

/**
 * The built-in `.downloads` folder is scratch space, so it is safe to expire.
 * A folder the user named is their own library, and deleting files out of it on
 * a timer would be destructive, so retention is off the moment they choose one.
 */
export const RETENTION_ENABLED = !(
  configuredOutputDir && configuredOutputDir.length > 0
);

/** Everything the registry knows lives here, so a restart can pick it back up. */
const INDEX_FILE = path.join(
  /* turbopackIgnore: true */ DOWNLOAD_ROOT,
  "index.json",
);

/**
 * YouTube intermittently answers "Please sign in" to unauthenticated clients.
 * Pointing this at a local browser profile is yt-dlp's documented remedy, and
 * it also unlocks age-restricted items. Opt in with PULLBOX_COOKIES_FROM_BROWSER.
 */
const COOKIE_BROWSERS = [
  "brave",
  "chrome",
  "chromium",
  "edge",
  "firefox",
  "opera",
  "safari",
  "vivaldi",
  "whale",
];

const cookieBrowser = (() => {
  const raw = process.env.PULLBOX_COOKIES_FROM_BROWSER?.trim().toLowerCase();
  if (!raw) return null;
  // Matched against a fixed list so the value can never inject extra flags.
  return COOKIE_BROWSERS.includes(raw) ? raw : null;
})();

export function authArgs(): string[] {
  return cookieBrowser ? ["--cookies-from-browser", cookieBrowser] : [];
}

const MAX_CONCURRENT = 2;
const JOB_TIMEOUT_MS = 30 * 60 * 1000;
const JOB_RETENTION_MS = 6 * 60 * 60 * 1000;

export type JobStatus =
  "queued" | "downloading" | "processing" | "done" | "error" | "canceled";

/**
 * What the source said the recording is, as opposed to what the video is
 * called. yt-dlp reports these for music videos and official audio uploads,
 * and they are the only credits available before anyone looks the track up.
 */
export type MusicTags = {
  track: string | null;
  artist: string | null;
  album: string | null;
  releaseYear: number | null;
  genre: string | null;
};

export type Job = {
  id: string;
  url: string;
  /** Null for folders adopted from disk, where the origin is unknowable. */
  source: Source | null;
  quality: Quality | null;
  /**
   * Which items of a multi-item post to fetch, 1-based. Null means the whole
   * link goes to yt-dlp as before; a list routes it through gallery-dl, which
   * is the only one of the two that can address items by position. More than
   * one item arrives as a single zip.
   */
  itemNums: number[] | null;
  clip: { start: number; end: number } | null;
  title: string;
  thumbnail: string | null;
  status: JobStatus;
  percent: number | null;
  speed: number | null;
  eta: number | null;
  downloadedBytes: number | null;
  totalBytes: number | null;
  error: string | null;
  filePath: string | null;
  fileName: string | null;
  fileSize: number | null;
  /**
   * Null until an audio download reports it, and null forever for video. The
   * tags are also written into the file itself, which stays the source of
   * truth; this copy is what the list can show without reading every file.
   */
  music: MusicTags | null;
  createdAt: number;
};

export type JobView = Omit<Job, "filePath">;

type Listener = (job: JobView) => void;

type Registry = {
  jobs: Map<string, Job>;
  /** Everyone being told about every job. There is no per-job subscription. */
  watchers: Set<Listener>;
  running: number;
  queue: string[];
  ready: Promise<void> | null;
  saveTimer: ReturnType<typeof setTimeout> | null;
};

/** Survives dev-server hot reloads so in-flight jobs are not orphaned. */
const registry: Registry = ((
  globalThis as typeof globalThis & { __pullbox?: Registry }
).__pullbox ??= {
  jobs: new Map(),
  watchers: new Set(),
  running: 0,
  queue: [],
  ready: null,
  saveTimer: null,
});

// The registry outlives a hot reload, so a field this build added has to be
// filled in rather than assumed: the object already in globalThis was built by
// the previous one and knows nothing about it.
registry.watchers ??= new Set();

export function toView(job: Job): JobView {
  const { filePath: _filePath, ...view } = job;
  void _filePath;
  return view;
}

export function getJob(id: string): Job | undefined {
  return registry.jobs.get(id);
}

export function listJobs(): JobView[] {
  return [...registry.jobs.values()]
    .sort((a, b) => b.createdAt - a.createdAt)
    .map(toView);
}

function emit(job: Job) {
  if (registry.watchers.size === 0) return;
  const view = toView(job);
  // Copied first: a watcher that unsubscribes on the news it has just been
  // given would otherwise be edited out of the set being walked.
  for (const listener of [...registry.watchers]) {
    try {
      listener(view);
    } catch {
      // A dead subscriber must never take the job down with it.
    }
  }
}

/**
 * Every change to every job, over one subscription.
 *
 * This used to be a subscription per job, and a stream per job with it. That
 * stops being a design the moment a list is queued: a browser holds only a
 * handful of connections to one origin — six, over the plain HTTP this app
 * serves — so the first few streams would carry the news while the rest, and
 * every ordinary request the page makes, waited in line behind them.
 */
export function subscribeAll(listener: Listener): () => void {
  registry.watchers.add(listener);
  return () => {
    registry.watchers.delete(listener);
  };
}

function jobDir(id: string) {
  // The output root is configurable, so the bundler cannot see it is scoped.
  return path.join(/* turbopackIgnore: true */ DOWNLOAD_ROOT, id);
}

/* -------------------------------------------------------------------------- */
/* Persistence                                                                */
/* -------------------------------------------------------------------------- */

/**
 * Call before touching the registry from a request. The index is read once per
 * process; every later call gets the same promise.
 */
export function ensureReady(): Promise<void> {
  registry.ready ??= load().catch(() => {
    // A broken index must not take the whole server down. Worst case the
    // registry starts empty and the folders on disk are adopted next time.
  });
  return registry.ready;
}

/** Progress ticks are not worth persisting; status transitions are. */
function scheduleSave() {
  if (registry.saveTimer) return;
  registry.saveTimer = setTimeout(() => {
    registry.saveTimer = null;
    void persist();
  }, 400);
}

/**
 * Reports whether the index actually reached disk. Most callers do not care —
 * losing the index costs bookkeeping, never a file — but a caller that has just
 * moved a file on disk needs to know, because for it an unwritten index is a
 * broken record rather than a stale one.
 */
async function persist(): Promise<boolean> {
  const jobs = [...registry.jobs.values()];
  const body = JSON.stringify({ version: 1, jobs }, null, 2);
  const tmp = `${INDEX_FILE}.tmp`;
  try {
    await fs.mkdir(DOWNLOAD_ROOT, { recursive: true });
    // Written aside then renamed, so a crash mid-write cannot leave a
    // half-parsed index behind.
    await fs.writeFile(tmp, body, "utf8");
    await fs.rename(tmp, INDEX_FILE);
    return true;
  } catch {
    return false;
  }
}

/**
 * Points a job at a file that has just been moved. The index holds absolute
 * paths, so a move that is not recorded here leaves the history, the player and
 * "Show in Finder" pointing at nothing. Returns false — with the record left
 * exactly as it was — when the index could not be written, so the caller can
 * put the file back and leave disk and index agreeing with each other.
 */
export async function relocateJobFile(
  id: string,
  nextPath: string,
): Promise<boolean> {
  const job = registry.jobs.get(id);
  if (!job) return false;

  const previousPath = job.filePath;
  const previousName = job.fileName;

  job.filePath = nextPath;
  job.fileName = path.basename(nextPath);

  if (await persist()) {
    emit(job);
    return true;
  }

  job.filePath = previousPath;
  job.fileName = previousName;
  return false;
}

async function load() {
  await fs.mkdir(DOWNLOAD_ROOT, { recursive: true });

  let stored: Job[] = [];
  try {
    const raw = await fs.readFile(INDEX_FILE, "utf8");
    const parsed = JSON.parse(raw) as { jobs?: unknown };
    if (Array.isArray(parsed.jobs)) stored = parsed.jobs as Job[];
  } catch {
    // No index yet, or an unreadable one. Disk is the fallback source of truth.
  }

  for (const job of stored) {
    if (!job || typeof job.id !== "string") continue;

    // Nothing survives the process that was running it, so a job caught mid
    // flight comes back as a failure rather than a download stuck at 40%.
    if (
      job.status === "queued" ||
      job.status === "downloading" ||
      job.status === "processing"
    ) {
      job.status = "error";
      job.error = "Interrupted by a restart.";
      job.speed = null;
      job.eta = null;
    }

    // A finished job whose file is gone is just noise in the list.
    if (job.status === "done") {
      if (!job.filePath || !(await isFile(job.filePath))) continue;
    }

    registry.jobs.set(job.id, job);
  }

  await adoptOrphanFolders();
  await sweepOldJobs();
  await persist();
}

/**
 * Folders written by an earlier process are real downloads the user asked for,
 * so they are taken into the list rather than deleted. Before the index existed
 * every restart stranded a folder here permanently.
 */
async function adoptOrphanFolders() {
  let entries;
  try {
    entries = await fs.readdir(DOWNLOAD_ROOT, { withFileTypes: true });
  } catch {
    return;
  }

  for (const entry of entries) {
    if (!entry.isDirectory()) continue;
    if (registry.jobs.has(entry.name)) continue;

    const dir = path.join(DOWNLOAD_ROOT, entry.name);

    // Adopting is a read. A folder with nothing usable, or one that cannot be
    // read at all, is skipped and left exactly where it is. An earlier version
    // deleted it here, and since a failed readdir looked identical to an empty
    // folder, that removed real downloads. Deleting is now only ever something
    // the user asks for.
    let produced: { path: string; size: number } | null = null;
    try {
      produced = await largestFileIn(dir);
    } catch {
      continue;
    }
    if (!produced) continue;

    let createdAt = Date.now();
    try {
      createdAt = (await fs.stat(dir)).mtimeMs;
    } catch {
      // Keep the default.
    }

    registry.jobs.set(entry.name, {
      id: entry.name,
      url: "",
      source: null,
      quality: null,
      itemNums: null,
      clip: null,
      title: path.parse(produced.path).name,
      thumbnail: null,
      status: "done",
      percent: 100,
      speed: null,
      eta: null,
      downloadedBytes: null,
      totalBytes: null,
      error: null,
      filePath: produced.path,
      fileName: path.basename(produced.path),
      fileSize: produced.size,
      // An adopted file carries whatever is already inside it; the Music tool
      // reads that off disk rather than guessing here.
      music: null,
      createdAt,
    });
  }
}

async function isFile(target: string): Promise<boolean> {
  try {
    return (await fs.stat(target)).isFile();
  } catch {
    return false;
  }
}

/* -------------------------------------------------------------------------- */
/* Running jobs                                                               */
/* -------------------------------------------------------------------------- */

/**
 * Progress is machine-parsed instead of scraped from the human progress bar,
 * which changes shape between yt-dlp versions and download strategies.
 */
const PROGRESS_TEMPLATE =
  "pbx|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(progress.speed)s|%(progress.eta)s";

/**
 * The same credits yt-dlp embeds into the file, printed once the file is in
 * place so the registry can show them without reading every file back.
 *
 * `j` emits one line of JSON, which is why a comma in an artist list cannot
 * be mistaken for a field break. `--print` implies both `--simulate` and
 * `--quiet`, and either one silently breaks a real download, so both are
 * turned back off here. Audio jobs only: nothing reads this for video, and
 * every extra flag on that path is a chance to disturb it.
 */
const MUSIC_TEMPLATE =
  "after_move:pbxmeta|%(.{track,artist,album,release_year,genre})j";

function musicArgs(quality: Quality): string[] {
  if (!isAudioFormat(quality)) return [];
  return ["--no-simulate", "--no-quiet", "--print", MUSIC_TEMPLATE];
}

/**
 * yt-dlp's default sort ranks codec above bitrate and prefers AV1. Since AV1 is
 * the most efficient codec, at any one resolution that always lands on the
 * smallest rendition, so "best" quietly meant "lightest": 1080p AV1 at 1.3 Mbps
 * over the 1080p AVC1 at 5 Mbps sitting right next to it. Sorting on resolution
 * then bitrate picks the richest rendition, which is what these labels promise.
 */
const VIDEO_SORT = ["-S", "res,br"];

/**
 * A list, not a single container: yt-dlp takes the first one that can actually
 * hold the streams. H.264 and AAC still land in mp4, while VP9 and Opus, which
 * every rung above 1080p uses, go to mkv where they belong.
 *
 * Forcing mp4 on them was valid but dishonest packaging. The extension implied
 * a file macOS could open, and QuickTime got as far as reading the track list
 * before giving up. The codec was always the real limit; this at least stops
 * the filename from hiding it.
 */
const MERGE_CONTAINERS = "mp4/mkv";

/**
 * TikTok serves the same clip twice over: an H.264 rendition and an HEVC one
 * at the same resolution, a few kbit/s apart. `res,br` picks the HEVC, which
 * is the rendition QuickTime refuses — for a difference in quality nobody can
 * see. Elsewhere the codec marks a real quality tier, so this stays local.
 *
 * `format_id!=download` drops the watermarked rendition. It reports neither
 * resolution nor bitrate today, so the sort already buries it; the filter is
 * there for the day TikTok starts reporting them.
 */
const TIKTOK_SORT = ["-S", "res,vcodec:h264,br"];
const TIKTOK_EXCLUDE_WATERMARK = "[format_id!=download]";

/**
 * The single answer to "does this source rank H.264 ahead of bitrate?".
 * Both the download and the probe that labels it read it from here, because
 * when those two drifted apart the app warned that a file would not open in
 * QuickTime while downloading one that opens fine.
 */
function prefersH264(source: Source | null): boolean {
  return source === "tiktok";
}

/**
 * Writes the track credits and the cover into the file. Only for containers
 * that have somewhere to put them: WAV has no standard tag or picture block,
 * and asking yt-dlp to embed into one produces warnings and no tags, so the
 * wav branch stays bare and the Music tool says why.
 */
const EMBED_TAGS = ["--embed-metadata", "--embed-thumbnail"];

function formatSelector(quality: Quality, source: Source | null): string[] {
  switch (quality) {
    // Audio modes pull an audio-only stream, so no video is ever transferred.
    case "mp3":
      return [
        "-f",
        "ba/b",
        "-x",
        "--audio-format",
        "mp3",
        "--audio-quality",
        "0",
        ...EMBED_TAGS,
      ];
    case "wav":
      return ["-f", "ba/b", "-x", "--audio-format", "wav"];
    case "source":
      // "best" tells yt-dlp to leave the stream as delivered. The source is
      // already lossy, so re-encoding it would only add a second generation.
      return ["-f", "ba/b", "-x", "--audio-format", "best", ...EMBED_TAGS];
  }

  // Whatever is left is a video quality: either "best" or a height cap. The
  // height is a validated integer, so it can go straight into the filter.
  const height = parseHeight(quality);
  const cap = height === null ? "" : `[height<=${height}]`;
  const extra = prefersH264(source) ? TIKTOK_EXCLUDE_WATERMARK : "";
  const filter = `${cap}${extra}`;

  const selector =
    filter === ""
      ? "bv*+ba/b"
      : `bv*${filter}+ba/b${filter}/bv*${extra}+ba/b${extra}`;

  const sort = prefersH264(source) ? TIKTOK_SORT : VIDEO_SORT;
  return ["-f", selector, ...sort, "--merge-output-format", MERGE_CONTAINERS];
}

function stringOrNull(value: unknown): string | null {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed.slice(0, 300) : null;
}

/**
 * Reads the music credits out of anything shaped like a yt-dlp info record:
 * the full `-J` dump when probing, and the one-line JSON the download prints
 * when it finishes. `creator` is yt-dlp's older name for the same field.
 */
function readMusicTags(item: Record<string, unknown>): MusicTags | null {
  const year =
    typeof item.release_year === "number" && Number.isInteger(item.release_year)
      ? item.release_year
      : null;

  const tags: MusicTags = {
    track: stringOrNull(item.track),
    artist: stringOrNull(item.artist) ?? stringOrNull(item.creator),
    album: stringOrNull(item.album),
    releaseYear: year !== null && year >= 1000 && year <= 2999 ? year : null,
    genre: stringOrNull(item.genre),
  };

  // A record with nothing in it is noise, not metadata.
  const empty = Object.values(tags).every((value) => value === null);
  return empty ? null : tags;
}

function numberOrNull(raw: string): number | null {
  if (!raw || raw === "NA" || raw === "None") return null;
  const value = Number(raw);
  return Number.isFinite(value) ? value : null;
}

/** One recording named by a list, before anything has been asked about it. */
export type PlaylistItem = {
  url: string;
  title: string;
  duration: number | null;
  thumbnail: string | null;
};

export type Playlist = {
  title: string;
  /**
   * What the source says the whole list holds. It can exceed `items.length`,
   * because a channel is a list too and some of them run to five figures.
   */
  count: number;
  items: PlaylistItem[];
};

/**
 * How far into a list one probe will read. A channel's uploads are a playlist
 * like any other, so without a bound this would enumerate everything a person
 * ever posted to answer a question about the first screenful.
 */
const MAX_PLAYLIST_ITEMS = 500;

export type ProbeResult = {
  title: string;
  thumbnail: string | null;
  duration: number | null;
  uploader: string | null;
  extractor: string | null;
  heights: number[];
  /** Heights that will arrive as H.264, so macOS plays them without help. */
  appleNative: number[];
  /** What the source calls the recording, when it calls it anything. */
  music: MusicTags | null;
  /** YouTube's own category, so music-only work can skip everything else. */
  isMusic: boolean;
  /**
   * Set when the link names a list rather than a recording. Nothing downloads
   * a list: the caller turns it into one job per item, or declines.
   */
  playlist: Playlist | null;
};

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

/** Runs yt-dlp in metadata-only mode. Never writes to disk. */
async function probeJson(
  url: string,
  extra: string[],
): Promise<Record<string, unknown>> {
  const raw = await run(
    YTDLP_BIN,
    [
      "-J",
      "--no-playlist",
      "--no-warnings",
      ...extra,
      ...authArgs(),
      "--",
      url,
    ],
    30_000,
  );

  try {
    const data = JSON.parse(raw) as unknown;
    if (!isRecord(data)) throw new Error("not an object");
    return data;
  } catch {
    throw new Error("Could not read that link.");
  }
}

/**
 * The smallest thumbnail on offer, because a list of five hundred of these is
 * a wall of postage stamps and the biggest file would be wasted on it.
 */
function smallestThumbnail(raw: unknown): string | null {
  if (!Array.isArray(raw)) return null;

  let best: { url: string; area: number } | null = null;
  for (const entry of raw) {
    if (!isRecord(entry) || typeof entry.url !== "string") continue;
    const width = typeof entry.width === "number" ? entry.width : 0;
    const height = typeof entry.height === "number" ? entry.height : 0;
    const area = width * height;
    // An unsized thumbnail is better than none, so it only loses to a sized one.
    if (!best || (area > 0 && (best.area === 0 || area < best.area))) {
      best = { url: entry.url, area };
    }
  }
  return best?.url ?? null;
}

function describeItem(
  item: Record<string, unknown>,
  source: Source | null,
): Omit<ProbeResult, "playlist"> {
  return {
    title: typeof item.title === "string" ? item.title : "Untitled",
    thumbnail:
      typeof item.thumbnail === "string"
        ? item.thumbnail
        : smallestThumbnail(item.thumbnails),
    duration: typeof item.duration === "number" ? item.duration : null,
    uploader:
      typeof item.uploader === "string"
        ? item.uploader
        : typeof item.channel === "string"
          ? item.channel
          : null,
    extractor:
      typeof item.extractor_key === "string" ? item.extractor_key : null,
    music: readMusicTags(item),
    isMusic:
      Array.isArray(item.categories) &&
      item.categories.some(
        (name) => typeof name === "string" && name.toLowerCase() === "music",
      ),
    ...videoHeights(item.formats, prefersH264(source)),
  };
}

/**
 * Reads a link without downloading anything, and says plainly whether it names
 * one recording or a list of them.
 *
 * `--flat-playlist` is what makes the question cheap. It costs a single video
 * nothing — yt-dlp still answers with the full format ladder — while a list
 * comes back as titles and ids instead of several hundred extractions. The
 * total it reports is the list's real length even when `--playlist-end` cut
 * the reading short.
 *
 * A container holding exactly one entry is not a list in any sense a person
 * would recognise: several sources wrap a lone video that way. That one is
 * read again without the flattening, so its formats are the real ones.
 */
export async function probe(
  url: string,
  source: Source | null,
): Promise<ProbeResult> {
  const data = await probeJson(url, [
    "--flat-playlist",
    "--playlist-end",
    String(MAX_PLAYLIST_ITEMS),
  ]);

  const entries = Array.isArray(data.entries)
    ? data.entries.filter(isRecord)
    : null;

  if (!entries || entries.length === 0) {
    return { ...describeItem(data, source), playlist: null };
  }

  if (entries.length === 1) {
    const only = entries[0];
    const inner = typeof only.url === "string" ? only.url : null;
    const full = inner ? await probeJson(inner, []) : only;
    return { ...describeItem(full, source), playlist: null };
  }

  const items: PlaylistItem[] = [];
  for (const entry of entries) {
    if (typeof entry.url !== "string") continue;
    items.push({
      url: entry.url,
      title: typeof entry.title === "string" ? entry.title : "Untitled",
      duration: typeof entry.duration === "number" ? entry.duration : null,
      thumbnail:
        typeof entry.thumbnail === "string"
          ? entry.thumbnail
          : smallestThumbnail(entry.thumbnails),
    });
  }

  const count =
    typeof data.playlist_count === "number" && data.playlist_count > 0
      ? data.playlist_count
      : items.length;

  return {
    ...describeItem(data, source),
    playlist: {
      title: typeof data.title === "string" ? data.title : "Untitled list",
      count,
      items,
    },
  };
}

/** QuickTime plays H.264 and little else of what YouTube serves. */
function isAppleNativeCodec(vcodec: string): boolean {
  const codec = vcodec.toLowerCase();
  return codec.startsWith("avc1") || codec.startsWith("h264");
}

/**
 * The distinct heights this video carries, tallest first, plus the subset that
 * will actually arrive as H.264.
 *
 * The second list is derived rather than assumed: whichever rendition the
 * download would pick at a given height, its codec is what the file will
 * really contain. YouTube stops offering H.264 above 1080p, which is why a 4K
 * download is VP9 or AV1 and QuickTime refuses it. TikTok is the other way
 * round — it offers both at one resolution, so `preferH264` decides.
 */
function videoHeights(
  raw: unknown,
  preferH264: boolean,
): {
  heights: number[];
  appleNative: number[];
} {
  if (!Array.isArray(raw)) return { heights: [], appleNative: [] };

  // The rendition that would win at each height, and the codec it carries.
  const best = new Map<number, { rate: number; vcodec: string }>();

  /**
   * Mirrors the sort `formatSelector` will use for this source. If the two
   * disagree, the badge describes a rendition the app is not going to fetch.
   */
  function wins(
    candidate: { rate: number; vcodec: string },
    current: { rate: number; vcodec: string },
  ): boolean {
    if (preferH264) {
      const candidateNative = isAppleNativeCodec(candidate.vcodec);
      if (candidateNative !== isAppleNativeCodec(current.vcodec)) {
        return candidateNative;
      }
    }
    return candidate.rate > current.rate;
  }

  for (const entry of raw) {
    if (!entry || typeof entry !== "object") continue;
    const format = entry as Record<string, unknown>;

    const vcodec = typeof format.vcodec === "string" ? format.vcodec : "";
    if (!vcodec || vcodec === "none") continue;

    const height = format.height;
    if (typeof height !== "number" || !Number.isFinite(height) || height <= 0) {
      continue;
    }

    const rate =
      (typeof format.vbr === "number" ? format.vbr : null) ??
      (typeof format.tbr === "number" ? format.tbr : null) ??
      0;

    const key = Math.round(height);
    const current = best.get(key);
    if (!current || wins({ rate, vcodec }, current))
      best.set(key, { rate, vcodec });
  }

  const heights = [...best.keys()].sort((a, b) => b - a);
  const appleNative = heights.filter((height) =>
    isAppleNativeCodec(best.get(height)?.vcodec ?? ""),
  );

  return { heights, appleNative };
}

export function run(
  bin: string,
  args: string[],
  timeoutMs: number,
): Promise<string> {
  return new Promise((resolve, reject) => {
    const child = spawn(bin, args, { stdio: ["ignore", "pipe", "pipe"] });
    let stdout = "";
    let stderr = "";
    const timer = setTimeout(() => {
      child.kill("SIGKILL");
      reject(new Error("The request timed out."));
    }, timeoutMs);

    child.stdout.on("data", (chunk) => (stdout += chunk));
    child.stderr.on("data", (chunk) => (stderr += chunk));
    child.on("error", (err) => {
      clearTimeout(timer);
      reject(
        (err as NodeJS.ErrnoException).code === "ENOENT"
          ? new Error("yt-dlp is not installed or not on PATH.")
          : err,
      );
    });
    child.on("close", (code) => {
      clearTimeout(timer);
      if (code === 0) resolve(stdout);
      else reject(new Error(firstUsefulLine(stderr) ?? "yt-dlp failed."));
    });
  });
}

function firstUsefulLine(stderr: string): string | null {
  const line = stderr
    .split("\n")
    .map((l) => l.trim())
    .filter(Boolean)
    .find((l) => l.startsWith("ERROR:") || l.startsWith("yt-dlp:"));
  if (!line) return null;
  return line.replace(/^ERROR:\s*/, "").slice(0, 300);
}

export function createJob(input: {
  url: string;
  source: Source;
  quality: Quality;
  itemNums: number[] | null;
  clip: { start: number; end: number } | null;
  title: string;
  thumbnail: string | null;
  /**
   * Optional because the download form does not have to know about credits:
   * an audio job reports its own as it finishes, which is also the only
   * moment the values are known to match the file that was written.
   */
  music?: MusicTags | null;
}): Job {
  const job: Job = {
    id: randomUUID(),
    url: input.url,
    source: input.source,
    quality: input.quality,
    itemNums: input.itemNums,
    clip: input.clip,
    title: input.title,
    thumbnail: input.thumbnail,
    status: "queued",
    percent: null,
    speed: null,
    eta: null,
    downloadedBytes: null,
    totalBytes: null,
    error: null,
    filePath: null,
    fileName: null,
    fileSize: null,
    music: input.music ?? null,
    createdAt: Date.now(),
  };

  registry.jobs.set(job.id, job);
  registry.queue.push(job.id);
  scheduleSave();
  void sweepOldJobs();
  pump();
  return job;
}

/** Removes the job and everything it wrote. */
export async function deleteJob(id: string): Promise<boolean> {
  const job = registry.jobs.get(id);
  if (!job) return false;
  if (job.status === "downloading" || job.status === "processing") return false;

  registry.jobs.delete(id);
  registry.queue = registry.queue.filter((queued) => queued !== id);
  await fs.rm(jobDir(id), { recursive: true, force: true }).catch(() => {});
  await persist();
  return true;
}

/**
 * Opens the enclosing folder with the file selected. The path is taken from the
 * registry rather than the request, and the command is spawned as an argument
 * array, so nothing the caller sends reaches a shell.
 */
export async function revealJob(id: string): Promise<boolean> {
  const job = registry.jobs.get(id);
  if (!job?.filePath) return false;

  const resolved = path.resolve(job.filePath);
  const root = path.resolve(DOWNLOAD_ROOT);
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

function pump() {
  while (registry.running < MAX_CONCURRENT && registry.queue.length > 0) {
    const id = registry.queue.shift();
    if (!id) return;
    const job = registry.jobs.get(id);
    if (!job || job.status !== "queued") continue;
    registry.running += 1;
    void execute(job).finally(() => {
      registry.running -= 1;
      pump();
    });
  }
}

async function execute(job: Job) {
  const dir = jobDir(job.id);

  try {
    await fs.mkdir(dir, { recursive: true });
  } catch {
    job.status = "error";
    job.error = "Could not create the output folder.";
    emit(job);
    scheduleSave();
    return;
  }

  /**
   * An item picked out of a post goes through gallery-dl, the only one of the
   * two that can address a carousel by position and the only one that sees
   * images at all. Everything else stays on the yt-dlp path, which is what
   * carries the resolution ladder and clip trimming.
   */
  const selection = job.itemNums ?? [];
  const viaGallery = selection.length > 0;
  const bundling = selection.length > 1;

  // A bundle lands in a subfolder so the finished zip ends up as the only file
  // at the job's top level, which is the one the download route serves.
  const targetDir = bundling ? path.join(dir, "items") : dir;
  if (bundling) await fs.mkdir(targetDir, { recursive: true }).catch(() => {});

  let bin: string;
  let args: string[];

  if (viaGallery) {
    bin = GALLERY_BIN;
    args = downloadArgs(job.url, selection, targetDir);
  } else {
    bin = YTDLP_BIN;
    args = [
      "--no-playlist",
      "--no-warnings",
      "--newline",
      "--progress",
      "--progress-template",
      PROGRESS_TEMPLATE,
      "--no-part",
      ...authArgs(),
      "-o",
      path.join(dir, "%(title).100B [%(id)s].%(ext)s"),
      ...formatSelector(job.quality ?? "best", job.source),
      ...musicArgs(job.quality ?? "best"),
    ];

    if (job.clip) {
      args.push(
        "--download-sections",
        `*${job.clip.start}-${job.clip.end}`,
        "--force-keyframes-at-cuts",
      );
    }

    args.push("--", job.url);
  }

  job.status = "downloading";
  emit(job);
  scheduleSave();

  const child = spawn(bin, args, { stdio: ["ignore", "pipe", "pipe"] });
  let stderr = "";

  const timer = setTimeout(() => {
    child.kill("SIGKILL");
  }, JOB_TIMEOUT_MS);

  let buffer = "";
  child.stdout.on("data", (chunk: Buffer) => {
    buffer += chunk.toString();
    const lines = buffer.split(/\r?\n/);
    buffer = lines.pop() ?? "";
    for (const line of lines) handleLine(job, line);
  });

  child.stderr.on("data", (chunk: Buffer) => {
    stderr += chunk.toString();
  });

  const code = await new Promise<number | null>((resolve) => {
    child.on("error", (err) => {
      stderr +=
        (err as NodeJS.ErrnoException).code === "ENOENT"
          ? "ERROR: yt-dlp is not installed or not on PATH."
          : String(err);
      resolve(1);
    });
    child.on("close", resolve);
  });

  clearTimeout(timer);

  if (code !== 0) {
    job.status = "error";
    job.error = firstUsefulLine(stderr) ?? "The download failed.";
    emit(job);
    scheduleSave();
    return;
  }

  if (bundling) {
    job.status = "processing";
    emit(job);
    const bundled = await bundleIntoZip(targetDir, dir, job.title);
    if (!bundled) {
      job.status = "error";
      job.error = "The items downloaded but could not be bundled into a zip.";
      emit(job);
      scheduleSave();
      return;
    }
  }

  const produced = await largestFileIn(dir).catch(() => null);
  if (!produced) {
    job.status = "error";
    job.error = `${viaGallery ? "gallery-dl" : "yt-dlp"} finished but produced no file.`;
    emit(job);
    scheduleSave();
    return;
  }

  job.filePath = produced.path;
  job.fileName = path.basename(produced.path);
  job.fileSize = produced.size;
  job.percent = 100;
  job.speed = null;
  job.eta = null;
  job.status = "done";
  emit(job);
  scheduleSave();
}

function handleLine(job: Job, line: string) {
  const trimmed = line.trim();
  if (!trimmed) return;

  if (trimmed.startsWith("pbx|")) {
    const [, downloaded, total, estimate, speed, eta] = trimmed.split("|");
    const downloadedBytes = numberOrNull(downloaded);
    const totalBytes = numberOrNull(total) ?? numberOrNull(estimate);

    job.downloadedBytes = downloadedBytes;
    job.totalBytes = totalBytes;
    job.speed = numberOrNull(speed);
    job.eta = numberOrNull(eta);
    job.percent =
      downloadedBytes !== null && totalBytes !== null && totalBytes > 0
        ? Math.min(100, (downloadedBytes / totalBytes) * 100)
        : null;
    if (job.status === "queued") job.status = "downloading";
    emit(job);
    return;
  }

  if (trimmed.startsWith("pbxmeta|")) {
    // Split once: everything after the first bar is the JSON payload, so a
    // bar inside a title cannot shift the fields.
    const payload = trimmed.slice("pbxmeta|".length);
    try {
      const parsed = JSON.parse(payload) as unknown;
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
        job.music = readMusicTags(parsed as Record<string, unknown>);
        emit(job);
        scheduleSave();
      }
    } catch {
      // Unreadable credits are a missing nicety, never a failed download.
    }
    return;
  }

  // Muxing, audio extraction and clip cutting all happen after the transfer.
  if (/^\[(Merger|ExtractAudio|VideoConvertor|Fixup\w*)\]/.test(trimmed)) {
    job.status = "processing";
    job.speed = null;
    job.eta = null;
    emit(job);
  }
}

/**
 * Packs a folder of items into one archive beside it. Uses the system `zip`
 * rather than a library because macOS already ships it, and -j flattens the
 * paths so the archive opens as a plain list of files instead of a nest of
 * folders no one asked for.
 */
function bundleIntoZip(
  from: string,
  into: string,
  title: string,
): Promise<boolean> {
  const target = path.join(into, `${safeFilename(title, "items")}.zip`);
  return new Promise((resolve) => {
    const child = spawn("zip", ["-j", "-r", target, from], { stdio: "ignore" });
    child.on("error", () => resolve(false));
    child.on("close", (code) => resolve(code === 0));
  });
}

/**
 * Null means the folder holds no usable file. An unreadable folder throws
 * instead, because collapsing those two into one value is what let a cleanup
 * step delete real downloads it had simply failed to look at.
 */
async function largestFileIn(
  dir: string,
): Promise<{ path: string; size: number } | null> {
  const entries = await fs.readdir(dir);

  let best: { path: string; size: number } | null = null;
  for (const entry of entries) {
    if (entry.endsWith(".part") || entry.endsWith(".ytdl")) continue;
    const full = path.join(dir, entry);
    try {
      const stat = await fs.stat(full);
      if (!stat.isFile()) continue;
      if (!best || stat.size > best.size)
        best = { path: full, size: stat.size };
    } catch {
      continue;
    }
  }
  return best;
}

/**
 * Keeps the scratch folder from growing without bound. Because every folder is
 * now tracked, this sees the ones a previous process left behind too. It does
 * nothing at all once the user has named their own output folder.
 */
async function sweepOldJobs() {
  if (!RETENTION_ENABLED) return;

  const cutoff = Date.now() - JOB_RETENTION_MS;
  let changed = false;

  for (const [id, job] of registry.jobs) {
    if (job.createdAt > cutoff) continue;
    if (job.status === "downloading" || job.status === "processing") continue;
    registry.jobs.delete(id);
    changed = true;
    await fs.rm(jobDir(id), { recursive: true, force: true }).catch(() => {});
  }

  if (changed) scheduleSave();
}

export function describeEnvironment() {
  return {
    bin: YTDLP_BIN,
    outputDir: DOWNLOAD_ROOT,
    platform: os.platform(),
    retention: RETENTION_ENABLED,
  };
}
