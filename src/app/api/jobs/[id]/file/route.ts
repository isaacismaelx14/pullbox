import { createReadStream } from "node:fs";
import fs from "node:fs/promises";
import path from "node:path";
import { Readable } from "node:stream";
import { DOWNLOAD_ROOT, ensureReady, getJob } from "@/lib/jobs";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const CONTENT_TYPES: Record<string, string> = {
  ".mp4": "video/mp4",
  ".webm": "video/webm",
  ".mkv": "video/x-matroska",
  ".mov": "video/quicktime",
  ".mp3": "audio/mpeg",
  ".m4a": "audio/mp4",
  ".opus": "audio/opus",
  ".wav": "audio/wav",
  ".ogg": "audio/ogg",
  ".flac": "audio/flac",
  ".aac": "audio/aac",
};

export async function GET(
  _request: Request,
  context: RouteContext<"/api/jobs/[id]/file">,
) {
  await ensureReady();
  const { id } = await context.params;
  const job = getJob(id);

  if (!job || job.status !== "done" || !job.filePath) {
    return new Response("That file is not ready.", { status: 404 });
  }

  // Defence in depth: never serve a path that escaped the output folder.
  const resolved = path.resolve(job.filePath);
  const root = path.resolve(DOWNLOAD_ROOT);
  if (!resolved.startsWith(root + path.sep)) {
    return new Response("Forbidden.", { status: 403 });
  }

  let size: number;
  try {
    const stat = await fs.stat(resolved);
    if (!stat.isFile()) throw new Error("not a file");
    size = stat.size;
  } catch {
    return new Response("That file is no longer on disk.", { status: 410 });
  }

  const name = job.fileName ?? path.basename(resolved);
  const extension = path.extname(resolved).toLowerCase();
  const stream = Readable.toWeb(
    createReadStream(resolved),
  ) as ReadableStream<Uint8Array>;

  return new Response(stream, {
    headers: {
      "Content-Type": CONTENT_TYPES[extension] ?? "application/octet-stream",
      "Content-Length": String(size),
      "Content-Disposition": `attachment; filename*=UTF-8''${encodeURIComponent(name)}`,
      "Cache-Control": "no-store",
    },
  });
}
