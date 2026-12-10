import { NextResponse } from "next/server";
import { probe } from "@/lib/jobs";
import { parseSourceUrl } from "@/lib/validate";
import { classify, findCounterpart, videoIdFrom } from "@/lib/youtube-versions";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/**
 * The other YouTube upload of the same recording, when there is one.
 *
 * Kept off /api/probe on purpose: this costs a search and a second probe, and
 * the options panel must not wait on it. The page asks for it after the probe
 * has already landed, and simply shows nothing when the answer is null — which
 * is the usual answer, since most uploads exist only once.
 */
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

  const videoId = parsed.source === "youtube" ? videoIdFrom(parsed.url) : null;
  if (videoId === null) {
    return NextResponse.json(
      { kind: null, counterpart: null },
      { headers: { "Cache-Control": "no-store" } },
    );
  }

  let meta: Awaited<ReturnType<typeof probe>>;
  try {
    meta = await probe(parsed.url, "youtube");
  } catch {
    // A link the main probe could read may still fail here; either way the
    // caller only loses an optional affordance.
    return NextResponse.json(
      { kind: null, counterpart: null },
      { headers: { "Cache-Control": "no-store" } },
    );
  }

  const counterpart = await findCounterpart({
    videoId,
    title: meta.title,
    uploader: meta.uploader,
    music: meta.music,
  }).catch(() => null);

  return NextResponse.json(
    { kind: classify(meta.music), counterpart },
    { headers: { "Cache-Control": "no-store" } },
  );
}
