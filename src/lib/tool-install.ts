/**
 * Fetching the external programs into the directory Pullbox owns.
 *
 * Every download is checked against a checksum its upstream publishes before
 * anything is moved into place. These are executables the app will run for the
 * rest of its life; a truncated transfer or a tampered mirror is not something
 * to discover later, and the cost of being sure is one hash.
 */
import { createWriteStream } from "node:fs";
import fs from "node:fs/promises";
import path from "node:path";
import { pipeline } from "node:stream/promises";

import { TOOLS_DIR, managedPath, type ToolName } from "./tools";
import { downloadsFor, type Checksum, type Download } from "./tool-sources";
import { resetVideoEncoder } from "./video-encoder";
import { extractZipEntry, listZip, sha256File } from "./zip";

export type InstallPhase = "download" | "verify" | "extract" | "done";

export type InstallProgress = {
  /** What is being fetched, in the user's words. */
  label: string;
  phase: InstallPhase;
  /** Bytes so far and expected; total is 0 while the server withholds it. */
  received: number;
  total: number;
  step: number;
  steps: number;
};

export type InstallResult = { installed: ToolName[] };

/** Partial files live here so a failed run never leaves half a binary where
 * the resolver would find it and try to execute it. */
const STAGING = path.join(TOOLS_DIR, ".staging");

function label(download: Download): string {
  const names = download.members.map((member) => member.tool);
  return names.length > 1
    ? `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`
    : names[0];
}

/**
 * Reads one hash out of whatever shape the upstream publishes.
 *
 * `sibling` resolves against the URL the download actually ended at, not the
 * one asked for: these "latest" links are redirects to a versioned path, and
 * the checksum sits beside the real file rather than beside the alias.
 */
async function expectedHash(
  checksum: Checksum,
  resolvedUrl: string,
): Promise<string> {
  const url =
    checksum.kind === "sibling" ? `${resolvedUrl}.sha256` : checksum.url;
  const response = await fetch(url);
  if (!response.ok) {
    throw new Error(`could not read the checksum (${response.status})`);
  }
  const text = await response.text();

  if (checksum.kind === "sibling") {
    const hash = text.trim().split(/\s+/)[0];
    if (!/^[0-9a-f]{64}$/i.test(hash ?? "")) {
      throw new Error("the checksum file was not a sha256");
    }
    return hash.toLowerCase();
  }

  // A sums file: "<hash>  <name>" per line. Matched on the exact name so a
  // substring like "...-gpl.zip" cannot pick up "...-gpl-shared.zip".
  for (const line of text.split("\n")) {
    const [hash, ...rest] = line.trim().split(/\s+/);
    const name = rest.join(" ").replace(/^\*/, "");
    if (name === checksum.entry && /^[0-9a-f]{64}$/i.test(hash ?? "")) {
      return hash.toLowerCase();
    }
  }
  throw new Error(`no checksum listed for ${checksum.entry}`);
}

async function fetchToFile(
  url: string,
  destination: string,
  onProgress: (received: number, total: number) => void,
): Promise<string> {
  const response = await fetch(url, { redirect: "follow" });
  if (!response.ok || !response.body) {
    throw new Error(`download failed (${response.status})`);
  }
  const total = Number(response.headers.get("content-length") ?? 0);

  let received = 0;
  const counter = new TransformStream<Uint8Array, Uint8Array>({
    transform(chunk, controller) {
      received += chunk.byteLength;
      onProgress(received, total);
      controller.enqueue(chunk);
    },
  });

  await pipeline(
    // @ts-expect-error Node accepts a web ReadableStream here; the DOM types
    // that ship with it do not describe the overload.
    response.body.pipeThrough(counter),
    createWriteStream(destination),
  );
  return response.url;
}

async function place(source: string, tool: ToolName): Promise<void> {
  const target = managedPath(tool);
  // Executable for the owner only: nothing else on the machine needs to run
  // a copy this app fetched for itself.
  await fs.chmod(source, 0o755).catch(() => {});
  await fs.rename(source, target);
}

async function install(
  download: Download,
  step: number,
  steps: number,
  report: (progress: InstallProgress) => void,
): Promise<ToolName[]> {
  const name = label(download);
  const emit = (phase: InstallPhase, received = 0, total = 0) =>
    report({ label: name, phase, received, total, step, steps });

  emit("download", 0, download.approxMb * 1024 * 1024);
  const archive = path.join(STAGING, `${step}-${Date.now()}`);
  const resolved = await fetchToFile(download.url, archive, (received, total) =>
    emit("download", received, total),
  );

  emit("verify");
  const want = await expectedHash(download.checksum, resolved);
  const got = await sha256File(archive);
  if (got !== want) {
    await fs.rm(archive, { force: true });
    throw new Error(
      `${name} did not match its published checksum and was discarded`,
    );
  }

  emit("extract");
  const installed: ToolName[] = [];
  const single = download.members.find((member) => member.path === null);
  if (single) {
    await place(archive, single.tool);
    installed.push(single.tool);
    emit("done");
    return installed;
  }

  const handle = await fs.open(archive, "r");
  try {
    const entries = await listZip(handle);
    for (const member of download.members) {
      const match = entries.find(
        (entry) => member.path !== null && member.path.test(entry.name),
      );
      if (!match) throw new Error(`${member.tool} was not inside the archive`);
      const extracted = `${archive}-${member.tool}`;
      await extractZipEntry(handle, match, extracted);
      await place(extracted, member.tool);
      installed.push(member.tool);
    }
  } finally {
    await handle.close();
    await fs.rm(archive, { force: true });
  }

  emit("done");
  return installed;
}

/** One install at a time, shared by every listener, so two browser tabs do
 * not each start a two-hundred-megabyte download. */
let running: Promise<InstallResult> | null = null;
const listeners = new Set<(progress: InstallProgress) => void>();

export function subscribeInstall(
  listener: (progress: InstallProgress) => void,
): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function installInProgress(): boolean {
  return running !== null;
}

/**
 * `downloads` is a parameter rather than a lookup so the whole pipeline can be
 * exercised against a local server: downloading, checksum parsing, unpacking
 * and placement are the parts that break, and none of them should have to be
 * tested by pulling two hundred megabytes off the internet.
 */
export async function installTools(
  downloads = downloadsFor(),
): Promise<InstallResult> {
  if (running) return running;

  running = (async () => {
    if (!downloads) {
      throw new Error(
        `no builds are published for ${process.platform}-${process.arch}; install yt-dlp and ffmpeg yourself`,
      );
    }

    await fs.mkdir(STAGING, { recursive: true });
    const report = (progress: InstallProgress) => {
      for (const listener of listeners) listener(progress);
    };

    const installed: ToolName[] = [];
    try {
      for (const [index, download] of downloads.entries()) {
        installed.push(
          ...(await install(download, index + 1, downloads.length, report)),
        );
      }
    } finally {
      await fs.rm(STAGING, { recursive: true, force: true });
      // A different ffmpeg may be built with a different set of encoders, so
      // whatever was chosen from the previous one is no longer an answer.
      resetVideoEncoder();
    }
    return { installed };
  })();

  try {
    return await running;
  } finally {
    running = null;
  }
}
