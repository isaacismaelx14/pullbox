import { isInfoHash } from "@/lib/torrent";
import { resolveMediaFile, torrentFolder } from "@/lib/torrent-files";
import { playbackResponse } from "@/lib/playback";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/**
 * Plays one file out of a torrent's folder, through the same planner the
 * downloads and compression tools use: a container WebKit can open is served
 * untouched with Range support, anything else is re-encoded on the way out.
 * Which is the whole reason torrents go through here rather than the file
 * manager — a torrent is usually an MKV, and WebKit cannot open one at all.
 */
export async function GET(
  request: Request,
  context: RouteContext<"/api/torrent/[hash]/files/[file]/stream">,
) {
  const { hash, file } = await context.params;
  if (!isInfoHash(hash)) {
    return new Response("Unknown torrent.", { status: 404 });
  }

  let folder;
  try {
    folder = await torrentFolder(hash);
  } catch {
    // The engine being down says nothing about the file, but without it there
    // is no folder to read, so this is a plain "not here" to the <video>.
    return new Response("That file is not available.", { status: 404 });
  }
  if (!folder) return new Response("Unknown torrent.", { status: 404 });

  const resolved = await resolveMediaFile(folder.dir, file);
  if (!resolved) {
    return new Response("That file is not on disk.", { status: 404 });
  }

  return playbackResponse(request, resolved);
}
