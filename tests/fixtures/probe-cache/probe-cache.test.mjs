/**
 * Runs tests/fixtures/probe-cache/cases.json against the live TypeScript, so
 * the same file can then be run against the Rust port.
 *
 * Each scenario gets its own temporary directory holding the stub and its
 * counter, and its own process: see the note at the top of probe.mjs for why
 * sharing one is not an option.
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

/** The stub is a shell script, so these scenarios do not run on Windows. */
const spawns = process.platform !== "win32";

function run(command, args, env) {
  return new Promise((resolve, reject) => {
    const child = spawn(command, args, {
      env,
      stdio: ["ignore", "pipe", "pipe"],
    });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk) => (stdout += chunk));
    child.stderr.on("data", (chunk) => (stderr += chunk));
    child.on("error", reject);
    child.on("close", (code) => resolve({ code, stdout, stderr }));
  });
}

for (const scenario of cases.scenarios) {
  test(
    `${scenario.id}: ${scenario.name}`,
    { skip: spawns ? false : `no shell stubs on ${process.platform}` },
    async () => {
      const root = await fs.mkdtemp(path.join(os.tmpdir(), "pullbox-probe-"));
      const stub = path.join(root, "yt-dlp");
      await fs.copyFile(path.join(here, "stub-yt-dlp.sh"), stub);
      await fs.chmod(stub, 0o755);
      const runs = path.join(root, "runs");
      await fs.mkdir(runs);

      const env = {
        PATH: process.env.PATH ?? "",
        HOME: process.env.HOME ?? "",
        NODE_OPTIONS: "",
        PULLBOX_YTDLP: stub,
        STUB_COUNTER_DIR: runs,
      };
      if (scenario.stub?.failOn) {
        env.STUB_FAIL_ON = String(scenario.stub.failOn);
      }

      const probe = await run(
        process.execPath,
        [
          "--disable-warning=MODULE_TYPELESS_PACKAGE_JSON",
          "--import",
          path.join(here, "../../golden/resolve-ts.mjs"),
          path.join(here, "probe.mjs"),
          JSON.stringify(scenario),
        ],
        env,
      );
      assert.equal(probe.code, 0, `the probe failed: ${probe.stderr}`);
      assert.deepStrictEqual(JSON.parse(probe.stdout), scenario.expect);

      await fs.rm(root, { recursive: true, force: true });
    },
  );
}
