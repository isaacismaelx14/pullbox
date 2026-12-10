"use client";

import {
  ArrowDownIcon,
  ArrowUpIcon,
  CaretDownIcon,
  CheckCircleIcon,
  FilesIcon,
  GearSixIcon,
  MagnetIcon,
  PauseIcon,
  PlayIcon,
  ProhibitIcon,
  ShareNetworkIcon,
  SpinnerGapIcon,
  TrashIcon,
  UploadSimpleIcon,
  UsersIcon,
  WarningCircleIcon,
} from "@phosphor-icons/react";
import { useCallback, useEffect, useRef, useState } from "react";
import type { PreviewView, Snapshot, TorrentView } from "@/lib/torrent";
import { torrentEta, torrentPercent } from "@/lib/torrent";
import { formatBytes, formatDuration } from "@/lib/validate";
import { Sheet } from "./sheet";
import { Field, IconButton, inputClass, ProgressBar } from "./ui";

/**
 * The one sentence this tool owes the user. Not a lecture and not buried: a
 * swarm is other people's upload, and taking from it without giving back has
 * consequences worth hearing once, in plain words.
 */
const FREELOADING =
  "Downloading without sharing takes from the swarm and gives nothing back: private trackers ban accounts for it, and on a public one it is freeloading.";

const STATE_LABELS: Record<TorrentView["state"], string> = {
  initializing: "Checking",
  live: "Running",
  paused: "Paused",
  error: "Failed",
};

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

async function readTorrentFile(file: File): Promise<string> {
  const buffer = await file.arrayBuffer();
  return toBase64(new Uint8Array(buffer));
}

/** What was pasted or dropped, in the shape the routes accept. */
type Body = { url: string } | { torrentBase64: string };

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

/* -------------------------------------------------------------------------- */
/* Sharing state                                                              */
/* -------------------------------------------------------------------------- */

/**
 * Whether anything is being uploaded stays on the page as one line. Only the
 * switch moved behind the gear: a setting is changed once and read every time,
 * so the reading is what earns a permanent place.
 */
function SharingStatus({
  seedAll,
  sharedCount,
  onOpenSettings,
}: {
  seedAll: boolean;
  sharedCount: number;
  onOpenSettings: () => void;
}) {
  const uploading = seedAll || sharedCount > 0;
  const label = seedAll
    ? "Sharing everything"
    : sharedCount > 0
      ? `Sharing ${sharedCount} ${sharedCount === 1 ? "torrent" : "torrents"}`
      : "Not sharing";

  return (
    <div
      role="group"
      aria-label="Sharing"
      className="flex min-w-0 items-center gap-2.5 border-b border-line pb-3"
    >
      <span aria-hidden className={uploading ? "text-accent" : "text-muted"}>
        {uploading ? (
          <ShareNetworkIcon size={16} weight="fill" />
        ) : (
          <ProhibitIcon size={16} />
        )}
      </span>
      <p className="min-w-0 flex-1 truncate text-[13px] font-medium text-ink">
        {label}
      </p>
      <IconButton label="Torrent settings" onClick={onOpenSettings}>
        <GearSixIcon size={16} />
      </IconButton>
    </div>
  );
}

/**
 * One switch, and the reason it matters. The copy lives beside the control it
 * explains instead of taking a block of the page it cannot be acted on from.
 */
function TorrentSettingsSheet({
  open,
  onClose,
  seedAll,
  disabled,
  onSeedAll,
  error,
}: {
  open: boolean;
  onClose: () => void;
  seedAll: boolean;
  disabled: boolean;
  onSeedAll: (value: boolean) => void;
  error: string | null;
}) {
  return (
    <Sheet
      open={open}
      onClose={onClose}
      title="Torrent settings"
      leading={
        <span aria-hidden className="text-muted">
          <GearSixIcon size={18} />
        </span>
      }
    >
      <div className="flex flex-col gap-4">
        <label className="flex cursor-pointer items-start gap-3 rounded-card border border-line bg-surface p-3.5">
          <input
            type="checkbox"
            checked={seedAll}
            disabled={disabled}
            onChange={(event) => onSeedAll(event.target.checked)}
            className="mt-0.5 size-4 shrink-0 accent-accent disabled:opacity-45"
          />
          <span className="min-w-0 flex-1">
            <span className="block text-[14px] font-medium text-ink">
              Share everything
            </span>
            <span className="mt-1 block text-[13px] leading-snug text-muted">
              {seedAll
                ? "Finished torrents stay in the swarm and upload to other people."
                : "Every torrent downloads, finishes and stops. Nothing is uploaded."}
            </span>
          </span>
        </label>

        <p className="rounded-control border border-dashed border-line p-3 text-[12.5px] leading-snug text-muted">
          {FREELOADING}
        </p>

        {error ? (
          <p role="alert" className="text-[13px] leading-snug text-danger">
            {error}
          </p>
        ) : null}
      </div>
    </Sheet>
  );
}

/* -------------------------------------------------------------------------- */
/* One torrent                                                                */
/* -------------------------------------------------------------------------- */

function StateMark({ torrent }: { torrent: TorrentView }) {
  if (torrent.state === "error") {
    return (
      <WarningCircleIcon size={15} weight="fill" className="text-danger" />
    );
  }
  if (torrent.finished) {
    return <CheckCircleIcon size={15} weight="fill" className="text-accent" />;
  }
  if (torrent.paused) return <PauseIcon size={15} className="text-muted" />;
  return (
    <SpinnerGapIcon size={15} className="text-muted motion-safe:animate-spin" />
  );
}

type Action = "sharing" | "paused" | "forget";

function TorrentRow({
  torrent,
  onAction,
}: {
  torrent: TorrentView;
  onAction: (action: Action, torrent: TorrentView) => Promise<void>;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const percent = torrentPercent(torrent);
  const eta = torrentEta(torrent);
  const active = !torrent.finished && !torrent.paused;

  async function run(action: Action) {
    setBusy(true);
    setError(null);
    try {
      await onAction(action, torrent);
    } catch (problem) {
      setError(
        problem instanceof Error ? problem.message : "That did not work.",
      );
    } finally {
      setBusy(false);
    }
  }

  return (
    <li className="rounded-card border border-line bg-surface p-3.5">
      <div className="flex min-w-0 items-start gap-2.5">
        <span className="mt-0.5 shrink-0">
          <StateMark torrent={torrent} />
        </span>

        <div className="min-w-0 flex-1">
          <p
            className="truncate text-[14px] font-medium text-ink"
            title={torrent.name}
          >
            {torrent.name}
          </p>
          <div className="mt-1 flex flex-wrap items-center gap-x-2.5 gap-y-1 text-[12.5px] text-muted">
            <span>{STATE_LABELS[torrent.state]}</span>
            <span className="font-mono">
              {formatBytes(torrent.progressBytes) || "0 B"}
              {torrent.totalBytes > 0
                ? ` of ${formatBytes(torrent.totalBytes)}`
                : ""}
            </span>
            {torrent.peers > 0 ? (
              <span className="flex items-center gap-1 font-mono">
                <UsersIcon size={13} aria-hidden />
                {torrent.peers}
              </span>
            ) : null}
          </div>
        </div>

        {/* The claim and its evidence in one place: this counter is the
            engine's own, so "not sharing" is checkable rather than asserted. */}
        <span
          className={[
            "shrink-0 rounded-[7px] px-2 py-1 font-mono text-[11.5px]",
            torrent.sharing
              ? "bg-accent text-accent-ink"
              : "bg-surface-2 text-muted",
          ].join(" ")}
          title={
            torrent.sharing
              ? "Shared: this torrent uploads to other peers."
              : "Not shared: this torrent cannot upload."
          }
        >
          {`↑ ${formatBytes(torrent.uploadedBytes) || "0 B"}`}
        </span>
      </div>

      {active ? (
        <div className="mt-3 flex flex-col gap-1.5">
          <ProgressBar
            percent={percent}
            indeterminate={torrent.state === "initializing"}
          />
          <div className="flex justify-between font-mono text-[12px] text-muted">
            <span>
              {percent !== null ? `${percent.toFixed(0)}%` : "Checking"}
              {eta !== null ? ` · ${formatDuration(eta)} left` : ""}
            </span>
            <span className="flex items-center gap-2.5">
              <span className="flex items-center gap-1">
                <ArrowDownIcon size={12} aria-hidden />
                {formatBytes(torrent.downloadBps) || "0 B"}/s
              </span>
              <span className="flex items-center gap-1">
                <ArrowUpIcon size={12} aria-hidden />
                {formatBytes(torrent.uploadBps) || "0 B"}/s
              </span>
            </span>
          </div>
        </div>
      ) : null}

      {torrent.error ? (
        <p className="mt-2.5 text-[13px] leading-snug text-danger">
          {torrent.error}
        </p>
      ) : null}
      {error ? (
        <p role="alert" className="mt-2.5 text-[13px] leading-snug text-danger">
          {error}
        </p>
      ) : null}

      <div className="mt-3 flex min-w-0 gap-2">
        <button
          type="button"
          onClick={() => void run("sharing")}
          disabled={busy}
          className={[
            "flex min-w-0 flex-1 items-center justify-center gap-2 rounded-control px-3 py-2 text-[13.5px] transition-colors disabled:opacity-45",
            torrent.sharing
              ? "bg-accent font-semibold text-accent-ink"
              : "border border-line font-medium text-ink hover:border-muted",
          ].join(" ")}
        >
          <ShareNetworkIcon
            size={15}
            weight={torrent.sharing ? "fill" : "regular"}
          />
          {torrent.sharing ? "Sharing" : "Share"}
        </button>

        <button
          type="button"
          onClick={() => void run("paused")}
          disabled={busy}
          aria-label={torrent.paused ? "Resume" : "Pause"}
          className="flex items-center justify-center rounded-control border border-line px-3 py-2 text-muted transition-colors hover:border-muted hover:text-ink disabled:opacity-45"
        >
          {torrent.paused ? (
            <PlayIcon size={15} weight="fill" />
          ) : (
            <PauseIcon size={15} weight="fill" />
          )}
        </button>

        <button
          type="button"
          onClick={() => void run("forget")}
          disabled={busy}
          aria-label="Remove from the list"
          title="Removes it from this list. The downloaded files stay on disk."
          className="flex items-center justify-center rounded-control border border-line px-3 py-2 text-muted transition-colors hover:border-danger hover:text-danger disabled:opacity-45"
        >
          <TrashIcon size={15} />
        </button>
      </div>
    </li>
  );
}

/* -------------------------------------------------------------------------- */
/* Preview                                                                    */
/* -------------------------------------------------------------------------- */

function PreviewCard({
  preview,
  busy,
  onStart,
  onDiscard,
}: {
  preview: PreviewView;
  busy: boolean;
  onStart: () => void;
  onDiscard: () => void;
}) {
  const [open, setOpen] = useState(false);

  return (
    <div className="rounded-card border border-line bg-surface p-3.5">
      <p className="text-[14px] font-medium text-ink" title={preview.name}>
        {preview.name}
      </p>
      <p className="mt-1 font-mono text-[12.5px] text-muted">
        {formatBytes(preview.totalBytes)} · {preview.files.length}{" "}
        {preview.files.length === 1 ? "file" : "files"}
      </p>
      <p
        className="mt-1 truncate text-[12.5px] text-muted"
        title={preview.outputDir}
      >
        Into {preview.outputDir}
      </p>

      <button
        type="button"
        onClick={() => setOpen((value) => !value)}
        aria-expanded={open}
        className="mt-2.5 flex items-center gap-1.5 text-[13px] text-muted transition-colors hover:text-ink"
      >
        <FilesIcon size={14} aria-hidden />
        {open ? "Hide files" : "Show files"}
        <CaretDownIcon
          size={12}
          weight="bold"
          aria-hidden
          className={`transition-transform duration-200 ${open ? "rotate-180" : ""}`}
        />
      </button>

      {/* 0fr to 1fr animates to the content's own height in pure CSS. Motion
          is kept away from layout here: it has failed at it in this repo. */}
      <div
        className="grid transition-[grid-template-rows] duration-300 ease-out motion-reduce:transition-none"
        style={{ gridTemplateRows: open ? "1fr" : "0fr" }}
      >
        <ul className="min-h-0 overflow-hidden">
          {preview.files.map((file) => (
            <li
              key={file.path}
              className="flex gap-3 pt-2 font-mono text-[12px] text-muted"
            >
              <span className="min-w-0 flex-1 truncate" title={file.path}>
                {file.path}
              </span>
              <span className="shrink-0">{formatBytes(file.bytes)}</span>
            </li>
          ))}
        </ul>
      </div>

      <div className="mt-3 flex gap-2">
        <button
          type="button"
          onClick={onStart}
          disabled={busy}
          className="flex flex-1 items-center justify-center gap-2 rounded-control bg-accent px-3 py-2 text-[13.5px] font-semibold text-accent-ink transition-transform active:scale-[0.98] disabled:opacity-45"
        >
          <ArrowDownIcon size={15} weight="bold" />
          Download
        </button>
        <button
          type="button"
          onClick={onDiscard}
          disabled={busy}
          className="rounded-control border border-line px-3 py-2 text-[13.5px] text-muted transition-colors hover:border-muted hover:text-ink disabled:opacity-45"
        >
          Cancel
        </button>
      </div>
    </div>
  );
}

/* -------------------------------------------------------------------------- */
/* Tool                                                                       */
/* -------------------------------------------------------------------------- */

export function Torrent() {
  const [link, setLink] = useState("");
  /** Held so "Download" does not resolve the same magnet a second time. */
  const [source, setSource] = useState<Body | null>(null);
  const [preview, setPreview] = useState<PreviewView | null>(null);
  const [pending, setPending] = useState(false);
  const [formError, setFormError] = useState<string | null>(null);
  const [panelError, setPanelError] = useState<string | null>(null);
  const [dragging, setDragging] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);

  const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  const [engineError, setEngineError] = useState<string | null>(null);

  const fileRef = useRef<HTMLInputElement>(null);

  /** The engine has no push channel, so the server polls it and streams here. */
  useEffect(() => {
    const stream = new EventSource("/api/torrent/events");

    stream.onmessage = (event) => {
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

  const describe = useCallback(async (body: Body) => {
    setPending(true);
    setFormError(null);
    try {
      const data = await post<{ preview: PreviewView }>(
        "/api/torrent/preview",
        body,
      );
      setPreview(data.preview);
    } catch (error) {
      setFormError(
        error instanceof Error ? error.message : "That did not work.",
      );
    } finally {
      setPending(false);
    }
  }, []);

  function submitLink(event: React.FormEvent) {
    event.preventDefault();
    const body: Body = { url: link.trim() };
    setSource(body);
    void describe(body);
  }

  async function acceptFile(file: File | null | undefined) {
    if (!file) return;
    if (!file.name.toLowerCase().endsWith(".torrent")) {
      setFormError("That is not a .torrent file.");
      return;
    }
    let body: Body;
    try {
      body = { torrentBase64: await readTorrentFile(file) };
    } catch {
      setFormError("That file could not be read.");
      return;
    }
    setSource(body);
    await describe(body);
  }

  async function start() {
    if (!source) return;
    setPending(true);
    setFormError(null);
    try {
      await post<{ torrent: TorrentView }>("/api/torrent", source);
      setPreview(null);
      setSource(null);
      setLink("");
      if (fileRef.current) fileRef.current.value = "";
    } catch (error) {
      setFormError(
        error instanceof Error ? error.message : "That did not work.",
      );
    } finally {
      setPending(false);
    }
  }

  async function act(action: Action, torrent: TorrentView) {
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
  }

  async function setSeedAll(value: boolean) {
    setPanelError(null);
    try {
      await post("/api/torrent/settings", { seedAll: value });
    } catch (error) {
      setPanelError(
        error instanceof Error ? error.message : "Could not change that.",
      );
    }
  }

  const torrents = snapshot?.torrents ?? [];
  const idle = torrents.length === 0 && preview === null;
  const seedAll = snapshot?.status.seedAll ?? false;
  const sharedCount = torrents.filter((torrent) => torrent.sharing).length;

  return (
    <div className="mx-auto flex w-full max-w-xl min-w-0 flex-1 flex-col gap-4 px-5 py-16 sm:px-8 sm:py-24">
      {idle ? (
        <div className="mb-1 flex flex-col gap-2">
          <h1 className="text-[34px] leading-[1.05] font-semibold tracking-tight text-ink sm:text-[42px]">
            Paste a magnet.
            <br />
            <span className="text-accent">Download only.</span>
          </h1>
          <p className="text-[14px] text-muted">
            Torrents finish and stop. Sharing is a button, not a default.
          </p>
        </div>
      ) : null}

      {engineError ? (
        <p
          role="alert"
          className="flex gap-2.5 rounded-card border border-dashed border-line px-3.5 py-3 text-[13px] leading-snug text-muted"
        >
          <WarningCircleIcon size={16} className="mt-px shrink-0" aria-hidden />
          {engineError}
        </p>
      ) : null}

      <SharingStatus
        seedAll={seedAll}
        sharedCount={sharedCount}
        onOpenSettings={() => setSettingsOpen(true)}
      />

      <TorrentSettingsSheet
        open={settingsOpen}
        onClose={() => setSettingsOpen(false)}
        seedAll={seedAll}
        disabled={engineError !== null}
        onSeedAll={(value) => void setSeedAll(value)}
        error={panelError}
      />

      <form onSubmit={submitLink} className="flex flex-col gap-3">
        <Field
          label="Magnet or .torrent link"
          htmlFor="torrent-link"
          hint="Nothing starts until you have seen what is inside."
          error={formError}
        >
          <div className="flex gap-2">
            <input
              id="torrent-link"
              type="text"
              value={link}
              onChange={(event) => setLink(event.target.value)}
              placeholder="magnet:?xt=urn:btih:…"
              spellCheck={false}
              autoComplete="off"
              disabled={pending}
              className={inputClass}
            />
            <button
              type="submit"
              disabled={pending || link.trim().length === 0}
              className="flex shrink-0 items-center gap-2 rounded-control bg-accent px-4 text-[14px] font-semibold text-accent-ink transition-transform active:scale-[0.98] disabled:opacity-45"
            >
              {pending ? (
                <SpinnerGapIcon
                  size={16}
                  className="motion-safe:animate-spin"
                />
              ) : (
                <MagnetIcon size={16} weight="bold" />
              )}
              Read
            </button>
          </div>
        </Field>

        <input
          ref={fileRef}
          id="torrent-file"
          type="file"
          accept=".torrent,application/x-bittorrent"
          className="sr-only"
          onChange={(event) => void acceptFile(event.target.files?.[0])}
        />
        <label
          htmlFor="torrent-file"
          onDragOver={(event) => {
            event.preventDefault();
            setDragging(true);
          }}
          onDragLeave={() => setDragging(false)}
          onDrop={(event) => {
            event.preventDefault();
            setDragging(false);
            void acceptFile(event.dataTransfer.files?.[0]);
          }}
          className={[
            "flex w-full cursor-pointer items-center justify-center gap-2 rounded-card border border-dashed px-6 py-5 text-center text-[13px] transition-colors",
            dragging
              ? "border-accent bg-surface text-ink"
              : "border-line text-muted hover:border-muted",
          ].join(" ")}
        >
          <UploadSimpleIcon size={16} aria-hidden />
          Or drop a .torrent file here
        </label>
      </form>

      {preview ? (
        <PreviewCard
          preview={preview}
          busy={pending}
          onStart={() => void start()}
          onDiscard={() => {
            setPreview(null);
            setSource(null);
          }}
        />
      ) : null}

      {torrents.length > 0 ? (
        <ul className="flex flex-col gap-2.5">
          {torrents.map((torrent) => (
            <TorrentRow
              key={torrent.infoHash}
              torrent={torrent}
              onAction={act}
            />
          ))}
        </ul>
      ) : null}

      {snapshot ? (
        <p
          className="truncate text-[12.5px] text-muted"
          title={snapshot.status.outputDir}
        >
          {snapshot.status.engine} {snapshot.status.version} · saving to{" "}
          {snapshot.status.outputDir}
        </p>
      ) : null}
    </div>
  );
}
