/**
 * What the app's own server answers with.
 *
 * The Rust side of each of these is a struct under `src-tauri/src/` that
 * serializes to this shape; the two are kept in step by hand, so a field added
 * there has to be added here before a component can read it.
 */
import type { Analysis } from "./compress-presets";
import type { Quality, Source } from "./validate";

/* -------------------------------------------------------------------------- */
/* Preferences                                                                */
/* -------------------------------------------------------------------------- */

export type Focus = "music" | "video" | "everything";

export type Preferences = {
  /** Null until the first run has been answered. */
  focus: Focus | null;
};

/* -------------------------------------------------------------------------- */
/* Tools                                                                      */
/* -------------------------------------------------------------------------- */

export type ToolName = "yt-dlp" | "ffmpeg" | "ffprobe";

/** Where a tool is being read from, which is what the setup screen reports. */
export type ToolSource = "managed" | "system" | "missing";

export type ToolState = {
  tool: ToolName;
  source: ToolSource;
  /** What would actually be spawned: an absolute path, or a bare name. */
  command: string;
  /** Only known for a tool that answered; the version line it printed. */
  version: string | null;
};

export type ToolReport = {
  platform: string;
  /** False where no upstream publishes builds, so the UI must not offer a
   * button that cannot possibly work. */
  supported: boolean;
  tools: ToolState[];
  ready: boolean;
};

export type InstallPhase = "download" | "verify" | "extract" | "done";

export type InstallProgress = {
  /** What is being fetched, in the user's words. */
  label: string;
  phase: InstallPhase;
  /** Bytes so far and expected; total is 0 while the server withholds it. */
  received: number;
  total: number;
  step: number;
  steps: number;
};

/* -------------------------------------------------------------------------- */
/* Downloads                                                                  */
/* -------------------------------------------------------------------------- */

export type JobStatus =
  "queued" | "downloading" | "processing" | "done" | "error" | "canceled";

/**
 * What the source said the recording is, as opposed to what the video is
 * called. yt-dlp reports these for music videos and official audio uploads,
 * and they are the only credits available before anyone looks the track up.
 */
export type MusicTags = {
  track: string | null;
  artist: string | null;
  album: string | null;
  releaseYear: number | null;
  genre: string | null;
};

export type JobView = {
  id: string;
  url: string;
  /** Null for folders adopted from disk, where the origin is unknowable. */
  source: Source | null;
  quality: Quality | null;
  /**
   * Which items of a multi-item post to fetch, 1-based. Null means the whole
   * link goes to yt-dlp as before; a list routes it through gallery-dl, which
   * is the only one of the two that can address items by position. More than
   * one item arrives as a single zip.
   */
  itemNums: number[] | null;
  clip: { start: number; end: number } | null;
  title: string;
  thumbnail: string | null;
  status: JobStatus;
  percent: number | null;
  speed: number | null;
  eta: number | null;
  downloadedBytes: number | null;
  totalBytes: number | null;
  error: string | null;
  fileName: string | null;
  fileSize: number | null;
  /**
   * Null until an audio download reports it, and null forever for video. The
   * tags are also written into the file itself, which stays the source of
   * truth; this copy is what the list can show without reading every file.
   */
  music: MusicTags | null;
  createdAt: number;
};

export type ItemKind = "image" | "video";

export type PostItem = {
  /** 1-based position in the post. This is what --range selects on. */
  num: number;
  kind: ItemKind;
  extension: string;
  width: number | null;
  height: number | null;
  /**
   * The media URL, used only to show a thumbnail in the picker. Video items on
   * some sites carry a `ytdl:` handle rather than a real image, so this is null
   * whenever it would not render.
   */
  preview: string | null;
};

export type VersionKind = "song" | "video";

export type Version = {
  kind: VersionKind;
  videoId: string;
  url: string;
  title: string;
  duration: number | null;
};

/* -------------------------------------------------------------------------- */
/* Compression                                                                */
/* -------------------------------------------------------------------------- */

export type CompressStatus =
  "uploading" | "analyzing" | "ready" | "encoding" | "done" | "error";

export type CompressSettings = {
  /** Share of the source bitrate to target, 10-100. */
  percent: number;
  heightCap: number | null;
  trim: { start: number; end: number } | null;
};

export type CompressJobView = {
  id: string;
  /** The name the file arrived with, cleaned. */
  fileName: string;
  status: CompressStatus;
  percent: number | null;
  error: string | null;
  analysis: Analysis | null;
  settings: CompressSettings | null;
  inputSize: number;
  outputName: string | null;
  outputSize: number | null;
  /**
   * The encode finished but the file did not get smaller. That is a result,
   * not a success, and the UI is required to say so.
   */
  notSmaller: boolean;
  createdAt: number;
};

/* -------------------------------------------------------------------------- */
/* Conversion                                                                 */
/* -------------------------------------------------------------------------- */

export type ConvertTarget = "mp4" | "mov" | "mkv" | "webm";

export type ConvertStatus = "ready" | "converting" | "done" | "error";

export type ConvertStep = {
  /** Codecs as ffprobe names them: h264, hevc, aac, subrip. */
  from: string;
  to: string;
  /**
   * - `copy`: the same bits in a new container.
   * - `lossless`: re-encoded, into a codec that throws nothing away.
   * - `text`: captions rewritten in the dialect the target reads.
   * - `encode`: re-encoded, which costs something however little it shows.
   */
  how: "copy" | "lossless" | "text" | "encode";
};

export type ConvertPlan = {
  picture: ConvertStep;
  sounds: ConvertStep[];
  captions: ConvertStep[];
  /** What stays behind, said the way a person would say it. */
  dropped: string[];
  /** Nothing in the picture or the sound is lost. */
  exact: boolean;
  /** Opens in the players people actually have, not only in VLC. */
  portable: boolean;
  /** The file already is what was asked for. */
  redundant: boolean;
};

/** One format on offer, with what choosing it would do. */
export type ConvertOffer = {
  target: ConvertTarget;
  plan: ConvertPlan;
  /** The same made to play everywhere, or null where that changes nothing. */
  portable: ConvertPlan | null;
};

export type ConvertJobView = {
  id: string;
  /** The name the file arrived with, cleaned. */
  fileName: string;
  status: ConvertStatus;
  percent: number | null;
  error: string | null;
  source: {
    /** Read from the file, not from its name. Null when it is none of ours. */
    container: ConvertTarget | null;
    width: number;
    height: number;
    /** Seconds. Zero when the container refuses to say. */
    duration: number;
    sizeBytes: number;
  };
  offers: ConvertOffer[];
  target: ConvertTarget | null;
  portable: boolean;
  outputName: string | null;
  outputSize: number | null;
};

/* -------------------------------------------------------------------------- */
/* Music                                                                      */
/* -------------------------------------------------------------------------- */

export type AudioTags = {
  title: string | null;
  artist: string | null;
  album: string | null;
  /** Kept as text because a tag can legitimately read "1998" and nothing more. */
  year: string | null;
  genre: string | null;
};

/**
 * What a container can actually hold. This is the honest answer to "will my
 * edit survive", and the UI is expected to show it rather than let someone
 * save five fields into a file that keeps none of them.
 */
export type TagCapability = {
  tags: boolean;
  cover: boolean;
  /** Set whenever the container is worse than it looks. */
  note: string | null;
};

export type MusicTrack = {
  id: string;
  /** What the download was called, which is not what the recording is called. */
  jobTitle: string;
  fileName: string;
  fileSize: number | null;
  durationSeconds: number | null;
  /** Read out of the file itself, so it reflects every edit immediately. */
  tags: AudioTags;
  /** What the source said at download time, offered as a one-click fill. */
  sourceTags: MusicTags | null;
  hasCover: boolean;
  capability: TagCapability;
  createdAt: number;
};

export type Suggestion = {
  /** The recording MBID, used only as a React key. */
  id: string;
  title: string;
  artist: string | null;
  album: string | null;
  year: string | null;
  /** Where a cover might be. The archive answers 404 when there is none. */
  coverUrl: string | null;
  score: number;
};

export type LyricLine = {
  /** Seconds from the start of the recording. */
  at: number;
  text: string;
};

export type Lyrics = {
  lines: LyricLine[];
  /** True when the source had no timings and the lines are only text. */
  plain: boolean;
};

/* -------------------------------------------------------------------------- */
/* Organizing                                                                 */
/* -------------------------------------------------------------------------- */

export type OrganizeKind =
  "music" | "movie" | "video" | "image" | "archive" | "other";

export type PlanEntry = {
  id: string;
  title: string;
  kind: OrganizeKind;
  /** Whether `kind` came from the file itself or from the user overriding it. */
  overridden: boolean;
  /** What the classification was read from, in the user's words. */
  evidence: string;
  /** Paths relative to the output root: nothing absolute reaches the browser. */
  from: string;
  to: string;
  fileSize: number | null;
  /** True when the file already sits where this kind would put it. */
  settled: boolean;
  /**
   * True when the file has already been organized once. Such a file is never
   * picked by default: its folder is where the user put it, and a fresh read of
   * the file would otherwise keep proposing to undo an override they made.
   */
  filed: boolean;
  /** Why this file cannot be moved at all, or null when it can. */
  blocked: string | null;
};

export type MoveResult = {
  id: string;
  title: string;
  from: string;
  to: string;
  ok: boolean;
  error: string | null;
};

/* -------------------------------------------------------------------------- */
/* Torrents                                                                   */
/* -------------------------------------------------------------------------- */

export type TorrentState = "initializing" | "live" | "paused" | "error";

export type TorrentView = {
  infoHash: string;
  name: string;
  state: TorrentState;
  paused: boolean;
  finished: boolean;
  error: string | null;
  progressBytes: number;
  totalBytes: number;
  /** Straight from the engine's counter. Zero unless this torrent is shared. */
  uploadedBytes: number;
  downloadBps: number;
  uploadBps: number;
  peers: number;
  /** True only while this torrent sits in the engine's uploading session. */
  sharing: boolean;
  outputDir: string;
};

export type EngineStatus = {
  engine: string;
  version: string;
  outputDir: string;
  /** New torrents are added straight into the sharing session. */
  seedAll: boolean;
  /** A session capable of uploading exists in the engine process. */
  sharingSessionActive: boolean;
  torrents: number;
};

export type TorrentFileView = { path: string; bytes: number };

export type PreviewView = {
  infoHash: string;
  name: string;
  totalBytes: number;
  outputDir: string;
  files: TorrentFileView[];
  seenPeers: number;
};

export type Snapshot = { status: EngineStatus; torrents: TorrentView[] };

export type TorrentMediaKind = "video" | "audio";

export type TorrentMediaFile = {
  /**
   * The file's id in a URL: its path inside the torrent's folder, in
   * base64url. A position in the list would be shorter and wrong — the list is
   * rebuilt from disk on every request, so an index starts pointing at a
   * different file the moment one more file lands or is deleted.
   */
  token: string;
  /** Path relative to the torrent's folder. Always `/` separated. */
  path: string;
  name: string;
  bytes: number;
  kind: TorrentMediaKind;
};
