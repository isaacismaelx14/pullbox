import { NextResponse } from "next/server";
import { ensureReady } from "@/lib/jobs";
import {
  describeTrack,
  forgetCachedFacts,
  parseTagPatch,
  resolveTrack,
  writeAudioTags,
} from "@/lib/music";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

export async function GET(
  _request: Request,
  context: RouteContext<"/api/music/[id]">,
) {
  await ensureReady();
  const { id } = await context.params;

  const track = await describeTrack(id);
  if (!track) {
    return NextResponse.json({ error: "Unknown track." }, { status: 404 });
  }
  return NextResponse.json({ track });
}

/**
 * Writes the five text tags and leaves any existing cover alone. The cover is
 * its own endpoint because replacing a picture and correcting a spelling are
 * different actions with different failure modes.
 */
export async function PATCH(
  request: Request,
  context: RouteContext<"/api/music/[id]">,
) {
  await ensureReady();
  const { id } = await context.params;

  const resolved = await resolveTrack(id);
  if (!resolved) {
    return NextResponse.json({ error: "Unknown track." }, { status: 404 });
  }

  let body: unknown;
  try {
    body = await request.json();
  } catch {
    return NextResponse.json({ error: "Malformed request." }, { status: 400 });
  }

  const parsed = parseTagPatch(body);
  if ("error" in parsed) {
    return NextResponse.json({ error: parsed.error }, { status: 400 });
  }

  try {
    await writeAudioTags({
      filePath: resolved.filePath,
      fileName: resolved.job.fileName ?? "",
      tags: parsed.tags,
      cover: { kind: "keep" },
    });
  } catch (error) {
    return NextResponse.json(
      {
        error:
          error instanceof Error ? error.message : "Could not save those tags.",
      },
      { status: 422 },
    );
  }

  forgetCachedFacts(resolved.filePath);
  return NextResponse.json({ track: await describeTrack(id) });
}
