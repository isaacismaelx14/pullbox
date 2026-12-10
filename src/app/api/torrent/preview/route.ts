import { NextResponse } from "next/server";
import { engineErrorStatus, preview, readSource } from "@/lib/torrent";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/**
 * Describes a torrent without starting it: the engine resolves the metadata,
 * checks every path it declares against the output folder, and writes nothing.
 * This is where a torrent that wants to escape the folder, or that would land
 * on top of a file already there, is refused — before any transfer begins.
 */
export async function POST(request: Request) {
  let body: Record<string, unknown>;
  try {
    body = (await request.json()) as Record<string, unknown>;
  } catch {
    return NextResponse.json({ error: "Malformed request." }, { status: 400 });
  }

  const source = readSource(body);
  if ("error" in source) {
    return NextResponse.json({ error: source.error }, { status: 400 });
  }

  try {
    return NextResponse.json({ preview: await preview(source) });
  } catch (error) {
    const { error: message, status } = engineErrorStatus(error);
    return NextResponse.json({ error: message }, { status });
  }
}
