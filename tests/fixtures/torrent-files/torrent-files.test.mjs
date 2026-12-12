/**
 * Runs tests/fixtures/torrent-files/cases.json against the live TypeScript, so
 * the same file can then be run against the Rust port.
 *
 * Each scenario gets its own temporary folder and its own process: see the note
 * at the top of probe.mjs for why sharing one is not an option.
 *
 * A reveal scenario also gets a folder of stub file managers, named after the
 * three binaries the module can reach and placed first on PATH. Each records
 * what it was handed and nothing else, which is the whole question: no test
 * can watch a real Finder window open.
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

/** The stubs are shell scripts, so these scenarios do not run on Windows. */
const spawns = process.platform !== "win32";

/**
 * Whether this filesystem will hold two names differing only in case. A
 * scenario about which of them sorts first has nothing to ask where it will
 * not.
 */
const distinctCase = await (async () => {
  const probe = await fs.mkdtemp(path.join(os.tmpdir(), "pullbox-case-"));
  await fs.writeFile(path.join(probe, "A"), "x");
  await fs.writeFile(path.join(probe, "a"), "x");
  const both = (await fs.readdir(probe)).length === 2;
  await fs.rm(probe, { recursive: true, force: true });
  return both;
})();

/** A limit, so a scenario that will never finish fails instead of hanging. */
const PROBE_LIMIT_MS = 30_000;

/**
 * A file manager that opens nothing. It writes its own name and then one
 * argument per line, so an argument holding a space cannot be mistaken for
 * two.
 */
const managerStub = (name, exit) => `#!/bin/sh
{
  echo ${name}
  for arg in "$@"; do echo "$arg"; done
} > "$STUB_ARGV"
exit ${exit}
`;

function run(command, args, env) {
  return new Promise((resolve, reject) => {
    const child = spawn(command, args, {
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
  test(
    `${scenario.id}: ${scenario.name}`,
    {
      skip: !spawns
        ? `no shell stubs on ${process.platform}`
        : scenario.needs === "distinctCase" && !distinctCase
          ? "this filesystem folds case"
          : false,
    },
    async () => {
      const root = await fs.mkdtemp(path.join(os.tmpdir(), "pullbox-torf-"));
      const bin = path.join(root, "bin");
      const recorded = path.join(root, "argv");
      await fs.mkdir(bin, { recursive: true });

      for (const name of scenario.managers ?? []) {
        const stub = path.join(bin, name);
        await fs.writeFile(stub, managerStub(name, scenario.managerExit ?? 0));
        await fs.chmod(stub, 0o755);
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
        {
          // The stubs come first, so a scenario that names one reaches it
          // rather than the real thing. A scenario that names none leaves the
          // module reaching for a binary that is not there, which is its own
          // answer.
          PATH: scenario.managers ? bin : "",
          HOME: process.env.HOME ?? "",
          NODE_OPTIONS: "",
          TMPDIR: root,
          PULLBOX_TORRENT_DIR: root,
          STUB_ARGV: recorded,
        },
      );
      assert.equal(probe.code, 0, `the probe failed: ${probe.stderr}`);
      assert.deepStrictEqual(JSON.parse(probe.stdout), scenario.expect);

      await fs.rm(root, { recursive: true, force: true });
    },
  );
}
