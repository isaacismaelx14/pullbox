import {
  ArrowLeftIcon,
  ArrowsInIcon,
  ArrowsOutIcon,
  FolderOpenIcon,
  PauseIcon,
  PlayIcon,
  SpeakerHighIcon,
  SpeakerSimpleXIcon,
  SpinnerGapIcon,
  WarningCircleIcon,
} from "@phosphor-icons/react";
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { isAudioFileName } from "@/lib/validate";
import { useMusicPlayer } from "./music-player";

/** Which registry the id belongs to, which is all that differs between them. */
export type PlayerKind = "job" | "compress" | "convert" | "torrent";

export type PlayerSource = {
  kind: PlayerKind;
  /**
   * Everything after the base path. A job and a compression are one id each;
   * a torrent file is `<infoHash>/files/<token>`, because a finished torrent
   * is a folder and the thing that plays is one file inside it.
   */
  id: string;
  title: string;
  /** Carries the extension, which is how a song is told from a video. */
  fileName?: string | null;
  /** Shown by the music bar when the file is audio. */
  artist?: string | null;
};

const BASE_PATHS: Record<PlayerKind, string> = {
  job: "/api/jobs",
  compress: "/api/compress",
  convert: "/api/convert",
  torrent: "/api/torrent",
};

/** How long the controls stay up after the pointer stops moving. */
const IDLE_MS = 2600;
const SKIP_SECONDS = 10;
/** How long a drag along the bar has to rest before the film goes there. Each
    place it goes to may have to be converted first. */
const SEEK_REST_MS = 120;

type PlayerApi = { play: (source: PlayerSource) => void };

const PlayerContext = createContext<PlayerApi | null>(null);

/**
 * One viewer for the whole app rather than one per card: a card list can be
 * hundreds long, and a full-screen layer per card would be hundreds of them.
 */
export function usePlayer(): PlayerApi {
  const api = useContext(PlayerContext);
  if (!api) throw new Error("usePlayer needs a PlayerProvider above it.");
  return api;
}

export function PlayerProvider({ children }: { children: ReactNode }) {
  const [source, setSource] = useState<PlayerSource | null>(null);
  const { playTrack, pause: pauseMusic } = useMusicPlayer();

  /**
   * One decision for the whole app: a song opens in the bar, everything else
   * in the viewer. Putting it here rather than in each card means Downloads,
   * Compress and anything added later all route the same way, and an audio
   * download never takes over the screen to show a black rectangle.
   */
  const play = useCallback(
    (next: PlayerSource) => {
      if (next.kind === "job" && isAudioFileName(next.fileName)) {
        playTrack({
          id: next.id,
          title: next.title,
          artist: next.artist ?? null,
        });
        return;
      }
      // Two things playing at once is never what the click meant. The bar
      // keeps the song loaded, so closing the video leaves it ready to resume.
      pauseMusic();
      setSource(next);
    },
    [playTrack, pauseMusic],
  );
  const close = useCallback(() => setSource(null), []);

  return (
    <PlayerContext.Provider value={{ play }}>
      {children}
      {/* Keyed by the item, so every open starts from a clean slate instead
          of inheriting the last file's conversion notice or error. */}
      {source ? (
        <Viewer
          key={`${source.kind}:${source.id}`}
          source={source}
          onClose={close}
        />
      ) : null}
    </PlayerContext.Provider>
  );
}

/**
 * Watching a video is not an interruption to confirm, it is the task — so the
 * viewer takes the whole window instead of floating a dialog over the app.
 * Controls are ours rather than the browser's: the native bar is a different
 * grey, a different radius and a different focus ring on every platform, and
 * it cannot be told to get out of the way while you watch.
 */
function Viewer({
  source,
  onClose,
}: {
  source: PlayerSource;
  onClose: () => void;
}) {
  const videoRef = useRef<HTMLVideoElement>(null);
  const shellRef = useRef<HTMLDivElement>(null);

  const [playing, setPlaying] = useState(false);
  const [position, setPosition] = useState(0);
  /** What the element says. Zero until it knows. */
  const [loadedDuration, setLoadedDuration] = useState(0);
  /** What the server read from the file, known from the start. */
  const [plannedDuration, setPlannedDuration] = useState(0);
  const [buffered, setBuffered] = useState(0);
  const [muted, setMuted] = useState(false);
  const [fullscreen, setFullscreen] = useState(false);
  const [converting, setConverting] = useState(false);
  /** Playing, but with nothing to show yet. */
  const [waiting, setWaiting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [revealing, setRevealing] = useState(false);
  const [idle, setIdle] = useState(false);
  /** Bumped on every sign of life, to restart the hide countdown. */
  const [stirred, setStirred] = useState(0);

  const duration = loadedDuration || plannedDuration;
  const base = `${BASE_PATHS[source.kind]}/${source.id}`;

  // Asking first means a slow first frame can be explained rather than endured.
  useEffect(() => {
    const controller = new AbortController();
    fetch(`${base}/playback`, { signal: controller.signal })
      .then((res) => (res.ok ? res.json() : null))
      .then((data: { mode?: string; duration?: number | null } | null) => {
        if (data?.mode === "transcode") setConverting(true);
        setPlannedDuration(data?.duration ?? 0);
      })
      .catch(() => {
        // Only hints for the user; playback does not depend on them.
      });
    return () => controller.abort();
  }, [base]);

  const wake = useCallback(() => {
    setIdle(false);
    setStirred((n) => n + 1);
  }, []);

  /**
   * Chrome hides only while the film is actually running: a paused or failed
   * video that swallows its own controls looks broken rather than immersive.
   * The countdown restarts whenever `stirred` changes, which is every pointer
   * move and key press, so the timer lives here and nowhere else.
   */
  useEffect(() => {
    if (!playing || error) return;
    const timer = window.setTimeout(() => setIdle(true), IDLE_MS);
    return () => window.clearTimeout(timer);
  }, [playing, error, stirred]);

  const toggle = useCallback(() => {
    const video = videoRef.current;
    if (!video) return;
    if (video.paused) void video.play().catch(() => {});
    else video.pause();
  }, []);

  /** Where the bar was last sent, until the film gets there. */
  const headed = useRef<number | null>(null);
  const seekTimer = useRef(0);
  useEffect(() => () => window.clearTimeout(seekTimer.current), []);

  const seek = useCallback((seconds: number) => {
    const video = videoRef.current;
    if (!video || video.seekable.length === 0) return;
    const reachable = video.seekable.end(video.seekable.length - 1);
    const target = Math.max(0, Math.min(reachable, seconds));
    headed.current = target;
    setPosition(target);
    window.clearTimeout(seekTimer.current);
    seekTimer.current = window.setTimeout(() => {
      video.currentTime = target;
    }, SEEK_REST_MS);
  }, []);

  const skip = useCallback(
    (delta: number) => {
      const video = videoRef.current;
      // From where it is going, so that five quick presses are five skips.
      if (video) seek((headed.current ?? video.currentTime) + delta);
    },
    [seek],
  );

  const nudgeVolume = useCallback((delta: number) => {
    const video = videoRef.current;
    if (!video) return;
    video.volume = Math.max(0, Math.min(1, video.volume + delta));
    video.muted = video.volume === 0;
    setMuted(video.muted);
  }, []);

  const toggleFullscreen = useCallback(() => {
    const shell = shellRef.current;
    if (!shell) return;
    if (document.fullscreenElement) void document.exitFullscreen();
    else void shell.requestFullscreen().catch(() => {});
  }, []);

  useEffect(() => {
    function onChange() {
      setFullscreen(document.fullscreenElement !== null);
    }
    document.addEventListener("fullscreenchange", onChange);
    return () => document.removeEventListener("fullscreenchange", onChange);
  }, []);

  useEffect(() => {
    function onKeyDown(event: KeyboardEvent) {
      // Captured, so the viewer gets the key and the downloads drawer
      // underneath does not also act on the same press.
      const handled = true;
      switch (event.key) {
        case "Escape":
          if (document.fullscreenElement) void document.exitFullscreen();
          else onClose();
          break;
        case " ":
        case "k":
          toggle();
          break;
        case "ArrowLeft":
          skip(-SKIP_SECONDS);
          break;
        case "ArrowRight":
          skip(SKIP_SECONDS);
          break;
        case "ArrowUp":
          nudgeVolume(0.1);
          break;
        case "ArrowDown":
          nudgeVolume(-0.1);
          break;
        case "m": {
          const video = videoRef.current;
          if (video) {
            video.muted = !video.muted;
            setMuted(video.muted);
          }
          break;
        }
        case "f":
          toggleFullscreen();
          break;
        default:
          return;
      }
      if (handled) {
        event.preventDefault();
        event.stopPropagation();
      }
      wake();
    }
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [onClose, toggle, skip, nudgeVolume, toggleFullscreen, wake]);

  async function reveal() {
    setRevealing(true);
    try {
      const res = await fetch(`${base}/reveal`, { method: "POST" });
      if (!res.ok) {
        const data = await res.json().catch(() => ({}));
        throw new Error(data.error ?? "Could not open that folder.");
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : "Something went wrong.");
    } finally {
      setRevealing(false);
    }
  }

  const chromeHidden = idle && playing && !error;

  return (
    <div
      ref={shellRef}
      role="dialog"
      aria-modal="true"
      aria-label={source.title}
      onMouseMove={wake}
      className={[
        "motion-safe:animate-[viewer-in_220ms_cubic-bezier(0.16,1,0.3,1)]",
        "fixed inset-0 z-50 flex flex-col bg-black",
        chromeHidden ? "cursor-none" : "",
      ].join(" ")}
    >
      {/* The picture is the page. Clicking it plays and pauses, the way every
          player has worked since the first one. */}
      <button
        type="button"
        onClick={toggle}
        onDoubleClick={toggleFullscreen}
        aria-label={playing ? "Pause" : "Play"}
        className="absolute inset-0 cursor-[inherit]"
        tabIndex={-1}
      />

      <video
        ref={videoRef}
        src={`${base}/stream`}
        autoPlay
        playsInline
        onPlay={() => setPlaying(true)}
        onPause={() => setPlaying(false)}
        onPlaying={() => {
          setPlaying(true);
          setConverting(false);
          setWaiting(false);
        }}
        onWaiting={() => setWaiting(true)}
        onCanPlay={() => setWaiting(false)}
        onSeeked={(event) => {
          // An earlier stop on the way does not count as having arrived.
          const { currentTime } = event.currentTarget;
          if (Math.abs(currentTime - (headed.current ?? currentTime)) < 1) {
            headed.current = null;
          }
        }}
        onTimeUpdate={(event) => {
          if (headed.current === null) {
            setPosition(event.currentTarget.currentTime);
          }
        }}
        onDurationChange={(event) => {
          const value = event.currentTarget.duration;
          setLoadedDuration(Number.isFinite(value) ? value : 0);
        }}
        onProgress={(event) => {
          // After a jump there are several stretches. The one that matters is
          // the one being played.
          const { buffered: ranges, currentTime } = event.currentTarget;
          let end = 0;
          for (let i = 0; i < ranges.length; i += 1) {
            if (ranges.start(i) <= currentTime + 0.5) end = ranges.end(i);
          }
          setBuffered(end);
        }}
        onError={() =>
          setError(
            "This file could not be played here. Open it in your own player instead.",
          )
        }
        className="pointer-events-none absolute inset-0 size-full object-contain"
      />

      <Chrome hidden={chromeHidden}>
        <div className="flex items-start gap-3 bg-gradient-to-b from-black/80 to-transparent p-4 pb-10">
          <ViewerButton label="Back to Pullbox" onClick={onClose}>
            <ArrowLeftIcon size={18} />
          </ViewerButton>
          <p
            className="mt-1.5 min-w-0 flex-1 truncate text-[14px] font-medium text-white"
            title={source.title}
          >
            {source.title}
          </p>
        </div>
      </Chrome>

      {/* A paused film shows one unmistakable target in the middle; while it
          runs, nothing sits on top of the picture. */}
      {!playing && !error ? (
        <button
          type="button"
          onClick={toggle}
          aria-label="Play"
          className="absolute top-1/2 left-1/2 flex size-16 -translate-x-1/2 -translate-y-1/2 items-center justify-center rounded-full bg-accent text-accent-ink transition-transform hover:scale-105 active:scale-95"
        >
          <PlayIcon size={26} weight="fill" className="translate-x-0.5" />
        </button>
      ) : null}

      {waiting && playing && !error ? (
        <SpinnerGapIcon
          size={34}
          role="status"
          aria-label="Loading"
          className="pointer-events-none absolute top-1/2 left-1/2 -translate-x-1/2 -translate-y-1/2 text-white/85 motion-safe:animate-spin"
        />
      ) : null}

      {converting && !playing && !error ? (
        <p className="absolute top-1/2 left-1/2 mt-16 flex -translate-x-1/2 items-center gap-2 rounded-full bg-black/55 px-3 py-1.5 text-[12.5px] text-white/80 backdrop-blur-sm">
          <SpinnerGapIcon size={14} className="motion-safe:animate-spin" />
          Converting for playback
        </p>
      ) : null}

      {error ? (
        <div className="absolute inset-0 m-auto flex h-fit w-[min(90vw,26rem)] flex-col items-center gap-3 text-center">
          <WarningCircleIcon size={22} className="text-danger" />
          <p role="alert" className="text-[13.5px] leading-snug text-white/80">
            {error}
          </p>
          <button
            type="button"
            onClick={reveal}
            disabled={revealing}
            className="flex items-center gap-2 rounded-control border border-white/20 px-3 py-2 text-[13px] font-medium text-white/80 transition hover:border-white/40 hover:text-white disabled:opacity-45"
          >
            <FolderOpenIcon size={15} />
            Show in Finder
          </button>
        </div>
      ) : null}

      <Chrome hidden={chromeHidden} className="mt-auto">
        <div className="bg-gradient-to-t from-black/85 to-transparent px-4 pt-12 pb-4">
          <Scrubber
            position={position}
            duration={duration}
            buffered={buffered}
            onSeek={seek}
          />

          <div className="mt-3 flex items-center gap-1">
            <ViewerButton label={playing ? "Pause" : "Play"} onClick={toggle}>
              {playing ? (
                <PauseIcon size={18} weight="fill" />
              ) : (
                <PlayIcon size={18} weight="fill" />
              )}
            </ViewerButton>

            <p className="ml-2 font-mono text-[12px] text-white/70 tabular-nums">
              {formatClock(position)}
              <span className="text-white/35"> / {formatClock(duration)}</span>
            </p>

            <div className="flex-1" />

            <ViewerButton
              label={muted ? "Unmute" : "Mute"}
              onClick={() => {
                const video = videoRef.current;
                if (!video) return;
                video.muted = !video.muted;
                setMuted(video.muted);
              }}
            >
              {muted ? (
                <SpeakerSimpleXIcon size={18} />
              ) : (
                <SpeakerHighIcon size={18} />
              )}
            </ViewerButton>

            <ViewerButton
              label={fullscreen ? "Leave full screen" : "Full screen"}
              onClick={toggleFullscreen}
            >
              {fullscreen ? (
                <ArrowsInIcon size={18} />
              ) : (
                <ArrowsOutIcon size={18} />
              )}
            </ViewerButton>
          </div>
        </div>
      </Chrome>
    </div>
  );
}

/** Fades the overlaid chrome without unmounting it, so focus is never lost. */
function Chrome({
  hidden,
  className = "",
  children,
}: {
  hidden: boolean;
  className?: string;
  children: ReactNode;
}) {
  return (
    <div
      className={[
        "relative z-10 transition-opacity duration-300 motion-reduce:transition-none",
        hidden ? "pointer-events-none opacity-0" : "opacity-100",
        className,
      ].join(" ")}
    >
      {children}
    </div>
  );
}

/**
 * Buffered range under the played range under an invisible native slider:
 * the look is ours, the drag, keyboard and accessibility are the browser's.
 */
function Scrubber({
  position,
  duration,
  buffered,
  onSeek,
}: {
  position: number;
  duration: number;
  buffered: number;
  onSeek: (seconds: number) => void;
}) {
  const played = duration > 0 ? (position / duration) * 100 : 0;
  const loaded = duration > 0 ? (buffered / duration) * 100 : 0;

  return (
    <div className="group relative h-4">
      <div className="absolute inset-x-0 top-1/2 h-1 -translate-y-1/2 overflow-hidden rounded-full bg-white/20">
        <div
          className="absolute inset-y-0 left-0 bg-white/25"
          style={{ width: `${loaded}%` }}
        />
        <div
          className="absolute inset-y-0 left-0 bg-accent"
          style={{ width: `${played}%` }}
        />
      </div>
      <span
        aria-hidden
        className="pointer-events-none absolute top-1/2 size-3 -translate-x-1/2 -translate-y-1/2 rounded-full bg-accent opacity-0 transition-opacity group-hover:opacity-100"
        style={{ left: `${played}%` }}
      />
      <input
        type="range"
        min={0}
        max={duration || 0}
        step={0.1}
        value={Math.min(position, duration || 0)}
        onChange={(event) => onSeek(Number(event.target.value))}
        aria-label="Seek"
        disabled={!duration}
        className="absolute inset-0 w-full cursor-pointer appearance-none bg-transparent opacity-0 disabled:cursor-default"
      />
    </div>
  );
}

/**
 * White rather than the app's ink: this chrome sits on the picture, not on a
 * Pullbox surface, so it takes its contrast from the video behind it.
 */
function ViewerButton({
  label,
  onClick,
  children,
}: {
  label: string;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      aria-label={label}
      title={label}
      className="flex size-9 shrink-0 items-center justify-center rounded-control text-white/75 transition hover:bg-white/10 hover:text-white"
    >
      {children}
    </button>
  );
}

function formatClock(value: number): string {
  const total = Math.max(0, Math.floor(value));
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = total % 60;
  const pad = (n: number) => String(n).padStart(2, "0");
  return hours > 0
    ? `${hours}:${pad(minutes)}:${pad(seconds)}`
    : `${minutes}:${pad(seconds)}`;
}
