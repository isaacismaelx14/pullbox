import { NextResponse } from "next/server";
import { engineErrorStatus, isInfoHash, setSharing } from "@/lib/torrent";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/**
 * Starts or stops sharing one torrent.
 *
 * This is the only route that can make anything in the engine able to upload,
 * and it does nothing on its own: it carries the boolean the user clicked. The
 * engine moves the torrent between a session that cannot upload and one that
 * can, so "not sharing" is a property of the running code, not a promise.
 */
export async function POST(
  request: Request,
  context: RouteContext<"/api/torrent/[hash]/sharing">,
) {
  const { hash } = await context.params;
  if (!isInfoHash(hash)) {
    return NextResponse.json({ error: "Unknown torrent." }, { status: 400 });
  }

  let body: Record<string, unknown>;
  try {
    body = (await request.json()) as Record<string, unknown>;
  } catch {
    return NextResponse.json({ error: "Malformed request." }, { status: 400 });
  }

  if (typeof body.sharing !== "boolean") {
    return NextResponse.json(
      { error: "sharing has to be true or false." },
      { status: 400 },
    );
  }

  try {
    return NextResponse.json({ torrent: await setSharing(hash, body.sharing) });
  } catch (error) {
    const { error: message, status } = engineErrorStatus(error);
    return NextResponse.json({ error: message }, { status });
  }
}
