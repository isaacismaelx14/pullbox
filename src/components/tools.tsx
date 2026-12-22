import {
  ArrowsInSimpleIcon,
  DownloadSimpleIcon,
  FilmSlateIcon,
  FoldersIcon,
  MusicNotesIcon,
  SquaresFourIcon,
  SwapIcon,
  type Icon,
} from "@phosphor-icons/react";
import { Compressor } from "./compressor";
import { Converter } from "./converter";
import { Downloader } from "./downloader";
import { Music } from "./music";
import { Organizer } from "./organizer";
import type { Focus } from "@/lib/api-types";

export type Tool = "download" | "compress" | "convert" | "music" | "organize";

export type ToolSpec = {
  value: Tool;
  label: string;
  Icon: Icon;
  /**
   * How a tool introduces itself in Tools, where there is no panel to look at
   * and the name alone does not say what it would do.
   */
  blurb: string;
  /**
   * Each tool states what it does with the network. "Runs locally" is about
   * where the work happens and what leaves the machine, not about having no
   * network — fetching a video, or a cover, is the job. Anything that *sends*
   * a derivative of the user's own files says so in its own words, inside
   * that tool.
   */
  footer: string;
};

export const TOOLS: Record<Tool, ToolSpec> = {
  download: {
    value: "download",
    label: "Download",
    Icon: DownloadSimpleIcon,
    blurb: "Pull a video, a playlist or a torrent down to this machine.",
    footer:
      "Runs locally. Download only what you have the rights to. Sharing a torrent stays off until you turn it on.",
  },
  compress: {
    value: "compress",
    label: "Compress",
    Icon: ArrowsInSimpleIcon,
    blurb: "Make a video smaller without sending it anywhere.",
    footer: "Runs locally. Nothing is uploaded anywhere but this machine.",
  },
  convert: {
    value: "convert",
    label: "Convert",
    Icon: SwapIcon,
    blurb:
      "Change a video to MP4, MOV, MKV or WebM, copying it untouched wherever the format allows.",
    footer: "Runs locally. Nothing is uploaded anywhere but this machine.",
  },
  music: {
    value: "music",
    label: "Music",
    Icon: MusicNotesIcon,
    blurb: "Play what you downloaded, with covers, credits and lyrics.",
    footer: "Runs locally. Covers, credits and lyrics are looked up online.",
  },
  organize: {
    value: "organize",
    label: "Organize",
    Icon: FoldersIcon,
    blurb: "Sort finished files into folders by what they are.",
    footer: "Runs locally. Files are moved on this machine, never copied away.",
  },
};

/**
 * One fixed order, so a tool is in the same place whether it is read off the
 * nav or out of Tools.
 */
export const TOOL_ORDER: Tool[] = [
  "download",
  "compress",
  "convert",
  "music",
  "organize",
];

/**
 * The whole of what the focus decides: which tools sit in the nav. Every
 * other tool is still there, one click away in Tools, and no focus takes
 * anything out of the app.
 */
export const NAV_TOOLS: Record<Focus, Tool[]> = {
  music: ["download", "music"],
  video: ["download", "compress"],
  everything: ["download", "compress", "music"],
};

export type FocusSpec = {
  value: Focus;
  label: string;
  Icon: Icon;
  /** What this answer changes, in one line, for whoever is about to pick it. */
  line: string;
};

export const FOCUSES: FocusSpec[] = [
  {
    value: "music",
    label: "Music",
    Icon: MusicNotesIcon,
    line: "Download and Music in the nav, and a new link starts as audio. Compress, Convert and Organize wait in Tools.",
  },
  {
    value: "video",
    label: "Video",
    Icon: FilmSlateIcon,
    line: "Download and Compress in the nav. Convert, Music and Organize wait in Tools.",
  },
  {
    value: "everything",
    label: "Everything",
    Icon: SquaresFourIcon,
    line: "Download, Compress and Music in the nav. Convert and Organize wait in Tools.",
  },
];

/**
 * Download is the one tool whose render depends on the focus — the focus
 * decides which mode its form opens on — so it is the only one handed the
 * answer, and the only one keyed to start over when that answer changes. The
 * key is the starting mode rather than the focus itself, so moving between
 * two focuses that open on video leaves a half-typed link alone.
 */
export function ToolPanel({ tool, focus }: { tool: Tool; focus: Focus }) {
  switch (tool) {
    case "download": {
      const startInAudio = focus === "music";
      return (
        <Downloader
          key={startInAudio ? "audio" : "video"}
          startInAudio={startInAudio}
        />
      );
    }
    case "compress":
      return <Compressor />;
    case "convert":
      return <Converter />;
    case "music":
      return <Music />;
    case "organize":
      return <Organizer />;
  }
}
