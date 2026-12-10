import { DOWNLOAD_ROOT, ensureReady, getJob } from "@/lib/jobs";
import { insideRoot, playbackResponse } from "@/lib/playback";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/**
 * Plays the finished file in the app window. Unlike the `file` route beside
 * it, this one honours Range, because a `<video>` element cannot seek against
 * a response that always hands back the whole thing.
 */
export async function GET(
  request: Request,
  context: RouteContext<"/api/jobs/[id]/stream">,
) {
  await ensureReady();
  const { id } = await context.params;
  const job = getJob(id);

  if (!job || job.status !== "done" || !job.filePath) {
    return new Response("That file is not ready.", { status: 404 });
  }

  // Defence in depth: never serve a path that escaped the output folder.
  const resolved = insideRoot(job.filePath, DOWNLOAD_ROOT);
  if (!resolved) {
    return new Response("Forbidden.", { status: 403 });
  }

  return playbackResponse(request, resolved);
}
