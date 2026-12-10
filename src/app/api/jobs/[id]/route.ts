import { NextResponse } from "next/server";
import { deleteJob, ensureReady, getJob } from "@/lib/jobs";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

export async function DELETE(
  _request: Request,
  context: RouteContext<"/api/jobs/[id]">,
) {
  await ensureReady();
  const { id } = await context.params;

  if (!getJob(id)) {
    return NextResponse.json({ error: "Unknown job." }, { status: 404 });
  }

  const removed = await deleteJob(id);
  if (!removed) {
    return NextResponse.json(
      { error: "That download is still running." },
      { status: 409 },
    );
  }

  return NextResponse.json({ ok: true });
}
