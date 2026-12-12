/**
 * Runs tests/fixtures/media/cases.json against the live TypeScript, so the
 * same file can then be run against the Rust port.
 *
 * Each scenario gets its own temporary directory holding a stub binary, and
 * its own process: see the note at the top of cases.json for why sharing one
 * is not an option.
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

/**
 * Only what the modules read, so a variable set in the shell running the tests
 * cannot change an answer.
 */
function baseEnv() {
  return {
    PATH: process.env.PATH ?? "",
    HOME: process.env.HOME ?? "",
    NODE_OPTIONS: "",
  };
}

for (const scenario of cases.scenarios) {
  const needsStub = Boolean(scenario.stub);
  test(
    `${scenario.id}: ${scenario.name}`,
    {
      skip:
        needsStub && !spawns ? `no shell stubs on ${process.platform}` : false,
    },
    async () => {
      const root = await fs.mkdtemp(path.join(os.tmpdir(), "pullbox-media-"));
      const env = { ...baseEnv(), ...(scenario.env ?? {}) };
      const argvFile = path.join(root, "argv");

      if (scenario.stub) {
        const { bin } = scenario.stub;
        const source =
          bin === "ffmpeg" ? "stub-ffmpeg.sh" : "stub-gallery-dl.sh";
        const target = path.join(
          root,
          bin === "__absent__" ? "nothing-here" : bin,
        );
        if (bin !== "__absent__") {
          await fs.copyFile(path.join(here, source), target);
          await fs.chmod(target, 0o755);
        }
        env[bin === "ffmpeg" ? "PULLBOX_FFMPEG" : "PULLBOX_GALLERYDL"] = target;
        env.STUB_ARGV_FILE = argvFile;
        if ("stdout" in scenario.stub) env.STUB_STDOUT = scenario.stub.stdout;
        if ("stderr" in scenario.stub) env.STUB_STDERR = scenario.stub.stderr;
        if ("exit" in scenario.stub) env.STUB_EXIT = String(scenario.stub.exit);
        if ("encoders" in scenario.stub)
          env.STUB_ENCODERS = scenario.stub.encoders;
        if ("works" in scenario.stub) env.STUB_WORKS = scenario.stub.works;
        if (scenario.stub.listFails) env.STUB_LIST_FAILS = "1";
      }

      const probe = await run(
        process.execPath,
        [
          "--disable-warning=MODULE_TYPELESS_PACKAGE_JSON",
          "--import",
          path.join(here, "../../golden/resolve-ts.mjs"),
          path.join(here, "probe.mjs"),
          scenario.ask,
          JSON.stringify(scenario.payload ?? {}),
        ],
        env,
      );
      assert.equal(probe.code, 0, `the probe failed: ${probe.stderr}`);
      assert.deepStrictEqual(JSON.parse(probe.stdout), scenario.expect);

      if (scenario.argv) {
        const recorded = await fs.readFile(argvFile, "utf8").catch(() => "");
        assert.deepStrictEqual(
          recorded.split("\n").filter(Boolean),
          scenario.argv,
        );
      }

      await fs.rm(root, { recursive: true, force: true });
    },
  );
}
