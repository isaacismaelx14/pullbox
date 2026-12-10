import { toolReport } from "@/lib/tools";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/** What the setup screen needs: what is present, and whether this machine can
 * be helped automatically at all. */
export async function GET() {
  return Response.json(await toolReport());
}
