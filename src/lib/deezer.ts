/**
 * Deezer's public search, tried ahead of MusicBrainz for ordinary lookups.
 *
 * It needs no key, answers in a few hundred milliseconds and has no
 * one-request-per-second budget to spend, so it carries the common case and
 * leaves MusicBrainz for what only MusicBrainz knows. Measured against this
 * library's own tracks it matched on the first result where an iTunes search
 * did not match at all.
 *
 * Nothing user-specific is sent: the query is the artist and title already
 * read from the file's own tags.
 */
import type { Suggestion } from "./musicbrainz";

const DEEZER = "https://api.deezer.com";

const REQUEST_TIMEOUT_MS = 10_000;

/** Deezer ranks its own results, so a handful is already the useful set. */
const LIMIT = 8;

/**
 * The release year lives on the album, one call away, and the search itself
 * omits it. Only the first few hits are worth that extra call; the rest are
 * rarely the one picked.
 */
const DATED = 4;

type RawAlbum = {
  id?: unknown;
  title?: unknown;
  cover_xl?: unknown;
  cover_big?: unknown;
};

type RawTrack = {
  id?: unknown;
  title?: unknown;
  artist?: { name?: unknown } | null;
  album?: RawAlbum | null;
};

function text(value: unknown): string | null {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : null;
}

function id(value: unknown): string | null {
  if (typeof value === "number" && Number.isFinite(value)) return String(value);
  return text(value);
}

async function get(url: string): Promise<unknown> {
  const response = await fetch(url, {
    headers: { Accept: "application/json" },
    signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
    cache: "no-store",
  });
  if (!response.ok) {
    throw new Error("Deezer did not answer that lookup.");
  }
  return (await response.json()) as unknown;
}

/**
 * Asks the album endpoint for the years of the first few hits. One album can
 * back several tracks, so the ids are deduplicated first, and a failure is
 * answered with no year rather than losing the whole lookup over a field the
 * caller can live without.
 */
async function years(albumIds: string[]): Promise<Map<string, string>> {
  const wanted = [...new Set(albumIds)].slice(0, DATED);
  const found = new Map<string, string>();

  await Promise.all(
    wanted.map(async (albumId) => {
      try {
        const body = await get(
          `${DEEZER}/album/${encodeURIComponent(albumId)}`,
        );
        const date = text((body as { release_date?: unknown })?.release_date);
        const year = date ? /(\d{4})/.exec(date)?.[1] : undefined;
        if (year) found.set(albumId, year);
      } catch {
        // A missing year is a cosmetic loss; the suggestion is still usable.
      }
    }),
  );

  return found;
}

/**
 * Deezer takes one free-text query rather than fields. Artist and title are
 * the pair that was measured to match; the album is deliberately left out,
 * because as loose text it drags the ranking towards compilations and
 * lullaby covers.
 */
export async function searchRecordings(query: {
  track?: string | null;
  artist?: string | null;
}): Promise<Suggestion[]> {
  const track = text(query.track);
  if (!track) return [];

  const artist = text(query.artist);
  const terms = artist ? `${artist} ${track}` : track;

  const body = await get(
    `${DEEZER}/search?q=${encodeURIComponent(terms)}&limit=${LIMIT}`,
  );
  const rows = (body as { data?: unknown })?.data;
  if (!Array.isArray(rows)) return [];

  const tracks = rows as RawTrack[];
  const dated = await years(
    tracks
      .slice(0, DATED)
      .map((row) => id(row.album?.id))
      .filter((value): value is string => value !== null),
  );

  const suggestions: Suggestion[] = [];
  tracks.forEach((row, index) => {
    const trackId = id(row.id);
    const title = text(row.title);
    if (!trackId || !title) return;

    const albumId = id(row.album?.id);

    suggestions.push({
      // Namespaced so a Deezer id can never collide with a MusicBrainz one
      // in the list's React keys.
      id: `deezer:${trackId}`,
      title,
      artist: text(row.artist?.name),
      album: text(row.album?.title),
      year: albumId ? (dated.get(albumId) ?? null) : null,
      coverUrl: text(row.album?.cover_xl) ?? text(row.album?.cover_big),
      // Deezer ranks its own results and publishes no comparable score, so
      // the rank is kept as one to preserve that order downstream.
      score: Math.max(0, LIMIT - index),
    });
  });

  return suggestions;
}
