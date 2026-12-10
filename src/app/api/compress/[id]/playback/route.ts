import { NextResponse } from "next/server";
import {
  COMPRESS_ROOT,
  ensureCompressReady,
  getCompressJob,
} from "@/lib/compress";
import { insideRoot, planPlayback } from "@/lib/playback";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/**
 * Says in advance whether the stream route will have to re-encode, so the
 * player can explain a slow first frame instead of looking like a hang.
 */
export async function GET(
  _request: Request,
  context: RouteContext<"/api/compress/[id]/playback">,
) {
  await ensureCompressReady();
  const { id } = await context.params;
  const job = getCompressJob(id);

  if (!job || job.status !== "done" || !job.outputPath) {
    return NextResponse.json(
      { error: "That file is not ready." },
      { status: 404 },
    );
  }

  const resolved = insideRoot(job.outputPath, COMPRESS_ROOT);
  if (!resolved) {
    return NextResponse.json({ error: "Forbidden." }, { status: 403 });
  }

  const plan = await planPlayback(resolved);
  return NextResponse.json({ mode: plan.mode, duration: plan.duration });
}
