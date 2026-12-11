/**
 * Answers one question about the on-disk stores, as JSON on stdout.
 *
 * Spawned once per scenario rather than called in a loop, because
 * DOWNLOAD_ROOT and each module's own FILE constant freeze when the module
 * loads, and lookup-cache and version-pairs both keep their map in a module
 * variable that would carry between scenarios.
 */
import fs from "node:fs/promises";
import path from "node:path";

const [, , ask, payload] = process.argv;
const args = payload ? JSON.parse(payload) : {};

/** Which file the question's module writes, so its state can be reported. */
const FILES = {
  readPreferences: "preferences.json",
  writePreferences: "preferences.json",
  readCached: "lookup-cache.json",
  writeCached: "lookup-cache.json",
  cacheKey: "lookup-cache.json",
  recall: "version-pairs.json",
  remember: "version-pairs.json",
};

async function answer() {
  switch (ask) {
    case "readPreferences": {
      const { readPreferences } = await import("../../../src/lib/preferences");
      return await readPreferences();
    }
    case "writePreferences": {
      const { writePreferences } = await import("../../../src/lib/preferences");
      await writePreferences({ focus: args.focus ?? null });
      return null;
    }
    case "readCached": {
      const { readCached } = await import("../../../src/lib/lookup-cache");
      return await readCached(args.key);
    }
    case "writeCached": {
      const { writeCached } = await import("../../../src/lib/lookup-cache");
      await writeCached(args.key, args.suggestions ?? []);
      return null;
    }
    case "recall": {
      const { recall } = await import("../../../src/lib/version-pairs");
      return await recall(args.videoId);
    }
    case "remember": {
      const { remember } = await import("../../../src/lib/version-pairs");
      await remember(args.self, args.counterpart ?? null);
      return null;
    }
    default:
      throw new Error(`probe does not answer ${ask}`);
  }
}

const result = { answer: await answer() };

const root = process.env.PULLBOX_OUTPUT_DIR;
const file = path.join(root, FILES[ask]);
try {
  const parsed = JSON.parse(await fs.readFile(file, "utf8"));
  result.file = parsed;
  // Returned as a list because the eviction order of lookup-cache is the
  // file's own key order, and comparing objects would not see it.
  if (parsed !== null && typeof parsed === "object" && !Array.isArray(parsed))
    result.keys = Object.keys(parsed);
  result.text = await fs.readFile(file, "utf8");
} catch {
  result.file = null;
}

// A write-then-rename that failed halfway would leave this behind.
try {
  result.stray = (await fs.readdir(root)).filter((name) =>
    name.endsWith(".tmp"),
  );
} catch {
  result.stray = [];
}

process.stdout.write(JSON.stringify(result));
