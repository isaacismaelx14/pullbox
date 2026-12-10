/**
 * What this install is for.
 *
 * Pullbox does the same things whatever the answer; the focus only decides
 * which tools sit in the window's nav and which wait in Tools, and what the
 * download form reaches for first. Nothing is taken away.
 */
import fs from "node:fs/promises";
import path from "node:path";
import { DOWNLOAD_ROOT } from "./jobs";

export type Focus = "music" | "video" | "everything";

export type Preferences = {
  /** Null until the first run has been answered. */
  focus: Focus | null;
};

const FILE = path.join(
  /* turbopackIgnore: true */ DOWNLOAD_ROOT,
  "preferences.json",
);

const EMPTY: Preferences = { focus: null };

export function isFocus(value: unknown): value is Focus {
  return value === "music" || value === "video" || value === "everything";
}

export async function readPreferences(): Promise<Preferences> {
  let raw: string;
  try {
    raw = await fs.readFile(FILE, "utf8");
  } catch {
    // No file yet is the normal state of a fresh install, not a failure.
    return EMPTY;
  }

  try {
    const parsed: unknown = JSON.parse(raw);
    if (parsed === null || typeof parsed !== "object") return EMPTY;
    const focus = (parsed as { focus?: unknown }).focus;
    return { focus: isFocus(focus) ? focus : null };
  } catch {
    // A corrupt file asks the question again, which is recoverable. Throwing
    // here would instead leave the window with no nav at all.
    return EMPTY;
  }
}

export async function writePreferences(next: Preferences): Promise<void> {
  await fs.mkdir(DOWNLOAD_ROOT, { recursive: true });
  const tmp = `${FILE}.tmp`;
  // Same write-then-rename as the job index: a crash mid-write leaves the old
  // file intact rather than a half-written one that parses to nothing.
  await fs.writeFile(tmp, JSON.stringify(next, null, 2), "utf8");
  await fs.rename(tmp, FILE);
}
