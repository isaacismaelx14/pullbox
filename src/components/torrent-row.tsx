"use client";

import {
  ArrowDownIcon,
  ArrowUpIcon,
  CheckCircleIcon,
  PauseIcon,
  PlayIcon,
  ShareNetworkIcon,
  SpinnerGapIcon,
  TrashIcon,
  UsersIcon,
  WarningCircleIcon,
} from "@phosphor-icons/react";
import { useState } from "react";
import type { TorrentView } from "@/lib/torrent";
import { torrentEta, torrentPercent } from "@/lib/torrent";
import { formatBytes, formatDuration } from "@/lib/validate";
import { TorrentResult } from "./torrent-files";
import { ProgressBar } from "./ui";
import { useTorrentControl, type TorrentAction } from "./use-torrent-engine";

const STATE_LABELS: Record<TorrentView["state"], string> = {
  initializing: "Checking",
  live: "Running",
  paused: "Paused",
  error: "Failed",
};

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

/**
 * One torrent in the downloads queue, beside the ordinary download cards. It
 * reads the engine itself rather than taking its actions as props: there is
 * one engine per window, and threading four callbacks through the drawer only
 * to call the same four functions would be ceremony.
 */
export function TorrentRow({ torrent }: { torrent: TorrentView }) {
  const { act } = useTorrentControl();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const percent = torrentPercent(torrent);
  const eta = torrentEta(torrent);
  const active = !torrent.finished && !torrent.paused;

  async function run(action: TorrentAction) {
    setBusy(true);
    setError(null);
    try {
      await act(action, torrent);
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

      {/* Where it went and what is in it, above the swarm controls: once a
          torrent is finished, watching it is the point and sharing is the
          aside. */}
      <div className="mt-3">
        <TorrentResult torrent={torrent} />
      </div>

      <div className="mt-2 flex min-w-0 gap-2">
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
