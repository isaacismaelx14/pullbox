/**
 * The Next.js side of the Torrent tool.
 *
 * None of the protocol lives here. The BitTorrent engine is a librqbit session
 * running inside the Rust shell (`src-tauri/src/torrent.rs`), reachable over a
 * loopback HTTP API whose address and token the shell passes in through the
 * environment. This module is the typed client for that API, plus the
 * validation of whatever the user pasted, so a malformed link is rejected here
 * rather than halfway down a Rust stack.
 *
 * The engine owns the no-seeding policy. It is not re-implemented here, and it
 * cannot be overridden from here: the only thing these routes can ask for is
 * the move the user explicitly triggered.
 */

const API_BASE = process.env.PULLBOX_TORRENT_API?.trim() ?? "";
const API_TOKEN = process.env.PULLBOX_TORRENT_TOKEN?.trim() ?? "";

/** How long the engine gets for a call that only reads its own state. */
const READ_TIMEOUT_MS = 10_000;

/**
 * Resolving a magnet means finding peers and asking them for the info dict.
 * The engine caps this too; this is the outer bound so a request cannot hang.
 */
const RESOLVE_TIMEOUT_MS = 100_000;

export type TorrentState = "initializing" | "live" | "paused" | "error";

export type TorrentView = {
  infoHash: string;
  name: string;
  state: TorrentState;
  paused: boolean;
  finished: boolean;
  error: string | null;
  progressBytes: number;
  totalBytes: number;
  /** Straight from the engine's counter. Zero unless this torrent is shared. */
  uploadedBytes: number;
  downloadBps: number;
  uploadBps: number;
  peers: number;
  /** True only while this torrent sits in the engine's uploading session. */
  sharing: boolean;
  outputDir: string;
};

export type EngineStatus = {
  engine: string;
  version: string;
  outputDir: string;
  /** New torrents are added straight into the sharing session. */
  seedAll: boolean;
  /** A session capable of uploading exists in the engine process. */
  sharingSessionActive: boolean;
  torrents: number;
};

export type TorrentFileView = { path: string; bytes: number };

export type PreviewView = {
  infoHash: string;
  name: string;
  totalBytes: number;
  outputDir: string;
  files: TorrentFileView[];
  seenPeers: number;
};

export type Snapshot = { status: EngineStatus; torrents: TorrentView[] };

export class EngineUnavailableError extends Error {
  constructor() {
    super(
      "The torrent engine is not running. It ships inside the desktop app; in a browser-only dev server start it with `cargo run --bin torrentd` in src-tauri.",
    );
    this.name = "EngineUnavailableError";
  }
}

export class EngineError extends Error {
  readonly status: number;

  constructor(message: string, status: number) {
    super(message);
    this.name = "EngineError";
    this.status = status;
  }
}

export function engineConfigured(): boolean {
  return API_BASE.length > 0 && API_TOKEN.length > 0;
}

type Method = "GET" | "POST" | "DELETE";

async function call<T>(
  path: string,
  options: { method?: Method; body?: unknown; timeoutMs?: number } = {},
): Promise<T> {
  if (!engineConfigured()) throw new EngineUnavailableError();

  const controller = new AbortController();
  const timer = setTimeout(
    () => controller.abort(),
    options.timeoutMs ?? READ_TIMEOUT_MS,
  );

  try {
    const response = await fetch(`${API_BASE}${path}`, {
      method: options.method ?? "GET",
      headers: {
        Authorization: `Bearer ${API_TOKEN}`,
        ...(options.body === undefined
          ? {}
          : { "Content-Type": "application/json" }),
      },
      body:
        options.body === undefined ? undefined : JSON.stringify(options.body),
      signal: controller.signal,
      cache: "no-store",
    });

    const text = await response.text();
    if (!response.ok) {
      let message = `The torrent engine refused that (${response.status}).`;
      try {
        const parsed: unknown = JSON.parse(text);
        if (
          parsed !== null &&
          typeof parsed === "object" &&
          "error" in parsed &&
          typeof parsed.error === "string"
        ) {
          message = parsed.error;
        }
      } catch {
        // A non-JSON body means the generic message is the best we have.
      }
      throw new EngineError(message, response.status);
    }

    return JSON.parse(text) as T;
  } catch (error) {
    if (error instanceof EngineError) throw error;
    if (error instanceof Error && error.name === "AbortError") {
      throw new EngineError("The torrent engine did not answer in time.", 504);
    }
    // A refused connection means the engine died after the server started.
    throw new EngineUnavailableError();
  } finally {
    clearTimeout(timer);
  }
}

export function snapshot(): Promise<Snapshot> {
  return call<Snapshot>("/torrents");
}

export function preview(source: TorrentSource): Promise<PreviewView> {
  return call<PreviewView>("/preview", {
    method: "POST",
    body: source,
    timeoutMs: RESOLVE_TIMEOUT_MS,
  });
}

export function add(source: TorrentSource): Promise<TorrentView> {
  return call<TorrentView>("/torrents", {
    method: "POST",
    body: source,
    timeoutMs: RESOLVE_TIMEOUT_MS,
  });
}

export function setSharing(
  infoHash: string,
  sharing: boolean,
): Promise<TorrentView> {
  return call<TorrentView>(`/torrents/${infoHash}/sharing`, {
    method: "POST",
    body: { sharing },
    // Moving a torrent re-checks its pieces against the info dict, which for a
    // large finished download is disk-bound work, not a network round trip.
    timeoutMs: 60_000,
  });
}

export function setPaused(
  infoHash: string,
  paused: boolean,
): Promise<TorrentView> {
  return call<TorrentView>(`/torrents/${infoHash}/paused`, {
    method: "POST",
    body: { paused },
  });
}

export function forget(infoHash: string): Promise<{ ok: boolean }> {
  return call<{ ok: boolean }>(`/torrents/${infoHash}`, { method: "DELETE" });
}

export function setSeedAll(seedAll: boolean): Promise<EngineStatus> {
  return call<EngineStatus>("/settings", { method: "POST", body: { seedAll } });
}

/* -------------------------------------------------------------------------- */
/* Input                                                                      */
/* -------------------------------------------------------------------------- */

export type TorrentSource =
  { url: string } | { torrentBase64: string; url?: undefined };

/** A v1 info hash is 40 hex characters, or the same 20 bytes in base32. */
const BTIH = /^urn:btih:([0-9a-fA-F]{40}|[A-Za-z2-7]{32})$/;

/**
 * Unlike the Downloader, there is no host allowlist here, and there should not
 * be: a tracker or index can live anywhere, and the thing being fetched is a
 * bencoded file, not a page to be scraped. What is checked is the shape — that
 * a magnet actually carries a BitTorrent v1 info hash, and that a URL is
 * http(s) — so nothing else ever reaches the engine.
 */
export function parseSource(raw: unknown): TorrentSource | { error: string } {
  if (typeof raw !== "string" || raw.trim().length === 0) {
    return { error: "Paste a magnet link or a .torrent link first." };
  }
  const trimmed = raw.trim();
  if (trimmed.length > 4096) {
    return { error: "That link is too long." };
  }

  if (trimmed.toLowerCase().startsWith("magnet:")) {
    let parsed: URL;
    try {
      parsed = new URL(trimmed);
    } catch {
      return { error: "That is not a valid magnet link." };
    }
    const hasInfoHash = parsed.searchParams
      .getAll("xt")
      .some((value) => BTIH.test(value));
    if (!hasInfoHash) {
      return { error: "That magnet link carries no BitTorrent info hash." };
    }
    return { url: trimmed };
  }

  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return { error: "That is not a valid link." };
  }
  if (parsed.protocol !== "https:" && parsed.protocol !== "http:") {
    return { error: "Only magnet, http and https links are supported." };
  }
  return { url: parsed.toString() };
}

/** Base64 as the browser produced it, with nothing else allowed through. */
export function parseTorrentFile(raw: unknown): string | { error: string } {
  if (typeof raw !== "string" || raw.length === 0) {
    return { error: "That file is empty." };
  }
  // 16 MiB of base64 is well past any real .torrent and matches the engine's
  // own body limit, so an oversized paste fails here with a readable message.
  if (raw.length > 16 * 1024 * 1024) {
    return { error: "That .torrent file is too big to be real." };
  }
  if (!/^[A-Za-z0-9+/\r\n]+={0,2}$/.test(raw)) {
    return { error: "That does not look like a .torrent file." };
  }
  return raw;
}

/** An info hash is the only id these routes accept, so it is checked as one. */
export function isInfoHash(value: string): boolean {
  return /^[0-9a-f]{40}$/i.test(value);
}

/* -------------------------------------------------------------------------- */
/* Route helpers                                                              */
/* -------------------------------------------------------------------------- */

/** Reads whichever of the two input shapes a request used. */
export function readSource(
  body: Record<string, unknown>,
): TorrentSource | { error: string } {
  if (typeof body.torrentBase64 === "string") {
    const parsed = parseTorrentFile(body.torrentBase64);
    return typeof parsed === "string" ? { torrentBase64: parsed } : parsed;
  }
  return parseSource(body.url);
}

/**
 * An unavailable engine is a 503, not a 500: nothing is broken, the BitTorrent
 * engine simply is not there, and the UI says so in its own words instead of
 * showing a failure.
 */
export function engineErrorStatus(error: unknown): {
  error: string;
  status: number;
} {
  if (error instanceof EngineUnavailableError) {
    return { error: error.message, status: 503 };
  }
  if (error instanceof EngineError) {
    // A 400 from the engine is the user's input being wrong, not a fault.
    return { error: error.message, status: error.status === 400 ? 400 : 502 };
  }
  return {
    error:
      error instanceof Error ? error.message : "The torrent engine failed.",
    status: 502,
  };
}

/* -------------------------------------------------------------------------- */
/* Shared formatting                                                          */
/* -------------------------------------------------------------------------- */

export function torrentPercent(view: TorrentView): number | null {
  if (view.totalBytes <= 0) return null;
  return Math.min(100, (view.progressBytes / view.totalBytes) * 100);
}

export function torrentEta(view: TorrentView): number | null {
  if (view.finished || view.downloadBps <= 0) return null;
  const left = view.totalBytes - view.progressBytes;
  if (left <= 0) return null;
  return left / view.downloadBps;
}
