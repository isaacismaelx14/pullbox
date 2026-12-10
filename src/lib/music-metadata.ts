/**
 * One lookup, three places it can come from: the memo on disk, then Deezer,
 * then MusicBrainz.
 *
 * The order is about cost. The memo is free. Deezer is fast, keyless and
 * ungated, and on this library's own tracks it answered correctly on the
 * first result. MusicBrainz is the one that rations requests, so it is asked
 * last, and only when the two ahead of it came back empty, which is also
 * where its deeper catalogue earns the wait.
 */
import { searchRecordings as searchDeezer } from "./deezer";
import { cacheKey, readCached, writeCached } from "./lookup-cache";
import {
  lookupRecordings as searchMusicBrainz,
  type Suggestion,
} from "./musicbrainz";

export type { Suggestion };

export async function lookupRecordings(query: {
  track?: string | null;
  artist?: string | null;
  album?: string | null;
}): Promise<Suggestion[]> {
  const key = cacheKey(query);
  if (key) {
    const cached = await readCached(key);
    if (cached) return cached;
  }

  let suggestions: Suggestion[] = [];
  try {
    suggestions = await searchDeezer(query);
  } catch {
    // Deezer being slow or down is no reason to answer nothing: what follows
    // is the service that was here first and still knows more.
  }

  if (suggestions.length === 0) {
    // Any error here is the caller's to show, because at this point nothing
    // else is left to try.
    suggestions = await searchMusicBrainz(query);
  }

  if (key && suggestions.length > 0) {
    // Not awaited: the answer is ready, and a failed memo only costs the
    // next lookup its shortcut.
    void writeCached(key, suggestions).catch(() => {});
  }

  return suggestions;
}
