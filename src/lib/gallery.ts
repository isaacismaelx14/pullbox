import { spawn } from "node:child_process";
import type { Source } from "./validate";

export const GALLERY_BIN = process.env.PULLBOX_GALLERYDL ?? "gallery-dl";

/**
 * gallery-dl reads galleries: it enumerates every item in a post, carousels
 * included, and hands video items to yt-dlp itself. yt-dlp alone cannot see an
 * image-only post at all, which is why both binaries are here.
 */
const GALLERY_SOURCES: Source[] = ["pinterest", "instagram", "x"];

export function usesGallery(source: Source): boolean {
  return GALLERY_SOURCES.includes(source);
}

const COOKIE_BROWSERS = [
  "brave",
  "chrome",
  "chromium",
  "edge",
  "firefox",
  "opera",
  "safari",
  "vivaldi",
];

const cookieBrowser = (() => {
  const raw = process.env.PULLBOX_COOKIES_FROM_BROWSER?.trim().toLowerCase();
  if (!raw) return null;
  // Matched against a fixed list so the value can never inject extra flags.
  return COOKIE_BROWSERS.includes(raw) ? raw : null;
})();

/**
 * Instagram answers an anonymous request with a redirect to its login page, so
 * without this a carousel there enumerates as zero items. Pinterest and X work
 * without it.
 */
function authArgs(): string[] {
  return cookieBrowser ? ["--cookies-from-browser", cookieBrowser] : [];
}

export type ItemKind = "image" | "video";

export type PostItem = {
  /** 1-based position in the post. This is what --range selects on. */
  num: number;
  kind: ItemKind;
  extension: string;
  width: number | null;
  height: number | null;
  /**
   * The media URL, used only to show a thumbnail in the picker. Video items on
   * some sites carry a `ytdl:` handle rather than a real image, so this is null
   * whenever it would not render.
   */
  preview: string | null;
};

const VIDEO_EXTENSIONS = new Set(["mp4", "webm", "mov", "m4v", "mkv", "avi"]);

function numberOrNull(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) && value > 0
    ? Math.round(value)
    : null;
}

/**
 * Every item a post contains, in order. An empty list means the post carries
 * nothing this tool can fetch, which is different from the request failing.
 */
export async function listItems(url: string): Promise<PostItem[]> {
  const raw = await run(
    GALLERY_BIN,
    ["--dump-json", "--no-download", ...authArgs(), "--", url],
    45_000,
  );

  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    throw new Error("Could not read that post.");
  }
  if (!Array.isArray(parsed)) return [];

  const items: PostItem[] = [];
  for (const row of parsed) {
    // Rows are [kind, url, metadata]; anything without metadata is a heading,
    // and a -1 row is gallery-dl reporting an error rather than an item.
    if (!Array.isArray(row) || row.length < 3) continue;
    if (row[0] === -1) {
      const message = (row[1] as { message?: unknown })?.message;
      throw new Error(
        typeof message === "string"
          ? message.slice(0, 300)
          : "Could not read that post.",
      );
    }

    const meta = row[2];
    if (!meta || typeof meta !== "object") continue;
    const record = meta as Record<string, unknown>;
    const extension =
      typeof record.extension === "string" ? record.extension : null;
    if (!extension) continue;

    const mediaUrl = typeof row[1] === "string" ? row[1] : null;
    const kind: ItemKind = VIDEO_EXTENSIONS.has(extension.toLowerCase())
      ? "video"
      : "image";

    // A video item's own url is the video, which no <img> can render. Sites
    // that carry a poster frame expose it as display_url, so a video carousel
    // gets real thumbnails instead of a grid of identical placeholders.
    const poster =
      typeof record.display_url === "string" ? record.display_url : null;
    const still = kind === "image" ? (mediaUrl ?? poster) : (poster ?? null);

    items.push({
      num: numberOrNull(record.num) ?? items.length + 1,
      kind,
      extension,
      width: numberOrNull(record.width),
      height: numberOrNull(record.height),
      preview: still && still.startsWith("http") ? still : null,
    });
  }

  return items;
}

/**
 * Downloads one item into `dir`. gallery-dl serves originals for these sites by
 * default (X is already asked for `name=orig`), so there is no quality knob to
 * turn: what comes back is the best the post holds.
 */
export function downloadArgs(
  url: string,
  nums: number[],
  dir: string,
): string[] {
  return [
    // gallery-dl takes a comma separated list, so one run fetches the whole
    // selection instead of a process per item.
    "--range",
    nums.join(","),
    // --directory, not --dest: --dest is a base that gallery-dl then nests its
    // own site/user folders under, which puts the file where the job cannot
    // find it. --directory is the exact location.
    "--directory",
    dir,
    "--filename",
    "{filename}.{extension}",
    ...authArgs(),
    "--",
    url,
  ];
}

function run(bin: string, args: string[], timeoutMs: number): Promise<string> {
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
          ? new Error("gallery-dl is not installed or not on PATH.")
          : err,
      );
    });
    child.on("close", (code) => {
      clearTimeout(timer);
      if (code === 0) resolve(stdout);
      else reject(new Error(firstUsefulLine(stderr) ?? "gallery-dl failed."));
    });
  });
}

function firstUsefulLine(stderr: string): string | null {
  const line = stderr
    .split("\n")
    .map((l) => l.trim())
    .filter(Boolean)
    .find((l) => l.includes("error") || l.includes("Error"));
  return line ? line.slice(0, 300) : null;
}
