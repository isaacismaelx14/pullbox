/**
 * Runs one music scenario in a fresh process and writes the answer as JSON.
 *
 * A fresh process per scenario because the module reads its two tool names and
 * its output folder from the environment as it is imported, and parks its
 * facts cache on `globalThis`. Neither can be undone from inside.
 */
import fs from "node:fs/promises";
import path from "node:path";

const scenario = JSON.parse(process.argv[2]);
const root = process.env.PULLBOX_OUTPUT_DIR;

/**
 * A folder beside the root whose name starts with the root's. Nothing in it is
 * inside the output folder, which is the case the containment check exists for
 * and the one a plain prefix test would wave through.
 */
const outside = `${root}-outside`;

/** `<root>` on the way in, so a stored path can be written in the cases file. */
const spell = (text) => JSON.stringify(text).slice(1, -1);
const resolved = (value) =>
  JSON.parse(
    JSON.stringify(value)
      .replaceAll("<outside>", spell(outside))
      .replaceAll("<root>", spell(root)),
  );

if (scenario.stored) {
  await fs.mkdir(root, { recursive: true });
  await fs.writeFile(
    path.join(root, "index.json"),
    JSON.stringify({ version: 1, jobs: resolved(scenario.stored) }),
    "utf8",
  );
}

for (const [relative, bytes] of Object.entries(scenario.files ?? {})) {
  const target = path.join(root, relative);
  await fs.mkdir(path.dirname(target), { recursive: true });
  await fs.writeFile(target, Buffer.alloc(bytes));
}
for (const [relative, bytes] of Object.entries(scenario.outside ?? {})) {
  const target = path.join(outside, relative);
  await fs.mkdir(path.dirname(target), { recursive: true });
  await fs.writeFile(target, Buffer.alloc(bytes));
}

const music = await import("../../../src/lib/music.ts");
const jobs = await import("../../../src/lib/jobs.ts");

/** Bytes as hex, so a cover can be compared without carrying binary in JSON. */
const asHex = (buffer) => Buffer.from(buffer).toString("hex");

/** The temporaries this module writes are named after a uuid; mask them. */
const UUID = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g;

let answer;
try {
  switch (scenario.ask) {
    case "capability": {
      answer = {
        container: music.tagCapability(scenario.fileName ?? null),
        track: music.trackCapability(
          scenario.fileName ?? null,
          scenario.hasCover ?? false,
        ),
        extension: music.audioExtension(scenario.fileName ?? null),
        isAudio: music.isAudioFile(scenario.fileName ?? null),
      };
      break;
    }

    case "patch": {
      answer = { patch: music.parseTagPatch(scenario.body) };
      break;
    }

    case "facts": {
      answer = {
        facts: await music.readAudioFacts(
          path.join(root, scenario.file ?? "a/track.mp3"),
        ),
      };
      break;
    }

    case "cover": {
      const found = await music.readCover(
        path.join(root, scenario.file ?? "a/track.mp3"),
      );
      answer = {
        cover: found
          ? { bytes: asHex(found.bytes), contentType: found.contentType }
          : null,
      };
      break;
    }

    case "sniff": {
      answer = {
        sniffed: music.sniffImageType(Buffer.from(scenario.hex, "hex")),
      };
      break;
    }

    case "write": {
      const file = scenario.file ?? "a/track.mp3";
      const target = path.join(root, file);
      const cover = scenario.cover ?? { kind: "keep" };
      await music.writeAudioTags({
        filePath: target,
        fileName: scenario.fileName ?? path.basename(file),
        tags: scenario.tags,
        cover:
          cover.kind === "replace"
            ? { kind: "replace", bytes: Buffer.from(cover.hex, "hex") }
            : cover,
      });
      answer = { wrote: true };
      break;
    }

    case "tracks": {
      await jobs.ensureReady();
      answer = { tracks: await music.listTracks() };
      break;
    }

    case "describe": {
      await jobs.ensureReady();
      answer = { track: await music.describeTrack(scenario.job) };
      break;
    }

    /**
     * Reads the same file twice. The stub answers differently the second time,
     * so what comes back says whether the second read happened at all.
     */
    case "cached": {
      await jobs.ensureReady();
      const target = path.join(root, scenario.file ?? "a/track.mp3");
      const first = await music.describeTrack(scenario.job).catch(() => null);
      if (scenario.forget) music.forgetCachedFacts(target);
      if (scenario.rewrite) {
        await fs.writeFile(target, Buffer.alloc(scenario.rewrite));
      }
      const second = await music.describeTrack(scenario.job).catch(() => null);
      answer = {
        first: first?.tags ?? null,
        second: second?.tags ?? null,
      };
      break;
    }

    default:
      throw new Error(`the probe does not know how to ask "${scenario.ask}"`);
  }
} catch (error) {
  answer = { failed: error instanceof Error ? error.message : String(error) };
}

/**
 * The one message neither language writes itself. A stat that finds nothing
 * reports in the words of the runtime, not of this module, so the scenario
 * that pins "a missing output is not a save" says that the wording is not its
 * claim and both harnesses stand a token in its place.
 */
if (scenario.failedIsFromTheFilesystem && answer.failed) {
  answer.failed = "<from the filesystem>";
}

const argvFile = scenario.argv === false ? null : process.env.STUB_ARGV_FILE;
if (argvFile) {
  const raw = await fs.readFile(argvFile, "utf8").catch(() => "");
  const blocks = raw
    .split("---\n")
    .map((block) => block.split("\n").filter(Boolean))
    .filter((block) => block.length > 0);
  if (blocks.length > 0) answer.argv = blocks;
}

/** What is left beside the file, so a scenario can say nothing was stranded. */
if (scenario.ask === "write" || scenario.ask === "remaining") {
  const dir = path.dirname(path.join(root, scenario.file ?? "a/track.mp3"));
  const names = await fs.readdir(dir).catch(() => null);
  answer.remaining = names ? names.sort() : null;
  const size = await fs
    .stat(path.join(root, scenario.file ?? "a/track.mp3"))
    .then((found) => found.size)
    .catch(() => null);
  answer.fileSize = size;
}

process.stdout.write(
  JSON.stringify(answer)
    .replaceAll(spell(outside), "<outside>")
    .replaceAll(spell(root), "<root>")
    .replace(UUID, "<stamp>"),
);
process.exit(0);
