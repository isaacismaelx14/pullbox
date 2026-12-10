"use client";

import {
  CaretDownIcon,
  ListIcon,
  SpinnerGapIcon,
  SquaresFourIcon,
} from "@phosphor-icons/react";
import { AnimatePresence } from "motion/react";
import { useEffect, useState } from "react";
import type { JobView } from "@/lib/jobs";
import { isTerminal, JobCard, JobTile } from "./job-card";
import { SharingStatus, TorrentSettingsSheet } from "./torrent-sharing";
import { TorrentRow } from "./torrent-row";
import { useTorrentControl, useTorrentQueue } from "./use-torrent-engine";

const LAYOUTS = [
  { value: "grid", label: "Grid", Icon: SquaresFourIcon },
  { value: "list", label: "List", Icon: ListIcon },
] as const;

type Layout = (typeof LAYOUTS)[number]["value"];

/**
 * One queue for everything this app pulls down.
 *
 * A yt-dlp job and a torrent are different transfers of the same thing — a
 * file that is not here yet — so they are watched in the same place. They do
 * not share a layout: a job is a thumbnail and a torrent is a row with
 * controls on it, so the grid/list switch belongs to the jobs and the torrents
 * stay full width above them.
 */
export function DownloadsDrawer({
  jobs,
  open,
  onOpenChange,
  onRemoveJob,
}: {
  jobs: JobView[];
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onRemoveJob: (id: string) => void;
}) {
  const { torrents, seedAll, sharedCount, status } = useTorrentQueue();
  const { engineError, setSeedAll } = useTorrentControl();

  const [layout, setLayout] = useState<Layout>("grid");
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [settingsError, setSettingsError] = useState<string | null>(null);

  /** Anything covering the screen needs a way out that is not a mouse. */
  useEffect(() => {
    if (!open) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") onOpenChange(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, onOpenChange]);

  async function changeSeedAll(value: boolean) {
    setSettingsError(null);
    try {
      await setSeedAll(value);
    } catch (error) {
      setSettingsError(
        error instanceof Error ? error.message : "Could not change that.",
      );
    }
  }

  const running =
    jobs.filter((job) => !isTerminal(job)).length +
    torrents.filter(
      (torrent) =>
        !torrent.finished && !torrent.paused && torrent.state !== "error",
    ).length;
  const total = jobs.length + torrents.length;

  if (total === 0) return null;

  return (
    <>
      {/* Dims the page behind the open sheet. Always mounted and faded by
          CSS, because a full-screen layer that gets stuck mid-animation
          swallows every click underneath it. */}
      <div
        aria-hidden
        onClick={() => onOpenChange(false)}
        className={[
          "fixed inset-0 z-30 bg-canvas/60 backdrop-blur-sm transition-opacity duration-300 motion-reduce:transition-none",
          open ? "opacity-100" : "pointer-events-none opacity-0",
        ].join(" ")}
      />

      {/* sticky, not fixed. A fixed bar leaves the flow and therefore has
          no idea the footer exists, so it sits on top of it at the end of
          the page. Sticky stays in the flow: it hugs the bottom of the
          viewport while there is page below it, then parks in its natural
          place above the footer once you reach the end. */}
      <section className="sticky bottom-[var(--player-h)] z-40 border-t border-line bg-canvas/95 backdrop-blur-md">
        {/* The sharing line sits beside the disclosure rather than inside it:
            a button cannot contain the gear's button, and the state has to
            stay readable while the queue is closed. */}
        <div className="mx-auto flex w-full max-w-5xl items-center gap-2 px-5 sm:px-8">
          <button
            type="button"
            onClick={() => onOpenChange(!open)}
            aria-expanded={open}
            className="flex min-w-0 flex-1 items-center justify-between gap-3 py-3.5 text-left"
          >
            <span className="flex min-w-0 items-center gap-2 text-[13.5px] font-medium text-ink">
              Downloads
              <span className="rounded-full bg-surface-2 px-1.5 py-px font-mono text-[11px] text-muted">
                {total}
              </span>
              {running > 0 ? (
                <SpinnerGapIcon
                  size={14}
                  className="shrink-0 text-muted motion-safe:animate-spin"
                  aria-label={`${running} running`}
                />
              ) : null}
            </span>
            <CaretDownIcon
              size={16}
              className={[
                "shrink-0 text-muted transition-transform duration-300",
                open ? "rotate-180" : "",
              ].join(" ")}
            />
          </button>

          {torrents.length > 0 ? (
            <SharingStatus
              seedAll={seedAll}
              sharedCount={sharedCount}
              onOpenSettings={() => setSettingsOpen(true)}
            />
          ) : null}
        </div>

        {/* grid-template-rows 0fr to 1fr is the CSS way to animate to an
            automatic height. It measures nothing, so there is nothing to
            mis-measure: a Motion height animation here settled 24px short and
            clipped the last row of the list. */}
        <div
          className={[
            "grid transition-[grid-template-rows] duration-300 ease-out motion-reduce:transition-none",
            open ? "grid-rows-[1fr]" : "grid-rows-[0fr]",
          ].join(" ")}
        >
          <div className="overflow-hidden">
            {jobs.length > 0 ? (
              <div
                role="radiogroup"
                aria-label="Layout"
                className="mx-auto flex w-full max-w-5xl justify-end gap-1 border-t border-line px-5 py-2 sm:px-8"
              >
                {LAYOUTS.map(({ value, label, Icon }) => (
                  <button
                    key={value}
                    type="button"
                    role="radio"
                    aria-checked={layout === value}
                    aria-label={label}
                    onClick={() => setLayout(value)}
                    className={[
                      "flex items-center justify-center rounded-[8px] px-2 py-1.5 transition-colors",
                      layout === value
                        ? "bg-surface-2 text-ink"
                        : "text-muted hover:text-ink",
                    ].join(" ")}
                  >
                    <Icon
                      size={16}
                      weight={layout === value ? "fill" : "regular"}
                    />
                  </button>
                ))}
              </div>
            ) : null}

            {/* Its own scroll, so a long history never pushes the sheet
                past the top of the screen. The rule above it belongs to the
                layout switch when there is one, and to this when there is not. */}
            <div
              className={[
                "mx-auto flex max-h-[60vh] w-full max-w-5xl flex-col gap-2.5 overflow-y-auto px-5 pb-6 sm:px-8",
                jobs.length > 0 ? "pt-2" : "border-t border-line pt-3",
              ].join(" ")}
            >
              {torrents.length > 0 ? (
                <ul className="flex flex-col gap-2.5">
                  {torrents.map((torrent) => (
                    <TorrentRow key={torrent.infoHash} torrent={torrent} />
                  ))}
                </ul>
              ) : null}

              {jobs.length > 0 ? (
                <ul
                  className={
                    layout === "grid"
                      ? "grid grid-cols-2 gap-2.5 sm:grid-cols-4 lg:grid-cols-6"
                      : "flex flex-col gap-2.5"
                  }
                >
                  <AnimatePresence initial={false}>
                    {jobs.map((job) =>
                      layout === "grid" ? (
                        <JobTile
                          key={job.id}
                          job={job}
                          onRemoved={onRemoveJob}
                          onPlayed={() => onOpenChange(false)}
                        />
                      ) : (
                        <JobCard
                          key={job.id}
                          job={job}
                          onRemoved={onRemoveJob}
                          onPlayed={() => onOpenChange(false)}
                        />
                      ),
                    )}
                  </AnimatePresence>
                </ul>
              ) : null}
            </div>
          </div>
        </div>
      </section>

      <TorrentSettingsSheet
        open={settingsOpen}
        onClose={() => setSettingsOpen(false)}
        seedAll={seedAll}
        disabled={engineError !== null}
        onSeedAll={(value) => void changeSeedAll(value)}
        /* The engine being down is why the switch is disabled, so it is the
           message to show when nothing else has failed. */
        error={settingsError ?? engineError}
        status={status}
      />
    </>
  );
}
