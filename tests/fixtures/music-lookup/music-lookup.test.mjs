/**
 * Runs tests/fixtures/music-lookup/cases.json against the live TypeScript, so
 * the same file can then be run against the Rust port.
 *
 * Covers the three modules that talk to the outside world: Deezer's search,
 * MusicBrainz's search and cover fetch, and the lookup that tries the memo,
 * then one, then the other. Nothing here reaches the network — see
 * fetch-stub.mjs for what stands in and why the request itself is pinned as
 * closely as the answer.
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

/** A limit, so a scenario that will never finish fails instead of hanging. */
const PROBE_LIMIT_MS = 30_000;

function run(args, env) {
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, args, {
      env,
      stdio: ["ignore", "pipe", "pipe"],
    });
    let stdout = "";
    let stderr = "";
    const timer = setTimeout(() => child.kill("SIGKILL"), PROBE_LIMIT_MS);
    child.stdout.on("data", (chunk) => (stdout += chunk));
    child.stderr.on("data", (chunk) => (stderr += chunk));
    child.on("error", (error) => {
      clearTimeout(timer);
      reject(error);
    });
    child.on("close", (code) => {
      clearTimeout(timer);
      resolve({ code, stdout, stderr });
    });
  });
}

for (const scenario of cases.scenarios) {
  test(`${scenario.id}: ${scenario.name}`, async () => {
    const root = await fs.mkdtemp(path.join(os.tmpdir(), "pullbox-lookup-"));

    const probe = await run(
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
        PULLBOX_OUTPUT_DIR: root,
        // Set per scenario, so the agent string is a value the fixture names
        // rather than whatever this machine happens to export.
        PULLBOX_CONTACT: "",
      },
    );
    assert.equal(probe.code, 0, `the probe failed: ${probe.stderr}`);
    assert.deepStrictEqual(JSON.parse(probe.stdout), scenario.expect);

    await fs.rm(root, { recursive: true, force: true });
  });
}
