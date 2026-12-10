/**
 * A height cap is written `h1080`. The rungs are not hardcoded because they
 * come from whatever the video actually offers, so a source with 4320 gets an
 * 8K button and one that stops at 480 never shows a 1080p button it cannot
 * honour.
 */
export type VideoQuality = "best" | `h${number}`;
export type AudioFormat = "mp3" | "wav" | "source";
export type Quality = VideoQuality | AudioFormat;

export const AUDIO_FORMATS: readonly AudioFormat[] = ["mp3", "wav", "source"];

export function isAudioFormat(value: Quality): value is AudioFormat {
  return (AUDIO_FORMATS as readonly string[]).includes(value);
}

/**
 * Returns the pixel height a video quality caps at, or null when the value is
 * not one. The result is a plain integer in a sane range, which is what makes
 * it safe to drop into a yt-dlp format filter.
 */
export function parseHeight(value: string): number | null {
  const match = /^h(\d{2,5})$/.exec(value);
  if (!match) return null;
  const height = Number(match[1]);
  return height >= 16 && height <= 10000 ? height : null;
}

/** Standard ladder, so an odd 1082px source still reads as 1080p. */
const RUNGS = [4320, 2160, 1440, 1080, 720, 480, 360, 240, 144];

export function heightLabel(height: number): string {
  const rung = RUNGS.find((step) => height >= step) ?? height;
  if (rung === 4320) return "8K";
  if (rung === 2160) return "4K";
  return `${rung}p`;
}

export type Source = "youtube" | "pinterest" | "instagram" | "tiktok" | "x";

export const SOURCE_NAMES: Record<Source, string> = {
  youtube: "YouTube",
  pinterest: "Pinterest",
  instagram: "Instagram",
  tiktok: "TikTok",
  x: "X",
};

const SUPPORTED_LIST = "YouTube, Pinterest, Instagram, TikTok and X";

/**
 * Only these hosts are accepted. Everything else is rejected before a URL is
 * ever handed to yt-dlp, so the tool cannot be pointed at arbitrary endpoints.
 */
function classifyHost(host: string): Source | null {
  const h = host.toLowerCase().replace(/^www\./, "");

  if (h === "youtu.be" || h === "youtube.com" || h.endsWith(".youtube.com")) {
    return "youtube";
  }
  if (h === "pin.it" || /^pinterest\.[a-z]{2,}(\.[a-z]{2,})?$/.test(h)) {
    return "pinterest";
  }
  if (/^[a-z]{2,3}\.pinterest\.com$/.test(h)) {
    return "pinterest";
  }
  if (
    h === "instagram.com" ||
    h === "instagr.am" ||
    h.endsWith(".instagram.com")
  ) {
    return "instagram";
  }
  // vm. and vt. are TikTok's own short domains: unlike t.co they only ever
  // forward within TikTok, so they do not widen the host list.
  if (h === "tiktok.com" || h.endsWith(".tiktok.com")) {
    return "tiktok";
  }
  // t.co is deliberately absent. It forwards anywhere, so accepting it would
  // turn a closed host list into "any host that someone wrapped in a shortener".
  if (
    h === "x.com" ||
    h === "twitter.com" ||
    h.endsWith(".x.com") ||
    h.endsWith(".twitter.com")
  ) {
    return "x";
  }
  return null;
}

/**
 * What a pasted string turns out to be.
 *
 * The field is the only way into the app, so it has to tell a video link from
 * a torrent before anything is started. Order matters: a magnet cannot be
 * confused with anything, but a `.torrent` URL and a YouTube URL are both
 * http(s), so the known hosts are checked first.
 */
export type Paste =
  | { kind: "source"; url: string; source: Source }
  | { kind: "torrent"; url: string }
  | { kind: "error"; error: string };

/**
 * A BitTorrent magnet carries its info hash in `xt`. v1 uses `btih`, v2 uses
 * `btmh`; both are accepted, because rejecting v2 here would be stricter than
 * the engine that ultimately takes the link.
 */
const MAGNET_HASH = /[?&]xt=urn:bt(ih|mh):/i;

export function classifyPaste(raw: unknown): Paste {
  if (typeof raw !== "string" || raw.trim().length === 0) {
    return { kind: "error", error: "Paste a link first." };
  }

  const trimmed = raw.trim();
  // The engine's own ceiling, so nothing is accepted here that it would refuse.
  if (trimmed.length > 4096) {
    return { kind: "error", error: "That link is too long." };
  }

  if (/^magnet:/i.test(trimmed)) {
    if (!MAGNET_HASH.test(trimmed)) {
      return {
        kind: "error",
        error: "That magnet link is missing its info hash.",
      };
    }
    return { kind: "torrent", url: trimmed };
  }

  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return { kind: "error", error: "That is not a valid link." };
  }

  if (parsed.protocol !== "https:" && parsed.protocol !== "http:") {
    return {
      kind: "error",
      error: "Only http and https links are supported.",
    };
  }

  const source = classifyHost(parsed.hostname);
  if (source) {
    return { kind: "source", url: parsed.toString(), source };
  }

  // Any host may serve a .torrent file, so this is decided by the path rather
  // than by a list of hosts the way video sources are.
  if (/\.torrent$/i.test(parsed.pathname)) {
    return { kind: "torrent", url: parsed.toString() };
  }

  return {
    kind: "error",
    error: `Only ${SUPPORTED_LIST} links, magnets and .torrent links are supported.`,
  };
}

export function parseSourceUrl(
  raw: unknown,
): { url: string; source: Source } | { error: string } {
  if (typeof raw !== "string" || raw.trim().length === 0) {
    return { error: "Paste a link first." };
  }
  const trimmed = raw.trim();
  if (trimmed.length > 2048) {
    return { error: "That link is too long." };
  }

  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return { error: "That is not a valid URL." };
  }

  if (parsed.protocol !== "https:" && parsed.protocol !== "http:") {
    return { error: "Only http and https links are supported." };
  }

  const source = classifyHost(parsed.hostname);
  if (!source) {
    return { error: `Only ${SUPPORTED_LIST} links are supported.` };
  }

  return { url: parsed.toString(), source };
}

/**
 * Formats a timecode while it is being typed. Only digits survive, so letters
 * and stray punctuation never appear in the field, and they fill from the
 * right: the last two digits are always the seconds. That is how every clock
 * and stopwatch field a person has already used behaves, and it is what makes
 * "400" read as 4:00 instead of failing at submit.
 *
 * Masking its own output must return that output unchanged, otherwise the
 * value would drift on every keystroke. Deleting a character therefore drops
 * one digit and reformats: 12:25 -> 1:22 -> 0:12 -> 0:01 -> "".
 *
 * Six digits is the whole of hh:mm:ss, so a seventh keystroke is ignored
 * rather than shifting the value out from under the caret.
 */
export function maskTimecode(raw: string): string {
  const digits = raw.replace(/\D/g, "").slice(0, 6);
  if (digits.length === 0) return "";

  // Zero is a real start time, so a typed 0 opens the field at 0:00 and that
  // value masks back to itself. Any other run of zeros is what deleting from
  // 0:00 leaves behind, and that reads as an empty field.
  if (/^0+$/.test(digits)) {
    return digits === "0" || digits === "000" ? "0:00" : "";
  }

  const trimmed = digits.replace(/^0+/, "");
  const seconds = trimmed.slice(-2).padStart(2, "0");
  const minutes = trimmed.slice(-4, -2);
  const hours = trimmed.slice(0, -4);

  if (hours.length > 0) return `${hours}:${minutes}:${seconds}`;
  return `${minutes.length > 0 ? minutes : "0"}:${seconds}`;
}

/**
 * Accepts 45, 12:25 or 1:02:03 and returns whole seconds.
 * Anything else is rejected, so no free-form text reaches the argument list.
 */
export function parseTimecode(raw: unknown): number | null {
  if (typeof raw !== "string") return null;
  const value = raw.trim();
  if (!/^\d{1,2}(:\d{1,2}){0,2}$/.test(value)) return null;

  const parts = value.split(":").map(Number);
  if (parts.some((n) => Number.isNaN(n))) return null;
  if (parts.length > 1 && parts.slice(1).some((n) => n > 59)) return null;

  const seconds = parts.reduce((total, part) => total * 60 + part, 0);
  if (seconds > 24 * 60 * 60) return null;
  return seconds;
}

export function isQuality(value: unknown): value is Quality {
  if (typeof value !== "string") return false;
  if (value === "best") return true;
  if ((AUDIO_FORMATS as readonly string[]).includes(value)) return true;
  return parseHeight(value) !== null;
}

export function formatDuration(
  totalSeconds: number | null | undefined,
): string {
  if (typeof totalSeconds !== "number" || !Number.isFinite(totalSeconds))
    return "";
  const seconds = Math.max(0, Math.round(totalSeconds));
  const h = Math.floor(seconds / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  const s = seconds % 60;
  const pad = (n: number) => n.toString().padStart(2, "0");
  return h > 0 ? `${h}:${pad(m)}:${pad(s)}` : `${m}:${pad(s)}`;
}

export function formatBytes(bytes: number | null | undefined): string {
  if (typeof bytes !== "number" || !Number.isFinite(bytes) || bytes <= 0)
    return "";
  const units = ["B", "KB", "MB", "GB"];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${value.toFixed(value >= 10 || unit === 0 ? 0 : 1)} ${units[unit]}`;
}

const ILLEGAL_FILENAME_CHARS = /["*/:<>?\\|]/g;

/** Strips anything that could escape a directory or break a header. */
export function safeFilename(name: string, fallback: string): string {
  const cleaned = name
    .replace(ILLEGAL_FILENAME_CHARS, " ")
    .replace(/\s+/g, " ")
    .replace(/^\.+/, "")
    .trim()
    .slice(0, 120);
  return cleaned.length > 0 ? cleaned : fallback;
}

/**
 * Names the player will accept. A download can also be a zip of images or a
 * bare picture, and offering to play one of those is just a dead end.
 */
const PLAYABLE_EXTENSIONS = new Set([
  ".mp4",
  ".m4v",
  ".mov",
  ".mkv",
  ".webm",
  ".avi",
  ".mpg",
  ".mpeg",
  ".ts",
  ".flv",
  ".wmv",
  ".3gp",
  ".ogv",
  ".mp3",
  ".m4a",
  ".wav",
  ".aac",
  ".flac",
  ".opus",
  ".ogg",
]);

export function isPlayableFile(fileName: string | null | undefined): boolean {
  if (!fileName) return false;
  const dot = fileName.lastIndexOf(".");
  if (dot === -1) return false;
  return PLAYABLE_EXTENSIONS.has(fileName.slice(dot).toLowerCase());
}

/**
 * Containers Pullbox treats as music rather than video. Lives here, not in
 * lib/music.ts, because the player has to make this call in the browser and
 * that module reaches for node's path and ffprobe.
 */
export const AUDIO_EXTENSIONS: ReadonlySet<string> = new Set([
  ".mp3",
  ".m4a",
  ".m4b",
  ".flac",
  ".wav",
  ".opus",
  ".ogg",
  ".oga",
  ".aiff",
  ".aac",
]);

export function isAudioFileName(fileName: string | null | undefined): boolean {
  if (!fileName) return false;
  const dot = fileName.lastIndexOf(".");
  return dot > 0 && AUDIO_EXTENSIONS.has(fileName.slice(dot).toLowerCase());
}
