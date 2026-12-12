/**
 * Runs one compress scenario in a fresh process and writes the answer as JSON.
 *
 * A fresh process per scenario because the module keeps its jobs in a registry
 * parked on `globalThis`, reads its root from the environment at import, and
 * puts the tools directory in front of PATH as a side effect of being imported.
 * None of that can be undone from inside, so none of it is shared.
 */
import fs from "node:fs/promises";
import path from "node:path";

const scenario = JSON.parse(process.argv[2]);
const root = process.env.PULLBOX_COMPRESS_DIR;

/**
 * `<root>` in a scenario stands for the temporary directory this run was given,
 * both on the way in and on the way out, so a stored path can be written down
 * in the cases file without naming a directory that only exists for one run.
 */
const resolved = (value) =>
  JSON.parse(
    JSON.stringify(value).replaceAll(
      "<root>",
      JSON.stringify(root).slice(1, -1),
    ),
  );

/** Seeds the index the module reads at startup, before it is imported. */
if (scenario.stored) {
  await fs.mkdir(root, { recursive: true });
  await fs.writeFile(
    path.join(root, "index.json"),
    JSON.stringify({ version: 1, jobs: resolved(scenario.stored) }),
    "utf8",
  );
}

/** Lays down the files a seeded job claims to hold. */
for (const [relative, bytes] of Object.entries(scenario.files ?? {})) {
  const target = path.join(root, relative);
  await fs.mkdir(path.dirname(target), { recursive: true });
  await fs.writeFile(target, Buffer.alloc(bytes));
}

const compress = await import("../../../src/lib/compress.ts");

const BASE = 1_700_000_000_000;
let answer;

try {
  switch (scenario.ask) {
    case "args": {
      answer = {
        args: compress.encodeArgs({
          inputPath: scenario.inputPath ?? "/in/clip.mp4",
          outputPath: scenario.outputPath ?? "/out/clip (compressed).mp4",
          analysis: scenario.analysis,
          settings: scenario.settings,
          encoder: scenario.encoder,
        }),
      };
      break;
    }

    case "settings": {
      answer = {
        settings: compress.parseSettings(scenario.raw, scenario.analysis),
      };
      break;
    }

    case "analyze": {
      const file = path.join(root, "input.mp4");
      await fs.mkdir(root, { recursive: true });
      await fs.writeFile(file, Buffer.alloc(scenario.sizeBytes ?? 0));
      answer = {
        analysis: await compress.analyze(file, scenario.sizeBytes ?? 0),
      };
      break;
    }

    case "encode": {
      await compress.ensureCompressReady();
      const job = compress.getCompressJob(scenario.job);
      if (!job) throw new Error(`no job ${scenario.job} was seeded`);

      /**
       * Every view the job emits, which is the stream a client watches. The
       * percents in it are the point: whole ones only, so a two-hour encode
       * does not push thousands of indistinguishable events down the wire.
       */
      const seen = [];
      const settled = new Promise((resolve) => {
        const stop = compress.subscribeCompress(job.id, (view) => {
          seen.push(view.percent);
          if (view.status === "done" || view.status === "error") {
            stop();
            resolve(view);
          }
        });
      });

      compress.startCompress(job, scenario.settings);
      const view = await settled;
      answer = {
        job: view,
        percents: seen,
        // Whether the output ffmpeg was told to write is still there, which is
        // the difference between a failure that cleaned up and one that left a
        // half-written file behind.
        leftBehind: await fs
          .readdir(path.join(root, job.id))
          .then((names) => names.sort())
          .catch(() => null),
      };
      break;
    }

    case "list": {
      await compress.ensureCompressReady();
      answer = { jobs: compress.listCompressJobs() };
      break;
    }

    default:
      throw new Error(`the probe does not know how to ask "${scenario.ask}"`);
  }
} catch (error) {
  answer = { failed: error instanceof Error ? error.message : String(error) };
}

/** What the stub was handed, one argv per block, so a scenario can pin it. */
const argvFile = process.env.STUB_ARGV_FILE;
if (argvFile) {
  const raw = await fs.readFile(argvFile, "utf8").catch(() => "");
  const blocks = raw
    .split("---\n")
    .map((block) => block.split("\n").filter(Boolean))
    .filter((block) => block.length > 0);
  if (blocks.length > 0) answer.argv = blocks;
}

/**
 * The root is a fresh temporary directory per scenario, so its name cannot be
 * in a stored expectation. Everything that quotes it is rewritten to one
 * stable token, which keeps the paths in the answer comparable without
 * dropping them: where the file lands is part of the behaviour.
 */
const masked = JSON.stringify(answer).replaceAll(
  JSON.stringify(root).slice(1, -1),
  "<root>",
);

void BASE;
process.stdout.write(masked);
process.exit(0);
