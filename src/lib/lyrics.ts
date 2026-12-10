/**
 * Timed lyrics, from LRCLIB.
 *
 * Chosen over the commercial providers because it needs no key and no
 * account: the request carries a song name, an artist and a length, and
 * nothing that identifies the person asking. That keeps this tool's one
 * network habit the same as the credits lookup next to it.
 */

const LRCLIB = "https://lrclib.net/api";

/** Named so the service's operators can see what the traffic is. */
const USER_AGENT = "Pullbox (local media tool)";

const TIMEOUT_MS = 8000;

export type LyricLine = {
  /** Seconds from the start of the recording. */
  at: number;
  text: string;
};

export type Lyrics = {
  lines: LyricLine[];
  /** True when the source had no timings and the lines are only text. */
  plain: boolean;
};

type RawLyrics = {
  syncedLyrics?: unknown;
  plainLyrics?: unknown;
  statusCode?: unknown;
};

function text(value: unknown): string | null {
  return typeof value === "string" && value.trim() ? value : null;
}

/**
 * One LRC line: `[mm:ss.xx] words`. A line may carry several stamps when the
 * same words repeat, and the metadata header lines (`[ar:...]`) parse as a
 * stamp of nonsense, so only digits are accepted.
 */
const STAMP = /\[(\d{1,3}):(\d{2})(?:[.:](\d{1,3}))?\]/g;

export function parseLrc(source: string): LyricLine[] {
  const lines: LyricLine[] = [];

  for (const raw of source.split(/\r?\n/)) {
    STAMP.lastIndex = 0;
    const stamps: number[] = [];
    let match: RegExpExecArray | null;

    while ((match = STAMP.exec(raw)) !== null) {
      // Only stamps at the front belong to this line's text.
      if (match.index > (stamps.length ? STAMP.lastIndex : 0) + 12) break;
      const minutes = Number(match[1]);
      const seconds = Number(match[2]);
      const fraction = match[3] ? Number(`0.${match[3]}`) : 0;
      stamps.push(minutes * 60 + seconds + fraction);
    }

    if (stamps.length === 0) continue;

    const body = raw.slice(raw.lastIndexOf("]") + 1).trim();
    // An empty stamped line is a real pause in the song, worth keeping so the
    // view can rest between verses.
    for (const at of stamps) lines.push({ at, text: body });
  }

  return lines.sort((a, b) => a.at - b.at);
}

async function ask(path: string, params: URLSearchParams): Promise<unknown> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), TIMEOUT_MS);
  try {
    const response = await fetch(`${LRCLIB}${path}?${params}`, {
      headers: { "User-Agent": USER_AGENT, Accept: "application/json" },
      signal: controller.signal,
    });
    if (!response.ok) return null;
    return await response.json();
  } catch {
    // A service that is down or slow must not take the player with it.
    return null;
  } finally {
    clearTimeout(timer);
  }
}

function read(body: unknown): Lyrics | null {
  if (typeof body !== "object" || body === null) return null;
  const raw = body as RawLyrics;

  const synced = text(raw.syncedLyrics);
  if (synced) {
    const lines = parseLrc(synced);
    if (lines.length > 0) return { lines, plain: false };
  }

  const flat = text(raw.plainLyrics);
  if (flat) {
    const lines = flat
      .split(/\r?\n/)
      .map((line) => ({ at: 0, text: line.trim() }));
    if (lines.some((line) => line.text)) return { lines, plain: true };
  }

  return null;
}

/**
 * Looks up one recording. `durationSeconds` is what separates a song from the
 * remix, the live cut and the sped-up upload that share its name, so it is
 * sent when known — but a miss on the exact match falls back to a search,
 * because a transcoded file is rarely the same length as the release.
 */
export async function findLyrics(query: {
  track: string;
  artist: string | null;
  album: string | null;
  durationSeconds: number | null;
}): Promise<Lyrics | null> {
  if (!query.track.trim()) return null;

  const exact = new URLSearchParams({ track_name: query.track });
  if (query.artist) exact.set("artist_name", query.artist);
  if (query.album) exact.set("album_name", query.album);
  if (query.durationSeconds) {
    exact.set("duration", String(Math.round(query.durationSeconds)));
  }

  const direct = read(await ask("/get", exact));
  if (direct) return direct;

  const search = new URLSearchParams({ track_name: query.track });
  if (query.artist) search.set("artist_name", query.artist);

  const results = await ask("/search", search);
  if (!Array.isArray(results)) return null;

  // The list is ranked by the service; the first entry that actually carries
  // timings beats a closer name match that carries none.
  for (const candidate of results.slice(0, 10)) {
    const parsed = read(candidate);
    if (parsed && !parsed.plain) return parsed;
  }
  for (const candidate of results.slice(0, 10)) {
    const parsed = read(candidate);
    if (parsed) return parsed;
  }

  return null;
}
