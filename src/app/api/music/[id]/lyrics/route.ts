import { NextResponse } from "next/server";
import { describeTrack } from "@/lib/music";
import { findLyrics } from "@/lib/lyrics";
import { parseTrackName } from "@/lib/track-name";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/**
 * The second place this tool talks to the network, and it sends the same kind
 * of thing as the first: a song name, an artist, an album and a length. No
 * file name, no path, no identifier of the person asking.
 */
export async function GET(
  _request: Request,
  context: { params: Promise<{ id: string }> },
) {
  const { id } = await context.params;

  const track = await describeTrack(id);
  if (!track) {
    return NextResponse.json({ error: "No such track." }, { status: 404 });
  }

  // The tag usually holds the upload's name; LRCLIB matches songs.
  const parsed = parseTrackName(
    track.tags.title ?? track.jobTitle,
    track.tags.artist,
  );

  const lyrics = await findLyrics({
    track: parsed.title,
    artist: track.tags.artist ?? parsed.artist,
    album: track.tags.album,
    durationSeconds: track.durationSeconds,
  });

  // Not finding words is an ordinary answer, not a failure.
  return NextResponse.json(
    { lyrics },
    { headers: { "Cache-Control": "no-store" } },
  );
}
