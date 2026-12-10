import { createReadStream } from "node:fs";
import fs from "node:fs/promises";
import path from "node:path";
import { Readable } from "node:stream";
import {
  COMPRESS_ROOT,
  ensureCompressReady,
  getCompressJob,
} from "@/lib/compress";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

export async function GET(
  _request: Request,
  context: RouteContext<"/api/compress/[id]/file">,
) {
  await ensureCompressReady();
  const { id } = await context.params;
  const job = getCompressJob(id);

  if (!job || job.status !== "done" || !job.outputPath) {
    return new Response("That file is not ready.", { status: 404 });
  }

  // Defence in depth: never serve a path that escaped the output folder.
  const resolved = path.resolve(job.outputPath);
  const root = path.resolve(COMPRESS_ROOT);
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

  const name = job.outputName ?? path.basename(resolved);
  const stream = Readable.toWeb(
    createReadStream(resolved),
  ) as ReadableStream<Uint8Array>;

  return new Response(stream, {
    headers: {
      // Every result this encoder writes is an HEVC mp4.
      "Content-Type": "video/mp4",
      "Content-Length": String(size),
      "Content-Disposition": `attachment; filename*=UTF-8''${encodeURIComponent(name)}`,
      "Cache-Control": "no-store",
    },
  });
}
