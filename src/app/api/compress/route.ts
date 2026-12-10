import { NextResponse } from "next/server";
import type { ReadableStream as WebReadableStream } from "node:stream/web";
import {
  ensureCompressReady,
  listCompressJobs,
  receiveUpload,
  toCompressView,
  UploadTooLarge,
  MAX_UPLOAD_BYTES,
} from "@/lib/compress";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

export async function GET() {
  await ensureCompressReady();
  return NextResponse.json({ jobs: listCompressJobs() });
}

/**
 * The file arrives as the raw request body rather than a multipart field.
 * Multipart would have to be buffered whole before a single byte could be
 * inspected, which makes a size limit meaningless on the very files it exists
 * for. A raw body streams to disk and is counted as it goes.
 */
export async function POST(request: Request) {
  await ensureCompressReady();

  const contentType = (request.headers.get("content-type") ?? "")
    .split(";")[0]
    .trim()
    .toLowerCase();

  if (!contentType.startsWith("video/")) {
    return NextResponse.json(
      { error: "That is not a video file." },
      { status: 415 }
    );
  }

  // The declared length is a courtesy, not a guarantee, so it only saves the
  // pointless transfer. The real limit is enforced byte by byte while writing.
  const declared = Number(request.headers.get("content-length"));
  if (Number.isFinite(declared) && declared > MAX_UPLOAD_BYTES) {
    return NextResponse.json(
      { error: "That file is over the 4 GB limit." },
      { status: 413 }
    );
  }

  if (!request.body) {
    return NextResponse.json({ error: "No file was sent." }, { status: 400 });
  }

  // Percent-encoded by the browser, because a header cannot carry a name with
  // an accent in it. A malformed value simply falls back to a default name.
  let fileName = "video";
  const rawName = request.headers.get("x-pullbox-filename");
  if (rawName) {
    try {
      fileName = decodeURIComponent(rawName);
    } catch {
      fileName = rawName;
    }
  }

  try {
    const job = await receiveUpload({
      body: request.body as unknown as WebReadableStream<Uint8Array>,
      contentType,
      fileName: fileName.slice(0, 200),
    });
    return NextResponse.json({ job: toCompressView(job) }, { status: 201 });
  } catch (err) {
    if (err instanceof UploadTooLarge) {
      return NextResponse.json({ error: err.message }, { status: 413 });
    }
    return NextResponse.json(
      {
        error:
          err instanceof Error ? err.message : "Could not read that file.",
      },
      { status: 400 }
    );
  }
}
