import {
  COMPRESS_ROOT,
  ensureCompressReady,
  getCompressJob,
} from "@/lib/compress";
import { insideRoot, playbackResponse } from "@/lib/playback";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/**
 * Plays the finished result in the app window. The encoder writes HEVC, which
 * WebKit plays, so this almost always takes the direct Range-aware path.
 */
export async function GET(
  request: Request,
  context: RouteContext<"/api/compress/[id]/stream">,
) {
  await ensureCompressReady();
  const { id } = await context.params;
  const job = getCompressJob(id);

  if (!job || job.status !== "done" || !job.outputPath) {
    return new Response("That file is not ready.", { status: 404 });
  }

  // Defence in depth: never serve a path that escaped the output folder.
  const resolved = insideRoot(job.outputPath, COMPRESS_ROOT);
  if (!resolved) {
    return new Response("Forbidden.", { status: 403 });
  }

  return playbackResponse(request, resolved);
}
