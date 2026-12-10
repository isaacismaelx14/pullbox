import { NextResponse } from "next/server";
import { engineErrorStatus, isInfoHash } from "@/lib/torrent";
import { listMediaFiles, torrentFolder } from "@/lib/torrent-files";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/**
 * The media files a torrent has on disk right now.
 *
 * Read from the folder rather than from the engine's file list: those are the
 * files the torrent *declares*, which while it downloads is a promise, and
 * after a delete is a memory. An empty list is a successful answer — the
 * torrent is still checking, holds no media, or is gone from disk.
 */
export async function GET(
  _request: Request,
  context: RouteContext<"/api/torrent/[hash]/files">,
) {
  const { hash } = await context.params;
  if (!isInfoHash(hash)) {
    return NextResponse.json({ error: "Unknown torrent." }, { status: 400 });
  }

  try {
    const folder = await torrentFolder(hash);
    if (!folder) {
      return NextResponse.json({ error: "Unknown torrent." }, { status: 404 });
    }

    return NextResponse.json({
      outputDir: folder.dir,
      finished: folder.torrent.finished,
      files: await listMediaFiles(folder.dir),
    });
  } catch (error) {
    const { error: message, status } = engineErrorStatus(error);
    return NextResponse.json({ error: message }, { status });
  }
}
