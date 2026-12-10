"use client";

import {
  ArrowsInSimpleIcon,
  FilmSlateIcon,
  FolderOpenIcon,
  PlayIcon,
  ScissorsIcon,
  SpinnerGapIcon,
  TrashIcon,
  UploadSimpleIcon,
  WarningCircleIcon,
  XIcon,
} from "@phosphor-icons/react";
import { useCallback, useEffect, useRef, useState } from "react";
import type { CompressJobView } from "@/lib/compress";
import {
  estimateBytes,
  HEIGHT_CAPS,
  presetsFor,
  sourceCaveat,
  type Analysis,
} from "@/lib/compress-presets";
import {
  formatBytes,
  formatDuration,
  heightLabel,
  maskTimecode,
  parseTimecode,
} from "@/lib/validate";
import { Field, inputClass, Segmented } from "./ui";
import { ProgressBar } from "./ui";
import { usePlayer } from "./video-player";

const MAX_UPLOAD_BYTES = 4 * 1024 * 1024 * 1024;

/** Names ffmpeg is happy with, used when the browser reports no MIME type. */
const EXTENSION_TYPES: Record<string, string> = {
  ".mp4": "video/mp4",
  ".m4v": "video/mp4",
  ".mov": "video/quicktime",
  ".mkv": "video/x-matroska",
  ".webm": "video/webm",
  ".avi": "video/x-msvideo",
  ".mpg": "video/mpeg",
  ".mpeg": "video/mpeg",
  ".ts": "video/mp2t",
  ".wmv": "video/x-ms-wmv",
  ".flv": "video/x-flv",
  ".3gp": "video/3gpp",
  ".ogv": "video/ogg",
};

function videoTypeOf(file: File): string | null {
  if (file.type.toLowerCase().startsWith("video/")) return file.type;
  const dot = file.name.lastIndexOf(".");
  if (dot === -1) return null;
  return EXTENSION_TYPES[file.name.slice(dot).toLowerCase()] ?? null;
}

/** Codec names as ffprobe reports them, said the way a person would say them. */
const CODEC_LABELS: Record<string, string> = {
  h264: "H.264",
  avc1: "H.264",
  hevc: "H.265",
  h265: "H.265",
  vp9: "VP9",
  vp8: "VP8",
  av1: "AV1",
  mpeg4: "MPEG-4",
};

function codecLabel(codec: string): string {
  return CODEC_LABELS[codec.toLowerCase()] ?? codec.toUpperCase();
}

const TIMECODE_ERROR = "Minutes and seconds go up to 59.";

function trimBoundError(
  value: string,
  bound: "start" | "end",
  duration: number | null,
): string | null {
  if (value.trim().length === 0) return null;
  const seconds = parseTimecode(value);
  if (seconds === null) return TIMECODE_ERROR;
  if (duration === null) return null;
  const past = bound === "start" ? seconds >= duration : seconds > duration;
  return past ? `This video is ${formatDuration(duration)} long.` : null;
}

type Stat = { label: string; value: string };

function analysisStats(analysis: Analysis): Stat[] {
  return [
    { label: "Codec", value: codecLabel(analysis.codec) },
    {
      label: "Resolution",
      value:
        analysis.width > 0 && analysis.height > 0
          ? `${analysis.width}×${analysis.height}`
          : "Unknown",
    },
    {
      label: "Duration",
      value: formatDuration(analysis.duration) || "Unknown",
    },
    { label: "Size", value: formatBytes(analysis.sizeBytes) || "Unknown" },
    {
      label: "Bitrate",
      value:
        analysis.bitrate > 0
          ? `${Math.round(analysis.bitrate / 1000).toLocaleString()} kbps`
          : "Unknown",
    },
  ];
}

export function Compressor() {
  /**
   * The picked file and the object URL that previews it, held together so the
   * two can never disagree about which file is on screen. The server owns
   * everything else about it the moment the upload lands.
   */
  const [picked, setPicked] = useState<{ file: File; url: string } | null>(
    null,
  );
  const [dragging, setDragging] = useState(false);

  const { play: openPlayer } = usePlayer();

  const [job, setJob] = useState<CompressJobView | null>(null);
  const [uploading, setUploading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const [percent, setPercent] = useState(50);
  const [heightCap, setHeightCap] = useState<number | null>(null);
  const [trimOn, setTrimOn] = useState(false);
  const [trimStart, setTrimStart] = useState("");
  const [trimEnd, setTrimEnd] = useState("");

  const inputRef = useRef<HTMLInputElement>(null);
  const streamRef = useRef<EventSource | null>(null);
  const uploadRef = useRef<AbortController | null>(null);

  /**
   * The preview never waits for the upload: the object URL is created the
   * moment the file is picked, so the video plays while the bytes are still on
   * their way to the server. This effect exists only to hand the URL back when
   * the file is replaced or the component goes away.
   */
  useEffect(() => {
    if (!picked) return;
    return () => URL.revokeObjectURL(picked.url);
  }, [picked]);

  useEffect(() => {
    return () => {
      streamRef.current?.close();
      uploadRef.current?.abort();
    };
  }, []);

  const watch = useCallback((id: string) => {
    streamRef.current?.close();
    const source = new EventSource(`/api/compress/${id}/events`);
    streamRef.current = source;

    source.onmessage = (event) => {
      const incoming = JSON.parse(event.data) as CompressJobView;
      setJob(incoming);
      if (incoming.status === "done" || incoming.status === "error") {
        source.close();
        streamRef.current = null;
      }
    };
    source.onerror = () => {
      source.close();
      streamRef.current = null;
    };
  }, []);

  const upload = useCallback(async (chosen: File) => {
    const type = videoTypeOf(chosen);
    if (!type) {
      setError("That is not a video file.");
      return;
    }
    if (chosen.size > MAX_UPLOAD_BYTES) {
      setError("That file is over the 4 GB limit.");
      return;
    }

    setUploading(true);
    setError(null);

    const controller = new AbortController();
    uploadRef.current = controller;

    try {
      const res = await fetch("/api/compress", {
        method: "POST",
        headers: {
          "Content-Type": type,
          // A header cannot carry an accent, so the name goes over encoded.
          "x-pullbox-filename": encodeURIComponent(chosen.name),
        },
        body: chosen,
        signal: controller.signal,
      });
      const data = await res.json();
      if (!res.ok) throw new Error(data.error ?? "Could not read that file.");

      const incoming = data.job as CompressJobView;
      setJob(incoming);
      if (incoming.settings) setPercent(incoming.settings.percent);
    } catch (err) {
      if (err instanceof Error && err.name === "AbortError") return;
      setError(err instanceof Error ? err.message : "Something went wrong.");
    } finally {
      uploadRef.current = null;
      setUploading(false);
    }
  }, []);

  function accept(chosen: File | null | undefined) {
    if (!chosen) return;
    streamRef.current?.close();
    streamRef.current = null;
    uploadRef.current?.abort();

    setJob(null);
    setError(null);
    setHeightCap(null);
    setTrimOn(false);
    setTrimStart("");
    setTrimEnd("");
    setPicked({ file: chosen, url: URL.createObjectURL(chosen) });
    void upload(chosen);
  }

  /** Drops the whole session. The server copy goes with it, on this request. */
  async function reset() {
    streamRef.current?.close();
    streamRef.current = null;
    uploadRef.current?.abort();

    const id = job?.id;
    setJob(null);
    setPicked(null);
    setError(null);
    if (inputRef.current) inputRef.current.value = "";

    if (id) {
      await fetch(`/api/compress/${id}`, { method: "DELETE" }).catch(() => {});
    }
  }

  async function reveal() {
    if (!job) return;
    setBusy(true);
    setError(null);
    try {
      const res = await fetch(`/api/compress/${job.id}/reveal`, {
        method: "POST",
      });
      if (!res.ok) {
        const data = await res.json().catch(() => ({}));
        throw new Error(data.error ?? "Could not open that folder.");
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : "Something went wrong.");
    } finally {
      setBusy(false);
    }
  }

  function play() {
    if (!job) return;
    openPlayer({
      kind: "compress",
      id: job.id,
      title: job.outputName ?? job.fileName,
    });
  }

  const analysis = job?.analysis ?? null;
  const duration = analysis && analysis.duration > 0 ? analysis.duration : null;

  const startSeconds = parseTimecode(trimStart);
  const endSeconds = parseTimecode(trimEnd);
  const trimStartError = trimOn
    ? trimBoundError(trimStart, "start", duration)
    : null;
  const trimEndError = trimOn
    ? (trimBoundError(trimEnd, "end", duration) ??
      (startSeconds !== null &&
      endSeconds !== null &&
      endSeconds <= startSeconds
        ? "The end time has to be after the start time."
        : null))
    : null;
  const trimReady =
    trimOn &&
    startSeconds !== null &&
    endSeconds !== null &&
    endSeconds > startSeconds;
  const trimInvalid =
    trimOn && (Boolean(trimStartError) || Boolean(trimEndError));

  // What the encode will actually cover, which is what every estimate is over.
  const span =
    trimReady && startSeconds !== null && endSeconds !== null
      ? endSeconds - startSeconds
      : (duration ?? 0);

  const presets = analysis ? presetsFor(analysis.codec) : [];
  const caveat = analysis ? sourceCaveat(analysis.codec) : null;

  const capOptions = analysis
    ? HEIGHT_CAPS.filter((cap) => analysis.height > 0 && cap < analysis.height)
    : [];

  const encoding = job?.status === "encoding";
  const done = job?.status === "done";
  const saved =
    done && job.outputSize !== null && job.inputSize > 0
      ? 1 - job.outputSize / job.inputSize
      : null;

  async function compress() {
    if (!job || !analysis) return;
    setError(null);
    setBusy(true);
    try {
      const res = await fetch(`/api/compress/${job.id}`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          percent,
          heightCap,
          trim:
            trimReady && startSeconds !== null && endSeconds !== null
              ? { start: startSeconds, end: endSeconds }
              : null,
        }),
      });
      const data = await res.json();
      if (!res.ok)
        throw new Error(data.error ?? "Could not start compressing.");
      setJob(data.job as CompressJobView);
      watch(job.id);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Something went wrong.");
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="mx-auto flex w-full max-w-xl min-w-0 flex-1 flex-col gap-4 px-5 py-16 sm:px-8 sm:py-24">
      {!picked ? (
        <div className="mb-1 flex flex-col gap-2">
          <h1 className="text-[34px] leading-[1.05] font-semibold tracking-tight text-ink sm:text-[42px]">
            Too big?
            <br />
            <span className="text-accent">Shrink it.</span>
          </h1>
          <p className="text-[14px] text-muted">
            Hardware H.265. Same picture, a fraction of the bytes.
          </p>
        </div>
      ) : null}

      <input
        ref={inputRef}
        id="compress-file"
        type="file"
        accept="video/*"
        className="sr-only"
        onChange={(event) => accept(event.target.files?.[0])}
      />

      {!picked ? (
        <label
          htmlFor="compress-file"
          onDragOver={(event) => {
            event.preventDefault();
            setDragging(true);
          }}
          onDragLeave={() => setDragging(false)}
          onDrop={(event) => {
            event.preventDefault();
            setDragging(false);
            accept(event.dataTransfer.files?.[0]);
          }}
          className={[
            "flex w-full cursor-pointer flex-col items-center justify-center gap-2 rounded-card border border-dashed px-6 py-16 text-center transition-colors",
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
      ) : null}

      {/* The preview is live from the moment the file is picked, long before
          the server has seen a byte of it. */}
      {picked ? (
        <div className="overflow-hidden rounded-card border border-line bg-surface">
          <video
            key={picked.url}
            src={picked.url}
            controls
            playsInline
            preload="metadata"
            className="block max-h-[52vh] w-full bg-canvas"
          />
          <div className="flex items-center gap-3 border-t border-line px-3.5 py-2.5">
            <FilmSlateIcon
              size={16}
              className="shrink-0 text-muted"
              aria-hidden
            />
            <p
              className="min-w-0 flex-1 truncate text-[13.5px] text-ink"
              title={picked.file.name}
            >
              {picked.file.name}
            </p>
            <button
              type="button"
              onClick={reset}
              aria-label="Remove this video"
              className="shrink-0 rounded-[8px] p-1.5 text-muted transition-colors hover:bg-surface-2 hover:text-ink"
            >
              <XIcon size={16} weight="bold" />
            </button>
          </div>
        </div>
      ) : null}

      {uploading ? (
        <div className="flex flex-col gap-2">
          <ProgressBar percent={null} indeterminate />
          <p className="text-[12.5px] text-muted">
            Uploading and reading the file. The preview above already works.
          </p>
        </div>
      ) : null}

      {error ? (
        <p role="alert" className="text-[13px] leading-snug text-danger">
          {error}
        </p>
      ) : null}

      {analysis ? (
        <div className="grid grid-cols-2 gap-x-4 gap-y-3 rounded-card border border-line bg-surface p-3.5 sm:grid-cols-3">
          {analysisStats(analysis).map((stat) => (
            <div key={stat.label} className="min-w-0">
              <p className="text-[11.5px] tracking-wide text-muted uppercase">
                {stat.label}
              </p>
              <p className="truncate font-mono text-[13.5px] text-ink">
                {stat.value}
              </p>
            </div>
          ))}
        </div>
      ) : null}

      {caveat && !done ? (
        <p className="flex gap-2.5 rounded-card border border-dashed border-line px-3.5 py-3 text-[13px] leading-snug text-muted">
          <WarningCircleIcon size={16} className="mt-px shrink-0" aria-hidden />
          {caveat}
        </p>
      ) : null}

      {/* Controls stay available after a finished encode, so a result that was
          not small enough can simply be run again at a lower target. */}
      {analysis && !encoding ? (
        <div className="flex flex-col gap-4">
          <div
            role="radiogroup"
            aria-label="Compression amount"
            className="flex flex-col gap-2"
          >
            {presets.map((preset) => {
              const active = preset.percent === percent;
              const estimate = estimateBytes(analysis, preset.percent, span);
              return (
                <button
                  key={preset.id}
                  type="button"
                  role="radio"
                  aria-checked={active}
                  onClick={() => setPercent(preset.percent)}
                  className={[
                    "flex min-w-0 items-center gap-3 rounded-control border px-3.5 py-3 text-left transition-colors",
                    active
                      ? "border-accent bg-surface"
                      : "border-line bg-surface hover:border-muted",
                  ].join(" ")}
                >
                  <span className="min-w-0 flex-1">
                    <span className="block text-[14px] font-medium text-ink">
                      {preset.label}
                      <span className="ml-2 font-mono text-[12px] text-muted">
                        {preset.percent}% of source bitrate
                      </span>
                    </span>
                    <span className="mt-0.5 block text-[12.5px] leading-snug text-muted">
                      {preset.note}
                    </span>
                  </span>
                  {estimate !== null ? (
                    <span className="shrink-0 text-right">
                      <span className="block font-mono text-[13px] text-ink">
                        ~{formatBytes(estimate)}
                      </span>
                      <span className="block text-[11.5px] text-muted">
                        estimate
                      </span>
                    </span>
                  ) : null}
                </button>
              );
            })}
          </div>

          {capOptions.length > 0 ? (
            <div className="flex flex-col gap-2">
              <p
                id="cap-label"
                className="text-[13px] font-medium tracking-tight text-ink"
              >
                Resolution
              </p>
              <Segmented
                name="resolution cap"
                labelledBy="cap-label"
                value={heightCap === null ? "original" : String(heightCap)}
                onChange={(value) =>
                  setHeightCap(value === "original" ? null : Number(value))
                }
                options={[
                  { value: "original", label: "Original" },
                  ...capOptions.map((cap) => ({
                    value: String(cap),
                    label: heightLabel(cap),
                  })),
                ]}
                disabled={busy}
              />
            </div>
          ) : null}

          <div className="flex flex-col gap-3">
            <button
              type="button"
              onClick={() => setTrimOn((on) => !on)}
              aria-pressed={trimOn}
              className={[
                "flex w-fit items-center gap-2 rounded-control border px-3 py-1.5 text-[13px] font-medium transition-colors",
                trimOn
                  ? "border-accent bg-surface text-ink"
                  : "border-line text-muted hover:text-ink",
              ].join(" ")}
            >
              <ScissorsIcon size={15} />
              Trim a section
            </button>

            {/* grid-template-rows 0fr to 1fr is the CSS way to animate to an
                automatic height. It measures nothing, so there is nothing to
                mis-measure. */}
            <div
              className={[
                "grid transition-[grid-template-rows] duration-300 ease-out motion-reduce:transition-none",
                trimOn ? "grid-rows-[1fr]" : "grid-rows-[0fr]",
              ].join(" ")}
            >
              <div className="overflow-hidden">
                <div className="grid grid-cols-2 gap-3 pt-px">
                  <div className="min-w-0">
                    <Field
                      label="Start"
                      htmlFor="trim-start"
                      hint={
                        duration === null
                          ? "mm:ss"
                          : `mm:ss - max ${formatDuration(duration)}`
                      }
                      error={trimStartError}
                    >
                      <input
                        id="trim-start"
                        value={trimStart}
                        onChange={(event) =>
                          setTrimStart(maskTimecode(event.target.value))
                        }
                        placeholder="0:00"
                        inputMode="numeric"
                        aria-invalid={Boolean(trimStartError)}
                        className={`${inputClass} font-mono`}
                      />
                    </Field>
                  </div>
                  <div className="min-w-0">
                    <Field
                      label="End"
                      htmlFor="trim-end"
                      hint={
                        duration === null
                          ? "mm:ss"
                          : `mm:ss - max ${formatDuration(duration)}`
                      }
                      error={trimEndError}
                    >
                      <input
                        id="trim-end"
                        value={trimEnd}
                        onChange={(event) =>
                          setTrimEnd(maskTimecode(event.target.value))
                        }
                        placeholder="1:30"
                        inputMode="numeric"
                        aria-invalid={Boolean(trimEndError)}
                        className={`${inputClass} font-mono`}
                      />
                    </Field>
                  </div>
                </div>
              </div>
            </div>
          </div>

          <button
            type="button"
            onClick={compress}
            disabled={busy || trimInvalid}
            className="flex items-center justify-center gap-2 rounded-control bg-accent px-4 py-3 text-[15px] font-semibold whitespace-nowrap text-accent-ink transition-transform active:scale-[0.99] disabled:cursor-not-allowed disabled:opacity-45"
          >
            {busy ? (
              <SpinnerGapIcon
                size={18}
                weight="bold"
                className="motion-safe:animate-spin"
              />
            ) : (
              <ArrowsInSimpleIcon size={18} weight="bold" />
            )}
            {done ? "Compress again" : "Compress"}
          </button>
        </div>
      ) : null}

      {encoding ? (
        <div className="flex flex-col gap-2">
          <ProgressBar percent={job?.percent ?? null} />
          <p className="font-mono text-[12px] text-muted">
            {job?.percent !== null && job?.percent !== undefined
              ? `${job.percent.toFixed(0)}% encoded`
              : "Encoding"}
          </p>
        </div>
      ) : null}

      {job?.status === "error" && job.error ? (
        <p role="alert" className="text-[13px] leading-snug text-danger">
          {job.error}
        </p>
      ) : null}

      {done ? (
        <div className="flex flex-col gap-3 rounded-card border border-line bg-surface p-3.5">
          {job.notSmaller ? (
            /* The guardrail. A file that did not shrink is not a win, and
               dressing it up as one would be the lie this whole feature is
               built to avoid. */
            <div className="flex flex-col gap-1.5">
              <p className="flex items-center gap-2 text-[14px] font-medium text-danger">
                <WarningCircleIcon size={16} weight="fill" aria-hidden />
                This file did not get smaller
              </p>
              <p className="text-[13px] leading-snug text-muted">
                {formatBytes(job.inputSize)} in, {formatBytes(job.outputSize)}{" "}
                out. The source is already encoded efficiently enough that H.265
                has nothing left to reclaim at this target. The result is still
                on disk if you want it; otherwise delete it.
              </p>
            </div>
          ) : (
            <>
              <div className="flex min-w-0 items-end gap-4">
                <div className="min-w-0">
                  <p className="text-[11.5px] tracking-wide text-muted uppercase">
                    Before
                  </p>
                  <p className="truncate font-mono text-[15px] text-muted line-through">
                    {formatBytes(job.inputSize)}
                  </p>
                </div>
                <div className="min-w-0">
                  <p className="text-[11.5px] tracking-wide text-muted uppercase">
                    After
                  </p>
                  <p className="truncate font-mono text-[15px] text-ink">
                    {formatBytes(job.outputSize)}
                  </p>
                </div>
                {saved !== null ? (
                  <p className="ml-auto shrink-0 font-mono text-[20px] font-semibold text-accent">
                    -{Math.round(saved * 100)}%
                  </p>
                ) : null}
              </div>
              <p className="text-[12.5px] leading-snug text-muted">
                Saved as H.265 in an mp4 tagged hvc1, so QuickTime plays it.
              </p>
            </>
          )}

          <div className="flex min-w-0 gap-2">
            <button
              type="button"
              onClick={play}
              className="flex min-w-0 shrink-0 items-center justify-center gap-2 rounded-control border border-line px-3 py-2 text-[13.5px] font-medium text-ink transition-colors hover:border-muted"
            >
              <PlayIcon size={16} weight="fill" />
              Play
            </button>
            {!job.notSmaller ? (
              <button
                type="button"
                onClick={reveal}
                disabled={busy}
                className="flex min-w-0 flex-1 items-center justify-center gap-2 rounded-control bg-accent px-3 py-2 text-[13.5px] font-semibold text-accent-ink transition-transform active:scale-[0.98] disabled:opacity-45"
              >
                <FolderOpenIcon size={16} weight="bold" />
                Show in Finder
              </button>
            ) : (
              <button
                type="button"
                onClick={reveal}
                disabled={busy}
                className="flex min-w-0 flex-1 items-center justify-center gap-2 rounded-control border border-line px-3 py-2 text-[13.5px] font-medium text-muted transition-colors hover:border-muted hover:text-ink disabled:opacity-45"
              >
                <FolderOpenIcon size={16} />
                Show in Finder
              </button>
            )}
            <button
              type="button"
              onClick={reset}
              disabled={busy}
              aria-label="Delete this file"
              className="flex shrink-0 items-center justify-center rounded-control border border-line px-3 py-2 text-muted transition-colors hover:border-danger hover:text-danger disabled:opacity-45"
            >
              <TrashIcon size={16} />
            </button>
          </div>
        </div>
      ) : null}
    </div>
  );
}
