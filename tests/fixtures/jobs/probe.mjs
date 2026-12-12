/**
 * Runs one jobs scenario in a fresh process and writes the answer as JSON.
 *
 * A fresh process per scenario because the module reads its root, its tool
 * name and its cookie browser from the environment at import, parks its
 * registry on `globalThis`, and puts the tools directory in front of PATH as a
 * side effect of being imported. None of that can be undone from inside.
 */
import fs from "node:fs/promises";
import os from "node:os";
import path from "node:path";

const scenario = JSON.parse(process.argv[2]);
/**
 * The same root the module will compute. A scenario that wants retention on
 * cannot name the folder, because naming one is exactly what turns retention
 * off: it runs with no PULLBOX_OUTPUT_DIR and a working directory of its own,
 * and the built-in `.downloads` under it is the root.
 */
const root =
  process.env.PULLBOX_OUTPUT_DIR ?? path.join(process.cwd(), ".downloads");

/** `<root>` on the way in, so a stored path can be written in the cases file. */
const resolved = (value) =>
  JSON.parse(
    JSON.stringify(value).replaceAll(
      "<root>",
      JSON.stringify(root).slice(1, -1),
    ),
  );

if (scenario.stored) {
  await fs.mkdir(root, { recursive: true });
  await fs.writeFile(
    path.join(root, "index.json"),
    JSON.stringify({ version: 1, jobs: resolved(scenario.stored) }),
    "utf8",
  );
}

/** Folders and files on disk, which is the other source of truth here. */
for (const [relative, bytes] of Object.entries(scenario.files ?? {})) {
  const target = path.join(root, relative);
  await fs.mkdir(path.dirname(target), { recursive: true });
  await fs.writeFile(target, Buffer.alloc(bytes));
}
for (const relative of scenario.dirs ?? []) {
  await fs.mkdir(path.join(root, relative), { recursive: true });
}

/**
 * A folder's modification time, set deliberately. An adopted folder takes its
 * creation time from here rather than from the clock, and a scenario can only
 * say so if it knows the value.
 */
for (const [relative, when] of Object.entries(scenario.touch ?? {})) {
  const target = path.join(root, relative);
  await fs.mkdir(target, { recursive: true });
  await fs.utimes(target, new Date(when), new Date(when));
}

/**
 * A root that cannot be written to. The index is still readable, so the
 * registry loads as usual and only the writing back fails, which is the one
 * situation where a moved file and an unwritten index disagree.
 */
if (scenario.readOnlyRoot) {
  await fs.mkdir(root, { recursive: true });
  await fs.chmod(root, 0o500);
}

/** What is left in the root, so a scenario can say nothing was deleted. */
async function onDisk() {
  const names = await fs.readdir(root).catch(() => null);
  if (!names) return null;
  return names.filter((name) => name !== "index.json").sort();
}

const jobs = await import("../../../src/lib/jobs.ts");

/**
 * Values a run invents rather than is given: the job's id comes from
 * randomUUID and its creation time from the clock. Both are replaced with a
 * token so a scenario can say they are there without knowing them.
 */
const masks = [];

let answer;
try {
  switch (scenario.ask) {
    case "probe": {
      answer = {
        probe: await jobs.probe(scenario.url, scenario.source ?? null),
      };
      break;
    }

    case "environment": {
      const described = jobs.describeEnvironment();
      answer = {
        environment: {
          bin: described.bin,
          outputDir: described.outputDir,
          retention: described.retention,
          /**
           * The claim is that this is the running platform's own name, which
           * is what a scenario can state without knowing which machine it is
           * on. Nothing here transforms it.
           */
          platformIsThisOne: described.platform === os.platform(),
        },
        auth: jobs.authArgs(),
      };
      break;
    }

    case "list": {
      await jobs.ensureReady();
      answer = { jobs: jobs.listJobs(), remaining: await onDisk() };
      break;
    }

    case "download": {
      await jobs.ensureReady();
      const seen = [];
      const stop = jobs.subscribeAll((view) => {
        // The rates belong in the stream: clearing them when the transfer ends
        // is a decision, and a change record without them cannot show it.
        seen.push({
          status: view.status,
          percent: view.percent,
          speed: view.speed,
          eta: view.eta,
        });
      });
      const settled = new Promise((resolve) => {
        const watch = jobs.subscribeAll((view) => {
          if (view.id !== created.id) return;
          if (view.status === "done" || view.status === "error") {
            watch();
            resolve(view);
          }
        });
      });
      const created = jobs.createJob(scenario.job);
      const view = await settled;
      stop();
      // The time is a number in the JSON, so its token carries its own quotes:
      // a bare <when> there would not parse.
      masks.push([created.id, "<id>"], [String(view.createdAt), '"<when>"']);
      answer = {
        job: view,
        /** Every change, which is the stream a client watches. */
        changes: seen.filter((change, index) => {
          if (index === 0) return true;
          const before = seen[index - 1];
          return (
            change.status !== before.status ||
            change.percent !== before.percent ||
            change.speed !== before.speed ||
            change.eta !== before.eta
          );
        }),
        produced: await fs
          .readdir(path.join(root, created.id))
          .then((names) => names.sort())
          .catch(() => null),
      };
      break;
    }

    case "relocate": {
      await jobs.ensureReady();
      const moved = await jobs.relocateJobFile(
        scenario.job,
        resolved(scenario.to),
      );
      answer = { moved, jobs: jobs.listJobs() };
      break;
    }

    default:
      throw new Error(`the probe does not know how to ask "${scenario.ask}"`);
  }
} catch (error) {
  answer = { failed: error instanceof Error ? error.message : String(error) };
}

/**
 * The argv the stub was handed. A scenario that is not about the command line
 * says so with `"argv": false`, because twelve scenarios already pin it in
 * full and repeating it in forty would bury what each one is really asking.
 */
const argvFile = scenario.argv === false ? null : process.env.STUB_ARGV_FILE;
if (argvFile) {
  const raw = await fs.readFile(argvFile, "utf8").catch(() => "");
  const blocks = raw
    .split("---\n")
    .map((block) => block.split("\n").filter(Boolean))
    .filter((block) => block.length > 0);
  if (blocks.length > 0) answer.argv = blocks;
}

/** The root is a fresh directory per scenario, so it cannot be in an expectation. */
let out = JSON.stringify(answer).replaceAll(
  JSON.stringify(root).slice(1, -1),
  "<root>",
);
for (const [value, token] of masks) out = out.replaceAll(value, token);
process.stdout.write(out);
process.exit(0);
