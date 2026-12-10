import { NextResponse } from "next/server";
import { engineErrorStatus, isInfoHash } from "@/lib/torrent";
import { revealOnDisk, torrentFolder } from "@/lib/torrent-files";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/**
 * Opens the torrent's folder on the machine running the server, the same way
 * the download and compression tools open theirs. The path is the engine's own
 * answer for that info hash, never anything the request carried.
 */
export async function POST(
  _request: Request,
  context: RouteContext<"/api/torrent/[hash]/reveal">,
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

    if (!(await revealOnDisk(folder.dir))) {
      return NextResponse.json(
        { error: "That folder is not on disk any more." },
        { status: 404 },
      );
    }
    return NextResponse.json({ ok: true });
  } catch (error) {
    const { error: message, status } = engineErrorStatus(error);
    return NextResponse.json({ error: message }, { status });
  }
}
