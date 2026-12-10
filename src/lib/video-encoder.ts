/**
 * Choosing what actually encodes the video.
 *
 * This used to be the single line `-c:v hevc_videotoolbox`, which is Apple's
 * hardware H.265 and does not exist anywhere else: on Windows and Linux every
 * compress job died with "Unknown encoder". The encoder has to be chosen from
 * what the running machine can do, not from what the machine it was written on
 * could do.
 *
 * Being listed is not the same as working. A build can advertise hevc_nvenc on
 * a laptop with no NVIDIA card, or hevc_qsv with no usable driver, and the
 * failure only shows up once a real job is half an hour in. So each candidate
 * is made to encode a single frame before it is trusted.
 */
import { spawn } from "node:child_process";
import { resolveTool } from "./tools";

export type VideoEncoder = {
  /** What goes after -c:v. */
  name: string;
  /** What it produces, which is what decides the mp4 sample-entry tag. */
  codec: "hevc" | "h264";
  /** Whether the GPU does the work, which is the difference between a laptop
   * finishing a film and a laptop getting hot for an hour. */
  hardware: boolean;
};

/**
 * Best first.
 *
 * H.265 before H.264 throughout, including software H.265 before hardware
 * H.264: the point of this tool is a smaller file, and HEVC wins that by
 * enough to be worth the wait. Within H.265, hardware before software for the
 * opposite reason — it was measured at roughly three times the speed of
 * libx265 for the same output size, which is what makes this usable at all.
 */
const CANDIDATES: readonly VideoEncoder[] = [
  // Apple silicon and recent Intel Macs.
  { name: "hevc_videotoolbox", codec: "hevc", hardware: true },
  // NVIDIA, then Intel Quick Sync, then AMD.
  { name: "hevc_nvenc", codec: "hevc", hardware: true },
  { name: "hevc_qsv", codec: "hevc", hardware: true },
  { name: "hevc_amf", codec: "hevc", hardware: true },
  // Software H.265: slow, but present in every GPL build and never refuses.
  { name: "libx265", codec: "hevc", hardware: false },
  // Only reached on an LGPL build with no libx265, where a bigger file beats
  // no file at all.
  { name: "h264_videotoolbox", codec: "h264", hardware: true },
  { name: "h264_nvenc", codec: "h264", hardware: true },
  { name: "libx264", codec: "h264", hardware: false },
];

/** Long enough for a cold GPU driver to wake up, short enough that a hanging
 * probe does not hold a job for ever. */
const PROBE_TIMEOUT_MS = 20_000;

function run(
  command: string,
  args: string[],
): Promise<{ ok: boolean; out: string }> {
  return new Promise((resolve) => {
    const child = spawn(command, args, {
      stdio: ["ignore", "pipe", "pipe"],
    });
    let out = "";
    const finish = (ok: boolean) => {
      clearTimeout(timer);
      child.removeAllListeners();
      child.kill();
      resolve({ ok, out });
    };
    const timer = setTimeout(() => finish(false), PROBE_TIMEOUT_MS);
    child.stdout.on("data", (chunk: Buffer) => (out += chunk.toString()));
    child.stderr.on("data", (chunk: Buffer) => (out += chunk.toString()));
    child.on("error", () => finish(false));
    child.on("close", (code) => finish(code === 0));
  });
}

/** The names this build was compiled with. Cheap: one process, no encoding. */
async function listed(ffmpeg: string): Promise<Set<string>> {
  const { ok, out } = await run(ffmpeg, ["-hide_banner", "-encoders"]);
  if (!ok) return new Set();
  const names = new Set<string>();
  for (const line of out.split("\n")) {
    // " V....D hevc_videotoolbox    VideoToolbox H.265 Encoder"
    const match = /^\s*[A-Z.]{6}\s+(\S+)/.exec(line);
    if (match) names.add(match[1]);
  }
  return names;
}

/**
 * One frame of black, encoded and thrown away. `-f null` means nothing is
 * written anywhere, so this is only as expensive as waking the encoder up.
 */
async function works(ffmpeg: string, encoder: VideoEncoder): Promise<boolean> {
  const { ok } = await run(ffmpeg, [
    "-hide_banner",
    "-v",
    "error",
    "-f",
    "lavfi",
    "-i",
    "color=black:s=320x240:r=1",
    "-frames:v",
    "1",
    "-pix_fmt",
    "yuv420p",
    "-c:v",
    encoder.name,
    "-f",
    "null",
    "-",
  ]);
  return ok;
}

/**
 * Settled once per process. The probe costs a couple of short spawns, which is
 * nothing against an encode, but it should not be paid per job.
 */
let chosen: Promise<VideoEncoder> | null = null;

export function resetVideoEncoder(): void {
  chosen = null;
}

export function pickVideoEncoder(): Promise<VideoEncoder> {
  chosen ??= (async () => {
    const ffmpeg = await resolveTool("ffmpeg");
    const available = await listed(ffmpeg);

    for (const candidate of CANDIDATES) {
      if (!available.has(candidate.name)) continue;
      if (await works(ffmpeg, candidate)) return candidate;
    }

    throw new Error(
      "This copy of ffmpeg has no usable H.265 or H.264 encoder, so nothing can be compressed with it.",
    );
  })();

  // A failed probe must not be remembered: the next attempt may come after the
  // user installed a build that works.
  chosen.catch(() => {
    chosen = null;
  });
  return chosen;
}
