import { NextResponse } from "next/server";
import { cachedProbe } from "@/lib/probe-cache";
import { parseSourceUrl } from "@/lib/validate";
import { recall, remember } from "@/lib/version-pairs";
import {
  classify,
  findCounterpart,
  videoIdFrom,
  type Version,
} from "@/lib/youtube-versions";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const NO_STORE = { "Cache-Control": "no-store" };

function answer(kind: Version["kind"] | null, counterpart: Version | null) {
  return NextResponse.json({ kind, counterpart }, { headers: NO_STORE });
}

/**
 * The other YouTube upload of the same recording, when there is one.
 *
 * Kept off /api/probe on purpose: discovering a pair costs a search and a
 * second probe, and the options panel must not wait on it. Once discovered it
 * is remembered in both directions, so flipping between the two versions —
 * which is the whole point of the control this feeds — asks nothing again.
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
  if (videoId === null) return answer(null, null);

  // Before anything costly: this pair may already be known, most often because
  // the user just arrived here from its other half.
  const known = await recall(videoId);
  if (known) return answer(known.kind, known.counterpart);

  let meta: Awaited<ReturnType<typeof cachedProbe>>;
  try {
    meta = await cachedProbe(parsed.url, "youtube");
  } catch {
    // A link the main probe could read may still fail here; either way the
    // caller only loses an optional affordance. Not remembered: a transport
    // failure says nothing about whether a counterpart exists.
    return answer(null, null);
  }

  const kind = classify(meta.music);
  const self: Version = {
    kind,
    videoId,
    url: parsed.url,
    title: meta.title,
    duration: meta.duration,
  };

  // A lecture or a vlog has no other version, and looking anyway costs the
  // page several seconds for an answer that was always going to be null. An
  // art track is music by definition; anything else has to say so.
  if (kind === "video" && !meta.isMusic) {
    await remember(self, null);
    return answer(kind, null);
  }

  const counterpart = await findCounterpart({
    videoId,
    title: meta.title,
    uploader: meta.uploader,
    music: meta.music,
  }).catch(() => null);

  await remember(self, counterpart);
  return answer(kind, counterpart);
}
