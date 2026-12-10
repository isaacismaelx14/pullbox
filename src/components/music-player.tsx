"use client";

import {
  MicrophoneStageIcon,
  MusicNoteIcon,
  PauseIcon,
  PlayIcon,
  SkipBackIcon,
  SkipForwardIcon,
  SpeakerHighIcon,
  SpeakerSimpleXIcon,
  XIcon,
} from "@phosphor-icons/react";
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import type { MusicTrack } from "@/lib/music";
import { parseTrackName } from "@/lib/track-name";
import type { Lyrics } from "@/lib/lyrics";
import { IconButton } from "./ui";

/**
 * What the bar needs to show a track. Deliberately not MusicTrack: the queue
 * outlives the library list it came from, and a tag edit elsewhere should not
 * leave the bar holding a stale object it cannot refresh.
 */
export type PlayerTrack = {
  id: string;
  title: string;
  artist: string | null;
  /**
   * Bumped when the file's artwork is replaced. The cover lives at a stable
   * URL, so without something changing in the request the webview keeps
   * serving the picture it already has.
   */
  artworkVersion?: number;
};

export function toPlayerTrack(track: MusicTrack): PlayerTrack {
  // Same reading as the card's heading, so the bar does not contradict the
  // list it was started from.
  const parsed = parseTrackName(
    track.tags.title ?? track.jobTitle,
    track.tags.artist,
  );
  return {
    id: track.id,
    title: parsed.title || track.tags.title?.trim() || track.jobTitle,
    artist: track.tags.artist?.trim() || parsed.artist,
  };
}

type MusicPlayerApi = {
  /** Starts `track`, with `queue` as what Next and Previous walk through. */
  playTrack: (track: PlayerTrack, queue?: PlayerTrack[]) => void;
  /** Stops the song without clearing the bar, for when a video takes over. */
  pause: () => void;
  /**
   * Re-labels a loaded track. The bar holds the names it was handed when
   * playback started, so saving tags left it showing the old ones.
   */
  relabel: (id: string, next: { title: string; artist: string | null }) => void;
  /** Fetches the artwork again, after the file's cover is replaced. */
  refreshArtwork: (id: string) => void;
  /** The id now loaded, so a list can mark its own row. */
  currentId: string | null;
  playing: boolean;
};

const MusicPlayerContext = createContext<MusicPlayerApi | null>(null);

export function useMusicPlayer(): MusicPlayerApi {
  const api = useContext(MusicPlayerContext);
  if (!api) {
    throw new Error("useMusicPlayer needs a MusicPlayerProvider above it.");
  }
  return api;
}

/**
 * The audio element lives here, above the tool panels, and is never unmounted
 * while the app is open. That is the whole point of the bar: switching to
 * Download or Torrent re-renders the panel below but leaves this element (and
 * the sound) exactly where it was. Putting <audio> inside the Music panel
 * would stop playback the moment you looked at another tool.
 */
export function MusicPlayerProvider({ children }: { children: ReactNode }) {
  const audioRef = useRef<HTMLAudioElement>(null);
  const [queue, setQueue] = useState<PlayerTrack[]>([]);
  const [index, setIndex] = useState(-1);
  const [playing, setPlaying] = useState(false);
  const [position, setPosition] = useState(0);
  const [duration, setDuration] = useState(0);
  const [muted, setMuted] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);
  const [lyricsOpen, setLyricsOpen] = useState(false);

  const current = index >= 0 ? (queue[index] ?? null) : null;

  const playTrack = useCallback(
    (track: PlayerTrack, nextQueue?: PlayerTrack[]) => {
      const list = nextQueue && nextQueue.length > 0 ? nextQueue : [track];
      const at = list.findIndex((item) => item.id === track.id);
      setQueue(list);
      setIndex(at >= 0 ? at : 0);
      setFailed(null);
      setPosition(0);
      setDuration(0);
    },
    [],
  );

  const step = useCallback(
    (delta: number) => {
      setIndex((at) => {
        const next = at + delta;
        if (next < 0 || next >= queue.length) return at;
        setFailed(null);
        setPosition(0);
        setDuration(0);
        return next;
      });
    },
    [queue.length],
  );

  const close = useCallback(() => {
    const audio = audioRef.current;
    if (audio) audio.pause();
    setQueue([]);
    setIndex(-1);
    setPlaying(false);
    setFailed(null);
  }, []);

  const relabel = useCallback(
    (id: string, next: { title: string; artist: string | null }) => {
      // Guarded so a save on a track that is not loaded costs no render.
      setQueue((list) =>
        list.some((item) => item.id === id)
          ? list.map((item) => (item.id === id ? { ...item, ...next } : item))
          : list,
      );
    },
    [],
  );

  const refreshArtwork = useCallback((id: string) => {
    setQueue((list) =>
      list.some((item) => item.id === id)
        ? list.map((item) =>
            item.id === id
              ? { ...item, artworkVersion: (item.artworkVersion ?? 0) + 1 }
              : item,
          )
        : list,
    );
  }, []);

  const pause = useCallback(() => {
    audioRef.current?.pause();
  }, []);

  const toggle = useCallback(() => {
    const audio = audioRef.current;
    if (!audio) return;
    if (audio.paused) void audio.play().catch(() => {});
    else audio.pause();
  }, []);

  // A new track means a new src, so ask for playback once it can start.
  useEffect(() => {
    const audio = audioRef.current;
    if (!audio || !current) return;
    void audio.play().catch(() => {
      // Autoplay refusal is not an error worth a banner: the user pressed
      // Play on a card, so the bar simply shows as paused and waits.
      setPlaying(false);
    });
  }, [current]);

  /**
   * macOS shows whatever is playing in Control Center, on the lock screen and
   * under the media keys — but only for a page that declares it. Without this
   * Pullbox appeared there as a blank row with the app's own icon, while the
   * song it was playing stayed invisible to the system.
   */
  useEffect(() => {
    if (!("mediaSession" in navigator)) return;
    const session = navigator.mediaSession;

    if (!current) {
      session.metadata = null;
      session.playbackState = "none";
      return;
    }

    session.metadata = new MediaMetadata({
      title: current.title,
      artist: current.artist ?? "",
      artwork: [
        {
          // Absolute, because the system fetches this itself rather than
          // resolving it against the page.
          src: new URL(
            `/api/music/${current.id}/cover${
              current.artworkVersion ? `?v=${current.artworkVersion}` : ""
            }`,
            window.location.origin,
          ).toString(),
          sizes: "512x512",
        },
      ],
    });
  }, [current]);

  useEffect(() => {
    if (!("mediaSession" in navigator)) return;
    navigator.mediaSession.playbackState = playing ? "playing" : "paused";
  }, [playing]);

  /**
   * Feeds the system's own scrubber. Read off the element rather than off
   * `position`, so this runs when the length settles instead of on every tick.
   */
  useEffect(() => {
    if (!("mediaSession" in navigator)) return;
    const audio = audioRef.current;
    if (!audio || !Number.isFinite(duration) || duration <= 0) return;
    try {
      navigator.mediaSession.setPositionState({
        duration,
        position: Math.min(audio.currentTime, duration),
        playbackRate: audio.playbackRate,
      });
    } catch {
      // Older webviews reject a position state they cannot show.
    }
  }, [duration, playing]);

  /**
   * The media keys and the Control Center buttons arrive here. Previous and
   * Next are registered as null when the queue cannot move, which is what
   * greys them out in the system UI instead of leaving a dead button.
   */
  useEffect(() => {
    if (!("mediaSession" in navigator)) return;
    const session = navigator.mediaSession;

    const handlers: [MediaSessionAction, MediaSessionActionHandler | null][] = [
      ["play", () => toggle()],
      ["pause", () => toggle()],
      ["previoustrack", index > 0 ? () => step(-1) : null],
      ["nexttrack", index < queue.length - 1 ? () => step(1) : null],
      [
        "seekto",
        (details) => {
          const audio = audioRef.current;
          if (!audio || details.seekTime === undefined) return;
          audio.currentTime = details.seekTime;
        },
      ],
    ];

    for (const [action, handler] of handlers) {
      try {
        session.setActionHandler(action, handler);
      } catch {
        // An action this webview does not know about is not worth a failure.
      }
    }

    return () => {
      for (const [action] of handlers) {
        try {
          session.setActionHandler(action, null);
        } catch {
          // Same: tearing down an unsupported action is a no-op.
        }
      }
    };
  }, [toggle, step, index, queue.length]);

  /**
   * The bar is fixed, so anything else anchored to the bottom of the window
   * would sit under it. Publishing its height lets those elements park above
   * it without importing this module or hard-coding the number.
   */
  useEffect(() => {
    const root = document.documentElement;
    root.style.setProperty("--player-h", current ? "70px" : "0px");
    return () => root.style.setProperty("--player-h", "0px");
  }, [current]);

  const api = useMemo<MusicPlayerApi>(
    () => ({
      playTrack,
      pause,
      relabel,
      refreshArtwork,
      currentId: current?.id ?? null,
      playing,
    }),
    [playTrack, pause, relabel, refreshArtwork, current?.id, playing],
  );

  return (
    <MusicPlayerContext.Provider value={api}>
      {children}

      {current ? (
        <>
          {/* The bar is fixed, so without this the last card sits under it. */}
          <div aria-hidden className="h-[70px]" />
          <MusicBar
            track={current}
            playing={playing}
            position={position}
            duration={duration}
            muted={muted}
            failed={failed}
            hasPrevious={index > 0}
            hasNext={index < queue.length - 1}
            onToggle={toggle}
            onPrevious={() => step(-1)}
            onNext={() => step(1)}
            onSeek={(seconds) => {
              const audio = audioRef.current;
              if (audio) audio.currentTime = seconds;
              setPosition(seconds);
            }}
            onToggleMute={() => {
              const audio = audioRef.current;
              if (!audio) return;
              audio.muted = !audio.muted;
              setMuted(audio.muted);
            }}
            onClose={close}
            lyricsOpen={lyricsOpen}
            onToggleLyrics={() => setLyricsOpen((open) => !open)}
          />
          {lyricsOpen ? (
            <LyricsView
              key={current.id}
              track={current}
              position={position}
              onSeek={(seconds) => {
                const audio = audioRef.current;
                if (audio) audio.currentTime = seconds;
                setPosition(seconds);
              }}
              onClose={() => setLyricsOpen(false)}
            />
          ) : null}
        </>
      ) : null}

      <audio
        ref={audioRef}
        src={current ? `/api/jobs/${current.id}/stream` : undefined}
        preload="metadata"
        onPlay={() => setPlaying(true)}
        onPause={() => setPlaying(false)}
        onTimeUpdate={(event) => setPosition(event.currentTarget.currentTime)}
        onLoadedMetadata={(event) => {
          const value = event.currentTarget.duration;
          setDuration(Number.isFinite(value) ? value : 0);
        }}
        onEnded={() => {
          if (index < queue.length - 1) step(1);
          else setPlaying(false);
        }}
        onError={() =>
          setFailed("That file would not play. It may have been moved.")
        }
      />
    </MusicPlayerContext.Provider>
  );
}

function MusicBar({
  track,
  playing,
  position,
  duration,
  muted,
  failed,
  hasPrevious,
  hasNext,
  onToggle,
  onPrevious,
  onNext,
  onSeek,
  onToggleMute,
  onClose,
  lyricsOpen,
  onToggleLyrics,
}: {
  track: PlayerTrack;
  playing: boolean;
  position: number;
  duration: number;
  muted: boolean;
  failed: string | null;
  hasPrevious: boolean;
  hasNext: boolean;
  onToggle: () => void;
  onPrevious: () => void;
  onNext: () => void;
  onSeek: (seconds: number) => void;
  onToggleMute: () => void;
  onClose: () => void;
  lyricsOpen: boolean;
  onToggleLyrics: () => void;
}) {
  return (
    <div className="border-line bg-surface fixed inset-x-0 bottom-0 z-[45] border-t">
      {/* The seek line spans the whole bar rather than sitting between the
          controls: it is the one thing read at a glance, and a full-width
          rule is also the easiest target to hit. */}
      <Seek position={position} duration={duration} onSeek={onSeek} />

      <div className="mx-auto flex h-[68px] max-w-3xl items-center gap-3 px-5 sm:px-8">
        <Cover key={`${track.id}:${track.artworkVersion ?? 0}`} track={track} />

        <div className="min-w-0 flex-1">
          <p className="text-ink truncate text-[13.5px] font-medium">
            {track.title}
          </p>
          <p
            className={[
              "truncate text-[12px]",
              failed ? "text-danger" : "text-muted",
            ].join(" ")}
          >
            {failed ?? track.artist ?? "Unknown artist"}
          </p>
        </div>

        <div className="flex shrink-0 items-center gap-1">
          <IconButton
            label="Previous track"
            onClick={onPrevious}
            disabled={!hasPrevious}
          >
            <SkipBackIcon size={16} weight="fill" />
          </IconButton>

          <button
            type="button"
            onClick={onToggle}
            aria-label={playing ? "Pause" : "Play"}
            className="bg-accent text-accent-ink hover:bg-accent-hover flex size-9 items-center justify-center rounded-full transition-transform active:scale-[0.96]"
          >
            {playing ? (
              <PauseIcon size={15} weight="fill" />
            ) : (
              // Nudged right so the triangle reads as centred, not the box.
              <PlayIcon size={15} weight="fill" className="translate-x-px" />
            )}
          </button>

          <IconButton label="Next track" onClick={onNext} disabled={!hasNext}>
            <SkipForwardIcon size={16} weight="fill" />
          </IconButton>
        </div>

        <p className="text-muted hidden shrink-0 font-mono text-[11px] tabular-nums sm:block">
          {formatClock(position)}
          <span className="opacity-45"> / {formatClock(duration)}</span>
        </p>

        <div className="flex shrink-0 items-center gap-1">
          <IconButton
            label={muted ? "Unmute" : "Mute"}
            onClick={onToggleMute}
            className="hidden sm:flex"
          >
            {muted ? (
              <SpeakerSimpleXIcon size={16} />
            ) : (
              <SpeakerHighIcon size={16} />
            )}
          </IconButton>

          <IconButton
            label={lyricsOpen ? "Hide lyrics" : "Show lyrics"}
            onClick={onToggleLyrics}
          >
            <MicrophoneStageIcon
              size={16}
              weight={lyricsOpen ? "fill" : "regular"}
            />
          </IconButton>

          <IconButton label="Close the player" onClick={onClose}>
            <XIcon size={16} />
          </IconButton>
        </div>
      </div>
    </div>
  );
}

/**
 * A styled rail with a real range input laid transparently over it: the app's
 * own progress language on screen, and the browser's keyboard and drag
 * behaviour underneath, which a div with a click handler would not give.
 */
function Seek({
  position,
  duration,
  onSeek,
}: {
  position: number;
  duration: number;
  onSeek: (seconds: number) => void;
}) {
  const percent = duration > 0 ? (position / duration) * 100 : 0;

  return (
    <div className="group relative h-1 w-full">
      <div className="bg-surface-2 absolute inset-0" />
      <div
        className="bg-accent absolute inset-y-0 left-0"
        style={{ width: `${percent}%` }}
      />
      {/* Appears on hover so the rail stays a hairline while you only read it. */}
      <span
        aria-hidden
        className="bg-accent pointer-events-none absolute top-1/2 size-2.5 -translate-x-1/2 -translate-y-1/2 rounded-full opacity-0 transition-opacity group-hover:opacity-100"
        style={{ left: `${percent}%` }}
      />
      <input
        type="range"
        min={0}
        max={duration || 0}
        step={0.5}
        value={Math.min(position, duration || 0)}
        onChange={(event) => onSeek(Number(event.target.value))}
        aria-label="Seek"
        disabled={!duration}
        className="absolute inset-x-0 -top-1.5 h-4 w-full cursor-pointer appearance-none bg-transparent opacity-0 disabled:cursor-default"
      />
    </div>
  );
}

type LyricsState =
  | { status: "loading" }
  | { status: "none" }
  | { status: "ready"; lyrics: Lyrics };

/**
 * The song, full height, with the words moving under it.
 *
 * Built as its own surface rather than a taller bar: reading lyrics is the
 * whole activity while it is open, and the tool underneath has nothing to
 * contribute to it.
 */
function LyricsView({
  track,
  position,
  onSeek,
  onClose,
}: {
  track: PlayerTrack;
  position: number;
  onSeek: (seconds: number) => void;
  onClose: () => void;
}) {
  // Keyed on the track by its parent, so a new song arrives as a new
  // component already in its loading state rather than being reset here.
  const [state, setState] = useState<LyricsState>({ status: "loading" });
  const activeRef = useRef<HTMLButtonElement | null>(null);

  useEffect(() => {
    let alive = true;

    void fetch(`/api/music/${track.id}/lyrics`, { cache: "no-store" })
      .then((response) => response.json())
      .then((body: { lyrics: Lyrics | null }) => {
        if (!alive) return;
        setState(
          body.lyrics
            ? { status: "ready", lyrics: body.lyrics }
            : { status: "none" },
        );
      })
      .catch(() => {
        if (alive) setState({ status: "none" });
      });

    return () => {
      alive = false;
    };
  }, [track.id]);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const lyrics = state.status === "ready" ? state.lyrics : null;
  const timed = lyrics !== null && !lyrics.plain;

  // The last line whose moment has passed. A plain sheet has no moments, so
  // nothing is lit and the whole text simply sits there.
  let active = -1;
  if (timed) {
    for (let i = 0; i < lyrics.lines.length; i += 1) {
      if (lyrics.lines[i].at <= position + 0.15) active = i;
      else break;
    }
  }

  useEffect(() => {
    activeRef.current?.scrollIntoView({
      // The browser honours a reduced-motion preference here on its own.
      behavior: "smooth",
      block: "center",
    });
  }, [active]);

  return (
    // Below the bar, never over it. The bar already owns play, skip, seek
    // and volume; covering it was the reason the song became untouchable
    // the moment the words came up.
    <div className="bg-canvas fixed inset-0 bottom-[var(--player-h)] z-40 flex flex-col motion-safe:animate-[viewer-in_220ms_cubic-bezier(0.16,1,0.3,1)]">
      <header className="border-line flex items-center gap-3 border-b px-5 py-4">
        <Cover key={`${track.id}:${track.artworkVersion ?? 0}`} track={track} />
        <div className="min-w-0 flex-1">
          <p className="text-ink truncate text-[15px] font-medium">
            {track.title}
          </p>
          <p className="text-muted truncate text-[13px]">
            {track.artist ?? "Unknown artist"}
          </p>
        </div>
        <IconButton label="Close lyrics" onClick={onClose}>
          <XIcon size={16} />
        </IconButton>
      </header>

      <div className="flex-1 overflow-y-auto px-6 py-[28vh]">
        <div className="mx-auto max-w-2xl">
          {state.status === "loading" ? (
            <p className="text-muted text-center text-[14px]">
              Looking for the words.
            </p>
          ) : null}

          {state.status === "none" ? (
            <p className="text-muted text-center text-[14px]">
              No lyrics found for this one. They are matched by song, artist and
              length, so fixing the tags often finds them.
            </p>
          ) : null}

          {lyrics
            ? lyrics.lines.map((line, index) => {
                const step = timed ? index - active : 0;
                const away = Math.abs(step);
                const isActive = timed && step === 0;

                return (
                  <button
                    key={`${line.at}:${index}`}
                    ref={isActive ? activeRef : null}
                    type="button"
                    // Without timings there is nowhere to jump to.
                    disabled={!timed}
                    onClick={() => onSeek(line.at)}
                    style={
                      timed
                        ? {
                            // Depth, not decoration: the further a line is from
                            // now, the further back it sits. Blur does the work
                            // a smaller size alone cannot, because it also
                            // removes the line from the reading path.
                            filter:
                              away > 1
                                ? `blur(${Math.min(away - 1, 3) * 0.9}px)`
                                : undefined,
                            opacity: isActive
                              ? 1
                              : Math.max(0.18, 0.62 - (away - 1) * 0.14),
                          }
                        : undefined
                    }
                    className={`block w-full origin-left py-2 text-left leading-snug transition-all duration-500 ease-out enabled:cursor-pointer ${
                      timed
                        ? isActive
                          ? "text-accent scale-100 text-[30px] font-bold"
                          : step < 0
                            ? "text-muted scale-[0.88] text-[21px] font-semibold"
                            : "text-ink scale-[0.88] text-[21px] font-semibold"
                        : "text-ink text-[17px] font-normal"
                    } ${timed ? "enabled:hover:opacity-100" : ""}`}
                  >
                    {line.text || "\u00a0"}
                  </button>
                );
              })
            : null}
        </div>
      </div>
    </div>
  );
}

function Cover({ track }: { track: PlayerTrack }) {
  const [broken, setBroken] = useState(false);

  // Always ask for the artwork and fall back when it is not there, rather
  // than making every caller know in advance: a 404 on a local route costs
  // nothing, and a card that happens not to track the flag still gets a cover.
  if (broken) {
    return (
      <div className="border-line bg-surface-2 text-muted rounded-control flex size-10 shrink-0 items-center justify-center border">
        <MusicNoteIcon size={16} />
      </div>
    );
  }

  return (
    // eslint-disable-next-line @next/next/no-img-element -- a local route, not a remote asset Next can optimise.
    <img
      src={`/api/music/${track.id}/cover${
        track.artworkVersion ? `?v=${track.artworkVersion}` : ""
      }`}
      alt=""
      onError={() => setBroken(true)}
      className="border-line rounded-control size-10 shrink-0 border object-cover"
    />
  );
}

function formatClock(value: number): string {
  const total = Math.max(0, Math.floor(value));
  return `${Math.floor(total / 60)}:${String(total % 60).padStart(2, "0")}`;
}
