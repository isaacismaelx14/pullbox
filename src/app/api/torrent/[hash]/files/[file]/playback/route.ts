import { NextResponse } from "next/server";
import { planPlayback } from "@/lib/playback";
import { isInfoHash } from "@/lib/torrent";
import { resolveMediaFile, torrentFolder } from "@/lib/torrent-files";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/**
 * Says in advance whether the stream route will have to re-encode, so the
 * viewer can explain a slow first frame instead of looking like a hang. A
 * torrent hits that path more often than anything else in the app.
 */
export async function GET(
  _request: Request,
  context: RouteContext<"/api/torrent/[hash]/files/[file]/playback">,
) {
  const { hash, file } = await context.params;
  if (!isInfoHash(hash)) {
    return NextResponse.json({ error: "Unknown torrent." }, { status: 404 });
  }

  let folder;
  try {
    folder = await torrentFolder(hash);
  } catch {
    // Only a hint for the player, so an unreachable engine is not an error
    // worth showing: playback does not depend on this answer.
    return NextResponse.json(
      { error: "That file is not available." },
      { status: 404 },
    );
  }
  if (!folder) {
    return NextResponse.json({ error: "Unknown torrent." }, { status: 404 });
  }

  const resolved = await resolveMediaFile(folder.dir, file);
  if (!resolved) {
    return NextResponse.json(
      { error: "That file is not on disk." },
      { status: 404 },
    );
  }

  const plan = await planPlayback(resolved);
  return NextResponse.json({ mode: plan.mode, duration: plan.duration });
}
