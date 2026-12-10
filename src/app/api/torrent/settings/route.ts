import { NextResponse } from "next/server";
import { engineErrorStatus, setSeedAll } from "@/lib/torrent";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/**
 * The one global switch: whether a new torrent is added straight into the
 * engine's uploading session. Off is the default, and the engine resets to off
 * every time it starts, so this never becomes a setting someone forgot about.
 */
export async function POST(request: Request) {
  let body: Record<string, unknown>;
  try {
    body = (await request.json()) as Record<string, unknown>;
  } catch {
    return NextResponse.json({ error: "Malformed request." }, { status: 400 });
  }

  if (typeof body.seedAll !== "boolean") {
    return NextResponse.json(
      { error: "seedAll has to be true or false." },
      { status: 400 },
    );
  }

  try {
    return NextResponse.json({ status: await setSeedAll(body.seedAll) });
  } catch (error) {
    const { error: message, status } = engineErrorStatus(error);
    return NextResponse.json({ error: message }, { status });
  }
}
