/**
 * YouTube Music publishes most releases twice: the label's master as an "art
 * track" (what the Song tab plays) and the official clip (the Video tab). They
 * are separate videos with separate ids, and the clip usually carries intro or
 * outro dialogue the master does not.
 *
 * This module tells the two apart and, when it is confident, finds the other
 * one, so a pasted link can offer both.
 */
import { authArgs, run, YTDLP_BIN, type MusicTags } from "./jobs";
import { cachedProbe } from "./probe-cache";

export type VersionKind = "song" | "video";

export type Version = {
  kind: VersionKind;
  videoId: string;
  url: string;
  title: string;
  duration: number | null;
};

const SEARCH_MS = 20_000;

/** How many candidates are worth a probe before the search is simply wrong. */
const MAX_CONFIRMATIONS = 3;
const ID = /^[A-Za-z0-9_-]{11}$/;

/** Dashes and pipes an uploader uses to fence off parts of a title. */
const SEPARATOR = /\s[-–—|｜]\s|\s*[|｜]\s*/;

/** Markers a clip's title carries and a master's never does. */
const CLIP_MARKER =
  /\b(official\s+(music\s+)?video|video\s+oficial|videoclip|official\s+visuali[sz]er|visuali[sz]er)\b|\bmv\b/i;

/** Suffixes that decorate a title without naming the recording. */
const DECORATION =
  /\s*[([][^)\]]*(official|oficial|video|visuali[sz]er|lyric|letra|audio|hd|4k|remaster|explicit|feat\.?|ft\.?|con|with)[^)\]]*[)\]]\s*/gi;

export function videoIdFrom(url: string): string | null {
  try {
    const parsed = new URL(url);
    const host = parsed.hostname.replace(/^www\./, "").toLowerCase();
    if (host === "youtu.be") {
      const id = parsed.pathname.slice(1);
      return ID.test(id) ? id : null;
    }
    if (host !== "youtube.com" && host !== "music.youtube.com") return null;
    const id = parsed.searchParams.get("v");
    return id !== null && ID.test(id) ? id : null;
  } catch {
    return null;
  }
}

/** Case, accents, punctuation and decoration all removed. */
function normalize(raw: string): string {
  return raw
    .replace(DECORATION, " ")
    .normalize("NFD")
    .replace(/[̀-ͯ]/g, "")
    .toLowerCase()
    .replace(/[^a-z0-9\s]/g, " ")
    .replace(/\s+/g, " ")
    .trim();
}

/**
 * An art track is the only one that carries a track name AND an album: YouTube
 * derives both from the label's delivery. A clip uploaded by the artist has
 * neither, whatever its title says.
 */
export function classify(music: MusicTags | null): VersionKind {
  return music?.track && music.album ? "song" : "video";
}

/**
 * The names this upload could be calling its recording.
 *
 * A master is tagged, so its name is known exactly. A clip is not: its title
 * is free text that usually reads "Artist - Song (Video Oficial)", and which
 * side of the dash holds the song varies by uploader. Rather than guess, both
 * sides are offered and a match on either counts — the artist and kind checks
 * in `confirm` are what keep that from being loose.
 */
function recordingNames(title: string, music: MusicTags | null): Set<string> {
  if (music?.track) return new Set([normalize(music.track)]);

  const names = new Set<string>();
  const whole = normalize(title);
  if (whole.length > 0) names.add(whole);

  // Artists separate the parts of a title with a dash or a pipe, in any order
  // and any number: "BAD BUNNY - MONACO (Official Video) | album name". Each
  // segment is a reading, so the song survives whatever sits around it.
  for (const part of title.split(SEPARATOR)) {
    const name = normalize(part);
    if (name.length > 0) names.add(name);
  }
  return names;
}

function shareName(a: Set<string>, b: Set<string>): boolean {
  for (const name of a) if (b.has(name)) return true;
  return false;
}

/** The first credited performer, which is the one a title tends to lead with. */
function leadArtist(music: MusicTags | null, uploader: string | null): string {
  const first = music?.artist?.split(",")[0];
  return normalize(first ?? uploader ?? "");
}

type Candidate = { videoId: string; title: string };

async function search(url: string, limit: number): Promise<Candidate[]> {
  let raw: string;
  try {
    raw = await run(
      YTDLP_BIN,
      [
        "--flat-playlist",
        "--no-warnings",
        "--playlist-end",
        String(limit),
        "--print",
        "%(id)s\t%(title)s",
        ...authArgs(),
        "--",
        url,
      ],
      SEARCH_MS,
    );
  } catch {
    return [];
  }

  const found: Candidate[] = [];
  for (const line of raw.split("\n")) {
    const tab = line.indexOf("\t");
    if (tab < 0) continue;
    const videoId = line.slice(0, tab).trim();
    const title = line.slice(tab + 1).trim();
    // Channels and shelves come back in the same list; only videos have an id.
    if (!ID.test(videoId) || title.length === 0) continue;
    found.push({ videoId, title });
  }
  return found;
}

/**
 * Art tracks are hidden from ordinary YouTube search, so the master is only
 * findable through the Music front end. Clips are the other way round.
 */
function musicSearch(query: string, limit: number): Promise<Candidate[]> {
  return search(
    `https://music.youtube.com/search?q=${encodeURIComponent(query)}`,
    limit,
  );
}

function videoSearch(query: string, limit: number): Promise<Candidate[]> {
  return search(`ytsearch${limit}:${query}`, limit);
}

/**
 * Confirms a candidate really is the other version of this recording, by
 * reading its own metadata rather than trusting the search that produced it.
 * A near-miss here means a remix or a reupload, which is worse than offering
 * nothing at all, so every test must pass.
 */
async function confirm(
  candidate: Candidate,
  want: VersionKind,
  names: Set<string>,
  artist: string,
): Promise<Version | null> {
  const url = `https://www.youtube.com/watch?v=${candidate.videoId}`;

  let meta: Awaited<ReturnType<typeof cachedProbe>>;
  try {
    meta = await cachedProbe(url, "youtube");
  } catch {
    return null;
  }

  if (classify(meta.music) !== want) return null;

  // The recording has to be the same one, not merely a similar title.
  if (!shareName(recordingNames(meta.title, meta.music), names)) return null;

  // And by the same act: a cover shares a name but not a performer.
  const theirs = leadArtist(meta.music, meta.uploader);
  if (artist.length > 0 && theirs.length > 0) {
    if (!theirs.includes(artist) && !artist.includes(theirs)) return null;
  }

  // A clip has to look like one. A master never announces itself.
  if (want === "video" && !CLIP_MARKER.test(meta.title)) return null;

  return {
    kind: want,
    videoId: candidate.videoId,
    url,
    title: meta.title,
    duration: meta.duration,
  };
}

/**
 * The other version of what was pasted, or null when there is no confident
 * match — which is the common case, since most uploads exist only once.
 */
export async function findCounterpart(current: {
  videoId: string;
  title: string;
  uploader: string | null;
  music: MusicTags | null;
}): Promise<Version | null> {
  const here = classify(current.music);
  const want: VersionKind = here === "song" ? "video" : "song";

  const names = recordingNames(current.title, current.music);
  const artist = leadArtist(current.music, current.uploader);
  if (names.size === 0) return null;

  // One of the readings is just the artist — "Rick Astley - Never Gonna Give
  // You Up" yields both — and it is never the recording's name. Dropping it
  // first matters because the artist is often the SHORTER of the two, and the
  // shortest reading is the one taken as the bare song name below.
  const readings = [...names].filter((name) => name !== artist);
  const song = (readings.length > 0 ? readings : [...names]).sort(
    (a, b) => a.length - b.length,
  )[0];
  const query = `${artist} ${song}`.trim();
  const candidates =
    want === "song"
      ? await musicSearch(query, 5)
      : await videoSearch(`${query} official video`, 5);

  const wanted = new Set(readings.length > 0 ? readings : [...names]);

  const worth = candidates
    .filter((candidate) => candidate.videoId !== current.videoId)
    // Cheap reject before paying for a probe: the title must at least mention
    // the recording.
    .filter((candidate) => normalize(candidate.title).includes(song))
    .slice(0, MAX_CONFIRMATIONS);

  // Each confirmation is a network round trip of its own, and a search that
  // puts the right upload third would otherwise cost three of them in a row.
  // They run together and the earliest-ranked winner is taken, so the answer
  // costs one round trip however many candidates are worth checking.
  const checked = await Promise.all(
    worth.map((candidate) => confirm(candidate, want, wanted, artist)),
  );
  return checked.find((version) => version !== null) ?? null;
}
