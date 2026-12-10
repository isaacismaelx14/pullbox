import { NextResponse } from "next/server";
import { engineErrorStatus, isInfoHash } from "@/lib/torrent";
import {
  resolveMediaFile,
  revealOnDisk,
  torrentFolder,
} from "@/lib/torrent-files";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/**
 * Opens the folder with this one file selected. The viewer offers it when a
 * file will not play here, which for a torrent is the likeliest failure: the
 * answer then is the user's own player, and this is how they find the file.
 */
export async function POST(
  _request: Request,
  context: RouteContext<"/api/torrent/[hash]/files/[file]/reveal">,
) {
  const { hash, file } = await context.params;
  if (!isInfoHash(hash)) {
    return NextResponse.json({ error: "Unknown torrent." }, { status: 400 });
  }

  try {
    const folder = await torrentFolder(hash);
    if (!folder) {
      return NextResponse.json({ error: "Unknown torrent." }, { status: 404 });
    }

    const resolved = await resolveMediaFile(folder.dir, file);
    if (!resolved || !(await revealOnDisk(resolved))) {
      return NextResponse.json(
        { error: "That file is not on disk any more." },
        { status: 404 },
      );
    }
    return NextResponse.json({ ok: true });
  } catch (error) {
    const { error: message, status } = engineErrorStatus(error);
    return NextResponse.json({ error: message }, { status });
  }
}
