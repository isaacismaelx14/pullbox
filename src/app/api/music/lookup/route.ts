import { NextResponse } from "next/server";
import { lookupRecordings } from "@/lib/music-metadata";
import { parseTrackName } from "@/lib/track-name";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/**
 * The only part of this tool that talks to the network. It sends the three
 * search terms and nothing else: no file names, no paths, no identifiers of
 * the person running it.
 */
export async function GET(request: Request) {
  const params = new URL(request.url).searchParams;

  const track = params.get("track");
  const artist = params.get("artist");
  const album = params.get("album");

  if (!track && !artist && !album) {
    return NextResponse.json(
      { error: "Fill in a title or an artist first." },
      { status: 400 },
    );
  }

  // What sits in the title field is usually the upload's name, not the song's.
  // MusicBrainz matches recordings, so it is sent the song.
  const parsed = track ? parseTrackName(track, artist) : null;
  const searchTrack = parsed?.title || track;
  const searchArtist = parsed?.artist || artist;

  try {
    let suggestions = await lookupRecordings({
      track: searchTrack,
      artist: searchArtist,
      album,
    });

    // The artist is the term most likely to be wrong, because it often holds a
    // channel name rather than a credit. Dropping it beats answering nothing.
    if (suggestions.length === 0 && searchTrack && searchArtist) {
      suggestions = await lookupRecordings({
        track: searchTrack,
        artist: null,
        album: null,
      });
    }

    return NextResponse.json({ suggestions });
  } catch (error) {
    return NextResponse.json(
      {
        error:
          error instanceof Error
            ? error.message
            : "The lookup did not come back.",
      },
      { status: 502 },
    );
  }
}
