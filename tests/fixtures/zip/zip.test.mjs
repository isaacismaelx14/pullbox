/**
 * Runs the hand-built archives in cases.json through src/lib/zip.ts.
 *
 * Separate from tests/golden, which only drives pure synchronous functions.
 * This reader needs a file handle and writes to disk, so it gets its own
 * harness rather than bending that one out of shape.
 */
import assert from "node:assert/strict";
import fs from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import cases from "./cases.json" with { type: "json" };
import { extractZipEntry, listZip, sha256File } from "../../../src/lib/zip.ts";

async function scratch() {
  return fs.mkdtemp(path.join(os.tmpdir(), "pullbox-zip-"));
}

/** Writes one archive to disk and hands its open handle to `body`. */
async function withArchive(spec, body) {
  const dir = await scratch();
  const file = path.join(dir, "archive.zip");
  await fs.writeFile(file, Buffer.from(spec.base64, "base64"));
  const handle = await fs.open(file, "r");
  try {
    return await body(handle, dir);
  } finally {
    await handle.close();
    await fs.rm(dir, { recursive: true, force: true });
  }
}

for (const [name, spec] of Object.entries(cases.archives)) {
  test(`listZip: ${name}`, async () => {
    await withArchive(spec, async (handle) => {
      if (spec.listThrows) {
        await assert.rejects(() => listZip(handle), {
          message: spec.listThrows,
        });
        return;
      }
      assert.deepStrictEqual(await listZip(handle), spec.entries);
    });
  });

  const extracts = {
    ...spec.extract,
    ...spec.extractThrows,
    ...spec.extractThrowsPrefix,
  };
  for (const entryName of Object.keys(extracts)) {
    test(`extractZipEntry: ${name} / ${entryName}`, async () => {
      await withArchive(spec, async (handle, dir) => {
        const entry = (await listZip(handle)).find(
          (one) => one.name === entryName,
        );
        assert.ok(entry, `${entryName} is not in the archive's directory`);
        const destination = path.join(dir, "out.bin");

        const message = spec.extractThrows?.[entryName];
        if (message) {
          await assert.rejects(
            () => extractZipEntry(handle, entry, destination),
            { message },
          );
          return;
        }
        const prefix = spec.extractThrowsPrefix?.[entryName];
        if (prefix) {
          await assert.rejects(
            () => extractZipEntry(handle, entry, destination),
            (error) => {
              assert.ok(
                error.message.startsWith(prefix),
                `expected a message starting "${prefix}", got "${error.message}"`,
              );
              return true;
            },
          );
          return;
        }

        await extractZipEntry(handle, entry, destination);
        assert.equal(
          await fs.readFile(destination, "utf8"),
          spec.extract[entryName],
        );
      });
    });
  }
}

test("sha256File", async () => {
  const dir = await scratch();
  try {
    for (const [index, item] of cases.sha256.entries()) {
      const file = path.join(dir, `input-${index}`);
      await fs.writeFile(file, Buffer.from(item.content, "utf8"));
      assert.equal(await sha256File(file), item.digest, `case ${index}`);
    }
  } finally {
    await fs.rm(dir, { recursive: true, force: true });
  }
});
