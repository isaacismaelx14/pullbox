import { NextResponse } from "next/server";
import { ensureReady } from "@/lib/jobs";
import {
  describeTrack,
  EMPTY_TAGS,
  forgetCachedFacts,
  MAX_COVER_BYTES,
  readAudioFacts,
  readCover,
  resolveTrack,
  sniffImageType,
  writeAudioTags,
  type CoverChange,
} from "@/lib/music";
import { fetchCover } from "@/lib/musicbrainz";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/** The picture already inside the file. 404 simply means there is none. */
export async function GET(
  _request: Request,
  context: RouteContext<"/api/music/[id]/cover">,
) {
  await ensureReady();
  const { id } = await context.params;

  const resolved = await resolveTrack(id);
  if (!resolved) return new Response("Unknown track.", { status: 404 });

  const cover = await readCover(resolved.filePath);
  if (!cover) return new Response("No cover art.", { status: 404 });

  return new Response(new Uint8Array(cover.bytes), {
    headers: {
      "Content-Type": cover.contentType,
      "Content-Length": String(cover.bytes.length),
      // The picture changes in place, so a cached copy would show the old one.
      "Cache-Control": "no-store",
    },
  });
}

/** Raw image bytes from the file picker. */
export async function PUT(
  request: Request,
  context: RouteContext<"/api/music/[id]/cover">,
) {
  const declared = Number(request.headers.get("content-length"));
  if (Number.isFinite(declared) && declared > MAX_COVER_BYTES) {
    return NextResponse.json(
      { error: "That image is too large to embed." },
      { status: 413 },
    );
  }

  const bytes = Buffer.from(await request.arrayBuffer());
  if (bytes.length > MAX_COVER_BYTES) {
    return NextResponse.json(
      { error: "That image is too large to embed." },
      { status: 413 },
    );
  }
  if (!sniffImageType(bytes)) {
    return NextResponse.json(
      { error: "Covers have to be a JPEG or a PNG." },
      { status: 415 },
    );
  }

  return apply(context, { kind: "replace", bytes });
}

/** A cover the Cover Art Archive holds, named by the lookup results. */
export async function POST(
  request: Request,
  context: RouteContext<"/api/music/[id]/cover">,
) {
  let body: Record<string, unknown>;
  try {
    body = (await request.json()) as Record<string, unknown>;
  } catch {
    return NextResponse.json({ error: "Malformed request." }, { status: 400 });
  }

  if (typeof body.url !== "string") {
    return NextResponse.json(
      { error: "No cover link given." },
      { status: 400 },
    );
  }

  let cover;
  try {
    cover = await fetchCover(body.url);
  } catch (error) {
    return NextResponse.json(
      {
        error:
          error instanceof Error
            ? error.message
            : "Could not fetch that cover.",
      },
      { status: 422 },
    );
  }

  return apply(context, { kind: "replace", bytes: cover.bytes });
}

export async function DELETE(
  _request: Request,
  context: RouteContext<"/api/music/[id]/cover">,
) {
  return apply(context, { kind: "remove" });
}

/**
 * One path for all three changes. The text tags are read back out of the file
 * and written again unchanged, because the remux rebuilds the whole header:
 * passing them through is what keeps a cover change from clearing the credits.
 */
async function apply(
  context: RouteContext<"/api/music/[id]/cover">,
  cover: CoverChange,
) {
  await ensureReady();
  const { id } = await context.params;

  const resolved = await resolveTrack(id);
  if (!resolved) {
    return NextResponse.json({ error: "Unknown track." }, { status: 404 });
  }

  const current = await readAudioFacts(resolved.filePath).catch(() => null);

  try {
    await writeAudioTags({
      filePath: resolved.filePath,
      fileName: resolved.job.fileName ?? "",
      tags: current?.tags ?? EMPTY_TAGS,
      cover,
    });
  } catch (error) {
    return NextResponse.json(
      {
        error:
          error instanceof Error
            ? error.message
            : "Could not change that cover.",
      },
      { status: 422 },
    );
  }

  forgetCachedFacts(resolved.filePath);
  return NextResponse.json({ track: await describeTrack(id) });
}
