import { MAX_COVER_BYTES, sniffImageType, type CoverImage } from "./music";

/**
 * MusicBrainz requires a descriptive agent and will block a client without
 * one. It identifies the program, nothing about the person running it: no
 * name, no address, no machine. Nothing user-specific is ever added here.
 *
 * Their policy also asks for a way to reach whoever runs the client, and
 * throttles harder when there is none. PULLBOX_CONTACT is that way: set it to
 * a URL or address you are willing to publish and it is appended verbatim. It
 * is empty by default rather than filled with a guess, because a contact
 * nobody answers is worse than no contact at all.
 */
const CONTACT = process.env.PULLBOX_CONTACT?.trim();

const USER_AGENT = CONTACT
  ? `Pullbox/0.1 (local media tool; ${CONTACT})`
  : "Pullbox/0.1 (local media tool)";

const MUSICBRAINZ = "https://musicbrainz.org/ws/2";
const COVER_ART = "https://coverartarchive.org";

/**
 * One request per second is the published limit and the condition for using
 * the service at all, so it is enforced here rather than hoped for in the UI.
 * 1100ms leaves room for clock drift; a burst of edits queues instead of
 * being dropped.
 */
const MIN_INTERVAL_MS = 1100;

/** Extra quiet added to the queue after the service asks us to slow down. */
const BACKOFF_MS = 2_500;

const REQUEST_TIMEOUT_MS = 15_000;

/**
 * Covers hosted by the archive itself, which is where its own links point,
 * plus Deezer's image CDN, which is where the covers on Deezer's suggestions
 * live. The list stays an allowlist: a URL arriving back through the browser
 * still cannot aim this at an arbitrary endpoint.
 */
const COVER_HOSTS = new Set([
  "coverartarchive.org",
  "archive.org",
  "ia600000.us.archive.org",
  "cdn-images.dzcdn.net",
]);

type Gate = { chain: Promise<void>; lastStart: number };

/** Survives hot reloads, otherwise every edit to this file resets the limiter. */
const gate: Gate = ((
  globalThis as typeof globalThis & { __pullboxMusicBrainz?: Gate }
).__pullboxMusicBrainz ??= { chain: Promise.resolve(), lastStart: 0 });

/**
 * Serialises every outbound call and spaces the starts. The queue advances on
 * the delay, not on the response, so one slow lookup does not stall the next
 * second's budget.
 */
function schedule<T>(task: () => Promise<T>): Promise<T> {
  const slot = gate.chain.then(async () => {
    const wait = gate.lastStart + MIN_INTERVAL_MS - Date.now();
    if (wait > 0) await new Promise((resolve) => setTimeout(resolve, wait));
    gate.lastStart = Date.now();
  });
  // A rejected slot must not break the chain for everyone behind it.
  gate.chain = slot.catch(() => {});
  return slot.then(task);
}

function send(url: string, accept: string): Promise<Response> {
  return schedule(() =>
    fetch(url, {
      headers: { "User-Agent": USER_AGENT, Accept: accept },
      signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
      redirect: "follow",
      cache: "no-store",
    }),
  );
}

/**
 * MusicBrainz answers 503 when it wants a client to ease off, and backing
 * down is the documented response rather than hammering on. The penalty goes
 * onto the shared gate, so everything queued behind this call waits too, and
 * there is exactly one retry: two polite attempts, never a loop.
 */
async function request(url: string, accept: string): Promise<Response> {
  const first = await send(url, accept);
  if (first.status !== 503) return first;

  gate.lastStart = Date.now() + BACKOFF_MS;
  return send(url, accept);
}

export type Suggestion = {
  /** The recording MBID, used only as a React key. */
  id: string;
  title: string;
  artist: string | null;
  album: string | null;
  year: string | null;
  /** Where a cover might be. The archive answers 404 when there is none. */
  coverUrl: string | null;
  score: number;
};

/**
 * Lucene treats a dozen characters as syntax. A track called "C++ (Pt. 2)"
 * is a search term, not a query, so everything meaningful is escaped before
 * it goes inside the quotes.
 */
function escapeLucene(value: string): string {
  return value.replace(/[+\-&|!(){}[\]^"~*?:\\/]/g, "\\$&");
}

function term(field: string, value: string | null | undefined): string | null {
  if (typeof value !== "string") return null;
  const trimmed = value.trim().slice(0, 200);
  if (trimmed.length === 0) return null;
  return `${field}:"${escapeLucene(trimmed)}"`;
}

type RawArtistCredit = { name?: unknown };
type RawRelease = {
  id?: unknown;
  title?: unknown;
  date?: unknown;
  "release-group"?: { id?: unknown; "primary-type"?: unknown };
};
type RawRecording = {
  id?: unknown;
  title?: unknown;
  score?: unknown;
  "artist-credit"?: RawArtistCredit[];
  releases?: RawRelease[];
};

function text(value: unknown): string | null {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed.slice(0, 300) : null;
}

/**
 * An album release beats a compilation or a single, because someone correcting
 * a track's credits almost always wants the record it came from rather than
 * the first radio mix the archive happens to list.
 */
function bestRelease(releases: RawRelease[] | undefined): RawRelease | null {
  if (!Array.isArray(releases) || releases.length === 0) return null;
  const album = releases.find(
    (release) => release["release-group"]?.["primary-type"] === "Album",
  );
  return album ?? releases[0];
}

export async function lookupRecordings(query: {
  track?: string | null;
  artist?: string | null;
  album?: string | null;
}): Promise<Suggestion[]> {
  const terms = [
    term("recording", query.track),
    term("artist", query.artist),
    term("release", query.album),
  ].filter((entry): entry is string => entry !== null);

  if (terms.length === 0) return [];

  const url = `${MUSICBRAINZ}/recording?query=${encodeURIComponent(
    terms.join(" AND "),
  )}&fmt=json&limit=8`;

  const response = await request(url, "application/json");
  if (response.status === 503) {
    throw new Error(
      "MusicBrainz is asking us to slow down. Try again shortly.",
    );
  }
  if (!response.ok) {
    throw new Error("MusicBrainz did not answer that lookup.");
  }

  const body = (await response.json()) as { recordings?: RawRecording[] };
  const recordings = Array.isArray(body.recordings) ? body.recordings : [];

  const suggestions: Suggestion[] = [];
  for (const recording of recordings) {
    const id = text(recording.id);
    const title = text(recording.title);
    if (!id || !title) continue;

    const credits = Array.isArray(recording["artist-credit"])
      ? recording["artist-credit"]
          .map((credit) => text(credit?.name))
          .filter((name): name is string => name !== null)
      : [];

    const release = bestRelease(recording.releases);
    const releaseId = text(release?.id);
    const groupId = text(release?.["release-group"]?.id);
    const date = text(release?.date);

    suggestions.push({
      id,
      title,
      artist: credits.length > 0 ? credits.join(", ") : null,
      album: text(release?.title),
      year: date ? (/(\d{4})/.exec(date)?.[1] ?? null) : null,
      coverUrl: releaseId
        ? `${COVER_ART}/release/${releaseId}/front-500`
        : groupId
          ? `${COVER_ART}/release-group/${groupId}/front-500`
          : null,
      score: typeof recording.score === "number" ? recording.score : 0,
    });
  }

  return suggestions;
}

/**
 * Fetches a cover so it can be embedded. The host is checked against a fixed
 * list first, so a URL coming back through the browser cannot aim this at an
 * arbitrary endpoint, and the bytes are checked to be an actual image before
 * they are handed to ffmpeg.
 */
export async function fetchCover(raw: string): Promise<CoverImage> {
  let parsed: URL;
  try {
    parsed = new URL(raw);
  } catch {
    throw new Error("That is not a valid cover link.");
  }

  if (parsed.protocol !== "https:" || !isCoverHost(parsed.hostname)) {
    throw new Error("That cover is not on a host Pullbox fetches from.");
  }

  const response = await request(parsed.toString(), "image/*");
  if (response.status === 404) {
    throw new Error("The archive has no cover for that release.");
  }
  if (!response.ok) {
    throw new Error("Could not download that cover.");
  }

  const declared = Number(response.headers.get("content-length"));
  if (Number.isFinite(declared) && declared > MAX_COVER_BYTES) {
    throw new Error("That cover is too large to embed.");
  }

  const bytes = Buffer.from(await response.arrayBuffer());
  if (bytes.length > MAX_COVER_BYTES) {
    throw new Error("That cover is too large to embed.");
  }

  const contentType = sniffImageType(bytes);
  if (!contentType) {
    throw new Error("That link did not return a JPEG or PNG.");
  }

  return { bytes, contentType };
}

function isCoverHost(hostname: string): boolean {
  const host = hostname.toLowerCase();
  return (
    COVER_HOSTS.has(host) ||
    host.endsWith(".archive.org") ||
    host.endsWith(".dzcdn.net")
  );
}
