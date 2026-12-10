/**
 * Pure compression logic, shared by the server and the browser.
 *
 * It lives apart from `compress.ts` because that module reaches for
 * `node:child_process`, and the picker has to show the very same numbers the
 * encoder will use. Sharing the table is what keeps the estimate honest.
 */

export type Analysis = {
  /** Video codec as ffprobe names it: h264, hevc, vp9, av1, mpeg4. */
  codec: string;
  width: number;
  height: number;
  /** Seconds. Zero when the container refuses to say. */
  duration: number;
  /**
   * Video bits per second. Taken from the video stream when the container
   * carries it, otherwise derived from the file size, which is the honest
   * fallback rather than a guess at a nominal rate.
   */
  bitrate: number;
  sizeBytes: number;
  audioCodec: string | null;
  audioBitrate: number | null;
};

/**
 * How much bitrate the source already needs for the quality it holds.
 * H.265 carries the same picture in roughly half the bits of H.264, and AV1
 * beats even H.265, so re-encoding to H.265 recovers less and less as the
 * source gets more efficient.
 */
export type CodecFamily = "baseline" | "efficient" | "av1";

export function codecFamily(codec: string): CodecFamily {
  const name = codec.toLowerCase();
  if (name.includes("av1") || name.includes("av01")) return "av1";
  if (
    name.includes("hevc") ||
    name.includes("h265") ||
    name.includes("hvc1") ||
    name.includes("vp9") ||
    name.includes("vp09")
  ) {
    return "efficient";
  }
  // h264, avc1, mpeg4 and anything unrecognised. Treating an unknown codec as
  // a baseline one is the safe direction: it only means the default target is
  // more conservative than it had to be.
  return "baseline";
}

export type PresetId = "same" | "smaller" | "smallest";

export type Preset = {
  id: PresetId;
  label: string;
  /** Percentage of the source bitrate this preset targets. */
  percent: number;
  /** What the choice costs, said plainly. */
  note: string;
};

/**
 * Measured on an H.264 source at 3524 kbps with hevc_videotoolbox:
 * 50% target came out 46% smaller, 35% came out 61% smaller, 25% came out 67%
 * smaller. Those three are the baseline ladder.
 *
 * The other two ladders are the same rungs scaled by how much less headroom
 * the source leaves: an already-efficient source needs 1.6x the share of its
 * own bitrate to hold up, and an AV1 source 1.8x.
 */
const LADDERS: Record<CodecFamily, Record<PresetId, number>> = {
  baseline: { same: 50, smaller: 35, smallest: 25 },
  efficient: { same: 80, smaller: 56, smallest: 40 },
  av1: { same: 90, smaller: 63, smallest: 45 },
};

const NOTES: Record<CodecFamily, Record<PresetId, string>> = {
  baseline: {
    same: "Visually identical for almost any footage.",
    smaller: "A little softer on fine detail.",
    smallest: "Visible loss on detailed footage.",
  },
  efficient: {
    same: "About as close as H.265 can stay to an already efficient source.",
    smaller: "Noticeably softer, because there is less slack to reclaim.",
    smallest: "Clear loss. This source was not carrying spare bitrate.",
  },
  av1: {
    same: "Barely any saving. AV1 already beats H.265 at this bitrate.",
    smaller:
      "Some saving, paid for with quality this source did not need to lose.",
    smallest: "Real loss for a modest saving. Rarely worth it on AV1.",
  },
};

const ORDER: PresetId[] = ["same", "smaller", "smallest"];

const LABELS: Record<PresetId, string> = {
  same: "Same quality",
  smaller: "Smaller",
  smallest: "Smallest",
};

export function presetsFor(codec: string): Preset[] {
  const family = codecFamily(codec);
  return ORDER.map((id) => ({
    id,
    label: LABELS[id],
    percent: LADDERS[family][id],
    note: NOTES[family][id],
  }));
}

/** The preset a fresh analysis opens on. */
export function defaultPercent(codec: string): number {
  return LADDERS[codecFamily(codec)].same;
}

/**
 * The warning that belongs above the controls, or null when the source is an
 * ordinary H.264 file with room to give.
 */
export function sourceCaveat(codec: string): string | null {
  const family = codecFamily(codec);
  if (family === "av1") {
    return "This file is already AV1, which is more efficient than H.265. Compressing it will likely gain little or nothing.";
  }
  if (family === "efficient") {
    return "This file is already efficiently encoded, so the savings will be modest.";
  }
  return null;
}

/** The only heights a cap may take. Anything else is refused server-side. */
export const HEIGHT_CAPS = [2160, 1440, 1080, 720, 480] as const;

export function isHeightCap(value: unknown): value is number {
  return (HEIGHT_CAPS as readonly number[]).includes(value as number);
}

export function isPercent(value: unknown): value is number {
  return (
    typeof value === "number" &&
    Number.isInteger(value) &&
    value >= 10 &&
    value <= 100
  );
}

/**
 * Estimated output bytes. It is only ever an estimate: the encoder aims at the
 * target bitrate rather than hitting it exactly, and a resolution cap makes the
 * real file smaller still than this says.
 */
export function estimateBytes(
  analysis: Analysis,
  percent: number,
  seconds: number,
): number | null {
  if (analysis.bitrate <= 0 || seconds <= 0) return null;
  const video = analysis.bitrate * (percent / 100);
  const audio = analysis.audioCodec ? 128_000 : 0;
  return Math.round(((video + audio) * seconds) / 8);
}
