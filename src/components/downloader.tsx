"use client";

import {
  MagnetIcon,
  CheckIcon,
  ClipboardIcon,
  DownloadSimpleIcon,
  FilmSlateIcon,
  InstagramLogoIcon,
  LinkSimpleIcon,
  PinterestLogoIcon,
  ScissorsIcon,
  SpinnerGapIcon,
  UploadSimpleIcon,
  WarningCircleIcon,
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
import type { PreviewView } from "@/lib/torrent";
import type { Version, VersionKind } from "@/lib/youtube-versions";
import {
  classifyPaste,
  formatDuration,
  heightLabel,
  maskTimecode,
  parseTimecode,
  type AudioFormat,
  type Quality,
  type Source,
  type VideoQuality,
} from "@/lib/validate";
import { DownloadsDrawer } from "./downloads-drawer";
import { TorrentPreviewCard } from "./torrent-preview";
import { Field, inputClass, Segmented } from "./ui";
import { VersionRow } from "./version-picker";
import {
  readTorrentFile,
  TorrentEngineProvider,
  useTorrentControl,
  type TorrentBody,
} from "./use-torrent-engine";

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
  /** Set when the link names a list of recordings rather than one of them. */
  playlist: PlaylistSummary | null;
};

/**
 * A list, as far as the page needs to know it: enough to say what was pasted
 * and how much of it there is. The item links stay on the server, which reads
 * them back from its own probe when the downloads start.
 */
type PlaylistSummary = {
  title: string;
  /**
   * What the source says the whole list holds. It can exceed `items.length`,
   * because one probe only reads so far into a channel.
   */
  count: number;
  items: { title: string; duration: number | null }[];
};

/**
 * Every probe result carries the link it belongs to, so a result for an older
 * link is simply ignored at render time instead of being cleared in an effect.
 */
type Probe =
  | { status: "loading"; forUrl: string }
  | { status: "ready"; forUrl: string; meta: Meta }
  | { status: "error"; forUrl: string; message: string };

/**
 * The counterpart lookup is tagged with the link it belongs to for the same
 * reason the probe is: it costs a search plus a probe, the field stays
 * editable while it runs, and an answer about a link that is no longer in the
 * field must never be shown as if it were about the current one.
 *
 * `kind` describes the link that was sent; `counterpart` is the other upload,
 * and null — the usual answer — means there is nothing to offer.
 */
type Versions = {
  forUrl: string;
  kind: VersionKind | null;
  counterpart: Version | null;
};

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

const SOURCE_ORDER: Source[] = [
  "youtube",
  "instagram",
  "tiktok",
  "pinterest",
  "x",
];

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

/**
 * The torrent engine's one subscription has to sit above everything that reads
 * it, and the workspace below reads it — so the exported component is nothing
 * but the mount point.
 */
export function Downloader({ startInAudio }: { startInAudio: boolean }) {
  return (
    <TorrentEngineProvider>
      <DownloadWorkspace startInAudio={startInAudio} />
    </TorrentEngineProvider>
  );
}

function DownloadWorkspace({ startInAudio }: { startInAudio: boolean }) {
  const reduce = useReducedMotion();
  /**
   * The control half only, never the queue: the drawer is what shows live
   * torrent progress, and this form has no business re-rendering every time
   * the engine reports a byte.
   */
  const engine = useTorrentControl();

  /**
   * Null until the user says otherwise. A pasted link names its own source, so
   * picking one up front is an option rather than a step.
   */
  const [active, setActive] = useState<Source | null>(null);
  /**
   * A starting point, not a lock: the music focus opens the form on audio, the
   * user can still switch to video on any link, and the reset after a submit
   * keeps whichever mode they last chose.
   */
  const [draft, setDraft] = useState<Draft>(
    startInAudio ? { ...EMPTY_DRAFT, mode: "audio" } : EMPTY_DRAFT,
  );
  /**
   * Kept out of the draft: it is an answer about a link rather than a choice
   * the user made, and nothing in the payload depends on it.
   */
  const [versions, setVersions] = useState<Versions | null>(null);

  const [formError, setFormError] = useState<string | null>(null);
  const [pasteError, setPasteError] = useState<string | null>(null);
  /** Collapsed by default; a new download opens it so progress is not hidden. */
  const [historyOpen, setHistoryOpen] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [jobs, setJobs] = useState<JobView[]>([]);

  /**
   * The torrent half of the field. A torrent is opaque until it is resolved,
   * so it gets a step the video sources do not need: read it, show what is
   * inside, and only then start it. The resolved body is held so pressing
   * Download does not go back out to the swarm for the same magnet.
   */
  const [torrentBody, setTorrentBody] = useState<TorrentBody | null>(null);
  const [torrentPreview, setTorrentPreview] = useState<PreviewView | null>(
    null,
  );
  const [torrentPending, setTorrentPending] = useState(false);
  const [dragging, setDragging] = useState(false);

  /**
   * One stream for the whole queue. It used to be one per download, which was
   * fine while a press meant a single file and broke the moment a list meant
   * several hundred: a browser holds six connections to an origin, so the rest
   * of the queue and the page's own requests would queue up behind them.
   */
  const stream = useRef<EventSource | null>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const fileRef = useRef<HTMLInputElement>(null);
  /**
   * The read whose answer is still wanted. Resolving a magnet can take a
   * minute, and the field stays editable throughout, so an answer that arrives
   * after the user moved on is dropped rather than shown as the current one.
   */
  const torrentRead = useRef<TorrentBody | null>(null);
  /** The last link actually sent to the probe, so it is never asked twice. */
  const probedUrl = useRef<string | null>(null);
  /**
   * The counterpart lookup whose answer is still wanted, held the same way the
   * torrent read is: the request takes seconds and the field stays editable,
   * so the answer is matched against this before it is kept.
   */
  const counterpartAsk = useRef<string | null>(null);

  const patch = useCallback((changes: Partial<Draft>) => {
    setDraft((current) => ({ ...current, ...changes }));
  }, []);

  /** The server already deleted it, so this just drops the row. */
  const removeJob = useCallback((id: string) => {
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
      })
      .catch(() => {});
  }, []);

  // Restore the queue after a reload so long downloads are not lost.
  useEffect(() => {
    syncJobs();
  }, [syncJobs]);

  useRefreshOnFocus(syncJobs);

  /**
   * Opened once and left open. The stream sends the current state of every job
   * on connect, so there is nothing to re-arm after a reload, and its errors
   * are deliberately not handled: an EventSource reconnects by itself, which
   * is exactly what a connection meant to outlive a restarted dev server
   * should do.
   */
  useEffect(() => {
    const source = new EventSource("/api/jobs/events");
    stream.current = source;

    source.onmessage = (event) => {
      upsertJob(JSON.parse(event.data) as JobView);
    };

    return () => {
      source.close();
      stream.current = null;
    };
  }, [upsertJob]);

  /**
   * One field, three outcomes. A magnet and a YouTube link arrive the same
   * way, so what was pasted is decided once, here, and every branch below
   * reads the answer rather than parsing the string again.
   */
  const paste = classifyPaste(draft.url);
  const isTorrentPaste = paste.kind === "torrent";
  /** Only a video source is probed: resolving a magnet is joining a swarm. */
  const normalizedUrl = paste.kind === "source" ? paste.url : null;
  const showLinkError = draft.url.trim().length > 0 && paste.kind === "error";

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

  /**
   * A list is not a download, it is a number of them. Nothing about it is
   * assumed: the count is shown and the press is what turns it into jobs,
   * because queueing a few hundred files is not something to discover
   * afterwards.
   */
  const playlist = meta?.playlist ?? null;
  // How many will actually be queued, which is not always the whole list.
  const queueCount = playlist?.items.length ?? 0;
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

  /**
   * Asked only after the main probe has landed, and only for YouTube: the two
   * versions are a YouTube Music arrangement, and no other platform has them.
   * `meta` is already the probe for the link in the field, so this cannot be
   * asked about an older one.
   */
  // A list has no second upload to offer: the question is about one recording.
  const counterpartUrl =
    meta?.source === "youtube" && meta.playlist === null ? normalizedUrl : null;

  /**
   * The second lookup, deliberately on its own: it costs a search plus a probe
   * and nothing on screen waits for it. The options panel is already rendered
   * from the first probe, so this only ever adds a control once it has an
   * answer — it never gates, clears or re-mounts what is there.
   */
  useEffect(() => {
    if (counterpartUrl === null) return;
    // One ask per link. The answer is kept keyed by url, so coming back to a
    // link that was already looked up shows the control without asking again.
    if (counterpartAsk.current === counterpartUrl) return;
    counterpartAsk.current = counterpartUrl;

    const controller = new AbortController();
    fetch("/api/probe/counterpart", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ url: counterpartUrl }),
      signal: controller.signal,
    })
      .then((res) => res.json())
      .then((data: Partial<Omit<Versions, "forUrl">>) => {
        // The ref names the lookup still wanted. An answer for a link the user
        // has since replaced is dropped rather than shown as the current one.
        if (counterpartAsk.current !== counterpartUrl) return;
        setVersions({
          forUrl: counterpartUrl,
          kind: data.kind ?? null,
          counterpart: data.counterpart ?? null,
        });
      })
      .catch((err: Error) => {
        // An aborted ask belongs to a link that is gone; its answer would be
        // dropped at render time anyway.
        if (err.name === "AbortError") return;
        if (counterpartAsk.current !== counterpartUrl) return;
        // The route reports "none found" as nulls, so reaching here means the
        // request itself failed. Recorded as nulls all the same: there is
        // nothing to offer, and the in-flight hint must not hang for ever.
        setVersions({ forUrl: counterpartUrl, kind: null, counterpart: null });
      });

    return () => controller.abort();
  }, [counterpartUrl]);

  /**
   * The counterpart for the link currently in the field, and only when one was
   * actually found. Matching on `forUrl` at render time is the second half of
   * the stale guard: state that outlived its link is ignored rather than
   * cleared in an effect.
   */
  const matchedVersions =
    versions !== null && versions.forUrl === normalizedUrl ? versions : null;

  /**
   * The lookup has been asked for and has not answered yet. Derived rather
   * than stored for the same reason the answer is matched on `forUrl`: state
   * kept for an older link leaves this true for the new one by itself, with no
   * effect clearing anything.
   */
  const versionsPending =
    counterpartUrl !== null &&
    (versions === null || versions.forUrl !== counterpartUrl);

  const versionChoice: { current: VersionKind; counterpart: Version } | null =
    matchedVersions !== null && matchedVersions.counterpart !== null
      ? {
          counterpart: matchedVersions.counterpart,
          // The route can name a counterpart while leaving `kind` null. The
          // counterpart is the other one by definition, so the current version
          // is whatever that is not.
          current:
            matchedVersions.kind ??
            (matchedVersions.counterpart.kind === "song" ? "video" : "song"),
        }
      : null;

  /** The link names its own source, so pasting is the whole interaction. */
  function handleUrlChange(value: string) {
    setFormError(null);
    patch({ url: value });
    // A torrent resolved from an older link is not about this one any more.
    discardTorrent();

    const parsed = classifyPaste(value);
    if (parsed.kind === "source") setActive(parsed.source);
  }

  /** Drops whatever a previous magnet or file resolved to, without stopping it. */
  function discardTorrent() {
    torrentRead.current = null;
    setTorrentPreview(null);
    setTorrentBody(null);
    if (fileRef.current) fileRef.current.value = "";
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
    discardTorrent();
    inputRef.current?.focus();
  }

  /**
   * Resolves a magnet, a .torrent link or a dropped file into what is inside
   * it. Nothing is started here: this is the step that lets the user see the
   * contents first, which is the whole reason a torrent is not added on paste.
   */
  async function readTorrent(body: TorrentBody) {
    torrentRead.current = body;
    setTorrentPending(true);
    setFormError(null);
    try {
      const preview = await engine.describe(body);
      if (torrentRead.current !== body) return;
      setTorrentBody(body);
      setTorrentPreview(preview);
    } catch (error) {
      if (torrentRead.current !== body) return;
      setFormError(
        error instanceof Error ? error.message : "That did not work.",
      );
    } finally {
      // A read that was replaced leaves the spinner to whoever replaced it;
      // one that was abandoned outright has nothing left to wait for.
      if (torrentRead.current === body || torrentRead.current === null) {
        setTorrentPending(false);
      }
    }
  }

  async function startTorrent() {
    if (!torrentBody) return;
    setTorrentPending(true);
    setFormError(null);
    try {
      await engine.add(torrentBody);
      discardTorrent();
      patch({ url: "" });
      // Hiding a download the user just started would be the wrong kind of tidy.
      setHistoryOpen(true);
    } catch (error) {
      setFormError(
        error instanceof Error ? error.message : "That did not work.",
      );
    } finally {
      setTorrentPending(false);
    }
  }

  async function acceptTorrentFile(file: File | null | undefined) {
    if (!file) return;
    if (!file.name.toLowerCase().endsWith(".torrent")) {
      setFormError("That is not a .torrent file.");
      return;
    }
    let body: TorrentBody;
    try {
      body = { torrentBase64: await readTorrentFile(file) };
    } catch {
      setFormError("That file could not be read.");
      return;
    }
    await readTorrent(body);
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

    const parsed = classifyPaste(draft.url);
    if (parsed.kind === "error") {
      setFormError(parsed.error);
      return;
    }

    // Enter in the field has to do the right thing for whichever kind of link
    // is in it, so the two paths fork here rather than at two submit buttons.
    if (parsed.kind === "torrent") {
      await readTorrent({ url: parsed.url });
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

    // A list sends the link and the format, nothing else. The titles and the
    // artwork belong to the items, and the server reads those from the probe.
    const payload = playlist
      ? { url: parsed.url, quality, playlist: true }
      : {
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

      // One job or a few hundred: the open stream reports all of them from
      // here, so this only has to put them on screen without waiting for it.
      const started: JobView[] = Array.isArray(data.jobs)
        ? (data.jobs as JobView[])
        : [data.job as JobView];
      for (const job of started) upsertJob(job);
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

  /**
   * The torrent path's own three states, mutually exclusive with the options
   * block above: that one needs a settled probe, and a magnet is never probed.
   * The upload box only shows while the field is empty — once there is a link
   * in it, two ways to start the same thing is one too many.
   */
  const showTorrentRead = isTorrentPaste && torrentPreview === null;
  const showTorrentUpload =
    draft.url.trim().length === 0 && torrentPreview === null && !probing;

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
            "pointer-events-none fixed inset-0 z-30 bg-canvas/70 backdrop-blur-md",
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
              <h1 className="text-[34px] leading-[1.05] font-semibold tracking-tight text-ink sm:text-[42px]">
                You need it?
                <br />
                <span className="text-accent">Download it.</span>
              </h1>
              <p className="text-[14px] text-muted">
                Five platforms, plus torrents. Full quality. All local.
              </p>

              {/* The platform buttons were a control and had to go: the field
                  reads the link itself. This is the opposite — it answers
                  "what can I paste here?" without asking to be clicked, so
                  nobody has to guess and be told off by an error. */}
              <ul className="mt-1 flex flex-wrap items-center gap-x-3.5 gap-y-2 text-[12.5px] text-muted">
                {SOURCE_ORDER.map((source) => {
                  const { label, Icon } = SOURCE_META[source];
                  return (
                    <li key={source} className="flex items-center gap-1.5">
                      <Icon size={15} aria-hidden />
                      {label}
                    </li>
                  );
                })}
                <li className="flex items-center gap-1.5">
                  <MagnetIcon size={15} aria-hidden />
                  Magnet or .torrent
                </li>
              </ul>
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
            className="pointer-events-none absolute top-1/2 left-4 -translate-y-1/2 text-muted"
          />
          <input
            id="url"
            name="url"
            // Not type="url": a magnet is a valid URL to the parser but the
            // browser's own validation would rather not submit one, and that
            // failure is silent. `classifyPaste` is the check that matters.
            type="text"
            inputMode="url"
            autoComplete="off"
            spellCheck={false}
            autoFocus
            aria-label="Link or magnet"
            aria-busy={probing}
            placeholder="Paste a link or a magnet"
            value={draft.url}
            onChange={(event) => handleUrlChange(event.target.value)}
            ref={inputRef}
            className={[
              "w-full rounded-card border border-line bg-surface pl-11 text-ink transition-[padding,font-size,color,border-color] duration-300 outline-none placeholder:text-muted focus:border-accent",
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
                className="flex items-center gap-1.5 rounded-[8px] px-2.5 py-1.5 text-[13px] font-medium text-muted transition-colors hover:text-ink"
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
                className="flex items-center gap-1.5 rounded-[8px] px-2.5 py-1.5 text-[13px] font-medium text-muted transition-colors hover:text-ink"
              >
                <ClipboardIcon size={15} aria-hidden />
                Paste
              </button>
            ) : (
              <button
                type="button"
                onClick={clearLink}
                aria-label="Clear the link"
                className="flex items-center justify-center rounded-[8px] p-1.5 text-muted transition-colors hover:bg-surface-2 hover:text-ink"
              >
                <XIcon size={16} weight="bold" />
              </button>
            )}
          </div>
        </motion.div>

        {pasteError ? (
          <p role="alert" className="text-[13px] leading-snug text-danger">
            {pasteError}
          </p>
        ) : null}

        {/* The parser owns this wording, so the list of platforms cannot drift
          between the check and the message. */}
        {showLinkError && paste.kind === "error" ? (
          <p role="alert" className="text-[13px] leading-snug text-danger">
            {paste.error}
          </p>
        ) : null}

        {/* The torrent half of the field. It never shows at the same time as
          the yt-dlp options below: those need a settled probe, and a magnet is
          never probed. */}
        {showTorrentRead || torrentPreview !== null || showTorrentUpload ? (
          <div className="flex flex-col gap-3">
            {/* Only raised once the user is actually holding a torrent: a
              yt-dlp download does not care that the engine is down. */}
            {engine.engineError !== null &&
            (isTorrentPaste || torrentPreview !== null) ? (
              <p
                role="alert"
                className="flex gap-2.5 rounded-card border border-dashed border-line px-3.5 py-3 text-[13px] leading-snug text-muted"
              >
                <WarningCircleIcon
                  size={16}
                  className="mt-px shrink-0"
                  aria-hidden
                />
                {engine.engineError}
              </p>
            ) : null}

            {formError ? (
              <p role="alert" className="text-[13px] leading-snug text-danger">
                {formError}
              </p>
            ) : null}

            {showTorrentRead ? (
              <>
                <button
                  type="submit"
                  disabled={torrentPending}
                  className="flex items-center justify-center gap-2 rounded-control bg-accent px-4 py-3 text-[15px] font-semibold whitespace-nowrap text-accent-ink transition-transform active:scale-[0.99] disabled:cursor-not-allowed disabled:opacity-45"
                >
                  {torrentPending ? (
                    <SpinnerGapIcon
                      size={18}
                      weight="bold"
                      className="motion-safe:animate-spin"
                    />
                  ) : (
                    <MagnetIcon size={18} weight="bold" />
                  )}
                  {torrentPending ? "Reading it" : "Read this torrent"}
                </button>
                <p className="text-[12.5px] leading-snug text-muted">
                  Nothing starts until you have seen what is inside. Reading a
                  magnet means asking the swarm for its file list, which can
                  take a minute.
                </p>
              </>
            ) : null}

            {torrentPreview ? (
              <TorrentPreviewCard
                preview={torrentPreview}
                busy={torrentPending}
                onStart={() => void startTorrent()}
                onDiscard={discardTorrent}
              />
            ) : null}

            {/* A .torrent is a file, so it is handed over as one. Moved here
              from the tool that used to own it: the queue is one queue now, and
              this is the only place a transfer is started. */}
            {showTorrentUpload ? (
              <>
                <input
                  ref={fileRef}
                  id="torrent-file"
                  type="file"
                  accept=".torrent,application/x-bittorrent"
                  className="sr-only"
                  disabled={torrentPending}
                  onChange={(event) =>
                    void acceptTorrentFile(event.target.files?.[0])
                  }
                />
                <label
                  htmlFor="torrent-file"
                  aria-busy={torrentPending}
                  onDragOver={(event) => {
                    event.preventDefault();
                    setDragging(true);
                  }}
                  onDragLeave={() => setDragging(false)}
                  onDrop={(event) => {
                    event.preventDefault();
                    setDragging(false);
                    void acceptTorrentFile(event.dataTransfer.files?.[0]);
                  }}
                  className={[
                    "flex w-full cursor-pointer items-center justify-center gap-2 rounded-card border border-dashed px-6 py-4 text-center text-[13px] transition-colors",
                    dragging
                      ? "border-accent bg-surface text-ink"
                      : "border-line text-muted hover:border-muted",
                  ].join(" ")}
                >
                  {/* A dropped file is read over the network like a magnet is,
                    so the box itself says it is working: there is no other
                    control on screen to put a spinner on. */}
                  {torrentPending ? (
                    <>
                      <SpinnerGapIcon
                        size={16}
                        aria-hidden
                        className="motion-safe:animate-spin"
                      />
                      Reading that file
                    </>
                  ) : (
                    <>
                      <UploadSimpleIcon size={16} aria-hidden />
                      Or drop a .torrent file here
                    </>
                  )}
                </label>
              </>
            ) : null}
          </div>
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
              className="flex flex-col gap-2.5 rounded-card border border-line bg-surface p-3"
            >
              <div className="flex gap-3.5">
                {meta.thumbnail ? (
                  // Thumbnails come from several CDN hosts, so a plain img
                  // avoids whitelisting every possible remote pattern.
                  // eslint-disable-next-line @next/next/no-img-element
                  <img
                    src={meta.thumbnail}
                    alt=""
                    className="h-[62px] w-28 shrink-0 rounded-[8px] bg-surface-2 object-cover"
                  />
                ) : null}
                <div className="min-w-0 flex-1 self-center">
                  <p className="line-clamp-2 text-[14px] leading-snug font-medium text-ink">
                    {meta.title}
                  </p>
                  <p className="mt-1 text-[12.5px] text-muted">
                    {[meta.uploader, formatDuration(meta.duration)]
                      .filter(Boolean)
                      .join(" · ")}
                  </p>
                </div>
              </div>
              {/* YouTube Music publishes the same recording twice, and until
                now the app made the user go and find the other one. The choice
                belongs here, next to the title: it says which recording is
                being downloaded, which is a different question from the format
                bars below. Mounted with the card rather than with the answer,
                so the four-second wait is visible and the answer — chips or,
                usually, nothing — lands in a row that is already there. */}
              {counterpartUrl !== null ? (
                <VersionRow
                  pending={versionsPending}
                  current={versionChoice?.current ?? null}
                  currentDuration={duration}
                  counterpartDuration={
                    versionChoice?.counterpart.duration ?? null
                  }
                  disabled={submitting}
                  // Switching is a pasted link like any other: the field takes
                  // the other url and the one probe path re-runs, so the
                  // ladder, the codec note and the clip limits all come back
                  // for that video rather than being patched up here.
                  onSwitch={() => {
                    if (versionChoice !== null)
                      handleUrlChange(versionChoice.counterpart.url);
                  }}
                />
              ) : null}
            </motion.div>
          ) : current?.status === "error" ? (
            <motion.p
              key="preview-error"
              initial={reduce ? false : { opacity: 0 }}
              animate={{ opacity: 1 }}
              exit={{ opacity: 0 }}
              className="rounded-card border border-dashed border-line px-3.5 py-3 text-[13px] leading-snug text-muted"
            >
              No preview available. {current.message} You can still try the
              download.
            </motion.p>
          ) : null}
        </AnimatePresence>

        {/* What a list is going to cost, said before the press rather than
          discovered in the downloads folder. The titles are there so it is
          recognisably the right list, and the count is the whole point. */}
        <AnimatePresence initial={false}>
          {playlist ? (
            <motion.div
              key="playlist"
              initial={reduce ? false : { opacity: 0, y: -6 }}
              animate={{ opacity: 1, y: 0 }}
              exit={reduce ? { opacity: 0 } : { opacity: 0, y: -6 }}
              transition={{ duration: 0.26, ease: [0.16, 1, 0.3, 1] }}
              className="flex flex-col gap-2.5 rounded-card border border-line bg-surface p-3.5"
            >
              <div className="flex items-baseline justify-between gap-3">
                <p className="text-[13px] font-medium text-ink">
                  This is a list, not one video
                </p>
                <span className="shrink-0 font-mono text-[12.5px] text-muted">
                  {queueCount === playlist.count
                    ? `${playlist.count} items`
                    : `${queueCount} of ${playlist.count}`}
                </span>
              </div>

              <p className="text-[12.5px] leading-snug text-muted">
                {queueCount === 1
                  ? "One download will be queued."
                  : `${queueCount} downloads will be queued, two at a time, each its own file.`}
                {queueCount < playlist.count
                  ? ` The list holds ${playlist.count}; this reads the first ${queueCount}.`
                  : ""}
              </p>

              <ul className="max-h-44 overflow-y-auto rounded-[8px] border border-line bg-canvas/40 px-2.5 py-1.5">
                {playlist.items.map((item, index) => (
                  <li
                    key={`${index}-${item.title}`}
                    className="flex gap-2.5 border-b border-line/60 py-1.5 text-[12.5px] leading-snug last:border-b-0"
                  >
                    <span className="w-7 shrink-0 text-right font-mono text-muted">
                      {index + 1}
                    </span>
                    <span className="min-w-0 flex-1 truncate text-ink">
                      {item.title}
                    </span>
                    {item.duration !== null ? (
                      <span className="shrink-0 font-mono text-muted">
                        {formatDuration(item.duration)}
                      </span>
                    ) : null}
                  </li>
                ))}
              </ul>
            </motion.div>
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
                <span className="text-[13px] text-muted">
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
                  className="shrink-0 rounded-[8px] px-2 py-1 text-[12.5px] font-medium text-muted transition-colors hover:bg-surface-2 hover:text-ink"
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
                        "relative flex aspect-square items-center justify-center overflow-hidden rounded-control border transition-colors",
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
                      <span className="absolute top-1 left-1 rounded-[6px] bg-canvas/75 px-1.5 py-px font-mono text-[11px] text-ink">
                        {item.num}
                      </span>
                      {chosen ? (
                        <span className="absolute top-1 right-1 flex h-5 w-5 items-center justify-center rounded-full bg-accent text-accent-ink">
                          <CheckIcon size={12} weight="bold" />
                        </span>
                      ) : null}
                      {item.width && item.height ? (
                        <span className="absolute right-1 bottom-1 rounded-[6px] bg-canvas/75 px-1.5 py-px font-mono text-[10px] text-muted">
                          {item.width}×{item.height}
                        </span>
                      ) : null}
                    </button>
                  );
                })}
              </div>
              {chosenNums.length > 0 ? (
                <p className="text-[12.5px] leading-snug text-muted">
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
                          <p className="text-[12.5px] leading-snug text-muted">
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
                      <p className="text-[12.5px] leading-snug text-muted">
                        {AUDIO_NOTES[draft.audioFormat]}
                      </p>
                    </>
                  )}
                </div>
              ) : null}

              {/* A single range cannot mean anything across a list: the same
                two timecodes would be cut out of every item in it. */}
              {!multiItem && playlist === null ? (
                <div className="flex flex-col gap-3">
                  <button
                    type="button"
                    onClick={() => patch({ clipOn: !draft.clipOn })}
                    aria-pressed={draft.clipOn}
                    className={[
                      "flex w-fit items-center gap-2 rounded-control border px-3 py-1.5 text-[13px] font-medium transition-colors",
                      draft.clipOn
                        ? "border-accent bg-surface text-ink"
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
                  className="text-[13px] leading-snug text-danger"
                >
                  {formError}
                </p>
              ) : null}

              {/* A clip range that cannot work is refused before the press, not
                after it. The guards in `submit` stay as the actual rule. */}
              <button
                type="submit"
                disabled={
                  paste.kind !== "source" ||
                  submitting ||
                  clipInvalid ||
                  // Nothing is preselected in a carousel, so there is genuinely
                  // nothing to download until the user picks at least one item.
                  (multiItem && chosenNums.length === 0)
                }
                className="flex items-center justify-center gap-2 rounded-control bg-accent px-4 py-3 text-[15px] font-semibold whitespace-nowrap text-accent-ink transition-transform active:scale-[0.99] disabled:cursor-not-allowed disabled:opacity-45"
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
                {/* The number is on the button because the button is what
                  commits to it. "Download" over a list of four hundred says
                  nothing about what is about to happen. */}
                {playlist && queueCount > 1
                  ? `Download all ${queueCount}`
                  : "Download"}
              </button>
            </motion.div>
          ) : null}
        </AnimatePresence>

        {/* Finished downloads are reference material, not the task at hand, so
          they fold away until asked for. */}
      </form>

      <DownloadsDrawer
        jobs={jobs}
        open={historyOpen}
        onOpenChange={setHistoryOpen}
        onRemoveJob={removeJob}
      />
    </>
  );
}
