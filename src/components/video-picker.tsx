import { FilmSlateIcon, UploadSimpleIcon, XIcon } from "@phosphor-icons/react";
import { useState } from "react";
import { VIDEO_ACCEPT } from "@/lib/video-file";

/** Where a video is handed to a tool, by dropping it or by browsing for it. */
export function VideoDropzone({
  id,
  onPick,
}: {
  id: string;
  onPick: (file: File) => void;
}) {
  const [dragging, setDragging] = useState(false);

  return (
    <>
      <input
        id={id}
        type="file"
        accept={VIDEO_ACCEPT}
        className="peer sr-only"
        onChange={(event) => {
          const file = event.target.files?.[0];
          if (file) onPick(file);
        }}
      />
      <label
        htmlFor={id}
        onDragOver={(event) => {
          event.preventDefault();
          setDragging(true);
        }}
        onDragLeave={() => setDragging(false)}
        onDrop={(event) => {
          event.preventDefault();
          setDragging(false);
          const file = event.dataTransfer.files?.[0];
          if (file) onPick(file);
        }}
        className={[
          "flex w-full cursor-pointer flex-col items-center justify-center gap-2 rounded-card border border-dashed px-6 py-16 text-center transition-colors peer-focus-visible:border-accent",
          dragging
            ? "border-accent bg-surface"
            : "border-line bg-surface hover:border-muted",
        ].join(" ")}
      >
        <UploadSimpleIcon size={26} className="text-muted" aria-hidden />
        <span className="text-[15px] font-medium text-ink">
          Drop a video here
        </span>
        <span className="text-[13px] text-muted">
          Or click to browse. Up to 4 GB, stays on this machine.
        </span>
      </label>
    </>
  );
}

/**
 * The picked file, playing from the moment it is picked and long before the
 * server has seen a byte of it. Key it by `url`, so a new file starts clean.
 */
export function VideoPreview({
  url,
  name,
  onRemove,
}: {
  url: string;
  name: string;
  onRemove: () => void;
}) {
  /** The webview opens MP4 and MOV. An MKV would sit here as a dead black box. */
  const [unplayable, setUnplayable] = useState(false);

  return (
    <div className="overflow-hidden rounded-card border border-line bg-surface">
      {unplayable ? null : (
        <video
          src={url}
          controls
          playsInline
          preload="metadata"
          onError={() => setUnplayable(true)}
          className="block max-h-[52vh] w-full border-b border-line bg-canvas"
        />
      )}
      <div className="flex items-center gap-3 px-3.5 py-2.5">
        <FilmSlateIcon size={16} className="shrink-0 text-muted" aria-hidden />
        <div className="min-w-0 flex-1">
          <p className="truncate text-[13.5px] text-ink" title={name}>
            {name}
          </p>
          {unplayable ? (
            <p className="text-[12.5px] leading-snug text-muted">
              This window cannot preview that format. It can still work on it.
            </p>
          ) : null}
        </div>
        <button
          type="button"
          onClick={onRemove}
          aria-label="Remove this video"
          className="shrink-0 rounded-[8px] p-1.5 text-muted transition-colors hover:bg-surface-2 hover:text-ink"
        >
          <XIcon size={16} weight="bold" />
        </button>
      </div>
    </div>
  );
}
