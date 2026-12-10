import { NextResponse } from "next/server";
import { engineErrorStatus, isInfoHash, setPaused } from "@/lib/torrent";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

export async function POST(
  request: Request,
  context: RouteContext<"/api/torrent/[hash]/paused">,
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

  if (typeof body.paused !== "boolean") {
    return NextResponse.json(
      { error: "paused has to be true or false." },
      { status: 400 },
    );
  }

  try {
    return NextResponse.json({ torrent: await setPaused(hash, body.paused) });
  } catch (error) {
    const { error: message, status } = engineErrorStatus(error);
    return NextResponse.json({ error: message }, { status });
  }
}
