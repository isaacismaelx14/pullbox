import { NextResponse } from "next/server";
import { createJob, ensureReady, listJobs, toView } from "@/lib/jobs";
import { isQuality, parseSourceUrl, parseTimecode } from "@/lib/validate";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

export async function GET() {
  await ensureReady();
  return NextResponse.json({ jobs: listJobs() });
}

export async function POST(request: Request) {
  await ensureReady();

  let body: Record<string, unknown>;
  try {
    body = (await request.json()) as Record<string, unknown>;
  } catch {
    return NextResponse.json({ error: "Malformed request." }, { status: 400 });
  }

  const parsed = parseSourceUrl(body.url);
  if ("error" in parsed) {
    return NextResponse.json({ error: parsed.error }, { status: 400 });
  }

  const quality = isQuality(body.quality) ? body.quality : "best";

  /**
   * Positions in a post. Every entry is validated as a small positive integer,
   * then deduped and sorted, because this list is joined straight into a
   * gallery-dl --range argument.
   */
  let itemNums: number[] | null = null;
  if (Array.isArray(body.itemNums) && body.itemNums.length > 0) {
    const seen = new Set<number>();
    for (const entry of body.itemNums) {
      const raw = Number(entry);
      if (!Number.isInteger(raw) || raw < 1 || raw > 500) {
        return NextResponse.json(
          { error: "That item does not exist in this post." },
          { status: 400 },
        );
      }
      seen.add(raw);
    }
    if (seen.size > 200) {
      return NextResponse.json(
        { error: "That is too many items for one download." },
        { status: 400 },
      );
    }
    itemNums = [...seen].sort((a, b) => a - b);
  }

  let clip: { start: number; end: number } | null = null;
  const hasClip = Boolean(body.clipStart) || Boolean(body.clipEnd);
  if (hasClip) {
    const start = parseTimecode(body.clipStart);
    const end = parseTimecode(body.clipEnd);
    if (start === null || end === null) {
      return NextResponse.json(
        { error: "Use mm:ss or hh:mm:ss for the clip range." },
        { status: 400 },
      );
    }
    if (end <= start) {
      return NextResponse.json(
        { error: "The end time has to be after the start time." },
        { status: 400 },
      );
    }
    clip = { start, end };
  }

  const job = createJob({
    url: parsed.url,
    source: parsed.source,
    quality,
    itemNums,
    clip,
    title:
      typeof body.title === "string" ? body.title.slice(0, 200) : "Untitled",
    thumbnail: typeof body.thumbnail === "string" ? body.thumbnail : null,
  });

  return NextResponse.json({ job: toView(job) }, { status: 201 });
}
