"use client";

import {
  CaretDownIcon,
  CheckIcon,
  ClipboardIcon,
  DownloadSimpleIcon,
  FilmSlateIcon,
  InstagramLogoIcon,
  LinkSimpleIcon,
  ListIcon,
  PinterestLogoIcon,
  ScissorsIcon,
  SpinnerGapIcon,
  SquaresFourIcon,
  XIcon,
  TiktokLogoIcon,
  XLogoIcon,
  YoutubeLogoIcon,
} from "@phosphor-icons/react";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useCallback, useEffect, useRef, useState } from "react";
import { useRefreshOnFocus } from "./use-refresh-on-focus";
import type { PostItem } from "@/lib/gallery";
import type { JobView } from "@/lib/jobs";
import {
  formatDuration,
  heightLabel,
  maskTimecode,
  parseSourceUrl,
  parseTimecode,
  type AudioFormat,
  type Quality,
  type Source,
  type VideoQuality,
} from "@/lib/validate";
import { Field, inputClass, Segmented } from "./ui";
import { JobCard, JobTile } from "./job-card";

type Meta = {
  title: string;
  thumbnail: string | null;
  duration: number | null;
  uploader: string | null;
  source: Source;
  /** Distinct pixel heights this video actually offers, tallest first. */
  heights: number[];
  /** The subset of those that arrive as H.264 and so play on macOS as is. */
  appleNative: number[];
  /** Everything the post holds. More than one means the user has to choose. */
  items: PostItem[];
};

/**
 * Every probe result carries the link it belongs to, so a result for an older
 * link is simply ignored at render time instead of being cleared in an effect.
 */
type Probe =
  | { status: "loading"; forUrl: string }
  | { status: "ready"; forUrl: string; meta: Meta }
  | { status: "error"; forUrl: string; message: string };

type Draft = {
  url: string;
  probe: Probe | null;
  /** Video and audio are separate axes, so each remembers its own choice. */
  mode: "video" | "audio";
  videoQuality: VideoQuality;
  audioFormat: AudioFormat;
  /** Which items of a multi-item post to fetch. Empty until the user picks. */
  itemNums: number[];
  clipOn: boolean;
  clipStart: string;
  clipEnd: string;
};

const EMPTY_DRAFT: Draft = {
  url: "",
  probe: null,
  mode: "video",
  videoQuality: "best",
  audioFormat: "mp3",
  itemNums: [],
  clipOn: false,
  clipStart: "",
  clipEnd: "",
};

const MODE_OPTIONS: { value: Draft["mode"]; label: string }[] = [
  { value: "video", label: "Video" },
  { value: "audio", label: "Audio" },
];

const AUDIO_OPTIONS: { value: AudioFormat; label: string }[] = [
  { value: "mp3", label: "MP3" },
  { value: "wav", label: "WAV" },
  { value: "source", label: "Original" },
];

/**
 * The source stream is already lossy, so these notes say plainly what each
 * choice costs rather than implying one of them recovers detail.
 */
const AUDIO_NOTES: Record<AudioFormat, string> = {
  mp3: "Plays everywhere. Re-encodes the stream, so it drops a little against the source.",
  wav: "Uncompressed, for editing. Large files, and no more detail than the source holds.",
  source:
    "Keeps the delivered stream as is, usually Opus or M4A. Closest to the source.",
};

const SOURCE_META: Record<
  Source,
  { label: string; Icon: typeof YoutubeLogoIcon }
> = {
  youtube: { label: "YouTube", Icon: YoutubeLogoIcon },
  pinterest: { label: "Pinterest", Icon: PinterestLogoIcon },
  instagram: { label: "Instagram", Icon: InstagramLogoIcon },
  tiktok: { label: "TikTok", Icon: TiktokLogoIcon },
  x: { label: "X", Icon: XLogoIcon },
};

/**
 * Resolutions come from the probed video, never from a fixed list, so the row
 * offers 8K when the source has it and never shows a 1080p button for
 * something that tops out at 480. Labels are snapped to the standard ladder
 * while the value keeps the exact height, because the download filter has to
 * match the real rendition rather than the rounded name.
 */
type VideoOption = { value: VideoQuality; label: string; native: boolean };

function videoOptions(meta: Meta | null): VideoOption[] {
  // "Best" resolves to the tallest rung, so it inherits that rung's codec.
  const tallest = meta?.heights[0] ?? null;
  const options: VideoOption[] = [
    {
      value: "best",
      label: "Best",
      native: tallest === null ? true : meta!.appleNative.includes(tallest),
    },
  ];
  if (!meta) return options;

  const seen = new Set<string>();
  for (const height of meta.heights) {
    const label = heightLabel(height);
    if (seen.has(label)) continue;
    seen.add(label);
    options.push({
      value: `h${height}`,
      label,
      native: meta.appleNative.includes(height),
    });
  }
  return options;
}

const TERMINAL: JobView["status"][] = ["done", "error", "canceled"];

/** The mask blocks everything else, so this is what is left to get wrong. */
const TIMECODE_ERROR = "Minutes and seconds go up to 59.";
const CLIP_ORDER_ERROR = "The end time has to be after the start time.";

/**
 * The message for one end of the clip range, or null while it is still fine.
 * An empty field says nothing: it means the user is still typing, and the
 * submit guard is what refuses a range that was never filled in.
 */
function clipBoundError(
  value: string,
  bound: "start" | "end",
  duration: number | null,
): string | null {
  if (value.trim().length === 0) return null;

  const seconds = parseTimecode(value);
  if (seconds === null) return TIMECODE_ERROR;

  // No probe has landed yet, or the source reports no duration. There is no
  // ceiling to enforce, so the field falls back to the format check alone,
  // exactly as it behaved before.
  if (duration === null) return null;

  // The clip has to contain something, so a start on the last second is out of
  // range while an end on it is simply the whole video.
  const past = bound === "start" ? seconds >= duration : seconds > duration;
  return past ? `This video is ${formatDuration(duration)} long.` : null;
}

/** Carried by End, because that is the field the user would move. */
function clipOrderError(start: string, end: string): string | null {
  const from = parseTimecode(start);
  const to = parseTimecode(end);
  if (from === null || to === null) return null;
  return to <= from ? CLIP_ORDER_ERROR : null;
}

export function Downloader() {
  const reduce = useReducedMotion();

  /**
   * Null until the user says otherwise. A pasted link names its own source, so
   * picking one up front is an option rather than a step.
   */
  const [active, setActive] = useState<Source | null>(null);
  const [draft, setDraft] = useState<Draft>(EMPTY_DRAFT);

  const [formError, setFormError] = useState<string | null>(null);
  const [pasteError, setPasteError] = useState<string | null>(null);
  /** Collapsed by default; a new download opens it so progress is not hidden. */
  const [historyOpen, setHistoryOpen] = useState(false);
  const [historyView, setHistoryView] = useState<"grid" | "list">("grid");
  const [submitting, setSubmitting] = useState(false);
  const [jobs, setJobs] = useState<JobView[]>([]);

  const streams = useRef(new Map<string, EventSource>());
  const inputRef = useRef<HTMLInputElement>(null);
  /** The last link actually sent to the probe, so it is never asked twice. */
  const probedUrl = useRef<string | null>(null);

  const patch = useCallback((changes: Partial<Draft>) => {
    setDraft((current) => ({ ...current, ...changes }));
  }, []);

  /** The server already deleted it, so this just drops the row and its stream. */
  const removeJob = useCallback((id: string) => {
    streams.current.get(id)?.close();
    streams.current.delete(id);
    setJobs((current) => current.filter((job) => job.id !== id));
  }, []);

  const upsertJob = useCallback((incoming: JobView) => {
    setJobs((current) => {
      const index = current.findIndex((job) => job.id === incoming.id);
      if (index === -1) return [incoming, ...current];
      const next = [...current];
      next[index] = incoming;
      return next;
    });
  }, []);

  const watch = useCallback(
    (id: string) => {
      if (streams.current.has(id)) return;
      const source = new EventSource(`/api/jobs/${id}/events`);
      streams.current.set(id, source);

      source.onmessage = (event) => {
        const job = JSON.parse(event.data) as JobView;
        upsertJob(job);
        if (TERMINAL.includes(job.status)) {
          source.close();
          streams.current.delete(id);
        }
      };
      source.onerror = () => {
        source.close();
        streams.current.delete(id);
      };
    },
    [upsertJob],
  );

  /**
   * The server's list is the truth: it holds work this window never started,
   * and the edits other tools made. `no-store` because the webview will
   * happily answer a repeat of this request from its own cache.
   */
  const syncJobs = useCallback(() => {
    void fetch("/api/jobs", { cache: "no-store" })
      .then((res) => res.json())
      .then((data: { jobs?: JobView[] }) => {
        if (!data.jobs) return;
        setJobs(data.jobs);
        // `watch` already ignores an id it is streaming, so re-arming is free.
        for (const job of data.jobs) {
          if (!TERMINAL.includes(job.status)) watch(job.id);
        }
      })
      .catch(() => {});
  }, [watch]);

  // Restore the queue after a reload so long downloads are not lost.
  useEffect(() => {
    syncJobs();
  }, [syncJobs]);

  useRefreshOnFocus(syncJobs);

  useEffect(() => {
    const open = streams.current;
    return () => {
      for (const source of open.values()) source.close();
      open.clear();
    };
  }, []);

  /** Anything covering the screen needs a way out that is not a mouse. */
  useEffect(() => {
    if (!historyOpen) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") setHistoryOpen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [historyOpen]);

  const linkCheck = parseSourceUrl(draft.url);
  const linkValid = !("error" in linkCheck);
  const normalizedUrl = linkValid ? linkCheck.url : null;
  const showLinkError = draft.url.trim().length > 0 && !linkValid;

  // Only a probe that matches the link currently in the field is shown.
  const current =
    draft.probe && normalizedUrl && draft.probe.forUrl === normalizedUrl
      ? draft.probe
      : null;
  const meta = current?.status === "ready" ? current.meta : null;

  /**
   * A post with more than one item cannot be downloaded whole, so the choice is
   * the user's and nothing is picked for them. Single-item posts keep the
   * original yt-dlp path, which is what carries resolutions and trimming.
   */
  const items = meta?.items ?? [];
  const multiItem = items.length > 1;
  const chosenNums = multiItem ? draft.itemNums : [];
  const allChosen = multiItem && chosenNums.length === items.length;

  const resolutions = videoOptions(meta);
  // A rung picked for a previous video may not exist on this one, so the
  // selection falls back instead of asking for a height the source lacks.
  const videoQuality: VideoQuality = resolutions.some(
    (option) => option.value === draft.videoQuality,
  )
    ? draft.videoQuality
    : "best";

  const selectedResolution =
    resolutions.find((option) => option.value === videoQuality) ?? null;
  const needsExternalPlayer =
    draft.mode === "video" &&
    selectedResolution !== null &&
    !selectedResolution.native;

  /**
   * Debounced metadata lookup. A failed probe never blocks the download.
   *
   * The url already asked for is remembered in a ref rather than inferred from
   * the probe state. An earlier version depended on a `settled` flag derived
   * from the very state this effect writes, which is a feedback loop: each
   * result changed the flag, the flag re-ran the effect, and the effect asked
   * again. One paste fired twelve requests and left the field stuck on
   * "loading" forever. A ref is not render state, so nothing here can retrigger
   * itself.
   */
  useEffect(() => {
    if (!normalizedUrl) return;
    if (probedUrl.current === normalizedUrl) return;

    const controller = new AbortController();
    const timer = setTimeout(() => {
      // Marked only once the request is really going out, so a url abandoned
      // mid-typing is not remembered as already handled.
      probedUrl.current = normalizedUrl;
      patch({ probe: { status: "loading", forUrl: normalizedUrl } });
      fetch("/api/probe", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ url: normalizedUrl }),
        signal: controller.signal,
      })
        .then(async (res) => {
          const data = await res.json();
          if (!res.ok)
            throw new Error(data.error ?? "Could not read that link.");
          return data as Meta;
        })
        .then((result) => {
          patch({
            probe: { status: "ready", forUrl: normalizedUrl, meta: result },
          });
        })
        .catch((err: Error) => {
          if (err.name === "AbortError") return;
          patch({
            probe: {
              status: "error",
              forUrl: normalizedUrl,
              message: err.message,
            },
          });
        });
    }, 500);

    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [normalizedUrl, patch]);

  /** The link names its own source, so pasting is the whole interaction. */
  function handleUrlChange(value: string) {
    setFormError(null);
    patch({ url: value });

    const parsed = parseSourceUrl(value);
    if (!("error" in parsed)) setActive(parsed.source);
  }

  /**
   * Reading the clipboard needs the user's permission and a secure context, so
   * a refusal is reported rather than swallowed: the field keeps focus and the
   * keyboard still works.
   */
  async function pasteFromClipboard() {
    setPasteError(null);
    try {
      const text = await navigator.clipboard.readText();
      if (text.trim().length > 0) handleUrlChange(text.trim());
    } catch {
      setPasteError("Could not read the clipboard. Paste with your keyboard.");
    }
    inputRef.current?.focus();
  }

  /**
   * Clearing the field is also how a probe is cancelled: with no link there is
   * no normalized url, so the effect's cleanup aborts the request in flight.
   */
  function clearLink() {
    setPasteError(null);
    setFormError(null);
    // Forgetting the url is what makes re-pasting the same link look it up
    // again rather than being skipped as already handled.
    probedUrl.current = null;
    patch({ url: "", probe: null });
    inputRef.current?.focus();
  }

  function toggleItem(num: number) {
    setFormError(null);
    setDraft((current) => {
      const has = current.itemNums.includes(num);
      return {
        ...current,
        itemNums: has
          ? current.itemNums.filter((n) => n !== num)
          : [...current.itemNums, num].sort((a, b) => a - b),
      };
    });
  }

  /** One control, because "select all" and "clear" are never both useful. */
  function toggleAllItems(everything: number[], clear: boolean) {
    setFormError(null);
    patch({ itemNums: clear ? [] : everything });
  }

  /**
   * The draft only ever holds a masked timecode, so the value sent to the
   * queue needs no cleanup and the field never shows something it would then
   * refuse.
   */
  function handleClipChange(changes: Partial<Draft>) {
    setFormError(null);
    patch(changes);
  }

  async function submit(event: React.FormEvent) {
    event.preventDefault();
    setFormError(null);

    const parsed = parseSourceUrl(draft.url);
    if ("error" in parsed) {
      setFormError(parsed.error);
      return;
    }

    if (draft.clipOn) {
      const start = parseTimecode(draft.clipStart);
      const end = parseTimecode(draft.clipEnd);
      if (start === null || end === null) {
        setFormError("Use mm:ss or hh:mm:ss for the clip range.");
        return;
      }
      if (end <= start) {
        setFormError(CLIP_ORDER_ERROR);
        return;
      }
    }

    const quality: Quality =
      draft.mode === "video" ? videoQuality : draft.audioFormat;

    const payload = {
      url: parsed.url,
      quality,
      itemNums: multiItem ? chosenNums : undefined,
      clipStart: draft.clipOn ? draft.clipStart : undefined,
      clipEnd: draft.clipOn ? draft.clipEnd : undefined,
      title: meta?.title ?? "Untitled",
      thumbnail: meta?.thumbnail ?? null,
    };

    // Clear straight away so the field is ready for the next link, and put the
    // link back only if the request never made it to the queue.
    probedUrl.current = null;
    patch({
      ...EMPTY_DRAFT,
      mode: draft.mode,
      videoQuality: draft.videoQuality,
      audioFormat: draft.audioFormat,
    });
    setSubmitting(true);

    try {
      const res = await fetch("/api/jobs", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(payload),
      });
      const data = await res.json();
      if (!res.ok)
        throw new Error(data.error ?? "Could not start the download.");

      upsertJob(data.job as JobView);
      watch((data.job as JobView).id);
      // Hiding a download the user just started would be the wrong kind of tidy.
      setHistoryOpen(true);
    } catch (err) {
      patch({ url: parsed.url });
      setFormError(
        err instanceof Error ? err.message : "Something went wrong.",
      );
    } finally {
      setSubmitting(false);
    }
  }

  // The ceiling comes from `meta`, the probe for the link currently in the
  // field, so a result for an older link can never set it. A duration of zero
  // would refuse every timecode, so it counts as unknown.
  const duration = meta?.duration ?? null;
  const clipLimit = duration !== null && duration > 0 ? duration : null;

  const clipStartError = draft.clipOn
    ? clipBoundError(draft.clipStart, "start", clipLimit)
    : null;
  const clipEndError = draft.clipOn
    ? (clipBoundError(draft.clipEnd, "end", clipLimit) ??
      clipOrderError(draft.clipStart, draft.clipEnd))
    : null;
  const clipInvalid = Boolean(clipStartError || clipEndError);
  const clipHint =
    clipLimit === null ? "mm:ss" : `mm:ss - max ${formatDuration(clipLimit)}`;

  const runningJobs = jobs.filter(
    (job) => !TERMINAL.includes(job.status),
  ).length;

  const config = active ? SOURCE_META[active] : null;

  /**
   * Three states, and the input is the only thing present in all of them.
   * Empty: the greeting. Probing: everything else clears out
   * and the field takes the screen. Settled: the field returns and the options
   * appear, now that the video has said what it can actually offer.
   */
  const probing = current?.status === "loading";
  const settledProbe =
    current?.status === "ready" || current?.status === "error";
  const showIntro = draft.url.trim().length === 0 && !probing;
  const showOptions = settledProbe && config !== null;

  return (
    <>
      <form
        onSubmit={submit}
        className="mx-auto flex w-full max-w-xl min-w-0 flex-1 flex-col gap-4 px-5 py-16 sm:px-8 sm:py-24"
      >
        {/* Mutes everything else while the probe runs, so the only live thing on
          screen is the link being read.
          Deliberately always mounted, never clickable, and faded by CSS rather
          than by Motion. Two earlier versions got stuck visible: as an
          AnimatePresence child the exit stalled part-way, and as a Motion
          `animate` it held opacity 1 even after the state said otherwise,
          most likely disturbed by the layout projection on the field below.
          A full-screen layer stuck at z-30 swallows every click on the page, so
          this one uses the dumbest mechanism that cannot desync: a class
          change the browser transitions on its own. */}
        <div
          aria-hidden
          className={[
            "bg-canvas/70 pointer-events-none fixed inset-0 z-30 backdrop-blur-md",
            "transition-opacity duration-300 motion-reduce:transition-none",
            probing ? "opacity-100" : "opacity-0",
          ].join(" ")}
        />

        {/* Holds the field's place in the column while it is lifted out of flow,
          so nothing below it jumps. */}
        {probing ? <div className="h-[58px]" aria-hidden /> : null}

        {/* Greets an empty field and gets out of the way the moment there is a
          link. The platform buttons used to sit below it; the field reads the
          link and names the platform itself, so picking one by hand was a
          second way to say what the link already said. */}
        <AnimatePresence initial={false}>
          {showIntro ? (
            <motion.div
              key="intro"
              initial={reduce ? false : { opacity: 0, y: -8 }}
              animate={{ opacity: 1, y: 0 }}
              exit={reduce ? { opacity: 0 } : { opacity: 0, y: -8 }}
              transition={{ duration: 0.3, ease: [0.16, 1, 0.3, 1] }}
              className="mb-1 flex flex-col gap-2"
            >
              <h1 className="text-ink text-[34px] leading-[1.05] font-semibold tracking-tight sm:text-[42px]">
                You need it?
                <br />
                <span className="text-accent">Download it.</span>
              </h1>
              <p className="text-muted text-[14px]">
                Five platforms. Full quality. All local.
              </p>
            </motion.div>
          ) : null}
        </AnimatePresence>

        <motion.div
          layout={!reduce}
          transition={{ duration: 0.42, ease: [0.16, 1, 0.3, 1] }}
          className={
            probing
              ? "fixed inset-0 z-40 m-auto h-fit w-[min(92vw,40rem)]"
              : "relative w-full"
          }
        >
          <LinkSimpleIcon
            size={probing ? 20 : 18}
            className="text-muted pointer-events-none absolute top-1/2 left-4 -translate-y-1/2"
          />
          <input
            id="url"
            name="url"
            type="url"
            inputMode="url"
            autoComplete="off"
            spellCheck={false}
            autoFocus
            aria-label="Video link"
            aria-busy={probing}
            placeholder="Paste a link"
            value={draft.url}
            onChange={(event) => handleUrlChange(event.target.value)}
            ref={inputRef}
            className={[
              "bg-surface border-line text-ink placeholder:text-muted rounded-card focus:border-accent w-full border pl-11 outline-none transition-[padding,font-size,color,border-color] duration-300",
              probing ? "py-6 pr-28 text-[19px]" : "py-4 text-[16px]",
              !probing && draft.url.length === 0 ? "pr-24" : "",
              !probing && draft.url.length > 0 ? "pr-12" : "",
            ].join(" ")}
          />

          {/* One slot, three jobs: fill the field, abandon the lookup, or empty
            it out. Which one is offered follows the state the field is in. */}
          <div className="absolute top-1/2 right-2.5 -translate-y-1/2">
            {probing ? (
              <button
                type="button"
                onClick={clearLink}
                className="text-muted hover:text-ink flex items-center gap-1.5 rounded-[8px] px-2.5 py-1.5 text-[13px] font-medium transition-colors"
              >
                <SpinnerGapIcon
                  size={15}
                  className="motion-safe:animate-spin"
                  aria-hidden
                />
                Cancel
              </button>
            ) : draft.url.length === 0 ? (
              <button
                type="button"
                onClick={pasteFromClipboard}
                className="text-muted hover:text-ink flex items-center gap-1.5 rounded-[8px] px-2.5 py-1.5 text-[13px] font-medium transition-colors"
              >
                <ClipboardIcon size={15} aria-hidden />
                Paste
              </button>
            ) : (
              <button
                type="button"
                onClick={clearLink}
                aria-label="Clear the link"
                className="text-muted hover:text-ink hover:bg-surface-2 flex items-center justify-center rounded-[8px] p-1.5 transition-colors"
              >
                <XIcon size={16} weight="bold" />
              </button>
            )}
          </div>
        </motion.div>

        {pasteError ? (
          <p role="alert" className="text-danger text-[13px] leading-snug">
            {pasteError}
          </p>
        ) : null}

        {/* The parser owns this wording, so the list of platforms cannot drift
          between the check and the message. */}
        {showLinkError && "error" in linkCheck ? (
          <p role="alert" className="text-danger text-[13px] leading-snug">
            {linkCheck.error}
          </p>
        ) : null}

        {/* Keyed per source: switching sources swaps context instantly instead of
          leaving the previous one's preview or error animating out on top of
          the new result. */}
        <AnimatePresence key={active ?? "none"} initial={false} mode="wait">
          {/* A carousel's "main" item is just the first one, so showing it above
            the grid states something about the post that is not true. The grid
            is the honest representation. */}
          {meta && !multiItem ? (
            <motion.div
              key="preview"
              initial={reduce ? false : { opacity: 0, y: 8 }}
              animate={{ opacity: 1, y: 0 }}
              exit={reduce ? { opacity: 0 } : { opacity: 0, y: -6 }}
              transition={{ duration: 0.3, ease: [0.16, 1, 0.3, 1] }}
              className="border-line bg-surface rounded-card flex gap-3.5 border p-3"
            >
              {meta.thumbnail ? (
                // Thumbnails come from several CDN hosts, so a plain img avoids
                // whitelisting every possible remote pattern.
                // eslint-disable-next-line @next/next/no-img-element
                <img
                  src={meta.thumbnail}
                  alt=""
                  className="bg-surface-2 h-[62px] w-28 shrink-0 rounded-[8px] object-cover"
                />
              ) : null}
              <div className="min-w-0 flex-1 self-center">
                <p className="text-ink line-clamp-2 text-[14px] leading-snug font-medium">
                  {meta.title}
                </p>
                <p className="text-muted mt-1 text-[12.5px]">
                  {[meta.uploader, formatDuration(meta.duration)]
                    .filter(Boolean)
                    .join(" · ")}
                </p>
              </div>
            </motion.div>
          ) : current?.status === "error" ? (
            <motion.p
              key="preview-error"
              initial={reduce ? false : { opacity: 0 }}
              animate={{ opacity: 1 }}
              exit={{ opacity: 0 }}
              className="text-muted border-line rounded-card border border-dashed px-3.5 py-3 text-[13px] leading-snug"
            >
              No preview available. {current.message} You can still try the
              download.
            </motion.p>
          ) : null}
        </AnimatePresence>

        {/* A carousel cannot be downloaded whole, so the post is laid out and the
          choice stays with the user. Nothing is preselected on purpose. */}
        <AnimatePresence initial={false}>
          {multiItem ? (
            <motion.div
              key="items"
              initial={reduce ? false : { opacity: 0, y: -6 }}
              animate={{ opacity: 1, y: 0 }}
              exit={reduce ? { opacity: 0 } : { opacity: 0, y: -6 }}
              transition={{ duration: 0.26, ease: [0.16, 1, 0.3, 1] }}
              className="flex flex-col gap-2"
            >
              <div className="flex items-center justify-between gap-3">
                <span className="text-muted text-[13px]">
                  {chosenNums.length > 0
                    ? `${chosenNums.length} of ${items.length} selected`
                    : `This post has ${items.length} items. Pick what you want.`}
                </span>
                <button
                  type="button"
                  onClick={() =>
                    toggleAllItems(
                      items.map((item) => item.num),
                      allChosen,
                    )
                  }
                  className="text-muted hover:text-ink hover:bg-surface-2 shrink-0 rounded-[8px] px-2 py-1 text-[12.5px] font-medium transition-colors"
                >
                  {allChosen ? "Clear all" : "Select all"}
                </button>
              </div>
              <div
                role="group"
                aria-label="Items to download"
                className="grid grid-cols-3 gap-2 sm:grid-cols-4"
              >
                {items.map((item) => {
                  const chosen = chosenNums.includes(item.num);
                  return (
                    <button
                      key={item.num}
                      type="button"
                      role="checkbox"
                      aria-checked={chosen}
                      aria-label={`Item ${item.num}, ${item.kind}`}
                      onClick={() => toggleItem(item.num)}
                      className={[
                        "rounded-control relative flex aspect-square items-center justify-center overflow-hidden border transition-colors",
                        chosen
                          ? "border-accent bg-surface-2"
                          : "border-line bg-surface hover:border-muted",
                      ].join(" ")}
                    >
                      {item.preview ? (
                        // eslint-disable-next-line @next/next/no-img-element
                        <img
                          src={item.preview}
                          alt=""
                          loading="lazy"
                          className="absolute inset-0 h-full w-full object-cover"
                        />
                      ) : (
                        <FilmSlateIcon size={20} className="text-muted" />
                      )}
                      <span className="bg-canvas/75 text-ink absolute top-1 left-1 rounded-[6px] px-1.5 py-px font-mono text-[11px]">
                        {item.num}
                      </span>
                      {chosen ? (
                        <span className="bg-accent text-accent-ink absolute top-1 right-1 flex h-5 w-5 items-center justify-center rounded-full">
                          <CheckIcon size={12} weight="bold" />
                        </span>
                      ) : null}
                      {item.width && item.height ? (
                        <span className="bg-canvas/75 text-muted absolute right-1 bottom-1 rounded-[6px] px-1.5 py-px font-mono text-[10px]">
                          {item.width}×{item.height}
                        </span>
                      ) : null}
                    </button>
                  );
                })}
              </div>
              {chosenNums.length > 0 ? (
                <p className="text-muted text-[12.5px] leading-snug">
                  {chosenNums.length === 1
                    ? `Item ${chosenNums[0]}, downloaded at full size.`
                    : `${chosenNums.length} items, downloaded at full size and bundled into one zip.`}
                </p>
              ) : null}
            </motion.div>
          ) : null}
        </AnimatePresence>

        {/* Nothing below here means anything until a source is known, so it stays
          out of the way until the link or a deliberate pick names one. */}
        <AnimatePresence initial={false}>
          {showOptions ? (
            <motion.div
              key="options"
              initial={reduce ? false : { opacity: 0, y: -6 }}
              animate={{ opacity: 1, y: 0 }}
              exit={reduce ? { opacity: 0 } : { opacity: 0, y: -6 }}
              transition={{ duration: 0.26, ease: [0.16, 1, 0.3, 1] }}
              className="flex flex-col gap-4"
            >
              {/* Resolution, audio and trimming belong to the yt-dlp path. A
                picked carousel item goes through gallery-dl, which fetches it
                at full size and has no such knobs, so offering them would be
                pretending. */}
              {!multiItem ? (
                <div className="flex flex-col gap-2">
                  <Segmented
                    name="format"
                    value={draft.mode}
                    onChange={(value) => patch({ mode: value })}
                    options={MODE_OPTIONS}
                    disabled={submitting}
                  />

                  {draft.mode === "video" ? (
                    // Only once the probe lands do we know which rungs exist, so
                    // until then there is nothing honest to show.
                    resolutions.length > 1 ? (
                      <>
                        <Segmented
                          name="resolution"
                          value={videoQuality}
                          onChange={(value) => patch({ videoQuality: value })}
                          options={resolutions}
                          disabled={submitting}
                        />
                        {/* Said before the download, not after 500 MB have landed. */}
                        {needsExternalPlayer ? (
                          <p className="text-muted text-[12.5px] leading-snug">
                            YouTube only offers H.264 up to 1080p, so this one
                            arrives as VP9 or AV1. QuickTime will refuse it. VLC
                            and IINA play it as is.
                          </p>
                        ) : null}
                      </>
                    ) : null
                  ) : (
                    <>
                      <Segmented
                        name="audio format"
                        value={draft.audioFormat}
                        onChange={(value) => patch({ audioFormat: value })}
                        options={AUDIO_OPTIONS}
                        disabled={submitting}
                      />
                      <p className="text-muted text-[12.5px] leading-snug">
                        {AUDIO_NOTES[draft.audioFormat]}
                      </p>
                    </>
                  )}
                </div>
              ) : null}

              {!multiItem ? (
                <div className="flex flex-col gap-3">
                  <button
                    type="button"
                    onClick={() => patch({ clipOn: !draft.clipOn })}
                    aria-pressed={draft.clipOn}
                    className={[
                      "rounded-control flex w-fit items-center gap-2 border px-3 py-1.5 text-[13px] font-medium transition-colors",
                      draft.clipOn
                        ? "border-accent text-ink bg-surface"
                        : "border-line text-muted hover:text-ink",
                    ].join(" ")}
                  >
                    <ScissorsIcon size={15} />
                    Trim a section
                  </button>

                  <AnimatePresence initial={false}>
                    {draft.clipOn ? (
                      <motion.div
                        key="clip"
                        initial={reduce ? false : { opacity: 0, y: -6 }}
                        animate={{ opacity: 1, y: 0 }}
                        exit={reduce ? { opacity: 0 } : { opacity: 0, y: -6 }}
                        transition={{ duration: 0.24, ease: [0.16, 1, 0.3, 1] }}
                        className="grid grid-cols-2 gap-3"
                      >
                        <Field
                          label="Start"
                          htmlFor="clip-start"
                          hint={clipHint}
                          error={clipStartError}
                        >
                          <input
                            id="clip-start"
                            value={draft.clipStart}
                            onChange={(event) =>
                              handleClipChange({
                                clipStart: maskTimecode(event.target.value),
                              })
                            }
                            placeholder="12:25"
                            inputMode="numeric"
                            aria-invalid={Boolean(clipStartError)}
                            className={`${inputClass} font-mono`}
                          />
                        </Field>
                        <Field
                          label="End"
                          htmlFor="clip-end"
                          hint={clipHint}
                          error={clipEndError}
                        >
                          <input
                            id="clip-end"
                            value={draft.clipEnd}
                            onChange={(event) =>
                              handleClipChange({
                                clipEnd: maskTimecode(event.target.value),
                              })
                            }
                            placeholder="13:05"
                            inputMode="numeric"
                            aria-invalid={Boolean(clipEndError)}
                            className={`${inputClass} font-mono`}
                          />
                        </Field>
                      </motion.div>
                    ) : null}
                  </AnimatePresence>
                </div>
              ) : null}

              {formError ? (
                <p
                  role="alert"
                  className="text-danger text-[13px] leading-snug"
                >
                  {formError}
                </p>
              ) : null}

              {/* A clip range that cannot work is refused before the press, not
                after it. The guards in `submit` stay as the actual rule. */}
              <button
                type="submit"
                disabled={
                  !linkValid ||
                  submitting ||
                  clipInvalid ||
                  // Nothing is preselected in a carousel, so there is genuinely
                  // nothing to download until the user picks at least one item.
                  (multiItem && chosenNums.length === 0)
                }
                className="bg-accent text-accent-ink rounded-control flex items-center justify-center gap-2 px-4 py-3 text-[15px] font-semibold whitespace-nowrap transition-transform active:scale-[0.99] disabled:cursor-not-allowed disabled:opacity-45"
              >
                {submitting ? (
                  <SpinnerGapIcon
                    size={18}
                    weight="bold"
                    className="motion-safe:animate-spin"
                  />
                ) : (
                  <DownloadSimpleIcon size={18} weight="bold" />
                )}
                Download
              </button>
            </motion.div>
          ) : null}
        </AnimatePresence>

        {/* Finished downloads are reference material, not the task at hand, so
          they fold away until asked for. */}
      </form>

      {jobs.length > 0 ? (
        <>
          {/* Dims the page behind the open sheet. Always mounted and faded by
              CSS, because a full-screen layer that gets stuck mid-animation
              swallows every click underneath it. */}
          <div
            aria-hidden
            onClick={() => setHistoryOpen(false)}
            className={[
              "bg-canvas/60 fixed inset-0 z-30 backdrop-blur-sm transition-opacity duration-300 motion-reduce:transition-none",
              historyOpen ? "opacity-100" : "pointer-events-none opacity-0",
            ].join(" ")}
          />

          {/* sticky, not fixed. A fixed bar leaves the flow and therefore has
              no idea the footer exists, so it sits on top of it at the end of
              the page. Sticky stays in the flow: it hugs the bottom of the
              viewport while there is page below it, then parks in its natural
              place above the footer once you reach the end. */}
          <section className="border-line bg-canvas/95 sticky bottom-[var(--player-h)] z-40 border-t backdrop-blur-md">
            <button
              type="button"
              onClick={() => setHistoryOpen((open) => !open)}
              aria-expanded={historyOpen}
              className="mx-auto flex w-full max-w-5xl items-center justify-between gap-3 px-5 py-3.5 text-left sm:px-8"
            >
              <span className="text-ink flex items-center gap-2 text-[13.5px] font-medium">
                Downloads
                <span className="bg-surface-2 text-muted rounded-full px-1.5 py-px font-mono text-[11px]">
                  {jobs.length}
                </span>
                {runningJobs > 0 ? (
                  <SpinnerGapIcon
                    size={14}
                    className="text-muted motion-safe:animate-spin"
                    aria-label={`${runningJobs} running`}
                  />
                ) : null}
              </span>
              <CaretDownIcon
                size={16}
                className={[
                  "text-muted transition-transform duration-300",
                  historyOpen ? "rotate-180" : "",
                ].join(" ")}
              />
            </button>

            {/* grid-template-rows 0fr to 1fr is the CSS way to animate to an
              automatic height. It measures nothing, so there is nothing to
              mis-measure: a Motion height animation here settled 24px short and
              clipped the last row of the list. */}
            <div
              className={[
                "grid transition-[grid-template-rows] duration-300 ease-out motion-reduce:transition-none",
                historyOpen ? "grid-rows-[1fr]" : "grid-rows-[0fr]",
              ].join(" ")}
            >
              <div className="overflow-hidden">
                <div
                  role="radiogroup"
                  aria-label="Layout"
                  className="border-line mx-auto flex w-full max-w-5xl justify-end gap-1 border-t px-5 py-2 sm:px-8"
                >
                  {(
                    [
                      { value: "grid", label: "Grid", Icon: SquaresFourIcon },
                      { value: "list", label: "List", Icon: ListIcon },
                    ] as const
                  ).map(({ value, label, Icon }) => (
                    <button
                      key={value}
                      type="button"
                      role="radio"
                      aria-checked={historyView === value}
                      aria-label={label}
                      onClick={() => setHistoryView(value)}
                      className={[
                        "flex items-center justify-center rounded-[8px] px-2 py-1.5 transition-colors",
                        historyView === value
                          ? "bg-surface-2 text-ink"
                          : "text-muted hover:text-ink",
                      ].join(" ")}
                    >
                      <Icon
                        size={16}
                        weight={historyView === value ? "fill" : "regular"}
                      />
                    </button>
                  ))}
                </div>

                <ul
                  className={[
                    // Its own scroll, so a long history never pushes the sheet
                    // past the top of the screen.
                    "mx-auto w-full max-w-5xl overflow-y-auto px-5 pb-6 sm:px-8",
                    "max-h-[60vh]",
                    historyView === "grid"
                      ? "grid grid-cols-2 gap-2.5 sm:grid-cols-4 lg:grid-cols-6"
                      : "flex flex-col gap-2.5",
                  ].join(" ")}
                >
                  <AnimatePresence initial={false}>
                    {jobs.map((job) =>
                      historyView === "grid" ? (
                        <JobTile
                          key={job.id}
                          job={job}
                          onRemoved={removeJob}
                          onPlayed={() => setHistoryOpen(false)}
                        />
                      ) : (
                        <JobCard
                          key={job.id}
                          job={job}
                          onRemoved={removeJob}
                          onPlayed={() => setHistoryOpen(false)}
                        />
                      ),
                    )}
                  </AnimatePresence>
                </ul>
              </div>
            </div>
          </section>
        </>
      ) : null}
    </>
  );
}
