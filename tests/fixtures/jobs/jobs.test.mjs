/**
 * Drives tests/fixtures/jobs/cases.json against src/lib/jobs.ts.
 *
 * Each scenario gets its own output root and its own process. The stub that
 * stands in for yt-dlp is a shell script, so a scenario needing one is skipped
 * where a shell cannot run it.
 */
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import fs from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const cases = JSON.parse(
  await fs.readFile(path.join(here, "cases.json"), "utf8"),
);

const PROBE_LIMIT_MS = 60_000;
const spawns = process.platform !== "win32";

function run(args, env, cwd) {
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, args, {
      cwd,
      env,
      stdio: ["ignore", "pipe", "pipe"],
    });
    let stdout = "";
    let stderr = "";
    const timer = setTimeout(() => {
      child.kill("SIGKILL");
      reject(new Error(`the probe ran past ${PROBE_LIMIT_MS}ms`));
    }, PROBE_LIMIT_MS);
    child.stdout.on("data", (chunk) => (stdout += chunk));
    child.stderr.on("data", (chunk) => (stderr += chunk));
    child.on("error", reject);
    child.on("close", (code) => {
      clearTimeout(timer);
      if (code !== 0) reject(new Error(stderr || `the probe exited ${code}`));
      else resolve(stdout);
    });
  });
}

for (const scenario of cases.scenarios) {
  // A shell stub needs a shell; a read-only folder is a Unix permission, and
  // Windows honours neither.
  const needsPosix = Boolean(scenario.stub) || Boolean(scenario.readOnlyRoot);
  test(
    `${scenario.id}: ${scenario.name}`,
    {
      skip:
        needsPosix && !spawns
          ? `needs a POSIX shell and permissions, not ${process.platform}`
          : false,
    },
    async () => {
      const root = await fs.mkdtemp(path.join(os.tmpdir(), "pullbox-jobs-"));
      const env = {
        PATH: process.env.PATH ?? "",
        HOME: process.env.HOME ?? "",
        NODE_OPTIONS: "",
        TMPDIR: root,
        ...(scenario.env ?? {}),
      };

      /**
       * Naming an output folder is what turns retention off, so a scenario
       * about retention cannot have one named for it. That one runs in a
       * working directory of its own instead, and the module builds the
       * built-in `.downloads` under it.
       */
      const cwd = scenario.ownFolder ? root : process.cwd();
      if (!scenario.ownFolder) env.PULLBOX_OUTPUT_DIR = root;

      if (scenario.stub) {
        const target = path.join(root, "yt-dlp");
        await fs.copyFile(path.join(here, "stub-yt-dlp.sh"), target);
        await fs.chmod(target, 0o755);
        env.PULLBOX_YTDLP = target;
        env.STUB_ARGV_FILE = path.join(root, "argv.txt");
        for (const [key, value] of Object.entries(scenario.stub)) {
          env[`STUB_${key.toUpperCase()}`] = String(value);
        }
      }

      const stdout = await run(
        [
          "--disable-warning=MODULE_TYPELESS_PACKAGE_JSON",
          "--import",
          path.join(here, "../../golden/resolve-ts.mjs"),
          path.join(here, "probe.mjs"),
          JSON.stringify(scenario),
        ],
        env,
        cwd,
      );

      assert.deepEqual(JSON.parse(stdout), scenario.expect);
      // A root the scenario locked has to be writable again to be removed.
      if (scenario.readOnlyRoot) await fs.chmod(root, 0o700);
      await fs.rm(root, { recursive: true, force: true });
    },
  );
}
