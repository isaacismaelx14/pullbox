/**
 * Runs each scenario in cases.json against the three stores that keep a JSON
 * file under DOWNLOAD_ROOT.
 *
 * One process per scenario: DOWNLOAD_ROOT and each module's FILE constant
 * freeze at import, and lookup-cache and version-pairs both hold their map in
 * a module variable, so a shared process would let one scenario read the state
 * the one before it left.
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

/** A generated row, in whichever of the two shapes the store holds. */
function row(shape, index, at) {
  if (shape === "entry")
    return {
      at,
      suggestions: [{ id: `mbid-${index}`, title: `Track ${index}` }],
    };
  return {
    kind: "song",
    counterpart: {
      kind: "video",
      videoId: `c${String(index).padStart(10, "0")}`,
      url: "https://www.youtube.com/watch?v=x",
      title: `Clip ${index}`,
      duration: 100,
    },
    at,
  };
}

/** Resolves the `__at` and `__fill` markers against this run's clock. */
function expand(value, now) {
  if (Array.isArray(value)) return value.map((item) => expand(item, now));
  if (value === null || typeof value !== "object") return value;

  if ("__at" in value) return now + value.__at;
  if ("__fill" in value) {
    const { shape, count, prefix, atOffsetMs, atStepMs } = value.__fill;
    const filled = {};
    for (let index = 0; index < count; index += 1)
      filled[`${prefix}${index}`] = row(
        shape,
        index,
        now + atOffsetMs + index * atStepMs,
      );
    return filled;
  }
  return Object.fromEntries(
    Object.entries(value).map(([key, item]) => [key, expand(item, now)]),
  );
}

for (const scenario of cases.scenarios) {
  test(`${scenario.id}: ${scenario.name}`, async () => {
    const root = path.join(
      await fs.mkdtemp(path.join(os.tmpdir(), "pullbox-store-")),
      "downloads",
    );
    const now = Date.now();

    if (!scenario.noRoot) {
      await fs.mkdir(root, { recursive: true });
      for (const [name, body] of Object.entries(scenario.seed ?? {}))
        await fs.writeFile(
          path.join(root, name),
          JSON.stringify(expand(body, now)),
          "utf8",
        );
      for (const [name, text] of Object.entries(scenario.seedText ?? {}))
        await fs.writeFile(path.join(root, name), text, "utf8");
    }

    const { stdout } = await run(
      process.execPath,
      [
        "--disable-warning=MODULE_TYPELESS_PACKAGE_JSON",
        "--import",
        RESOLVE,
        PROBE,
        scenario.ask,
        JSON.stringify(expand(scenario.args ?? {}, now)),
      ],
      { env: { ...baseEnv(), PULLBOX_OUTPUT_DIR: root }, cwd: ROOT },
    );
    const got = JSON.parse(stdout);
    const want = scenario.expect;

    if ("answer" in want)
      assert.deepStrictEqual(got.answer, expand(want.answer, now));
    if (want.answerNotNull) assert.notStrictEqual(got.answer, null);
    if ("text" in want) assert.strictEqual(got.text, want.text);
    if ("file" in want) {
      const expected = expand(want.file, now);
      // A scenario that writes cannot know the timestamp the module will
      // stamp on the row, so it asks for the shape and the clock is only
      // checked for being recent.
      if (scenario.atTolerance)
        for (const [key, row] of Object.entries(got.file ?? {})) {
          assert.ok(
            Math.abs(row.at - expected[key].at) < 60_000,
            `${key} was stamped ${row.at}, nowhere near ${expected[key].at}`,
          );
          row.at = expected[key].at;
        }
      assert.deepStrictEqual(got.file, expected);
    }
    if ("keys" in want) assert.deepStrictEqual(got.keys, want.keys);
    if ("keyCount" in want) assert.strictEqual(got.keys?.length, want.keyCount);
    if ("firstKey" in want) assert.strictEqual(got.keys?.at(0), want.firstKey);
    if ("lastKey" in want) assert.strictEqual(got.keys?.at(-1), want.lastKey);
    if ("keysStart" in want)
      assert.deepStrictEqual(
        got.keys?.slice(0, want.keysStart.length),
        want.keysStart,
      );
    if ("keysEnd" in want)
      assert.deepStrictEqual(
        got.keys?.slice(-want.keysEnd.length),
        want.keysEnd,
      );
    if ("stray" in want) assert.deepStrictEqual(got.stray, want.stray);

    for (const key of want.presentKeys ?? [])
      assert.ok(got.keys?.includes(key), `${key} should be in the file`);
    for (const key of want.absentKeys ?? [])
      assert.ok(!got.keys?.includes(key), `${key} should have been evicted`);

    await fs.rm(path.dirname(root), { recursive: true, force: true });
  });
}
