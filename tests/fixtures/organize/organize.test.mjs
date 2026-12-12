/**
 * Runs tests/fixtures/organize/cases.json against the live TypeScript, so the
 * same file can then be run against the Rust port.
 *
 * Each scenario gets a temporary output root, a sibling folder outside it, an
 * ffprobe stub carrying that scenario's answers, and its own process: see the
 * note at the top of probe.mjs for why sharing one is not an option.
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

const quote = (value) => `'${String(value).replace(/'/g, "'\\''")}'`;

/**
 * An ffprobe that answers from the scenario rather than from the file. The
 * answers are written into the script instead of being read from somewhere at
 * run time, so one stub is one scenario and there is nothing to get stale.
 */
function stubSource(probes) {
  const arms = Object.entries(probes ?? {}).map(
    ([name, answer]) =>
      `  ${quote(name)}) printf '%s' ${quote(JSON.stringify(answer))} ;;`,
  );
  return [
    "#!/bin/sh",
    "# Stands in for ffprobe. The path is the last argument, after the --.",
    'for last in "$@"; do :; done',
    'case "${last##*/}" in',
    ...arms,
    "  # Nothing canned for this file, so ffprobe refuses it and the caller is",
    "  # left with the name to go on.",
    "  *) exit 1 ;;",
    "esac",
    "",
  ].join("\n");
}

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
      const base = await fs.mkdtemp(path.join(os.tmpdir(), "pullbox-org-"));
      const root = path.join(base, "root");
      const outside = path.join(base, "outside");
      // A folder whose name starts with the root's, which is the whole reason
      // the containment check compares against the root plus a separator
      // rather than the root alone.
      const sibling = `${root}-evil`;
      await fs.mkdir(root);
      await fs.mkdir(outside);
      await fs.mkdir(sibling);

      const stub = path.join(base, "ffprobe");
      await fs.writeFile(stub, stubSource(scenario.probes));
      await fs.chmod(stub, 0o755);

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
          PULLBOX_OUTPUT_DIR: root,
          PULLBOX_OUTSIDE_DIR: outside,
          PULLBOX_SIBLING_DIR: sibling,
          PULLBOX_FFPROBE: stub,
        },
      );
      assert.equal(probe.code, 0, `the probe failed: ${probe.stderr}`);
      assert.deepStrictEqual(JSON.parse(probe.stdout), scenario.expect);

      await fs.rm(base, { recursive: true, force: true });
    },
  );
}
