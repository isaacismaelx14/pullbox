"use client";

import { ArrowDownIcon, CaretDownIcon, FilesIcon } from "@phosphor-icons/react";
import { useState } from "react";
import type { PreviewView } from "@/lib/torrent";
import { formatBytes } from "@/lib/validate";

/**
 * What a magnet or a .torrent turns out to contain, before anything is
 * started. A torrent is opaque until it is resolved, so this is the step that
 * keeps "paste a link" from meaning "download whatever this is".
 */
export function TorrentPreviewCard({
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
