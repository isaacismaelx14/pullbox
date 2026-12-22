import {
  FolderOpenIcon,
  PlayIcon,
  SpinnerGapIcon,
  SwapIcon,
  WarningCircleIcon,
} from "@phosphor-icons/react";
import { useCallback, useEffect, useRef, useState } from "react";
import type {
  ConvertJobView,
  ConvertPlan,
  ConvertStep,
  ConvertTarget,
} from "@/lib/api-types";
import { formatBytes, formatDuration } from "@/lib/validate";
import { codecLabel, sendVideo } from "@/lib/video-file";
import { ProgressBar, Segmented } from "./ui";
import { VideoDropzone, VideoPreview } from "./video-picker";
import { usePlayer } from "./video-player";

const TARGET_LABELS: Record<ConvertTarget, string> = {
  mp4: "MP4",
  mov: "MOV",
  mkv: "MKV",
  webm: "WebM",
};

/** MP4 is what nearly everyone comes for, unless that is what they brought. */
function firstUsefulTarget(job: ConvertJobView): ConvertTarget {
  return job.offers.find((offer) => !offer.plan.redundant)?.target ?? "mp4";
}

type Row = { label: string; from: string; to: string; kept: boolean };

function outcome(step: ConvertStep): string {
  switch (step.how) {
    case "copy":
      return "Copied as is";
    case "lossless":
      return `${codecLabel(step.to)}, lossless`;
    case "text":
      return `Rewritten as ${codecLabel(step.to)}`;
    case "encode":
      return `Re-encoded to ${codecLabel(step.to)}`;
  }
}

/** Tracks that meet the same fate share a line: six dubs are not six facts. */
function rowsFor(label: string, steps: ConvertStep[]): Row[] {
  const groups = new Map<string, { step: ConvertStep; amount: number }>();
  for (const step of steps) {
    const key = `${step.from} ${step.to}`;
    const group = groups.get(key);
    if (group) group.amount += 1;
    else groups.set(key, { step, amount: 1 });
  }
  return [...groups.values()].map(({ step, amount }) => ({
    label,
    from: `${codecLabel(step.from)}${amount > 1 ? ` × ${amount}` : ""}`,
    to: outcome(step),
    kept: step.how !== "encode",
  }));
}

function verdict(
  plan: ConvertPlan,
  target: ConvertTarget,
  portable: boolean,
): string {
  const name = TARGET_LABELS[target];
  if (plan.exact) {
    return plan.sounds.some((step) => step.how === "lossless")
      ? `No quality is lost. The picture is copied as is, and the sound ${name} cannot take is rewritten in a lossless format.`
      : "No quality is lost. The tracks move into the new file without being compressed again.";
  }
  const cost =
    "It is done at a quality you should not be able to tell from the original, but it is not the same data, and the file may grow.";
  if (plan.picture.how !== "encode") {
    return `The picture is copied as is. Only the sound is re-encoded. ${cost}`;
  }
  const reason = portable
    ? "The picture is re-encoded so it plays everywhere."
    : `${name} does not take ${codecLabel(plan.picture.from)}, so the picture has to be re-encoded.`;
  return `${reason} ${cost}`;
}

export function Converter() {
  /** The picked file and the object URL that previews it, never apart. */
  const [picked, setPicked] = useState<{ file: File; url: string } | null>(
    null,
  );
  const [job, setJob] = useState<ConvertJobView | null>(null);
  const [uploading, setUploading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const [target, setTarget] = useState<ConvertTarget>("mp4");
  const [portable, setPortable] = useState(false);

  const { play } = usePlayer();
  const streamRef = useRef<EventSource | null>(null);
  const uploadRef = useRef<AbortController | null>(null);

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
    const stream = new EventSource(`/api/convert/${id}/events`);
    streamRef.current = stream;

    stream.onmessage = (event) => {
      const incoming = JSON.parse(event.data) as ConvertJobView;
      setJob(incoming);
      if (incoming.status !== "converting") stream.close();
    };
    stream.onerror = () => {
      // A dropped connection reconnects by itself and is told where things
      // stand. Only a refusal is final.
      if (stream.readyState !== EventSource.CLOSED) return;
      setJob((current) =>
        current?.status === "converting"
          ? { ...current, status: "error", error: "Lost track of that file." }
          : current,
      );
    };
  }, []);

  async function accept(file: File) {
    setPicked({ file, url: URL.createObjectURL(file) });
    setJob(null);
    setError(null);
    setPortable(false);
    setUploading(true);

    const controller = new AbortController();
    uploadRef.current = controller;
    try {
      const incoming = (await sendVideo(
        "/api/convert",
        file,
        controller.signal,
      )) as ConvertJobView;
      setTarget(firstUsefulTarget(incoming));
      setJob(incoming);
    } catch (err) {
      if (controller.signal.aborted) return;
      setError(err instanceof Error ? err.message : "Something went wrong.");
    } finally {
      if (uploadRef.current === controller) {
        uploadRef.current = null;
        setUploading(false);
      }
    }
  }

  /** Lets go of the file. Anything already converted stays in its folder. */
  function reset() {
    streamRef.current?.close();
    uploadRef.current?.abort();
    uploadRef.current = null;
    if (job) {
      void fetch(`/api/convert/${job.id}`, { method: "DELETE" }).catch(
        () => {},
      );
    }
    setUploading(false);
    setJob(null);
    setPicked(null);
    setError(null);
  }

  /** One shape for the three things a loaded file can be asked to do. */
  async function ask(action: "" | "/cancel" | "/reveal", body?: unknown) {
    if (!job) return null;
    setBusy(true);
    setError(null);
    try {
      const res = await fetch(`/api/convert/${job.id}${action}`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: body === undefined ? undefined : JSON.stringify(body),
      });
      const data = await res.json();
      if (!res.ok) throw new Error(data.error ?? "Something went wrong.");
      return data as { job?: ConvertJobView };
    } catch (err) {
      setError(err instanceof Error ? err.message : "Something went wrong.");
      return null;
    } finally {
      setBusy(false);
    }
  }

  async function convert() {
    const answer = await ask("", { target, portable });
    if (!answer?.job) return;
    setJob(answer.job);
    watch(answer.job.id);
  }

  async function cancel() {
    const answer = await ask("/cancel");
    if (answer?.job) setJob(answer.job);
  }

  const source = job?.source ?? null;
  const converting = job?.status === "converting";
  const done = job?.status === "done";

  const offer = job?.offers.find((one) => one.target === target) ?? null;
  const plan = (portable && offer?.portable) || (offer?.plan ?? null);
  /** The choice on screen is the one already converted. */
  const settled = done && job.target === target && job.portable === portable;

  const rows = plan
    ? [
        ...rowsFor("Picture", [plan.picture]),
        ...rowsFor("Sound", plan.sounds),
        ...rowsFor("Subtitles", plan.captions),
      ]
    : [];

  return (
    <div className="mx-auto flex w-full max-w-xl min-w-0 flex-1 flex-col gap-4 px-5 py-16 sm:px-8 sm:py-24">
      {picked ? (
        <VideoPreview
          key={picked.url}
          url={picked.url}
          name={picked.file.name}
          onRemove={reset}
        />
      ) : (
        <>
          <div className="mb-1 flex flex-col gap-2">
            <h1 className="text-[34px] leading-[1.05] font-semibold tracking-tight text-ink sm:text-[42px]">
              Won&apos;t open?
              <br />
              <span className="text-accent">Change the format.</span>
            </h1>
            <p className="text-[14px] text-muted">
              Same picture, new container. Nothing is compressed again unless it
              has to be.
            </p>
          </div>
          <VideoDropzone
            id="convert-file"
            onPick={(file) => void accept(file)}
          />
        </>
      )}

      {uploading ? (
        <div className="flex flex-col gap-2">
          <ProgressBar percent={null} indeterminate />
          <p className="text-[12.5px] text-muted">Reading the file.</p>
        </div>
      ) : null}

      {error ? (
        <p role="alert" className="text-[13px] leading-snug text-danger">
          {error}
        </p>
      ) : null}

      {job && source && plan ? (
        <>
          <div className="flex flex-col gap-2">
            <p
              id="convert-target"
              className="text-[13px] font-medium tracking-tight text-ink"
            >
              Convert to
            </p>
            <Segmented
              name="format"
              labelledBy="convert-target"
              value={target}
              onChange={(next) => {
                setTarget(next);
                setPortable(false);
              }}
              options={job.offers.map((one) => ({
                value: one.target,
                label: TARGET_LABELS[one.target],
              }))}
              disabled={converting}
            />
          </div>

          <div className="rounded-card border border-line bg-surface">
            <p className="flex flex-wrap gap-x-4 gap-y-1 border-b border-line px-3.5 py-2.5 font-mono text-[12.5px] text-muted">
              {source.container ? (
                <span>{TARGET_LABELS[source.container]}</span>
              ) : null}
              {source.width > 0 ? (
                <span>
                  {source.width}×{source.height}
                </span>
              ) : null}
              {source.duration > 0 ? (
                <span>{formatDuration(source.duration)}</span>
              ) : null}
              <span>{formatBytes(source.sizeBytes)}</span>
            </p>

            {plan.redundant ? (
              <p className="px-3.5 py-3 text-[13px] leading-snug text-muted">
                This file is already {TARGET_LABELS[target]}. There is nothing
                to convert.
              </p>
            ) : (
              <>
                <dl className="flex flex-col gap-2 px-3.5 py-3">
                  {rows.map((row) => (
                    <div
                      key={`${row.label} ${row.from} ${row.to}`}
                      className="grid grid-cols-[4.5rem_minmax(0,1fr)_auto] items-baseline gap-3 text-[13.5px]"
                    >
                      <dt className="text-muted">{row.label}</dt>
                      <dd className="truncate text-ink">{row.from}</dd>
                      <dd className={row.kept ? "text-accent" : "text-ink"}>
                        {row.to}
                      </dd>
                    </div>
                  ))}
                </dl>
                <p
                  aria-live="polite"
                  className="border-t border-line px-3.5 py-3 text-[13px] leading-snug text-muted"
                >
                  {verdict(plan, target, portable)}
                </p>
              </>
            )}
          </div>

          {offer?.portable ? (
            <label className="flex cursor-pointer items-start gap-3 rounded-card border border-line bg-surface px-3.5 py-3 transition-colors hover:border-muted">
              <input
                type="checkbox"
                checked={portable}
                disabled={converting}
                onChange={(event) => setPortable(event.target.checked)}
                className="mt-0.5 size-4 shrink-0 accent-(--accent)"
              />
              <span className="min-w-0">
                <span className="block text-[14px] font-medium text-ink">
                  Make it play everywhere
                </span>
                <span className="mt-0.5 block text-[12.5px] leading-snug text-muted">
                  QuickTime, iPhones and many TVs may not open this file as it
                  is. This re-encodes the tracks they do not read.
                </span>
              </span>
            </label>
          ) : null}

          {plan.dropped.length > 0 && !plan.redundant ? (
            <p className="flex gap-2.5 rounded-card border border-dashed border-line px-3.5 py-3 text-[13px] leading-snug text-muted">
              <WarningCircleIcon
                size={16}
                className="mt-px shrink-0"
                aria-hidden
              />
              <span>
                Will not be carried over: {plan.dropped.join(", ")}. Your
                original keeps everything.
              </span>
            </p>
          ) : null}

          {converting ? (
            <div className="flex items-center gap-4">
              <div className="flex min-w-0 flex-1 flex-col gap-2">
                <ProgressBar percent={job.percent} />
                <p className="font-mono text-[12px] text-muted">
                  {Math.floor(job.percent ?? 0)}% converted
                </p>
              </div>
              <button
                type="button"
                onClick={() => void cancel()}
                disabled={busy}
                className="shrink-0 rounded-control border border-line px-3 py-2 text-[13.5px] font-medium text-ink transition-colors hover:border-muted disabled:opacity-45"
              >
                Cancel
              </button>
            </div>
          ) : settled ? null : (
            <button
              type="button"
              onClick={() => void convert()}
              disabled={busy || plan.redundant}
              className="flex items-center justify-center gap-2 rounded-control bg-accent px-4 py-3 text-[15px] font-semibold whitespace-nowrap text-accent-ink transition-transform active:scale-[0.99] disabled:cursor-not-allowed disabled:opacity-45"
            >
              {busy ? (
                <SpinnerGapIcon
                  size={18}
                  weight="bold"
                  className="motion-safe:animate-spin"
                />
              ) : (
                <SwapIcon size={18} weight="bold" />
              )}
              Convert to {TARGET_LABELS[target]}
            </button>
          )}
        </>
      ) : null}

      {job?.status === "error" && job.error ? (
        <p role="alert" className="text-[13px] leading-snug text-danger">
          {job.error}
        </p>
      ) : null}

      {done && job.outputName ? (
        <div className="flex flex-col gap-3 rounded-card border border-line bg-surface p-3.5">
          <div className="flex min-w-0 items-baseline gap-3">
            <p
              className="min-w-0 flex-1 truncate text-[14px] font-medium text-ink"
              title={job.outputName}
            >
              {job.outputName}
            </p>
            <p className="shrink-0 font-mono text-[13px] text-muted">
              {formatBytes(job.outputSize)}
            </p>
          </div>
          <div className="flex min-w-0 gap-2">
            <button
              type="button"
              onClick={() =>
                play({
                  kind: "convert",
                  id: job.id,
                  title: job.outputName ?? job.fileName,
                })
              }
              className="flex shrink-0 items-center justify-center gap-2 rounded-control border border-line px-3 py-2 text-[13.5px] font-medium text-ink transition-colors hover:border-muted"
            >
              <PlayIcon size={16} weight="fill" />
              Play
            </button>
            <button
              type="button"
              onClick={() => void ask("/reveal")}
              disabled={busy}
              className="flex min-w-0 flex-1 items-center justify-center gap-2 rounded-control bg-accent px-3 py-2 text-[13.5px] font-semibold text-accent-ink transition-transform active:scale-[0.98] disabled:opacity-45"
            >
              <FolderOpenIcon size={16} weight="bold" />
              Show in Finder
            </button>
            <button
              type="button"
              onClick={reset}
              className="flex shrink-0 items-center justify-center rounded-control border border-line px-3 py-2 text-[13.5px] font-medium text-ink transition-colors hover:border-muted"
            >
              Convert another
            </button>
          </div>
        </div>
      ) : null}
    </div>
  );
}
