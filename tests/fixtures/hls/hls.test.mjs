/**
 * Runs tests/fixtures/hls/cases.json against the live TypeScript, so the same
 * file can then be run against the Rust port.
 *
 * Each scenario gets its own temporary folder, its own ffmpeg stub, and its own
 * process: this module keeps a session registry for the life of the process,
 * and sharing one would let a scenario inherit another's encoders.
 */
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import fs from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { ffmpegStub } from "./ffmpeg-stub.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const cases = JSON.parse(
  await fs.readFile(path.join(here, "cases.json"), "utf8"),
);

/** The stub is a shell script, so these scenarios do not run on Windows. */
const spawns = process.platform !== "win32";

/**
 * The probe is given a wall-clock limit of its own. Every wait in this module
 * is reached by moving a patched clock rather than by elapsing, so a scenario
 * that takes this long is a scenario that will never finish — and a test that
 * hangs says far less than one that fails.
 */
const PROBE_LIMIT_MS = 30_000;

function run(command, args, env) {
  return new Promise((resolve, reject) => {
    const child = spawn(command, args, {
      env,
      stdio: ["ignore", "pipe", "pipe"],
    });
    let stdout = "";
    let stderr = "";
    const limit = setTimeout(() => {
      child.kill("SIGKILL");
      stderr += `the probe was still running after ${PROBE_LIMIT_MS}ms`;
    }, PROBE_LIMIT_MS);
    child.stdout.on("data", (chunk) => (stdout += chunk));
    child.stderr.on("data", (chunk) => (stderr += chunk));
    child.on("error", (error) => {
      clearTimeout(limit);
      reject(error);
    });
    child.on("close", (code) => {
      clearTimeout(limit);
      resolve({ code, stdout, stderr });
    });
  });
}

for (const scenario of cases.scenarios) {
  test(
    `${scenario.id}: ${scenario.name}`,
    { skip: spawns ? false : `no shell stubs on ${process.platform}` },
    async () => {
      const root = await fs.mkdtemp(path.join(os.tmpdir(), "pullbox-hls-"));
      const runs = path.join(root, "runs");
      await fs.mkdir(runs);

      const stub = path.join(root, "ffmpeg");
      await fs.writeFile(stub, ffmpegStub(scenario.ffmpeg));
      await fs.chmod(stub, 0o755);

      // The session directories go under the temporary root, not the machine's
      // own, so a scenario cannot see another's and nothing outlives the run.
      const probe = await run(
        process.execPath,
        [
          "--disable-warning=MODULE_TYPELESS_PACKAGE_JSON",
          "--import",
          path.join(here, "../../golden/resolve-ts.mjs"),
          path.join(here, "probe.mjs"),
          JSON.stringify(scenario),
        ],
        {
          PATH: process.env.PATH ?? "",
          HOME: process.env.HOME ?? "",
          NODE_OPTIONS: "",
          TMPDIR: root,
          PULLBOX_HLS_DIR: root,
          PULLBOX_FFMPEG: stub,
          STUB_RUNS: runs,
        },
      );
      assert.equal(probe.code, 0, `the probe failed: ${probe.stderr}`);
      assert.deepStrictEqual(JSON.parse(probe.stdout), scenario.expect);

      await fs.rm(root, { recursive: true, force: true });
    },
  );
}
