/**
 * A short-lived memory of what yt-dlp said about a link.
 *
 * Reading a YouTube link costs a network round trip of roughly three seconds,
 * and the page asks about the same link more than once: the options panel
 * probes it, then the version lookup wants the same facts. Without this the
 * second question pays full price for an answer given moments earlier.
 */
import { probe } from "./jobs";
import type { Source } from "./validate";

type Entry = { at: number; value: Awaited<ReturnType<typeof probe>> };

const TTL_MS = 5 * 60_000;
const MAX = 40;

const cache = new Map<string, Entry>();

function sweep(): void {
  const cutoff = Date.now() - TTL_MS;
  for (const [key, entry] of cache) if (entry.at < cutoff) cache.delete(key);
  // Map iterates in insertion order, so the front is the oldest.
  while (cache.size > MAX) {
    const oldest = cache.keys().next();
    if (oldest.done) break;
    cache.delete(oldest.value);
  }
}

export async function cachedProbe(
  url: string,
  source: Source | null,
): Promise<Awaited<ReturnType<typeof probe>>> {
  const key = `${source ?? "-"} ${url}`;
  const hit = cache.get(key);
  if (hit && Date.now() - hit.at < TTL_MS) return hit.value;

  const value = await probe(url, source);
  cache.set(key, { at: Date.now(), value });
  sweep();
  return value;
}
