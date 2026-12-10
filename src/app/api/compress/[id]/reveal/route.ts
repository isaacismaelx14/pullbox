import { NextResponse } from "next/server";
import { ensureCompressReady, revealCompressJob } from "@/lib/compress";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/**
 * Opens the result's folder on the machine running the server, which in the
 * intended local setup is the same machine as the browser.
 */
export async function POST(
  _request: Request,
  context: RouteContext<"/api/compress/[id]/reveal">,
) {
  await ensureCompressReady();
  const { id } = await context.params;

  const opened = await revealCompressJob(id);
  if (!opened) {
    return NextResponse.json(
      { error: "That file is not on disk any more." },
      { status: 404 },
    );
  }

  return NextResponse.json({ ok: true });
}
