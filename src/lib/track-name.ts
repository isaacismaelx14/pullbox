/**
 * Turning an upload title into a song.
 *
 * A download from YouTube carries the video's title, not the track's: the file
 * for "SEXO NAMA" arrives called
 * "Anuel AA ft De la Rose - SEXO NAMA ( Video Oficial ) | R.H.L.M 2".
 * Sent to MusicBrainz as a recording name that matches nothing, which is why
 * the lookup used to come back empty on songs it certainly knows.
 *
 * `src-tauri/src/track_name.rs` is the other copy: it decides what is sent to a
 * lookup, while this one is what the screen shows. `tests/golden/` holds them to
 * the same answers.
 */

export type ParsedTrackName = {
  /** The song, with the upload's packaging taken off. */
  title: string;
  /** The lead credit, when the title carried one. */
  artist: string | null;
  /** Names that followed a "feat."-style marker, lead excluded. */
  featured: string[];
};

/**
 * Bracketed asides that describe the upload rather than the recording. A
 * bracket is dropped only when its whole content is one of these, so
 * "(Remix)", "(En Vivo)" and "(feat. Ozuna)" — which do name a different
 * recording — survive.
 */
const PACKAGING =
  /^(?:(?:official|oficial)\s+)?(?:(?:music|hd|4k|8k|full\s*hd|uhd)\s+)*(?:video\s*clip|videoclip|video|audio|lyrics?|lyrics?\s+video|letra|letras|con\s+letra|visuali[sz]er|clip|mv|hq|hd|4k|8k)(?:\s+(?:official|oficial))?$/;

/**
 * Feature markers, split in two on purpose. "con" and "x" separate names in a
 * credit ("Bad Bunny con Jhay Cortez") but are ordinary words inside a song
 * name, and treating them the same turned "HABLÉ CON DIOS" into "HABLÉ".
 */
const FEATURE_CREDIT =
  /(?:\s*[,&]\s*|\s+(?:feat\.?|ft\.?|featuring|with|con|x)\s+)/i;
const FEATURE_TITLE = /\s+(?:feat\.?|ft\.?|featuring)\s+/i;

/**
 * Quality markers left bare once their bracket is gone, as in
 * "SEXO NAMA (Audio Oficial) 4K".
 */
const TRAILING_QUALITY =
  /(?:\s+(?:4k|8k|hd|uhd|hq|full\s*hd|mv|audio|oficial|official))+$/i;

/** Dividers an upload uses between the credit and the song. */
const DIVIDER = /\s+[-–—]\s+/;

/**
 * Platform categories that arrive in the genre tag. "Music" is what YouTube
 * calls the whole category, so it says nothing a genre should say.
 */
const CATEGORIES = new Set([
  "music",
  "musica",
  "entertainment",
  "entretenimiento",
  "people & blogs",
  "people and blogs",
  "film & animation",
  "gaming",
  "education",
  "howto & style",
  "news & politics",
  "sports",
  "comedy",
  "autos & vehicles",
  "science & technology",
  "travel & events",
  "nonprofits & activism",
  "pets & animals",
]);

/** Lowercase, unaccented, single-spaced — for comparing, never for display. */
function fold(value: string): string {
  return value
    .normalize("NFD")
    .replace(/[̀-ͯ]/g, "")
    .toLowerCase()
    .replace(/[._]+/g, " ")
    .replace(/\s+/g, " ")
    .trim();
}

/**
 * Emoji and other pictographs. Uploads end in them often enough that leaving
 * them in poisons every search term built from the title.
 */
function stripPictographs(value: string): string {
  return value.replace(
    /[\p{Extended_Pictographic}\p{Emoji_Presentation}️]/gu,
    "",
  );
}

function tidy(value: string): string {
  return value
    .replace(/\s+/g, " ")
    .replace(/^[\s\-–—|/,:;]+/, "")
    .replace(/[\s\-–—|/,:;]+$/, "")
    .trim();
}

/**
 * Drops brackets whose content is only packaging. Scans with a depth counter
 * rather than a regex so a nested "((Official Video))" closes correctly.
 */
function dropPackaging(value: string): string {
  const OPEN: Record<string, string> = { "(": ")", "[": "]", "{": "}" };
  let out = "";
  let depth = 0;
  let start = -1;
  let closer = "";

  for (let i = 0; i < value.length; i += 1) {
    const char = value[i];

    if (depth === 0 && OPEN[char]) {
      depth = 1;
      start = i;
      closer = OPEN[char];
      continue;
    }

    if (depth > 0) {
      if (char === value[start]) depth += 1;
      else if (char === closer) {
        depth -= 1;
        if (depth === 0) {
          const inner = value.slice(start + 1, i);
          // Kept verbatim, brackets and all, when it names the recording.
          if (!PACKAGING.test(fold(inner))) out += value.slice(start, i + 1);
          else out += " ";
        }
      }
      continue;
    }

    out += char;
  }

  // An unclosed bracket means the title was already malformed; keep the text.
  if (depth > 0) out += value.slice(start);
  return out;
}

/**
 * Splits a credit into its lead and the names that follow a feature marker.
 * The lead is what a search wants: MusicBrainz matches "Feid" where it finds
 * nothing for "Feid, Young Miko".
 */
function splitFeatures(
  credit: string,
  marker: RegExp,
): { lead: string; featured: string[] } {
  const parts = credit.split(marker).map(tidy).filter(Boolean);
  if (parts.length === 0) return { lead: "", featured: [] };
  return { lead: parts[0], featured: parts.slice(1) };
}

/**
 * Reads a song out of an upload title.
 *
 * `fallbackArtist` is the artist already on the file — usually the channel
 * name. It is used only when the title carries no credit of its own, because
 * a credit written in the title is the more specific of the two.
 */
export function parseTrackName(
  raw: string,
  fallbackArtist?: string | null,
): ParsedTrackName {
  const fallback = tidy(fallbackArtist ?? "") || null;

  let working = stripPictographs(raw ?? "");

  // "Artist - Song | Series" — the tail after the first bar is the uploader's
  // own labelling. Taking the first segment loses a title that genuinely uses
  // a bar as its divider, which these fields stay editable for.
  const bar = working.indexOf("|");
  if (bar > 0 && tidy(working.slice(0, bar)).length >= 3) {
    working = working.slice(0, bar);
  }

  working = tidy(tidy(dropPackaging(working)).replace(TRAILING_QUALITY, ""));

  if (!working) {
    return { title: tidy(raw ?? ""), artist: fallback, featured: [] };
  }

  const divider = working.match(DIVIDER);
  if (divider?.index !== undefined) {
    const credit = tidy(working.slice(0, divider.index));
    const song = tidy(working.slice(divider.index + divider[0].length));

    if (credit && song) {
      const fromCredit = splitFeatures(credit, FEATURE_CREDIT);
      const fromSong = splitFeatures(song, FEATURE_TITLE);
      return {
        title: fromSong.lead,
        artist: fromCredit.lead || fallback,
        featured: [...fromCredit.featured, ...fromSong.featured],
      };
    }
  }

  const onlySong = splitFeatures(working, FEATURE_TITLE);
  return {
    title: onlySong.lead,
    artist: fallback,
    featured: onlySong.featured,
  };
}

/** True when a genre tag only repeats the platform's own category. */
export function isPlatformCategory(genre: string | null | undefined): boolean {
  if (!genre) return false;
  return CATEGORIES.has(fold(genre));
}
