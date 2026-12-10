import { NextResponse } from "next/server";
import { ensureReady } from "@/lib/jobs";
import {
  isOrganizeKind,
  planOrganize,
  type OrganizeKind,
} from "@/lib/organize";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/** Reads every classification the user has already corrected, and nothing else. */
function parseOverrides(raw: unknown): Record<string, OrganizeKind> {
  const overrides: Record<string, OrganizeKind> = {};
  if (!raw || typeof raw !== "object") return overrides;

  for (const [id, kind] of Object.entries(raw as Record<string, unknown>)) {
    if (id.length > 0 && id.length <= 200 && isOrganizeKind(kind)) {
      overrides[id] = kind;
    }
  }
  return overrides;
}

/**
 * A POST because it carries the overrides, not because it changes anything:
 * planning reads the index and probes files, and moves nothing. The plan is
 * the whole point — the user sees exactly what would happen before it does.
 */
export async function POST(request: Request) {
  await ensureReady();

  let body: unknown = {};
  try {
    body = await request.json();
  } catch {
    // An empty body is the ordinary first call: classify everything fresh.
  }

  const overrides = parseOverrides(
    (body as { overrides?: unknown } | null)?.overrides,
  );

  try {
    return NextResponse.json({ entries: await planOrganize(overrides) });
  } catch (err) {
    return NextResponse.json(
      {
        error:
          err instanceof Error ? err.message : "Could not read the downloads.",
      },
      { status: 500 },
    );
  }
}
