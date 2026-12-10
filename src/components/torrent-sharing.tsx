"use client";

import {
  GearSixIcon,
  ProhibitIcon,
  ShareNetworkIcon,
} from "@phosphor-icons/react";
import { Sheet } from "./sheet";
import { IconButton } from "./ui";

/**
 * The one sentence this tool owes the user. Not a lecture and not buried: a
 * swarm is other people's upload, and taking from it without giving back has
 * consequences worth hearing once, in plain words.
 */
const FREELOADING =
  "Downloading without sharing takes from the swarm and gives nothing back: private trackers ban accounts for it, and on a public one it is freeloading.";

/**
 * Whether anything is being uploaded stays on screen as one line. Only the
 * switch sits behind the gear: a setting is changed once and read every time,
 * so the reading is what earns a permanent place.
 *
 * Sized for the downloads drawer's header row, which is why the label
 * truncates rather than growing: at 320px it shares that row with the queue
 * count and the disclosure caret.
 */
export function SharingStatus({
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
      className="flex min-w-0 shrink items-center gap-2"
    >
      <span
        aria-hidden
        className={uploading ? "shrink-0 text-accent" : "shrink-0 text-muted"}
      >
        {uploading ? (
          <ShareNetworkIcon size={16} weight="fill" />
        ) : (
          <ProhibitIcon size={16} />
        )}
      </span>
      <p className="min-w-0 truncate text-[13px] font-medium text-ink">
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
export function TorrentSettingsSheet({
  open,
  onClose,
  seedAll,
  disabled,
  onSeedAll,
  error,
  status,
}: {
  open: boolean;
  onClose: () => void;
  seedAll: boolean;
  disabled: boolean;
  onSeedAll: (value: boolean) => void;
  error: string | null;
  /** Which engine is running and where it writes. Null until it has answered. */
  status: { engine: string; version: string; outputDir: string } | null;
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

        {status ? (
          <p
            className="truncate text-[12.5px] text-muted"
            title={status.outputDir}
          >
            {status.engine} {status.version} · saving to {status.outputDir}
          </p>
        ) : null}

        {error ? (
          <p role="alert" className="text-[13px] leading-snug text-danger">
            {error}
          </p>
        ) : null}
      </div>
    </Sheet>
  );
}
