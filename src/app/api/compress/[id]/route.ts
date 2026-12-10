import { NextResponse } from "next/server";
import {
  deleteCompressJob,
  ensureCompressReady,
  getCompressJob,
  parseSettings,
  startCompress,
  toCompressView,
} from "@/lib/compress";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/** Starts the encode. Every number in the body is validated here, not trusted. */
export async function POST(
  request: Request,
  context: RouteContext<"/api/compress/[id]">,
) {
  await ensureCompressReady();
  const { id } = await context.params;

  const job = getCompressJob(id);
  if (!job) {
    return NextResponse.json({ error: "Unknown file." }, { status: 404 });
  }
  if (!job.analysis) {
    return NextResponse.json(
      { error: "That file has not been analysed yet." },
      { status: 409 },
    );
  }
  if (job.status === "encoding") {
    return NextResponse.json(
      { error: "That file is already being compressed." },
      { status: 409 },
    );
  }

  let body: Record<string, unknown>;
  try {
    body = (await request.json()) as Record<string, unknown>;
  } catch {
    return NextResponse.json({ error: "Malformed request." }, { status: 400 });
  }

  const settings = parseSettings(body, job.analysis);
  if ("error" in settings) {
    return NextResponse.json({ error: settings.error }, { status: 400 });
  }

  startCompress(job, settings);
  return NextResponse.json({ job: toCompressView(job) });
}

export async function DELETE(
  _request: Request,
  context: RouteContext<"/api/compress/[id]">,
) {
  await ensureCompressReady();
  const { id } = await context.params;

  if (!getCompressJob(id)) {
    return NextResponse.json({ error: "Unknown file." }, { status: 404 });
  }

  const removed = await deleteCompressJob(id);
  if (!removed) {
    return NextResponse.json(
      { error: "That file is still being compressed." },
      { status: 409 },
    );
  }

  return NextResponse.json({ ok: true });
}
