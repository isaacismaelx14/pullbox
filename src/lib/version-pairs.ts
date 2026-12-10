/**
 * What is already known about which uploads are two versions of one recording.
 *
 * Learning a pair costs a search and a probe, several seconds of waiting. The
 * relation itself never changes — a YouTube id is permanent, and so is the
 * master a clip belongs to — so it is worth remembering across restarts rather
 * than asking again every time the user flips between the two.
 *
 * Crucially the memory is symmetric: finding that A's counterpart is B also
 * establishes that B's counterpart is A, which is exactly the flip the user
 * makes right after asking.
 */
import fs from "node:fs/promises";
import path from "node:path";
import { DOWNLOAD_ROOT } from "./jobs";
import type { Version, VersionKind } from "./youtube-versions";

export type Pairing = {
  /** What the video itself is. */
  kind: VersionKind;
  /** The other version, or null when a search found none. */
  counterpart: Version | null;
  at: number;
};

const FILE = path.join(
  /* turbopackIgnore: true */ DOWNLOAD_ROOT,
  "version-pairs.json",
);

/**
 * A found pair is permanent, so only misses expire: a label can publish an art
 * track months after the clip, and a search that failed then should not keep
 * failing for ever.
 */
const MISS_TTL_MS = 14 * 24 * 60 * 60_000;
const MAX = 500;

let memory: Map<string, Pairing> | null = null;

async function load(): Promise<Map<string, Pairing>> {
  if (memory) return memory;

  const next = new Map<string, Pairing>();
  try {
    const parsed: unknown = JSON.parse(await fs.readFile(FILE, "utf8"));
    if (parsed !== null && typeof parsed === "object") {
      for (const [id, value] of Object.entries(parsed)) {
        if (value !== null && typeof value === "object" && "kind" in value) {
          next.set(id, value as Pairing);
        }
      }
    }
  } catch {
    // Missing or corrupt means nothing is known yet, which is a valid state.
  }
  memory = next;
  return next;
}

async function save(store: Map<string, Pairing>): Promise<void> {
  // Oldest first, so trimming drops what was learned longest ago.
  const entries = [...store.entries()].sort((a, b) => a[1].at - b[1].at);
  while (entries.length > MAX) entries.shift();
  const trimmed = new Map(entries);
  memory = trimmed;

  try {
    await fs.mkdir(DOWNLOAD_ROOT, { recursive: true });
    const tmp = `${FILE}.tmp`;
    await fs.writeFile(
      tmp,
      JSON.stringify(Object.fromEntries(trimmed)),
      "utf8",
    );
    await fs.rename(tmp, FILE);
  } catch {
    // The memory is an optimisation. Failing to persist it costs a repeated
    // search later, which is not worth failing the request over.
  }
}

export async function recall(videoId: string): Promise<Pairing | null> {
  const known = (await load()).get(videoId);
  if (!known) return null;
  if (known.counterpart === null && Date.now() - known.at > MISS_TTL_MS) {
    return null;
  }
  return known;
}

/**
 * Records what was learned, in both directions when there is a pair.
 *
 * `self` describes the video that was asked about, so the reverse entry can be
 * written without probing it a second time.
 */
export async function remember(
  self: Version,
  counterpart: Version | null,
): Promise<void> {
  const store = await load();
  const at = Date.now();

  store.set(self.videoId, { kind: self.kind, counterpart, at });
  if (counterpart) {
    store.set(counterpart.videoId, {
      kind: counterpart.kind,
      counterpart: self,
      at,
    });
  }

  await save(store);
}
