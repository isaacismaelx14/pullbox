import { NextResponse } from "next/server";
import { ensureReady } from "@/lib/jobs";
import { listTracks } from "@/lib/music";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

export async function GET() {
  await ensureReady();

  try {
    return NextResponse.json({ tracks: await listTracks() });
  } catch {
    return NextResponse.json(
      { error: "Could not read the music library." },
      { status: 500 },
    );
  }
}
