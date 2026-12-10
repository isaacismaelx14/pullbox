import { NextResponse } from "next/server";
import { ensureReady, revealJob } from "@/lib/jobs";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/**
 * Opens the file's folder on the machine running the server. That is the same
 * machine as the browser in the intended local setup, and meaningless anywhere
 * else, which is one more reason this is not built to be hosted.
 */
export async function POST(
  _request: Request,
  context: RouteContext<"/api/jobs/[id]/reveal">,
) {
  await ensureReady();
  const { id } = await context.params;

  const opened = await revealJob(id);
  if (!opened) {
    return NextResponse.json(
      { error: "That file is not on disk any more." },
      { status: 404 },
    );
  }

  return NextResponse.json({ ok: true });
}
