/**
 * What the browser needs to know about a video somebody dropped, shared by the
 * tools that take one.
 */

export const MAX_UPLOAD_BYTES = 4 * 1024 * 1024 * 1024;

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
  ".m2ts": "video/mp2t",
  ".wmv": "video/x-ms-wmv",
  ".flv": "video/x-flv",
  ".3gp": "video/3gpp",
  ".ogv": "video/ogg",
};

/**
 * The extensions as well as the wildcard: a system that has never heard of
 * Matroska does not count an .mkv as a video, and greys it out in the picker.
 */
export const VIDEO_ACCEPT = ["video/*", ...Object.keys(EXTENSION_TYPES)].join();

function videoTypeOf(file: File): string | null {
  if (file.type.toLowerCase().startsWith("video/")) return file.type;
  const dot = file.name.lastIndexOf(".");
  if (dot === -1) return null;
  return EXTENSION_TYPES[file.name.slice(dot).toLowerCase()] ?? null;
}

/** Hands a file to a tool's upload route. Throws with words fit to show. */
export async function sendVideo(
  url: string,
  file: File,
  signal: AbortSignal,
): Promise<unknown> {
  const type = videoTypeOf(file);
  if (!type) throw new Error("That is not a video file.");
  if (file.size > MAX_UPLOAD_BYTES) {
    throw new Error("That file is over the 4 GB limit.");
  }

  const res = await fetch(url, {
    method: "POST",
    headers: {
      "Content-Type": type,
      // A header cannot carry an accent, so the name goes over encoded.
      "x-pullbox-filename": encodeURIComponent(file.name),
    },
    body: file,
    signal,
  });
  const data = await res.json();
  if (!res.ok) throw new Error(data.error ?? "Could not read that file.");
  return data.job;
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
  mpeg2video: "MPEG-2",
  mpeg1video: "MPEG-1",
  prores: "ProRes",
  opus: "Opus",
  vorbis: "Vorbis",
  eac3: "E-AC-3",
  ac3: "AC-3",
  truehd: "TrueHD",
  subrip: "SRT",
  webvtt: "WebVTT",
  mov_text: "MP4 text",
  hdmv_pgs_subtitle: "PGS",
  dvd_subtitle: "DVD",
  dvb_subtitle: "DVB",
};

export function codecLabel(codec: string): string {
  const name = codec.toLowerCase();
  if (name.startsWith("pcm_")) return "PCM";
  return CODEC_LABELS[name] ?? codec.toUpperCase();
}
