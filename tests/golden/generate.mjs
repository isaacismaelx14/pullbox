/**
 * Writes what the interface's copy of each shared module answers. Only for a
 * deliberate change of behavior, made on both sides — a regenerated golden
 * that nobody read is a test that proves nothing.
 */
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { EXPECTED_DIR, loadCases, runModule } from "./runner.mjs";

const modules = await loadCases();
await mkdir(EXPECTED_DIR, { recursive: true });

for (const [name, spec] of Object.entries(modules)) {
  const cases = await runModule(name, spec);
  const target = path.join(EXPECTED_DIR, `${name}.json`);
  const body = { module: name, source: spec.source, cases };
  await writeFile(target, `${JSON.stringify(body, null, 2)}\n`, "utf8");
  const threw = cases.filter((entry) => "threw" in entry).length;
  console.log(
    `${name}: ${cases.length} cases written${threw > 0 ? ` (${threw} throw)` : ""}`,
  );
}
