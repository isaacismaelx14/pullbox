/**
 * Runs one tool-install scenario against a local HTTP server and prints what
 * happened as JSON.
 *
 * Spawned once per scenario. TOOLS_DIR freezes when src/lib/tools.ts loads and
 * the staging directory is derived from it, so the directory a scenario
 * installs into cannot be varied inside one process. installTools also keeps
 * its in-flight run in a module variable, which a second scenario would
 * inherit.
 *
 * The server is this process's, started before the URLs are built: the port is
 * whatever the OS hands out, so `{{base}}` can only be substituted once it is
 * known. Everything the module reaches for — the archive, the checksum file,
 * the redirect to a versioned path — is answered from the scenario's own
 * `routes`, and every request is counted, which is how a scenario pins that
 * the sibling checksum was asked for beside the resolved URL rather than
 * beside the alias.
 */
import { createHash } from "node:crypto";
import fs from "node:fs/promises";
import http from "node:http";
import path from "node:path";

const blobs = JSON.parse(
  await fs.readFile(path.join(import.meta.dirname, "blobs.json"), "utf8"),
).blobs;

const scenario = JSON.parse(process.argv[3]);
const hits = {};

const server = http.createServer((request, response) => {
  const route = scenario.routes?.[request.url];
  hits[request.url] = (hits[request.url] ?? 0) + 1;

  if (!route) {
    response.writeHead(404).end("no such route\n");
    return;
  }
  if (route.redirect) {
    response.writeHead(302, { location: route.redirect }).end();
    return;
  }
  if (route.status && route.status >= 400) {
    response.writeHead(route.status).end("refused\n");
    return;
  }
  if (route.blob) {
    const body = Buffer.from(blobs[route.blob].base64, "base64");
    // Without content-length the server answers chunked, which is what makes
    // a download report a total of zero.
    const headers = route.chunked ? {} : { "content-length": body.length };
    response.writeHead(route.status ?? 200, headers).end(body);
    return;
  }
  response.writeHead(route.status ?? 200).end(route.text ?? "");
});

await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
const base = `http://127.0.0.1:${server.address().port}`;

/** `{{base}}`, and a blob's hash or length, in any string the scenario holds. */
const fill = (text) =>
  text
    .replaceAll("{{base}}", base)
    .replaceAll(/\{\{sha256:(\w+)\}\}/g, (_, name) => blobs[name].sha256)
    .replaceAll(/\{\{sha256Upper:(\w+)\}\}/g, (_, name) =>
      blobs[name].sha256.toUpperCase(),
    )
    .replaceAll(/\{\{bytes:(\w+)\}\}/g, (_, name) => String(blobs[name].bytes));

for (const route of Object.values(scenario.routes ?? {})) {
  if (route.text) route.text = fill(route.text);
}

const downloads =
  scenario.downloads === null
    ? null
    : scenario.downloads.map((download) => ({
        url: fill(download.url),
        approxMb: download.approxMb,
        checksum:
          download.checksum.kind === "sums"
            ? {
                kind: "sums",
                url: fill(download.checksum.url),
                entry: download.checksum.entry,
              }
            : { kind: "sibling" },
        members: download.members.map((member) => ({
          tool: member.tool,
          path: member.path === null ? null : new RegExp(member.path),
        })),
      }));

const install = await import("../../../src/lib/tool-install.ts");
const tools = await import("../../../src/lib/tools.ts");

/**
 * Every report, with runs of the same phase collapsed: a download fires one
 * per chunk, and how many chunks a given implementation reads is not something
 * either side should be pinned to.
 */
const reports = [];
install.subscribeInstall((progress) => reports.push(progress));

const settle = async (make) => {
  try {
    return { ok: await make() };
  } catch (error) {
    return { threw: error instanceof Error ? error.message : String(error) };
  }
};

const ask = process.argv[2];
let outcome;
if (ask === "installTools") {
  outcome = await settle(() => install.installTools(downloads));
} else if (ask === "installTwice") {
  // Both started before either is awaited, which is the only way to ask
  // whether the second caller joins the first run or starts its own.
  const first = install.installTools(downloads);
  const second = install.installTools(downloads);
  outcome = {
    ok: [await settle(() => first), await settle(() => second)],
  };
} else {
  outcome = { threw: `the probe does not know how to answer "${ask}"` };
}

const phases = [];
for (const report of reports) {
  const step = [report.label, report.phase, report.step, report.steps];
  const last = phases.at(-1);
  if (!last || last.join("\u0000") !== step.join("\u0000")) phases.push(step);
}

const downloadReports = reports.filter((report) => report.phase === "download");
const totals = downloadReports.length
  ? {
      first: downloadReports[0].total,
      lastReceived: downloadReports.at(-1).received,
      lastTotal: downloadReports.at(-1).total,
    }
  : null;

const files = {};
const modes = {};
let staging = false;
for (const name of await fs.readdir(tools.TOOLS_DIR).catch(() => [])) {
  if (name === ".staging") {
    staging = true;
    continue;
  }
  const file = path.join(tools.TOOLS_DIR, name);
  const bytes = await fs.readFile(file);
  files[name] = createHash("sha256").update(bytes).digest("hex");
  if (process.platform !== "win32") {
    modes[name] = ((await fs.stat(file)).mode & 0o777).toString(8);
  }
}

const answer = {
  ...outcome,
  phases,
  ...(totals ? { totals } : {}),
  files,
  ...(process.platform === "win32" ? {} : { modes }),
  staging,
  inProgress: install.installInProgress(),
  hits,
};

server.close();
process.stdout.write(JSON.stringify(answer));
