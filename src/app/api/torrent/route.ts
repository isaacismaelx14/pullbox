import { NextResponse } from "next/server";
import { add, engineErrorStatus, readSource, snapshot } from "@/lib/torrent";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

export async function GET() {
  try {
    return NextResponse.json(await snapshot());
  } catch (error) {
    const { error: message, status } = engineErrorStatus(error);
    return NextResponse.json({ error: message }, { status });
  }
}

export async function POST(request: Request) {
  let body: Record<string, unknown>;
  try {
    body = (await request.json()) as Record<string, unknown>;
  } catch {
    return NextResponse.json({ error: "Malformed request." }, { status: 400 });
  }

  const source = readSource(body);
  if ("error" in source) {
    return NextResponse.json({ error: source.error }, { status: 400 });
  }

  try {
    return NextResponse.json({ torrent: await add(source) }, { status: 201 });
  } catch (error) {
    const { error: message, status } = engineErrorStatus(error);
    return NextResponse.json({ error: message }, { status });
  }
}
