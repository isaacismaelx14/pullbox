"use client";

import {
  ArrowsInSimpleIcon,
  DownloadSimpleIcon,
  FoldersIcon,
  MagnetIcon,
  MusicNotesIcon,
} from "@phosphor-icons/react";
import { useState } from "react";
import { Compressor } from "@/components/compressor";
import { Downloader } from "@/components/downloader";
import { Music } from "@/components/music";
import { Organizer } from "@/components/organizer";
import { Torrent } from "@/components/torrent";
import { MusicPlayerProvider } from "@/components/music-player";
import { PlayerProvider } from "@/components/video-player";

type Mode = "download" | "compress" | "music" | "organize" | "torrent";

const MODES: { value: Mode; label: string; Icon: typeof DownloadSimpleIcon }[] =
  [
    { value: "download", label: "Download", Icon: DownloadSimpleIcon },
    { value: "compress", label: "Compress", Icon: ArrowsInSimpleIcon },
    { value: "music", label: "Music", Icon: MusicNotesIcon },
    { value: "organize", label: "Organize", Icon: FoldersIcon },
    { value: "torrent", label: "Torrent", Icon: MagnetIcon },
  ];

/**
 * Each tool states what it does with the network. "Runs locally" is about where
 * the work happens and what leaves the machine, not about having no network —
 * fetching a video, or a cover, is the job. Anything that *sends* a derivative
 * of the user's own files says so in its own words, inside that tool.
 */
const FOOTERS: Record<Mode, string> = {
  download: "Runs locally. Download only what you have the rights to.",
  compress: "Runs locally. Nothing is uploaded anywhere but this machine.",
  music: "Runs locally. Covers, credits and lyrics are looked up online.",
  organize: "Runs locally. Files are moved on this machine, never copied away.",
  torrent: "Runs locally. Sharing stays off until you turn it on.",
};

const PANELS: Record<Mode, () => React.ReactElement> = {
  download: Downloader,
  compress: Compressor,
  music: Music,
  organize: Organizer,
  torrent: Torrent,
};

export default function Home() {
  /**
   * The tools are separate programs that share a window, not tabs over one
   * document, so only the active one is mounted. None holds state another needs.
   */
  const [mode, setMode] = useState<Mode>("download");
  const Panel = PANELS[mode];

  return (
    // One player overlay above every tool, so none has to carry its own.
    // The music bar wraps it in turn: its <audio> must outlive every panel
    // switch, so it sits above the tool that is being swapped underneath.
    <MusicPlayerProvider>
      <PlayerProvider>
        <header className="border-line bg-canvas/85 sticky top-0 z-20 border-b backdrop-blur-md">
          <div className="mx-auto flex h-16 max-w-3xl items-center justify-between gap-3 px-5 sm:px-8">
            <span className="text-ink shrink-0 text-[15px] font-semibold tracking-tight">
              Pullbox
            </span>

            <div
              role="radiogroup"
              aria-label="Mode"
              className="border-line bg-surface-2 rounded-control flex min-w-0 gap-1 border p-1"
            >
              {MODES.map(({ value, label, Icon }) => {
                const active = value === mode;
                return (
                  <button
                    key={value}
                    type="button"
                    role="radio"
                    aria-checked={active}
                    aria-label={label}
                    onClick={() => setMode(value)}
                    className={[
                      "flex items-center gap-1.5 rounded-[7px] px-2 py-1.5 text-[13px] font-medium transition-colors sm:px-2.5",
                      active
                        ? "bg-accent text-accent-ink"
                        : "text-muted hover:text-ink hover:bg-surface",
                    ].join(" ")}
                  >
                    <Icon size={15} weight={active ? "bold" : "regular"} />
                    {/* Five tools do not fit as words on a narrow window, and the
                      icons carry the meaning; the label stays for screen
                      readers either way. */}
                    <span className="hidden lg:inline">{label}</span>
                  </button>
                );
              })}
            </div>
          </div>
        </header>

        {/* Full width and no padding of its own: each tool carries its own
          column, and the downloads bar needs the whole page to stick across. */}
        <main className="flex w-full flex-1 flex-col">
          <Panel />
        </main>

        <footer className="border-line border-t">
          <div className="text-muted mx-auto max-w-3xl px-5 py-6 text-[12.5px] sm:px-8">
            {FOOTERS[mode]}
          </div>
        </footer>
      </PlayerProvider>
    </MusicPlayerProvider>
  );
}
