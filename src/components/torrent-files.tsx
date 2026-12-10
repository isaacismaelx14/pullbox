"use client";

import {
  FilesIcon,
  FilmSlateIcon,
  FolderOpenIcon,
  MusicNoteIcon,
  PlayIcon,
} from "@phosphor-icons/react";
import { useCallback, useEffect, useState } from "react";
import type { TorrentView } from "@/lib/torrent";
import type { TorrentMediaFile } from "@/lib/torrent-files";
import { formatBytes } from "@/lib/validate";
import { Sheet } from "./sheet";
import { Skeleton } from "./ui";
import { usePlayer } from "./video-player";

/**
 * What a torrent left on disk, as a piece of UI that can be dropped anywhere a
 * `TorrentView` is in hand — the torrent tool today, the downloads queue next.
 * It owns its own fetching, its own sheet and its own errors, and it knows
 * nothing about the layout it is mounted in.
 *
 * Until this existed a finished torrent was a row of numbers: the files were
 * on disk, under a path the app never showed, with no way to open or play
 * them. Everything here answers one of those two questions.
 */

/* -------------------------------------------------------------------------- */
/* Reading the server's answer                                               */
/* -------------------------------------------------------------------------- */

function readError(data: unknown, fallback: string): string {
  return data !== null &&
    typeof data === "object" &&
    "error" in data &&
    typeof data.error === "string"
    ? data.error
    : fallback;
}

/**
 * Checked field by field rather than asserted: this crosses a process
 * boundary, and a wrong shape should mean "no files" instead of a render that
 * throws halfway down the list.
 */
function readFiles(data: unknown): TorrentMediaFile[] {
  if (data === null || typeof data !== "object" || !("files" in data))
    return [];
  if (!Array.isArray(data.files)) return [];
  const items: unknown[] = data.files;

  const files: TorrentMediaFile[] = [];
  for (const item of items) {
    if (item === null || typeof item !== "object") continue;
    if (
      "token" in item &&
      typeof item.token === "string" &&
      "path" in item &&
      typeof item.path === "string" &&
      "name" in item &&
      typeof item.name === "string" &&
      "bytes" in item &&
      typeof item.bytes === "number" &&
      "kind" in item &&
      (item.kind === "video" || item.kind === "audio")
    ) {
      files.push({
        token: item.token,
        path: item.path,
        name: item.name,
        bytes: item.bytes,
        kind: item.kind,
      });
    }
  }
  return files;
}

/** The folder a file sits in, or nothing when it sits at the top level. */
function folderOf(relative: string): string | null {
  const cut = relative.lastIndexOf("/");
  return cut > 0 ? relative.slice(0, cut) : null;
}

/* -------------------------------------------------------------------------- */
/* Reveal                                                                     */
/* -------------------------------------------------------------------------- */

/**
 * Opens the torrent's folder in the file manager, the same request the
 * downloads and compression cards make for theirs.
 */
export function useTorrentReveal(infoHash: string) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const reveal = useCallback(async () => {
    setBusy(true);
    setError(null);
    try {
      const response = await fetch(`/api/torrent/${infoHash}/reveal`, {
        method: "POST",
      });
      if (!response.ok) {
        const data: unknown = await response.json().catch(() => null);
        throw new Error(readError(data, "Could not open that folder."));
      }
    } catch (problem) {
      setError(
        problem instanceof Error ? problem.message : "Something went wrong.",
      );
    } finally {
      setBusy(false);
    }
  }, [infoHash]);

  return { reveal, busy, error };
}

function RevealButton({
  busy,
  primary,
  onClick,
}: {
  busy: boolean;
  /** The one emphasised control in its view, or a quiet one beside it. */
  primary: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      disabled={busy}
      className={[
        "flex min-w-0 flex-1 items-center justify-center gap-2 rounded-control px-3 py-2.5 text-[13.5px] transition-colors disabled:opacity-45",
        primary
          ? "bg-accent font-semibold text-accent-ink transition-transform active:scale-[0.98]"
          : "border border-line font-medium text-ink hover:border-muted",
      ].join(" ")}
    >
      <FolderOpenIcon size={16} weight={primary ? "bold" : "regular"} />
      Show in Finder
    </button>
  );
}

/* -------------------------------------------------------------------------- */
/* The file list                                                              */
/* -------------------------------------------------------------------------- */

export function TorrentFileList({
  infoHash,
  finished,
  onPlayed,
}: {
  infoHash: string;
  /** Changes only the wording of the empty state, never what is listed. */
  finished: boolean;
  /** Called after a play starts, so a layer over this list can step aside. */
  onPlayed?: () => void;
}) {
  const [files, setFiles] = useState<TorrentMediaFile[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const { play: openPlayer } = usePlayer();

  // Read once per mount. The caller remounts this with a key to refresh,
  // rather than this effect reaching for state it does not own.
  useEffect(() => {
    const controller = new AbortController();

    fetch(`/api/torrent/${infoHash}/files`, {
      signal: controller.signal,
      cache: "no-store",
    })
      .then(async (response) => {
        const data: unknown = await response.json().catch(() => null);
        if (!response.ok) {
          throw new Error(readError(data, "Could not read that folder."));
        }
        return readFiles(data);
      })
      .then(setFiles)
      .catch((problem: unknown) => {
        if (problem instanceof Error && problem.name === "AbortError") return;
        setError(
          problem instanceof Error
            ? problem.message
            : "Could not read that folder.",
        );
      });

    return () => controller.abort();
  }, [infoHash]);

  /**
   * Both video and audio open in the viewer, not in the music bar. The bar is
   * the music library's: it streams `/api/jobs/<id>` and looks covers and
   * lyrics up by job id, none of which can address a file inside a torrent's
   * folder. Teaching it to is a change to the music registry, not to this.
   */
  function play(file: TorrentMediaFile) {
    openPlayer({
      kind: "torrent",
      id: `${infoHash}/files/${file.token}`,
      title: file.name,
      fileName: file.name,
    });
    onPlayed?.();
  }

  if (error) {
    return (
      <p role="alert" className="text-[13px] leading-snug text-danger">
        {error}
      </p>
    );
  }

  if (files === null) {
    return (
      <ul
        aria-busy="true"
        aria-label="Reading the folder"
        className="flex flex-col gap-2"
      >
        {[0, 1, 2].map((row) => (
          <li key={row}>
            <Skeleton className="h-12 w-full" />
          </li>
        ))}
      </ul>
    );
  }

  if (files.length === 0) {
    return (
      <p className="text-[13px] leading-snug text-muted">
        {finished
          ? "Nothing in this folder can be played here. Open it in Finder to see what came down."
          : "No playable file yet. They appear here as the torrent writes them."}
      </p>
    );
  }

  return (
    <ul className="flex flex-col gap-1.5">
      {files.map((file) => {
        const folder = folderOf(file.path);
        return (
          <li key={file.token}>
            <button
              type="button"
              onClick={() => play(file)}
              aria-label={`Play ${file.name}`}
              className="group flex w-full min-w-0 items-center gap-3 rounded-control border border-line bg-surface px-3 py-3 text-left transition-colors hover:border-muted"
            >
              <span aria-hidden className="shrink-0 text-muted">
                {file.kind === "audio" ? (
                  <MusicNoteIcon size={16} />
                ) : (
                  <FilmSlateIcon size={16} />
                )}
              </span>

              <span className="min-w-0 flex-1">
                <span className="block truncate text-[13.5px] text-ink">
                  {file.name}
                </span>
                {folder ? (
                  <span
                    className="block truncate font-mono text-[11.5px] text-muted"
                    title={file.path}
                  >
                    {folder}
                  </span>
                ) : null}
              </span>

              <span className="shrink-0 font-mono text-[12px] text-muted">
                {formatBytes(file.bytes)}
              </span>
              <span
                aria-hidden
                className="shrink-0 text-muted transition-colors group-hover:text-accent group-focus-visible:text-accent"
              >
                <PlayIcon size={15} weight="fill" />
              </span>
            </button>
          </li>
        );
      })}
    </ul>
  );
}

/* -------------------------------------------------------------------------- */
/* The sheet                                                                  */
/* -------------------------------------------------------------------------- */

/**
 * The list over the page rather than inside the card: a torrent is a folder,
 * often a long one, and a season of episodes pushed into a row would bury the
 * rest of the queue. Mount it with a `key` that changes per opening — the list
 * reads the folder when it mounts, so a new key is how it is refreshed.
 */
export function TorrentFilesSheet({
  torrent,
  open,
  onClose,
}: {
  torrent: TorrentView;
  open: boolean;
  onClose: () => void;
}) {
  const { reveal, busy, error } = useTorrentReveal(torrent.infoHash);

  return (
    <Sheet
      open={open}
      onClose={onClose}
      title={torrent.name}
      subtitle={torrent.outputDir}
      leading={
        <span aria-hidden className="text-muted">
          <FilesIcon size={18} />
        </span>
      }
      footer={
        <div className="flex flex-col gap-2">
          <RevealButton
            busy={busy}
            primary={false}
            onClick={() => void reveal()}
          />
          {error ? (
            <p role="alert" className="text-[13px] leading-snug text-danger">
              {error}
            </p>
          ) : null}
        </div>
      }
    >
      <TorrentFileList
        infoHash={torrent.infoHash}
        finished={torrent.finished}
        onPlayed={onClose}
      />
    </Sheet>
  );
}

/* -------------------------------------------------------------------------- */
/* The drop-in                                                                */
/* -------------------------------------------------------------------------- */

/**
 * Everything a finished torrent owes the user, in one element: where it went,
 * and how to watch it. Takes a `TorrentView` and nothing else, so it can hang
 * off any card that has one.
 */
export function TorrentResult({ torrent }: { torrent: TorrentView }) {
  const { reveal, busy, error } = useTorrentReveal(torrent.infoHash);
  const [open, setOpen] = useState(false);
  /**
   * Zero until the sheet has been opened once, so a long list of torrents does
   * not read a folder each on mount. Bumped on every opening, which remounts
   * the sheet and with it the list that reads the folder.
   */
  const [session, setSession] = useState(0);

  return (
    <div className="flex min-w-0 flex-col gap-2">
      <div className="flex min-w-0 flex-wrap gap-2">
        {/* While it downloads there is nothing to play, so the only thing
            offered is the folder. */}
        {torrent.finished ? (
          <button
            type="button"
            onClick={() => {
              setSession((count) => count + 1);
              setOpen(true);
            }}
            className="flex min-w-0 flex-1 items-center justify-center gap-2 rounded-control bg-accent px-3 py-2.5 text-[13.5px] font-semibold text-accent-ink transition-transform active:scale-[0.98]"
          >
            <PlayIcon size={15} weight="fill" />
            Files
          </button>
        ) : null}

        <RevealButton
          busy={busy}
          primary={!torrent.finished}
          onClick={() => void reveal()}
        />
      </div>

      {error ? (
        <p role="alert" className="text-[13px] leading-snug text-danger">
          {error}
        </p>
      ) : null}

      {session > 0 ? (
        <TorrentFilesSheet
          key={session}
          torrent={torrent}
          open={open}
          onClose={() => setOpen(false)}
        />
      ) : null}
    </div>
  );
}
