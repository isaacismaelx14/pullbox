/**
 * Where each external program is fetched from, per platform.
 *
 * Kept apart from the rest of the install machinery because this is the part
 * that rots: upstreams move, naming schemes change, and a build host stops
 * publishing. Everything here points at a "latest" URL rather than a pinned
 * version, so a fresh install gets a current yt-dlp without this file being
 * edited — which is the whole point, since a stale yt-dlp is a broken one.
 */

/** How the integrity of a download is confirmed. */
export type Checksum =
  /** A `<file>.sha256` sitting next to the file, after redirects. */
  | { kind: "sibling" }
  /** A combined sums file, as yt-dlp and BtbN both publish. */
  | { kind: "sums"; url: string; entry: string };

export type Download = {
  url: string;
  checksum: Checksum;
  /** Roughly, for the progress line before Content-Length is known. */
  approxMb: number;
  /** Which tools this one download yields, and where they sit inside it. */
  members: { tool: "yt-dlp" | "ffmpeg" | "ffprobe"; path: RegExp | null }[];
};

const YTDLP = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";
const YTDLP_SUMS = `${YTDLP}/SHA2-256SUMS`;

/** Martin Riedl's build server: the only one publishing current static
 * macOS arm64 builds of both ffmpeg and ffprobe, with a checksum each. */
const RIEDL = "https://ffmpeg.martin-riedl.de/redirect/latest";

/** BtbN covers Windows, where Riedl does not build. One archive, both. */
const BTBN = "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest";

function ytdlp(asset: string): Download {
  return {
    url: `${YTDLP}/${asset}`,
    checksum: { kind: "sums", url: YTDLP_SUMS, entry: asset },
    approxMb: 30,
    members: [{ tool: "yt-dlp", path: null }],
  };
}

function riedl(platform: string): Download[] {
  // Separate archives, so ffprobe is a second download rather than a second
  // member. "snapshot" and not "release": the release channel is not built
  // for every platform here, and upstream recommends the snapshot anyway.
  return (["ffmpeg", "ffprobe"] as const).map((tool) => ({
    url: `${RIEDL}/${platform}/snapshot/${tool}.zip`,
    checksum: { kind: "sibling" } as Checksum,
    approxMb: 27,
    members: [{ tool, path: new RegExp(`(^|/)${tool}$`) }],
  }));
}

const WINDOWS_FFMPEG: Download = {
  url: `${BTBN}/ffmpeg-master-latest-win64-gpl.zip`,
  checksum: {
    kind: "sums",
    url: `${BTBN}/checksums.sha256`,
    entry: "ffmpeg-master-latest-win64-gpl.zip",
  },
  approxMb: 196,
  members: [
    { tool: "ffmpeg", path: /(^|\/)bin\/ffmpeg\.exe$/ },
    { tool: "ffprobe", path: /(^|\/)bin\/ffprobe\.exe$/ },
  ],
};

/**
 * Keyed by Node's own platform and architecture strings, so the lookup is
 * whatever the running process actually is rather than a guess.
 */
const CATALOG: Record<string, Download[]> = {
  // One macOS yt-dlp build serves both architectures.
  "darwin-arm64": [ytdlp("yt-dlp_macos"), ...riedl("macos/arm64")],
  "darwin-x64": [ytdlp("yt-dlp_macos"), ...riedl("macos/amd64")],
  "linux-x64": [ytdlp("yt-dlp_linux"), ...riedl("linux/amd64")],
  "linux-arm64": [ytdlp("yt-dlp_linux_aarch64"), ...riedl("linux/arm64")],
  "win32-x64": [ytdlp("yt-dlp.exe"), WINDOWS_FFMPEG],
};

export function platformKey(): string {
  return `${process.platform}-${process.arch}`;
}

/** Null on a platform nothing is published for, which the UI must say out
 * loud rather than offering a button that cannot work. */
export function downloadsFor(key = platformKey()): Download[] | null {
  return CATALOG[key] ?? null;
}
