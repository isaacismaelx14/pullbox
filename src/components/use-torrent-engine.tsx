"use client";

import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import type {
  EngineStatus,
  PreviewView,
  Snapshot,
  TorrentView,
} from "@/lib/torrent";

/** What was pasted, dropped or picked, in the shape the routes accept. */
export type TorrentBody = { url: string } | { torrentBase64: string };

export type TorrentAction = "sharing" | "paused" | "forget";

/** `btoa` only takes a binary string, and a .torrent is arbitrary bytes. */
function toBase64(bytes: Uint8Array): string {
  let binary = "";
  // In chunks: spreading a megabyte of bytes into one call blows the stack.
  const CHUNK = 0x8000;
  for (let offset = 0; offset < bytes.length; offset += CHUNK) {
    binary += String.fromCharCode(...bytes.subarray(offset, offset + CHUNK));
  }
  return btoa(binary);
}

export async function readTorrentFile(file: File): Promise<string> {
  const buffer = await file.arrayBuffer();
  return toBase64(new Uint8Array(buffer));
}

function errorMessage(data: unknown, fallback: string): string {
  return data !== null &&
    typeof data === "object" &&
    "error" in data &&
    typeof data.error === "string"
    ? data.error
    : fallback;
}

async function post<T>(path: string, body: unknown): Promise<T> {
  const response = await fetch(path, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  const data: unknown = await response.json().catch(() => null);
  if (!response.ok) {
    throw new Error(errorMessage(data, "Something went wrong."));
  }
  return data as T;
}

/**
 * What can be asked of the engine, plus whether it is there to ask.
 *
 * The actions throw instead of holding an error of their own: whichever
 * surface triggered one owns the message, which is why the row, the paste
 * field and the settings sheet each report their failure in their own place.
 */
export type TorrentControl = {
  /** Set when the engine itself is unreachable, which disables every action. */
  engineError: string | null;
  /** Resolves a magnet or file into what is inside it, starting nothing. */
  describe: (body: TorrentBody) => Promise<PreviewView>;
  add: (body: TorrentBody) => Promise<void>;
  act: (action: TorrentAction, torrent: TorrentView) => Promise<void>;
  setSeedAll: (value: boolean) => Promise<void>;
};

/** What the engine is doing right now. Replaced on every change it reports. */
export type TorrentQueue = {
  status: EngineStatus | null;
  torrents: TorrentView[];
  seedAll: boolean;
  sharedCount: number;
};

const ControlContext = createContext<TorrentControl | null>(null);
const QueueContext = createContext<TorrentQueue | null>(null);

/**
 * One subscription for the whole tool.
 *
 * The engine's state feeds two places that are nowhere near each other in the
 * tree — the paste field at the top of the page and the drawer pinned to the
 * bottom — and a second `EventSource` would mean a second server-side poll of
 * the engine and two snapshots drifting apart. A context makes the single
 * stream structural rather than a thing to remember: a consumer can only read
 * a provider, never open a stream of its own.
 *
 * It is published as two contexts because the two halves change at completely
 * different rates. The queue ticks with the engine's poll; the control surface
 * only changes when the engine appears or disappears. Handing the paste field
 * one object for both would re-render it, and the Motion layout animation on
 * that field, a little over once a second for its whole life.
 */
export function TorrentEngineProvider({ children }: { children: ReactNode }) {
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  const [engineError, setEngineError] = useState<string | null>(null);

  /** The last frame as it arrived, so an identical one can be dropped. */
  const lastFrame = useRef<string | null>(null);

  /** The engine has no push channel, so the server polls it and streams here. */
  useEffect(() => {
    const stream = new EventSource("/api/torrent/events");

    stream.onmessage = (event) => {
      // Polling means most frames are the previous one again, byte for byte.
      // Re-rendering the queue to say nothing changed is what this skips, and
      // with no torrents running that is every frame.
      if (event.data === lastFrame.current) return;
      lastFrame.current = event.data;

      const incoming: unknown = JSON.parse(event.data);
      if (
        incoming !== null &&
        typeof incoming === "object" &&
        "error" in incoming &&
        typeof incoming.error === "string"
      ) {
        setEngineError(incoming.error);
        setSnapshot(null);
        return;
      }
      setEngineError(null);
      setSnapshot(incoming as Snapshot);
    };

    return () => stream.close();
  }, []);

  const describe = useCallback(async (body: TorrentBody) => {
    const data = await post<{ preview: PreviewView }>(
      "/api/torrent/preview",
      body,
    );
    return data.preview;
  }, []);

  const add = useCallback(async (body: TorrentBody) => {
    await post<{ torrent: TorrentView }>("/api/torrent", body);
  }, []);

  const act = useCallback(
    async (action: TorrentAction, torrent: TorrentView) => {
      if (action === "forget") {
        const response = await fetch(`/api/torrent/${torrent.infoHash}`, {
          method: "DELETE",
        });
        if (!response.ok) {
          const data: unknown = await response.json().catch(() => null);
          throw new Error(errorMessage(data, "Could not remove it."));
        }
        return;
      }

      await post(
        `/api/torrent/${torrent.infoHash}/${action}`,
        action === "sharing"
          ? { sharing: !torrent.sharing }
          : { paused: !torrent.paused },
      );
    },
    [],
  );

  const setSeedAll = useCallback(async (value: boolean) => {
    await post("/api/torrent/settings", { seedAll: value });
  }, []);

  const control = useMemo<TorrentControl>(
    () => ({ engineError, describe, add, act, setSeedAll }),
    [engineError, describe, add, act, setSeedAll],
  );

  const queue = useMemo<TorrentQueue>(() => {
    const torrents = snapshot?.torrents ?? [];
    return {
      status: snapshot?.status ?? null,
      torrents,
      seedAll: snapshot?.status.seedAll ?? false,
      sharedCount: torrents.filter((torrent) => torrent.sharing).length,
    };
  }, [snapshot]);

  return (
    <ControlContext.Provider value={control}>
      <QueueContext.Provider value={queue}>{children}</QueueContext.Provider>
    </ControlContext.Provider>
  );
}

export function useTorrentControl(): TorrentControl {
  const control = useContext(ControlContext);
  if (control === null) {
    throw new Error(
      "useTorrentControl needs a TorrentEngineProvider above it.",
    );
  }
  return control;
}

export function useTorrentQueue(): TorrentQueue {
  const queue = useContext(QueueContext);
  if (queue === null) {
    throw new Error("useTorrentQueue needs a TorrentEngineProvider above it.");
  }
  return queue;
}
