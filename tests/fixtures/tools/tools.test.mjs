/**
 * Runs each scenario in cases.json against src/lib/tools.ts.
 *
 * One process per scenario, because TOOLS_DIR and OVERRIDES are module
 * constants read at import time. The environment is cut back to what Node
 * needs to start plus whatever the scenario sets, so nothing of the developer's
 * own machine leaks into an answer.
 */
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import fs from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { promisify } from "node:util";

import cases from "./cases.json" with { type: "json" };

const run = promisify(execFile);
const HERE = import.meta.dirname;
const ROOT = path.resolve(HERE, "../../..");
const PROBE = path.join(HERE, "probe.mjs");
const RESOLVE = path.join(ROOT, "tests/golden/resolve-ts.mjs");

/** Only what Node itself needs; Windows will not start without these two. */
function baseEnv() {
  const keep = ["PATH", "SystemRoot", "windir", "TEMP", "TMP"];
  return Object.fromEntries(
    keep
      .filter((name) => process.env[name] !== undefined)
      .map((name) => [name, process.env[name]]),
  );
}

async function ask(environment, question) {
  const { stdout } = await run(
    process.execPath,
    [
      "--disable-warning=MODULE_TYPELESS_PACKAGE_JSON",
      "--import",
      RESOLVE,
      PROBE,
      question,
    ],
    { env: environment, cwd: ROOT },
  );
  return JSON.parse(stdout);
}

/**
 * A directory holding what a managed install looks like: yt-dlp executable and
 * printing two lines, ffmpeg present but not executable.
 */
async function makeStub(dir) {
  const suffix = process.platform === "win32" ? ".exe" : "";
  const script = `#!/bin/sh\necho "fixture 1.2.3"\necho "a second line, which is dropped"\n`;
  await fs.writeFile(path.join(dir, `yt-dlp${suffix}`), script, {
    mode: 0o755,
  });
  await fs.writeFile(path.join(dir, `ffmpeg${suffix}`), script, {
    mode: 0o644,
  });
}

/**
 * A stub that answers with the flag it was handed, so the per-tool choice of
 * `-version` against `--version` is pinned rather than assumed. Without this,
 * handing all three tools one flag passes every other scenario while reporting
 * half the installed tools as missing.
 */
async function makeFlagStub(dir) {
  const script = '#!/bin/sh\necho "asked $1"\n';
  const suffix = process.platform === "win32" ? ".exe" : "";
  for (const tool of ["yt-dlp", "ffmpeg", "ffprobe"])
    await fs.writeFile(path.join(dir, `${tool}${suffix}`), script, {
      mode: 0o755,
    });
}

function fill(value, places) {
  if (typeof value === "string") {
    return Object.entries(places).reduce(
      (text, [key, replacement]) => text.split(`{{${key}}}`).join(replacement),
      value,
    );
  }
  if (Array.isArray(value)) return value.map((item) => fill(item, places));
  if (value && typeof value === "object") {
    return Object.fromEntries(
      Object.entries(value).map(([key, item]) => [key, fill(item, places)]),
    );
  }
  return value;
}

for (const scenario of cases.scenarios) {
  const applies = scenario.platforms.includes(process.platform);
  test(
    scenario.name,
    { skip: applies ? false : `not for ${process.platform}` },
    async () => {
      const root = await fs.mkdtemp(path.join(os.tmpdir(), "pullbox-tools-"));
      try {
        const places = {
          dir: path.join(root, "empty"),
          home: path.join(root, "home"),
          stub: path.join(root, "stub"),
          flags: path.join(root, "flags"),
        };
        for (const place of Object.values(places))
          await fs.mkdir(place, { recursive: true });
        await makeStub(places.stub);
        await makeFlagStub(places.flags);

        const environment = { ...baseEnv(), ...fill(scenario.env, places) };

        if (scenario.expectPath) {
          const onPath =
            scenario.expectPath === "unchanged"
              ? `${path.join(root, "first")}${path.delimiter}${places.dir}`
              : `${path.join(root, "first")}${path.delimiter}${path.join(root, "second")}`;
          environment.PATH = onPath;
          const answer = await ask(environment, scenario.ask);
          assert.equal(
            answer,
            scenario.expectPath === "unchanged"
              ? onPath
              : `${places.dir}${path.delimiter}${onPath}`,
          );
          return;
        }

        if (scenario.expectDefaultDir) {
          const withoutOverride = { ...environment };
          delete withoutOverride.PULLBOX_TOOLS_DIR;
          const [blank, reference] = await Promise.all([
            ask(environment, scenario.ask),
            ask(withoutOverride, scenario.ask),
          ]);
          assert.equal(
            blank,
            reference,
            "blank PULLBOX_TOOLS_DIR should behave as if unset",
          );
          return;
        }

        const answer = await ask(environment, scenario.ask);

        if (scenario.expectJoin) {
          const segments = fill(scenario.expectJoin, places);
          if (scenario.windowsSuffix && process.platform === "win32") {
            segments[segments.length - 1] += scenario.windowsSuffix;
          }
          assert.equal(answer, path.join(...segments));
          return;
        }

        assert.deepStrictEqual(answer, fill(scenario.expect, places));
      } finally {
        await fs.rm(root, { recursive: true, force: true });
      }
    },
  );
}
