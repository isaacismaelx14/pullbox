import { NextResponse } from "next/server";
import { engineErrorStatus, forget, isInfoHash } from "@/lib/torrent";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/**
 * Forgets a torrent. It does not delete anything: the engine's delete is
 * always called with `delete_files: false`, so the download stays on disk and
 * the user removes it themselves if they want to. This app has destroyed a
 * folder of someone's downloads once already.
 */
export async function DELETE(
  _request: Request,
  context: RouteContext<"/api/torrent/[hash]">,
) {
  const { hash } = await context.params;
  if (!isInfoHash(hash)) {
    return NextResponse.json({ error: "Unknown torrent." }, { status: 400 });
  }

  try {
    await forget(hash);
    return NextResponse.json({ ok: true });
  } catch (error) {
    const { error: message, status } = engineErrorStatus(error);
    return NextResponse.json({ error: message }, { status });
  }
}
