/**
 * Runs tests/fixtures/playback/cases.json against the live TypeScript, so the
 * same file can then be run against the Rust port.
 *
 * Each scenario gets a temporary folder, an ffprobe stub carrying that
 * scenario's answers, and its own process: see the note at the top of
 * probe.mjs for why sharing one is not an option.
 */
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import fs from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { ffprobeStub } from "../ffprobe-stub.mjs";
import { ffmpegStub } from "../hls/ffmpeg-stub.mjs";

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
      const root = await fs.mkdtemp(path.join(os.tmpdir(), "pullbox-play-"));
      const stub = path.join(root, "ffprobe");
      await fs.writeFile(stub, ffprobeStub(scenario.probes));
      await fs.chmod(stub, 0o755);

      // The re-encoding path reaches hls, which spawns one of these. The runs
      // folder is where it claims its number; nothing here counts them, but
      // the stub does not know that.
      const encoder = path.join(root, "ffmpeg");
      const runs = path.join(root, "runs");
      await fs.mkdir(runs, { recursive: true });
      await fs.writeFile(encoder, ffmpegStub(scenario.ffmpeg));
      await fs.chmod(encoder, 0o755);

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
          PULLBOX_PLAYBACK_DIR: root,
          PULLBOX_FFPROBE: stub,
          PULLBOX_FFMPEG: encoder,
          STUB_RUNS: runs,
        },
      );
      assert.equal(probe.code, 0, `the probe failed: ${probe.stderr}`);
      assert.deepStrictEqual(JSON.parse(probe.stdout), scenario.expect);

      await fs.rm(root, { recursive: true, force: true });
    },
  );
}
