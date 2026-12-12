/**
 * Runs tests/fixtures/install/cases.json against the live TypeScript, so the
 * same file can then be run against the Rust port.
 *
 * Each scenario gets its own temporary tools directory and its own process:
 * see the note at the top of probe.mjs for why sharing one is not an option.
 */
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import fs from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const read = async (name) =>
  JSON.parse(await fs.readFile(path.join(here, name), "utf8"));
const cases = await read("cases.json");
const { blobs } = await read("blobs.json");

const platformKey = `${process.platform}-${process.arch}`;

/**
 * The expectations carry a blob's hash or length rather than a literal, so
 * regenerating the archives cannot leave a stale number behind. A whole string
 * that is one byte count becomes a number, because that is what the report
 * holds.
 */
function fill(value) {
  if (Array.isArray(value)) return value.map(fill);
  if (value && typeof value === "object") {
    return Object.fromEntries(
      Object.entries(value).map(([key, inner]) => [key, fill(inner)]),
    );
  }
  if (typeof value !== "string") return value;

  const bytes = /^\{\{bytes:(\w+)\}\}$/.exec(value);
  if (bytes) return blobs[bytes[1]].bytes;
  return value
    .replaceAll(/\{\{sha256:(\w+)\}\}/g, (_, name) => blobs[name].sha256)
    .replaceAll(/\{\{sha256Upper:(\w+)\}\}/g, (_, name) =>
      blobs[name].sha256.toUpperCase(),
    )
    .replaceAll("{{platformKey}}", platformKey);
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
  test(`${scenario.id}: ${scenario.name}`, async () => {
    const root = await fs.mkdtemp(path.join(os.tmpdir(), "pullbox-install-"));

    const probe = await run(
      process.execPath,
      [
        "--disable-warning=MODULE_TYPELESS_PACKAGE_JSON",
        "--import",
        path.join(here, "../../golden/resolve-ts.mjs"),
        path.join(here, "probe.mjs"),
        scenario.ask,
        JSON.stringify(scenario),
      ],
      {
        PATH: process.env.PATH ?? "",
        HOME: process.env.HOME ?? "",
        NODE_OPTIONS: "",
        PULLBOX_TOOLS_DIR: root,
      },
    );
    assert.equal(probe.code, 0, `the probe failed: ${probe.stderr}`);

    const want = fill(scenario.expect);
    // The mode is the one thing a Windows runner cannot answer, so neither
    // side reports it there.
    if (process.platform === "win32") delete want.modes;
    assert.deepStrictEqual(JSON.parse(probe.stdout), want);

    await fs.rm(root, { recursive: true, force: true });
  });
}
