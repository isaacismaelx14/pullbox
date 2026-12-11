import { NextResponse } from "next/server";
import { listItems, usesGallery, type PostItem } from "@/lib/gallery";
import { cachedProbe } from "@/lib/probe-cache";
import { parseSourceUrl } from "@/lib/validate";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

export async function POST(request: Request) {
  let body: unknown;
  try {
    body = await request.json();
  } catch {
    return NextResponse.json({ error: "Malformed request." }, { status: 400 });
  }

  const parsed = parseSourceUrl((body as { url?: unknown })?.url);
  if ("error" in parsed) {
    return NextResponse.json({ error: parsed.error }, { status: 400 });
  }

  const gallery = usesGallery(parsed.source);

  /**
   * The two tools see different things, so both are asked at once and neither
   * is allowed to sink the answer. yt-dlp knows nothing about an image-only
   * post; gallery-dl does not report a video's resolution ladder. A post can
   * legitimately produce one and not the other.
   */
  const [meta, items] = await Promise.all([
    cachedProbe(parsed.url, parsed.source).catch((err: Error) => err),
    gallery
      ? listItems(parsed.url).catch((err: Error) => err)
      : Promise.resolve([] as PostItem[]),
  ]);

  const metaOk = !(meta instanceof Error);
  const itemsOk = !(items instanceof Error);

  // Only when neither tool could say anything is this actually a failure.
  if (!metaOk && (!gallery || !itemsOk || items.length === 0)) {
    const reason = metaOk
      ? "Could not read that link."
      : (meta as Error).message;
    const galleryReason = gallery && !itemsOk ? (items as Error).message : null;
    return NextResponse.json(
      { error: galleryReason ?? reason },
      { status: 502 },
    );
  }

  const list = itemsOk ? items : [];

  return NextResponse.json({
    url: parsed.url,
    source: parsed.source,
    title: metaOk ? meta.title : "Untitled",
    thumbnail: metaOk ? meta.thumbnail : null,
    duration: metaOk ? meta.duration : null,
    uploader: metaOk ? meta.uploader : null,
    heights: metaOk ? meta.heights : [],
    appleNative: metaOk ? meta.appleNative : [],
    items: list,
    /**
     * Titles and lengths, and no links. The page only has to tell a person
     * what they pasted and how much of it there is. The item links stay on
     * this side, so the fan-out reads them from this same probe instead of
     * trusting a list of URLs posted back to us.
     */
    playlist:
      metaOk && meta.playlist
        ? {
            title: meta.playlist.title,
            count: meta.playlist.count,
            items: meta.playlist.items.map((item) => ({
              title: item.title,
              duration: item.duration,
            })),
          }
        : null,
  });
}
