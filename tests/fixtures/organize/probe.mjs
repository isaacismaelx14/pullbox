/**
 * Walks one organize scenario and prints what it answered.
 *
 * Spawned once per scenario, because three separate things freeze when
 * src/lib/jobs.ts loads: the output root, the ffprobe binary, and the job
 * registry itself, which is a module-level map read from disk once per
 * process.
 *
 * Two things are faked. ffprobe is a shell stub the harness wrote, carrying
 * this scenario's answers inline — one per file name — so a file can be made
 * to read as audio, as a still, or as nothing readable at all without any of
 * those files having to be real media. And the job registry is seeded by
 * writing the index this app already keeps, which is the same way it comes
 * back after a restart.
 *
 * What a scenario asks for is reported with the output root and the folder
 * outside it put back as {{root}} and {{outside}}: the real ones are
 * temporary directories, and nothing about them is the same twice.
 */
import fs from "node:fs/promises";
import path from "node:path";

const scenario = JSON.parse(process.argv[2]);
const root = process.env.PULLBOX_OUTPUT_DIR;
const outside = process.env.PULLBOX_OUTSIDE_DIR;
const sibling = process.env.PULLBOX_SIBLING_DIR;

/** The paths in a scenario are written relative to one of the two roots. */
function absolute(spelled) {
  return spelled
    .replace("{{sibling}}", sibling)
    .replace("{{root}}", root)
    .replace("{{outside}}", outside)
    .split("/")
    .join(path.sep);
}

function tidy(value) {
  if (Array.isArray(value)) return value.map(tidy);
  if (value && typeof value === "object") {
    return Object.fromEntries(
      Object.entries(value).map(([key, inner]) => [key, tidy(inner)]),
    );
  }
  if (typeof value !== "string") return value;
  const slashed = (p) => p.split(path.sep).join("/");
  return (
    value
      .split(path.sep)
      .join("/")
      // The sibling first: its name begins with the root's, so the root would
      // otherwise eat the front of it.
      .replace(slashed(sibling), "{{sibling}}")
      .replace(slashed(root), "{{root}}")
      .replace(slashed(outside), "{{outside}}")
  );
}

async function layout() {
  const found = [];
  async function walk(dir, prefix) {
    for (const entry of await fs.readdir(dir, { withFileTypes: true })) {
      const next = prefix ? `${prefix}/${entry.name}` : entry.name;
      if (entry.isDirectory()) await walk(path.join(dir, entry.name), next);
      // The registry's own files are left out: only one of the two languages
      // keeps a registry on disk at all. That covers index.json.tmp, which a
      // failed publish leaves behind — a wart of jobs.ts, not of organize.
      else if (!next.startsWith("index.json")) found.push(next);
    }
  }
  await walk(root, "");
  return found.sort();
}

/* The files first: a finished job whose file is missing is dropped by the
 * registry as it loads, so the layout has to exist before the index is read. */
for (const [spelled, file] of Object.entries(scenario.files ?? {})) {
  const target = absolute(spelled);
  await fs.mkdir(path.dirname(target), { recursive: true });
  await fs.writeFile(target, "x".repeat(file.bytes ?? 1));
}

const seeded = (scenario.jobs ?? []).map((job) => ({
  ...job,
  filePath: job.filePath === undefined ? null : absolute(job.filePath),
  fileName: job.filePath ? path.basename(absolute(job.filePath)) : null,
}));
await fs.mkdir(root, { recursive: true });
await fs.writeFile(
  path.join(root, "index.json"),
  JSON.stringify({ version: 1, jobs: seeded }, null, 2),
);

const jobs = await import("../../../src/lib/jobs.ts");
const organize = await import("../../../src/lib/organize.ts");
await jobs.ensureReady();

/* Deleting after the registry has loaded is the only way to reach the "not on
 * disk any more" answers: a job whose file is already gone never makes it into
 * the registry at all. */
for (const spelled of scenario.deleteAfterLoad ?? []) {
  await fs.rm(absolute(spelled), { force: true });
}

/* An index that cannot be written is what the put-back path is for. A
 * directory where the file belongs is refused by the rename that publishes it,
 * and the registry reports the failure rather than hiding it. */
if (scenario.breakTheIndex) {
  const index = path.join(root, "index.json");
  await fs.rm(index, { force: true });
  await fs.mkdir(index);
}

const stored = async () =>
  Object.fromEntries(
    (scenario.jobs ?? []).map((job) => [
      job.id,
      tidy(jobs.getJob(job.id)?.filePath ?? null),
    ]),
  );

let answer;
if (scenario.ask === "classify") {
  answer = { classification: await organize.classify(absolute(scenario.file)) };
} else if (scenario.ask === "plan") {
  answer = {
    plan: tidy(await organize.planOrganize(scenario.overrides ?? {})),
  };
} else if (scenario.ask === "apply") {
  const results = await organize.applyOrganize(scenario.apply);
  answer = {
    results: tidy(results),
    stored: await stored(),
    layout: await layout(),
  };
} else {
  throw new Error(`the probe does not know how to ask "${scenario.ask}"`);
}

process.stdout.write(JSON.stringify(answer));
