import { NextResponse } from "next/server";
import { isFocus, readPreferences, writePreferences } from "@/lib/preferences";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const NO_STORE = { "Cache-Control": "no-store" };

export async function GET() {
  const preferences = await readPreferences();
  return NextResponse.json(preferences, { headers: NO_STORE });
}

export async function PUT(request: Request) {
  let body: unknown;
  try {
    body = await request.json();
  } catch {
    return NextResponse.json({ error: "Malformed request." }, { status: 400 });
  }

  const focus = (body as { focus?: unknown })?.focus;
  // Null is a legitimate value: it is how the first-run question is asked
  // again after someone decides they picked wrong.
  if (focus !== null && !isFocus(focus)) {
    return NextResponse.json({ error: "Unknown focus." }, { status: 400 });
  }

  await writePreferences({ focus });
  return NextResponse.json({ focus }, { headers: NO_STORE });
}
