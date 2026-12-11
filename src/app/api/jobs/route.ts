import { NextResponse } from "next/server";
import { createJob, ensureReady, listJobs, toView } from "@/lib/jobs";
import { cachedProbe } from "@/lib/probe-cache";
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
   * A list is not one download. Each item becomes its own job, which is what
   * the queue and the cards were already built for, and the only honest
   * reading of a link that names several hundred recordings.
   *
   * The items come from the probe, not from this request. The page was never
   * sent their links, so accepting a list of URLs here would be a new way to
   * name arbitrary targets, and the probe is already holding the titles and
   * the artwork.
   */
  if (body.playlist === true) {
    let meta: Awaited<ReturnType<typeof cachedProbe>>;
    try {
      meta = await cachedProbe(parsed.url, parsed.source);
    } catch (err) {
      return NextResponse.json(
        {
          error:
            err instanceof Error ? err.message : "Could not read that link.",
        },
        { status: 502 },
      );
    }

    if (!meta.playlist || meta.playlist.items.length === 0) {
      return NextResponse.json(
        { error: "That link does not hold a list." },
        { status: 400 },
      );
    }

    const jobs = meta.playlist.items.map((item) =>
      toView(
        createJob({
          url: item.url,
          source: parsed.source,
          quality,
          itemNums: null,
          clip: null,
          title: item.title.slice(0, 200),
          thumbnail: item.thumbnail,
        }),
      ),
    );

    return NextResponse.json({ jobs }, { status: 201 });
  }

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
