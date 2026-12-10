import { NextResponse } from "next/server";
import { ensureReady } from "@/lib/jobs";
import {
  applyOrganize,
  isOrganizeKind,
  type OrganizeKind,
} from "@/lib/organize";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const MAX_MOVES = 500;

/**
 * Only a job id and a category cross the wire. The server resolves the paths
 * itself from its own index, so nothing the browser sends is ever treated as a
 * place on disk.
 */
function parseMoves(
  raw: unknown
): { id: string; kind: OrganizeKind }[] | null {
  if (!Array.isArray(raw) || raw.length === 0 || raw.length > MAX_MOVES) {
    return null;
  }

  const moves: { id: string; kind: OrganizeKind }[] = [];
  for (const entry of raw) {
    const id = (entry as { id?: unknown })?.id;
    const kind = (entry as { kind?: unknown })?.kind;
    if (typeof id !== "string" || id.length === 0 || id.length > 200) {
      return null;
    }
    if (!isOrganizeKind(kind)) return null;
    moves.push({ id, kind });
  }
  return moves;
}

export async function POST(request: Request) {
  await ensureReady();

  let body: unknown;
  try {
    body = await request.json();
  } catch {
    return NextResponse.json({ error: "Malformed request." }, { status: 400 });
  }

  const moves = parseMoves((body as { moves?: unknown } | null)?.moves);
  if (!moves) {
    return NextResponse.json(
      { error: "Pick the files to move first." },
      { status: 400 }
    );
  }

  const results = await applyOrganize(moves);
  return NextResponse.json({ results });
}
