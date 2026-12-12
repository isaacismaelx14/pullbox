/**
 * Drives tests/fixtures/music/cases.json against src/lib/music.ts.
 *
 * Each scenario gets its own output root and its own process. The two stubs
 * standing in for ffprobe and ffmpeg are shell scripts, so a scenario needing
 * one is skipped where a shell cannot run it.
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

function run(args, env) {
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, args, {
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
  const needsShell = Boolean(scenario.stub);
  test(
    `${scenario.id}: ${scenario.name}`,
    {
      skip:
        needsShell && !spawns ? `no shell stubs on ${process.platform}` : false,
    },
    async () => {
      const root = await fs.mkdtemp(path.join(os.tmpdir(), "pullbox-music-"));
      const env = {
        PATH: process.env.PATH ?? "",
        HOME: process.env.HOME ?? "",
        NODE_OPTIONS: "",
        TMPDIR: root,
        PULLBOX_OUTPUT_DIR: root,
        ...(scenario.env ?? {}),
      };

      if (scenario.stub) {
        for (const bin of ["ffprobe", "ffmpeg"]) {
          // A path inside a folder that was never made, for the scenario about
          // a tool that is not installed. The basename is still the tool's.
          if (scenario.absentTools) {
            env[`PULLBOX_${bin.toUpperCase()}`] = path.join(
              root,
              "absent",
              bin,
            );
            continue;
          }
          const target = path.join(root, bin);
          await fs.copyFile(path.join(here, `stub-${bin}.sh`), target);
          await fs.chmod(target, 0o755);
          env[`PULLBOX_${bin.toUpperCase()}`] = target;
        }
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
      );

      assert.deepEqual(JSON.parse(stdout), scenario.expect);
      await fs.rm(root, { recursive: true, force: true });
      // The sibling folder a containment scenario needs lives beside the root.
      await fs.rm(`${root}-outside`, { recursive: true, force: true });
    },
  );
}
