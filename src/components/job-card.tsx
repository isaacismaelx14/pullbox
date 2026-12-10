"use client";

import {
  CheckCircleIcon,
  ClockIcon,
  FileIcon,
  FolderOpenIcon,
  InstagramLogoIcon,
  PinterestLogoIcon,
  PlayIcon,
  SpinnerGapIcon,
  TrashIcon,
  WarningCircleIcon,
  TiktokLogoIcon,
  XLogoIcon,
  YoutubeLogoIcon,
} from "@phosphor-icons/react";
import { motion, useReducedMotion } from "motion/react";
import { useState } from "react";
import type { JobView } from "@/lib/jobs";
import type { Source } from "@/lib/validate";
import {
  formatBytes,
  formatDuration,
  isPlayableFile,
  SOURCE_NAMES,
} from "@/lib/validate";
import { ProgressBar } from "./ui";
import { usePlayer } from "./video-player";

const LABELS: Record<JobView["status"], string> = {
  queued: "Queued",
  downloading: "Downloading",
  processing: "Processing",
  done: "Ready",
  error: "Failed",
  canceled: "Canceled",
};

/** Typed as a full record, so adding a Source fails here instead of at use. */
const SOURCE_ICONS: Record<Source, typeof YoutubeLogoIcon> = {
  youtube: YoutubeLogoIcon,
  pinterest: PinterestLogoIcon,
  instagram: InstagramLogoIcon,
  tiktok: TiktokLogoIcon,
  x: XLogoIcon,
};

function StatusMark({ status }: { status: JobView["status"] }) {
  if (status === "done") {
    return <CheckCircleIcon size={16} weight="fill" className="text-accent" />;
  }
  if (status === "error" || status === "canceled") {
    return (
      <WarningCircleIcon size={16} weight="fill" className="text-danger" />
    );
  }
  if (status === "queued") {
    return <ClockIcon size={16} className="text-muted" />;
  }
  return (
    <SpinnerGapIcon size={16} className="text-muted motion-safe:animate-spin" />
  );
}

/** Folders adopted from disk have no known origin, so they simply say nothing. */
function SourceMark({ source }: { source: JobView["source"] }) {
  if (!source) return null;
  const Icon = SOURCE_ICONS[source];
  return <Icon size={14} weight="fill" aria-label={SOURCE_NAMES[source]} />;
}

/** Shared by both views, so the two never drift apart in behaviour. */
function useJobActions(
  job: JobView,
  onRemoved: (id: string) => void,
  onPlayed?: () => void,
) {
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const { play: openPlayer } = usePlayer();

  // A zip of images or a bare picture has nothing to play, so it offers nothing.
  const playable = job.status === "done" && isPlayableFile(job.fileName);

  function play() {
    openPlayer({
      kind: "job",
      id: job.id,
      title: job.music?.track ?? job.title,
      // The provider reads this to send a song to the bar, not the overlay.
      fileName: job.fileName,
      artist: job.music?.artist ?? null,
    });
    // Lets the list that owns this card step aside — the downloads drawer
    // sits exactly where the music bar appears.
    onPlayed?.();
  }

  async function reveal() {
    setBusy(true);
    setActionError(null);
    try {
      const res = await fetch(`/api/jobs/${job.id}/reveal`, { method: "POST" });
      if (!res.ok) {
        const data = await res.json().catch(() => ({}));
        throw new Error(data.error ?? "Could not open that folder.");
      }
    } catch (err) {
      setActionError(
        err instanceof Error ? err.message : "Something went wrong.",
      );
    } finally {
      setBusy(false);
    }
  }

  async function remove() {
    setBusy(true);
    setActionError(null);
    try {
      const res = await fetch(`/api/jobs/${job.id}`, { method: "DELETE" });
      if (!res.ok) {
        const data = await res.json().catch(() => ({}));
        throw new Error(data.error ?? "Could not delete that file.");
      }
      onRemoved(job.id);
    } catch (err) {
      setActionError(
        err instanceof Error ? err.message : "Something went wrong.",
      );
      setBusy(false);
    }
  }

  return { busy, actionError, reveal, remove, play, playable };
}

export function JobCard({
  job,
  onRemoved,
  onPlayed,
}: {
  job: JobView;
  onRemoved: (id: string) => void;
  /** Called after a play starts, so a list can collapse itself. */
  onPlayed?: () => void;
}) {
  const reduce = useReducedMotion();
  const { busy, actionError, reveal, remove, play, playable } = useJobActions(
    job,
    onRemoved,
    onPlayed,
  );

  const active = job.status === "downloading" || job.status === "processing";
  const transferred = formatBytes(job.downloadedBytes);
  const total = formatBytes(job.totalBytes);

  return (
    <motion.li
      layout={!reduce}
      initial={reduce ? false : { opacity: 0, y: 8 }}
      animate={{ opacity: 1, y: 0 }}
      exit={reduce ? { opacity: 0 } : { opacity: 0, y: -6 }}
      transition={{ duration: 0.28, ease: [0.16, 1, 0.3, 1] }}
      className="border-line bg-surface rounded-card border p-3.5"
    >
      <div className="flex gap-3">
        {job.thumbnail ? (
          // Thumbnails come from several CDN hosts, so a plain img avoids
          // whitelisting every possible remote pattern.
          // eslint-disable-next-line @next/next/no-img-element
          <img
            src={job.thumbnail}
            alt=""
            loading="lazy"
            className="bg-surface-2 h-12 w-20 shrink-0 rounded-[8px] object-cover"
          />
        ) : null}

        <div className="min-w-0 flex-1">
          <p
            className="text-ink truncate text-[14px] font-medium"
            title={job.title}
          >
            {job.title}
          </p>
          <div className="text-muted mt-1 flex items-center gap-1.5 text-[12.5px]">
            <SourceMark source={job.source} />
            <StatusMark status={job.status} />
            <span>{LABELS[job.status]}</span>
            {job.clip ? (
              <span className="font-mono">
                {formatDuration(job.clip.start)} to{" "}
                {formatDuration(job.clip.end)}
              </span>
            ) : null}
            {job.status === "done" && job.fileSize ? (
              <span className="font-mono">{formatBytes(job.fileSize)}</span>
            ) : null}
          </div>
        </div>
      </div>

      {active ? (
        <div className="mt-3 flex flex-col gap-1.5">
          <ProgressBar
            percent={job.percent}
            indeterminate={job.status === "processing"}
          />
          <div className="text-muted flex justify-between font-mono text-[12px]">
            <span>
              {job.percent !== null ? `${job.percent.toFixed(0)}%` : "Working"}
              {transferred && total ? ` · ${transferred} of ${total}` : ""}
            </span>
            <span>
              {job.speed ? `${formatBytes(job.speed)}/s` : ""}
              {job.eta ? ` · ${formatDuration(job.eta)} left` : ""}
            </span>
          </div>
        </div>
      ) : null}

      {job.status === "error" && job.error ? (
        <p className="text-danger mt-2.5 text-[13px] leading-snug">
          {job.error}
        </p>
      ) : null}

      {actionError ? (
        <p role="alert" className="text-danger mt-2.5 text-[13px] leading-snug">
          {actionError}
        </p>
      ) : null}

      {/* The file is already on disk, so the primary action points at it rather
          than handing the browser a second copy. */}
      {!active ? (
        <div className="mt-3 flex min-w-0 gap-2">
          {playable ? (
            <button
              type="button"
              onClick={play}
              className="border-line text-ink hover:border-muted rounded-control flex min-w-0 items-center justify-center gap-2 border px-3 py-2 text-[13.5px] font-medium transition-colors"
            >
              <PlayIcon size={15} weight="fill" />
              Play
            </button>
          ) : null}
          {job.status === "done" ? (
            <button
              type="button"
              onClick={reveal}
              disabled={busy}
              className="bg-accent text-accent-ink rounded-control flex flex-1 items-center justify-center gap-2 px-3 py-2 text-[13.5px] font-semibold transition-transform active:scale-[0.98] disabled:opacity-45"
            >
              <FolderOpenIcon size={16} weight="bold" />
              Show in Finder
            </button>
          ) : null}
          <button
            type="button"
            onClick={remove}
            disabled={busy}
            aria-label="Delete this download"
            className={[
              "rounded-control border-line text-muted hover:text-danger hover:border-danger flex items-center justify-center border px-3 py-2 transition-colors disabled:opacity-45",
              job.status === "done" ? "" : "flex-1 gap-2 text-[13.5px]",
            ].join(" ")}
          >
            <TrashIcon size={16} />
            {job.status === "done" ? null : "Remove"}
          </button>
        </div>
      ) : null}
    </motion.li>
  );
}

/** The same job, sized for a wall of thumbnails rather than a reading list. */
export function JobTile({
  job,
  onRemoved,
  onPlayed,
}: {
  job: JobView;
  onRemoved: (id: string) => void;
  /** Called after a play starts, so a list can collapse itself. */
  onPlayed?: () => void;
}) {
  const reduce = useReducedMotion();
  const { busy, actionError, reveal, remove, play, playable } = useJobActions(
    job,
    onRemoved,
    onPlayed,
  );
  const active = job.status === "downloading" || job.status === "processing";

  return (
    <motion.li
      layout={!reduce}
      initial={reduce ? false : { opacity: 0, scale: 0.97 }}
      animate={{ opacity: 1, scale: 1 }}
      exit={reduce ? { opacity: 0 } : { opacity: 0, scale: 0.97 }}
      transition={{ duration: 0.24, ease: [0.16, 1, 0.3, 1] }}
      className="border-line bg-surface rounded-card overflow-hidden border"
    >
      <div className="bg-surface-2 relative aspect-square">
        {job.thumbnail ? (
          // eslint-disable-next-line @next/next/no-img-element
          <img
            src={job.thumbnail}
            alt=""
            loading="lazy"
            className="absolute inset-0 h-full w-full object-cover"
          />
        ) : (
          <FileIcon
            size={22}
            className="text-muted absolute top-1/2 left-1/2 -translate-x-1/2 -translate-y-1/2"
          />
        )}

        <span className="bg-canvas/75 text-muted absolute top-1.5 left-1.5 flex items-center gap-1 rounded-[6px] px-1.5 py-0.5">
          <SourceMark source={job.source} />
          <StatusMark status={job.status} />
        </span>

        {job.status === "done" && job.fileSize ? (
          <span className="bg-canvas/75 text-muted absolute right-1.5 bottom-1.5 rounded-[6px] px-1.5 py-px font-mono text-[10px]">
            {formatBytes(job.fileSize)}
          </span>
        ) : null}

        {/* The picture is the obvious thing to click, so it is the button.
            Laid over the badges, which are decoration, not controls. */}
        {playable ? (
          <button
            type="button"
            onClick={play}
            aria-label={`Play ${job.title}`}
            className="group absolute inset-0 flex items-center justify-center"
          >
            <span className="bg-canvas/75 text-ink rounded-full p-2.5 opacity-0 transition-opacity duration-200 group-hover:opacity-100 group-focus-visible:opacity-100 motion-reduce:transition-none">
              <PlayIcon size={18} weight="fill" />
            </span>
          </button>
        ) : null}
      </div>

      <div className="flex flex-col gap-2 p-2">
        <p className="text-ink truncate text-[12.5px]" title={job.title}>
          {job.title}
        </p>

        {active ? (
          <ProgressBar
            percent={job.percent}
            indeterminate={job.status === "processing"}
          />
        ) : (
          <div className="flex min-w-0 gap-1.5">
            {playable ? (
              <button
                type="button"
                onClick={play}
                aria-label="Play"
                className="border-line text-ink hover:border-muted flex min-w-0 items-center justify-center rounded-[8px] border px-2.5 py-1.5 transition-colors"
              >
                <PlayIcon size={15} weight="fill" />
              </button>
            ) : null}
            {job.status === "done" ? (
              <button
                type="button"
                onClick={reveal}
                disabled={busy}
                aria-label="Show in Finder"
                className="bg-accent text-accent-ink rounded-[8px] flex flex-1 items-center justify-center py-1.5 transition-transform active:scale-[0.98] disabled:opacity-45"
              >
                <FolderOpenIcon size={15} weight="bold" />
              </button>
            ) : null}
            <button
              type="button"
              onClick={remove}
              disabled={busy}
              aria-label="Delete this download"
              className={[
                "border-line text-muted hover:text-danger hover:border-danger flex items-center justify-center rounded-[8px] border py-1.5 transition-colors disabled:opacity-45",
                job.status === "done" ? "px-2.5" : "flex-1",
              ].join(" ")}
            >
              <TrashIcon size={15} />
            </button>
          </div>
        )}

        {actionError ? (
          <p role="alert" className="text-danger text-[11.5px] leading-snug">
            {actionError}
          </p>
        ) : null}
      </div>
    </motion.li>
  );
}
