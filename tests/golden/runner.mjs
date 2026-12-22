/**
 * Shared by the generator and the test, so both read the cases the same way.
 * If they decoded arguments differently the goldens would pass against a
 * harness bug rather than against the implementation.
 */
import { readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, "../..");

export const EXPECTED_DIR = path.join(here, "expected");

/**
 * The modules the interface has a copy of. The others in `cases.json` exist
 * only in Rust, whose own suite reads their goldens; nothing here can check
 * them or cut them again.
 */
const SHARED = ["compress-presets", "track-name", "validate"];

export async function loadCases() {
  const raw = await readFile(path.join(here, "cases.json"), "utf8");
  const { modules } = JSON.parse(raw);
  return Object.fromEntries(SHARED.map((name) => [name, modules[name]]));
}

/**
 * JSON cannot hold `undefined`, and a 4097-character string does not belong in
 * a case file. Both markers decode to one value each, and the Rust side has
 * the same two rules.
 */
export function decodeArg(value) {
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    return value;
  }
  if (value.__undefined === true) return undefined;
  if (value.__repeat) return value.__repeat.s.repeat(value.__repeat.n);
  return value;
}

/**
 * A RegExp stringifies to `{}`, which would leave a golden claiming nothing
 * about a pattern the port has to reproduce. Carrying its source instead keeps
 * the hole from being silent: a Rust port compares against this string.
 */
export function normalize(value) {
  if (value instanceof RegExp) {
    return { __regex: value.source, __flags: value.flags };
  }
  if (Array.isArray(value)) return value.map(normalize);
  if (value && typeof value === "object") {
    return Object.fromEntries(
      Object.entries(value).map(([key, inner]) => [key, normalize(inner)]),
    );
  }
  return value;
}

/** Runs every case of one module against the interface's copy. */
export async function runModule(moduleName, spec) {
  const mod = await import(path.join(repoRoot, spec.source));
  const results = [];

  for (const testCase of spec.cases) {
    const fn = mod[testCase.fn];
    if (typeof fn !== "function") {
      throw new Error(
        `${moduleName}: ${spec.source} exports no ${testCase.fn}`,
      );
    }
    const args = testCase.args.map(decodeArg);
    let out;
    try {
      out = { ok: normalize(fn(...args) ?? null) };
    } catch (error) {
      // A throw is behavior too: pinning it means the port has to throw here
      // as well, instead of quietly returning something.
      out = { threw: error instanceof Error ? error.message : String(error) };
    }
    results.push({ fn: testCase.fn, args: testCase.args, ...out });
  }

  return results;
}
