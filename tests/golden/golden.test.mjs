/**
 * A few pure rules exist twice: in Rust, which acts on them, and here, so the
 * interface can show the answer before asking. Both suites read the same
 * expected/*.json, so neither copy can move without the other.
 */
import { readFile } from "node:fs/promises";
import assert from "node:assert/strict";
import path from "node:path";
import { describe, it } from "node:test";
import { EXPECTED_DIR, loadCases, runModule } from "./runner.mjs";

const modules = await loadCases();

for (const [name, spec] of Object.entries(modules)) {
  describe(name, async () => {
    const golden = JSON.parse(
      await readFile(path.join(EXPECTED_DIR, `${name}.json`), "utf8"),
    );
    const actual = await runModule(name, spec);

    it("has a golden for every case", () => {
      assert.equal(actual.length, golden.cases.length);
    });

    for (const [index, expected] of golden.cases.entries()) {
      const label = `${expected.fn}(${JSON.stringify(expected.args).slice(1, -1)})`;
      it(label, () => {
        assert.deepStrictEqual(actual[index], expected);
      });
    }
  });
}
