/**
 * A small on-disk memo of finished track lookups.
 *
 * The same album gets tagged a track at a time, and the same song gets looked
 * up again whenever a file is revisited. Without this, every one of those is
 * another round trip to a service that rations them. It sits beside the job
 * index so it travels with the library it describes.
 */
import fs from "node:fs/promises";
import path from "node:path";
import { DOWNLOAD_ROOT } from "./jobs";
import type { Suggestion } from "./musicbrainz";

const FILE = path.join(
  /* turbopackIgnore: true */ DOWNLOAD_ROOT,
  "lookup-cache.json",
);

/** Release metadata barely moves, so a month-old answer is still a good one. */
const TTL_MS = 30 * 24 * 60 * 60 * 1_000;

/** Plenty for a large library's distinct lookups, and still tiny on disk. */
const MAX = 500;

type Entry = { at: number; suggestions: Suggestion[] };

type State = { entries: Map<string, Entry> | null; chain: Promise<void> };

/** Survives hot reloads, otherwise every edit to this file drops the memo. */
const state: State = ((
  globalThis as typeof globalThis & { __pullboxLookupCache?: State }
).__pullboxLookupCache ??= { entries: null, chain: Promise.resolve() });

/**
 * Accents, case and punctuation vary between what a tag says and what a user
 * types, and none of it changes which recording is meant.
 */
export function cacheKey(query: {
  track?: string | null;
  artist?: string | null;
}): string | null {
  const track = normalise(query.track);
  if (!track) return null;
  return `${normalise(query.artist) ?? ""}|${track}`;
}

function normalise(value: string | null | undefined): string | null {
  if (typeof value !== "string") return null;
  const flattened = value
    .normalize("NFD")
    .replace(/\p{Diacritic}/gu, "")
    .toLowerCase()
    .replace(/[^\p{Letter}\p{Number}]+/gu, " ")
    .trim();
  return flattened.length > 0 ? flattened : null;
}

function isSuggestion(value: unknown): value is Suggestion {
  if (value === null || typeof value !== "object") return false;
  const row = value as Record<string, unknown>;
  return typeof row.id === "string" && typeof row.title === "string";
}

async function load(): Promise<Map<string, Entry>> {
  if (state.entries) return state.entries;

  const entries = new Map<string, Entry>();
  try {
    const parsed: unknown = JSON.parse(await fs.readFile(FILE, "utf8"));
    if (parsed !== null && typeof parsed === "object") {
      for (const [key, raw] of Object.entries(parsed)) {
        if (raw === null || typeof raw !== "object") continue;
        const entry = raw as { at?: unknown; suggestions?: unknown };
        if (typeof entry.at !== "number") continue;
        if (!Array.isArray(entry.suggestions)) continue;
        const suggestions = entry.suggestions.filter(isSuggestion);
        if (suggestions.length > 0)
          entries.set(key, { at: entry.at, suggestions });
      }
    }
  } catch {
    // No file is the normal state of a fresh install, and a corrupt one is
    // only a lost memo: either way the lookup simply happens for real.
  }

  state.entries = entries;
  return entries;
}

export async function readCached(key: string): Promise<Suggestion[] | null> {
  const entries = await load();
  const entry = entries.get(key);
  if (!entry) return null;

  if (Date.now() - entry.at > TTL_MS) {
    entries.delete(key);
    return null;
  }

  return entry.suggestions;
}

export async function writeCached(
  key: string,
  suggestions: Suggestion[],
): Promise<void> {
  const entries = await load();

  // Re-inserting moves the key to the end of the map's own order, which is
  // what makes the eviction below drop the least recently written.
  entries.delete(key);
  entries.set(key, { at: Date.now(), suggestions });
  while (entries.size > MAX) {
    const oldest = entries.keys().next();
    if (oldest.done) break;
    entries.delete(oldest.value);
  }

  await persist(entries);
}

/**
 * Writes are serialised and the whole file is rewritten, so two lookups
 * finishing at once cannot interleave into a half-valid file.
 */
function persist(entries: Map<string, Entry>): Promise<void> {
  const next = state.chain.then(async () => {
    await fs.mkdir(DOWNLOAD_ROOT, { recursive: true });
    const tmp = `${FILE}.tmp`;
    // Same write-then-rename as the job index: a crash mid-write leaves the
    // previous file intact rather than a truncated one.
    await fs.writeFile(
      tmp,
      JSON.stringify(Object.fromEntries(entries)),
      "utf8",
    );
    await fs.rename(tmp, FILE);
  });

  // A failed write must not break the chain for everything queued behind it.
  state.chain = next.catch(() => {});
  return next;
}
